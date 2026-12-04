# Opens files in Microsoft Word, Excel and PowerPoint through COM automation
# and writes what the applications report as JSON. Run by bench/office_check.py.
#
#   powershell -NoProfile -ExecutionPolicy Bypass -File bench/office_check.ps1 -Manifest in.json -Out out.json
#
# The manifest lists files per application:
#   {"word":       [{"path": "a.docx", "pdf": "a.pdf"}],
#    "excel":      [{"path": "a.xlsx"},
#                   {"path": "data.xlsx", "sheet": "Cases", "formulas": [{"cell": "B2", "formula": "=1+1"}], "save": "typed.xlsx"}],
#    "probe_functions": ["XLOOKUP", "SUM"],
#    "powerpoint": [{"path": "a.pptx", "pdf": "a.pdf", "png": "a-1.png"}]}
# Alerts are switched off and repair is not allowed, so a file that an
# application would offer to repair shows up as an error here.
param([Parameter(Mandatory = $true)][string]$Manifest, [Parameter(Mandatory = $true)][string]$Out)
$ErrorActionPreference = 'Stop'
$m = Get-Content -Raw -Encoding UTF8 $Manifest | ConvertFrom-Json
$missing = [Type]::Missing
$product = ''
try { $product = (Get-ItemProperty 'HKLM:\SOFTWARE\Microsoft\Office\ClickToRun\Configuration').ProductReleaseIds } catch { }
$result = [ordered]@{ product = $product; versions = [ordered]@{}; start_ms = [ordered]@{}; word = @(); excel = @(); powerpoint = @() }

function Running($name) { return [bool](Get-Process -Name $name -ErrorAction SilentlyContinue) }
# Office puts the full path of the file into its messages; the report keeps the file name only.
function Message($e) { return (($e.Exception.Message -replace '\s+', ' ') -replace '[A-Za-z]:\\\S*\\', '').Trim() }

# Excel returns error values as 32-bit integers; every other number is a double.
$xlErrors = @{ -2146826288 = '#NULL!'; -2146826281 = '#DIV/0!'; -2146826273 = '#VALUE!'; -2146826265 = '#REF!';
    -2146826259 = '#NAME?'; -2146826252 = '#NUM!'; -2146826246 = '#N/A'; -2146826245 = '#GETTING_DATA';
    -2146826243 = '#SPILL!'; -2146826242 = '#CONNECT!'; -2146826241 = '#BLOCKED!'; -2146826240 = '#UNKNOWN!';
    -2146826239 = '#FIELD!'; -2146826238 = '#CALC!' }
function Encode($v) {
    if ($null -eq $v) { return 'blank' }
    if ($v -is [int]) { if ($xlErrors.ContainsKey($v)) { return 'e:' + $xlErrors[$v] } else { return "e:#$v" } }
    if ($v -is [bool]) { if ($v) { return 'b:TRUE' } else { return 'b:FALSE' } }
    if ($v -is [double]) { return 'n:' + $v.ToString('R', [Globalization.CultureInfo]::InvariantCulture) }
    return 's:' + [string]$v
}

# ---------------------------------------------------------------- Word
if ($m.word) {
    $own = -not (Running 'WINWORD')
    $start = [Diagnostics.Stopwatch]::StartNew()
    $word = New-Object -ComObject Word.Application
    $word.Visible = $false
    $word.DisplayAlerts = 0
    $result.start_ms.word = $start.ElapsedMilliseconds
    $result.versions.word = "$($word.Name) $($word.Version) build $($word.Build)"
    foreach ($f in $m.word) {
        $r = [ordered]@{ path = $f.path; ok = $false }
        $sw = [Diagnostics.Stopwatch]::StartNew()
        try {
            # FileName, ConfirmConversions, ReadOnly, AddToRecentFiles, 4 passwords/revert,
            # WritePasswordTemplate, Format, Encoding, Visible, OpenAndRepair
            $doc = $word.Documents.Open($f.path, $false, $true, $false, $missing, $missing, $missing, $missing,
                $missing, $missing, $missing, $false, $false)
            $r.open_ms = $sw.ElapsedMilliseconds
            $r.pages = $doc.ComputeStatistics(2)
            $r.words = $doc.ComputeStatistics(0)
            $r.paragraphs = $doc.Paragraphs.Count
            $r.tables = $doc.Tables.Count
            $r.pictures = $doc.InlineShapes.Count + $doc.Shapes.Count
            $r.footnotes = $doc.Footnotes.Count
            $r.revisions = $doc.Revisions.Count
            $r.comments = $doc.Comments.Count
            if ($f.pdf) {
                $sw.Restart()
                $doc.ExportAsFixedFormat($f.pdf, 17)
                $r.pdf_ms = $sw.ElapsedMilliseconds
            }
            $doc.Close(0)
            $r.ok = $true
        } catch { $r.error = Message $_ }
        $result.word += $r
    }
    if ($own) { $word.Quit() }
    [void][Runtime.InteropServices.Marshal]::ReleaseComObject($word)
}

# --------------------------------------------------------------- Excel
if ($m.excel) {
    $start = [Diagnostics.Stopwatch]::StartNew()
    $xl = New-Object -ComObject Excel.Application
    $xl.Visible = $false
    $result.start_ms.excel = $start.ElapsedMilliseconds
    $xl.DisplayAlerts = $false
    $xl.AskToUpdateLinks = $false
    $xl.EnableEvents = $false
    $result.versions.excel = "$($xl.Name) $($xl.Version) build $($xl.Build)"
    if ($m.probe_functions) {
        # Which function names does this Excel not know? Typed in lower case
        # with no arguments, a known name is refused (too few arguments) or
        # comes back in upper case; an unknown one is kept as typed.
        $scratch = $xl.Workbooks.Add()
        $cell = $scratch.Worksheets.Item(1).Range('A1')
        $unknown = @()
        foreach ($name in $m.probe_functions) {
            $typed = '=' + $name.ToLower() + '()'
            try { $cell.Formula = $typed; if ([string]$cell.Formula -ceq $typed) { $unknown += $name } } catch { }
            $cell.ClearContents() | Out-Null
        }
        $scratch.Close($false)
        $result.unknown_functions = $unknown
    }
    foreach ($f in $m.excel) {
        $r = [ordered]@{ path = $f.path; ok = $false }
        $sw = [Diagnostics.Stopwatch]::StartNew()
        try {
            # Filename, UpdateLinks (0 = never), ReadOnly
            $wb = $xl.Workbooks.Open($f.path, 0, $true)
            $r.open_ms = $sw.ElapsedMilliseconds
            $caption = [string]$xl.ActiveWindow.Caption
            $r.caption = $caption
            $r.repaired = ($caption -match 'Repaired')
            if ($f.formulas) {
                # Enter formulas as a user would type them (ordinary, non-array formulas).
                $target = $wb.Worksheets.Item($f.sheet)
                $rejected = @()
                foreach ($e in $f.formulas) {
                    try { $target.Range($e.cell).Formula = $e.formula } catch { $rejected += $e.cell }
                }
                $r.rejected = $rejected
            }
            $xl.CalculateFullRebuild()
            $sheets = @()
            $charts = 0
            foreach ($ws in $wb.Worksheets) {
                $used = $ws.UsedRange
                $s = [ordered]@{ name = $ws.Name; range = $used.Address($false, $false); cells = [ordered]@{}; formulas = 0 }
                $charts += $ws.ChartObjects().Count
                $rows = $used.Rows.Count
                $cols = $used.Columns.Count
                $r0 = $used.Row
                $c0 = $used.Column
                $vals = $used.Value2
                $fs = $used.Formula
                for ($i = 1; $i -le $rows; $i++) {
                    for ($j = 1; $j -le $cols; $j++) {
                        if ($rows -eq 1 -and $cols -eq 1) { $v = $vals; $fx = $fs } else { $v = $vals[$i, $j]; $fx = $fs[$i, $j] }
                        if ($null -eq $v) { continue }
                        $addr = $ws.Cells.Item($r0 + $i - 1, $c0 + $j - 1).Address($false, $false)
                        $s.cells[$addr] = Encode $v
                        if (([string]$fx).StartsWith('=')) { $s.formulas++ }
                    }
                }
                $sheets += $s
            }
            $r.sheets = $sheets
            $r.charts = $charts
            if ($f.pdf) {
                $sw.Restart()
                $wb.ExportAsFixedFormat(0, $f.pdf)
                $r.pdf_ms = $sw.ElapsedMilliseconds
            }
            if ($f.save) { $wb.SaveAs($f.save, 51) }
            $wb.Close($false)
            $r.ok = -not $r.repaired
        } catch { $r.error = Message $_ }
        $result.excel += $r
    }
    $xl.Quit()
    [void][Runtime.InteropServices.Marshal]::ReleaseComObject($xl)
}

# ---------------------------------------------------------- PowerPoint
if ($m.powerpoint) {
    # PowerPoint has one instance per user: only quit it if it was not running.
    $own = -not (Running 'POWERPNT')
    $start = [Diagnostics.Stopwatch]::StartNew()
    $pp = New-Object -ComObject PowerPoint.Application
    $pp.DisplayAlerts = 1
    $result.start_ms.powerpoint = $start.ElapsedMilliseconds
    $result.versions.powerpoint = "$($pp.Name) $($pp.Version) build $($pp.Build)"
    foreach ($f in $m.powerpoint) {
        $r = [ordered]@{ path = $f.path; ok = $false }
        $sw = [Diagnostics.Stopwatch]::StartNew()
        try {
            # FileName, ReadOnly, Untitled, WithWindow
            $pres = $pp.Presentations.Open($f.path, -1, 0, 0)
            $r.open_ms = $sw.ElapsedMilliseconds
            $r.slides = $pres.Slides.Count
            $slides = @()
            foreach ($sl in $pres.Slides) {
                $title = ''
                if ($sl.Shapes.HasTitle -eq -1) { $title = $sl.Shapes.Title.TextFrame.TextRange.Text }
                $charts = 0; $tables = 0; $pictures = 0
                foreach ($sh in $sl.Shapes) {
                    if ($sh.HasChart -eq -1) { $charts++ }
                    if ($sh.HasTable -eq -1) { $tables++ }
                    if ($sh.Type -eq 13) { $pictures++ }
                }
                $notes = ''
                try { $notes = $sl.NotesPage.Shapes.Placeholders.Item(2).TextFrame.TextRange.Text } catch { }
                $slides += [ordered]@{ title = $title; layout = $sl.CustomLayout.Name; shapes = $sl.Shapes.Count;
                    charts = $charts; tables = $tables; pictures = $pictures; notes = $notes.Length }
            }
            $r.slide_list = $slides
            if ($f.pdf) {
                $sw.Restart()
                $pres.SaveAs($f.pdf, 32)
                $r.pdf_ms = $sw.ElapsedMilliseconds
            }
            if ($f.png) { $pres.Slides.Item([int]$f.png_slide).Export($f.png, 'PNG', 1280, 720) }
            $pres.Close()
            $r.ok = $true
        } catch { $r.error = Message $_ }
        $result.powerpoint += $r
    }
    if ($own) { $pp.Quit() }
    [void][Runtime.InteropServices.Marshal]::ReleaseComObject($pp)
}

[GC]::Collect()
$json = $result | ConvertTo-Json -Depth 8
[IO.File]::WriteAllText($Out, $json, (New-Object Text.UTF8Encoding($false)))
