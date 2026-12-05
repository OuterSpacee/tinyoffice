# tinyoffice output in LibreOffice

Measured by `python bench/libreoffice_check.py --runs 5` on 2026-12-05, Windows 11.

- LibreOffice 26.8.3.1 861effc5289d539f15c4c18d1ba8579ffd78728b
- LibreOffice runs headless (`soffice --headless --convert-to ...`) with an empty profile of its own, set to
  recalculate every workbook when it is loaded.

## Every file loads

LibreOffice does not report when it had to repair a file, so this shows that each file loads and prints,
not that LibreOffice found nothing wrong with it. The damaged copies below show how much it tolerates.

| File | Loads and prints to PDF | Pages |
|---|---|--:|
| examples/out/contract-v1.docx | yes | 1 |
| examples/out/contract-v2.docx | yes | 1 |
| examples/out/deck-edited.pptx | yes | 6 |
| examples/out/deck.pptx | yes | 5 |
| examples/out/invoice.docx | yes | 1 |
| examples/out/mcp-status.docx | yes | 1 |
| examples/out/model-lambda.xlsx | yes | 1 |
| examples/out/model-ranked.xlsx | yes | 3 |
| examples/out/model-upside.xlsx | yes | 2 |
| examples/out/model.xlsx | yes | 2 |
| examples/out/offer-priya.docx | yes | 1 |
| examples/out/offer-template.docx | yes | 1 |
| examples/out/report.docx | yes | 1 |
| examples/out/sales.xlsx | yes | 2 |
| bench/work/big.xlsx | yes | 1112 |
| bench/work/deck.pptx | yes | 20 |
| bench/work/model.xlsx | yes | 45 |
| bench/work/out.docx | yes | 18 |
| bench/work/out.pptx | yes | 20 |
| bench/work/out.xlsx | yes | 45 |
| bench/work/report.docx | yes | 18 |

21 of 21 files load and print.

Damaged copies (`cut`: the main XML part is cut off half way; `bad`: a shared-string index out of range in the
workbook, a bogus element in the document, a slide without its relationships in the deck):

| Damaged copy | LibreOffice's answer |
|---|---|
| damaged-cut.docx | no output |
| damaged-bad.docx | loads and prints, 1 page(s) |
| damaged-cut.xlsx | loads and prints, 1 page(s) |
| damaged-bad.xlsx | loads and prints, 1 page(s) |
| damaged-cut.pptx | loads and prints, 6 page(s) |
| damaged-bad.pptx | loads and prints, 6 page(s) |

## Cell values: tinyoffice and LibreOffice

LibreOffice recalculates each workbook when it loads it and saves it as flat ODS. Every non-empty cell is
compared with the value tinyoffice calculated: same kind, numbers equal to 1e-9 relative.

Control: in a copy of `examples/out/model-lambda.xlsx` the stored result of C8 was changed from 0.0795719 to 123456789.
LibreOffice gives `e:Err:509` for that cell, so the values below are its own, not the stored ones.

| Workbook | Sheets | Cells compared | Formulas | Different | Errors with another code | `#NAME?` in LibreOffice |
|---|--:|--:|--:|--:|--:|--:|
| examples/out/model-lambda.xlsx | 1 | 38 | 7 | 7 | 0 | 12 |
| examples/out/model-ranked.xlsx | 2 | 67 | 35 | 0 | 0 | 1 |
| examples/out/model-upside.xlsx | 2 | 60 | 33 | 0 | 0 | 0 |
| examples/out/model.xlsx | 2 | 60 | 33 | 0 | 0 | 0 |
| examples/out/sales.xlsx | 2 | 51 | 13 | 0 | 0 | 0 |
| bench/work/big.xlsx | 1 | 200,004 | 0 | 0 | 0 | 0 |
| bench/work/model.xlsx | 1 | 14,014 | 8,006 | 0 | 0 | 0 |
| bench/work/out.xlsx | 1 | 14,014 | 8,006 | 0 | 0 | 0 |

`#NAME?` in LibreOffice: the cell uses something LibreOffice does not have, such as a reference to a
whole spilled range (`H2#`).

Cells that differ:

| Workbook | Cell | tinyoffice | LibreOffice |
|---|---|---|---|
| examples/out/model-lambda.xlsx | Plan!D2 | `n:30233.088000000003` | `e:Err:514` |
| examples/out/model-lambda.xlsx | Plan!D3 | `n:32626.54080000001` | `e:Err:514` |
| examples/out/model-lambda.xlsx | Plan!D4 | `n:35271.93600000001` | `e:Err:514` |
| examples/out/model-lambda.xlsx | Plan!D5 | `n:38043.30240000001` | `e:Err:514` |
| examples/out/model-lambda.xlsx | Plan!D6 | `n:41066.6112` | `e:Err:514` |
| examples/out/model-lambda.xlsx | Plan!C8 | `n:0.07957194409164137` | `e:Err:509` |
| examples/out/model-lambda.xlsx | Plan!C11 | `n:0.07947019867549665` | `e:Err:509` |

## Formula corpus: written by tinyoffice, recalculated by LibreOffice

The 959 formulas of `tests/corpus/cases.txt`, entered into a workbook by tinyoffice (`tinyoffice set`),
recalculated by LibreOffice. All rows are in `bench/libreoffice_corpus.tsv`.

Excel's answers for the same formulas are in `bench/office.md`. The third column counts the formulas where
Excel gave the value tinyoffice gives; the last one the 96 formulas that Excel could not calculate
(functions it does not have, most of them dynamic-array functions).

| Result | Formulas | Excel gives tinyoffice's value | Excel could not calculate |
|---|--:|--:|--:|
| same value in LibreOffice and tinyoffice | 850 | 782 | 67 |
| a spill that is blocked in both (`#SPILL!`; tinyoffice stores it as `#VALUE!`) | 2 | 0 | 0 |
| same to 7 significant digits | 1 | 0 | 0 |
| an error in both, with different codes | 33 | 32 | 1 |
| different value | 46 | 40 | 6 |
| depends on the clock or on random numbers | 0 | 0 | 0 |
| `#NAME?` in LibreOffice: it does not have the function or cannot read the formula | 23 | 1 | 22 |
| not accepted by tinyoffice | 4 | 0 | 0 |

LibreOffice gives another value or another error code than tinyoffice for 79 formulas. In 72 of them
Excel gives tinyoffice's result: these are places where LibreOffice and Excel differ (TRUE as 1,
the leap day of 1900, `Err:502` instead of `#NUM!`, and the like), and tinyoffice follows Excel.

Formulas with a different value:

| Formula | tinyoffice | LibreOffice | Excel |
|---|---|---|---|
| `TRUE&""` | `s:TRUE` | `s:1` | agree |
| `"a"<TRUE` | `b:TRUE` | `b:FALSE` | agree |
| `12345678901234567890&""` | `s:12345678901234500000` | `s:1.23456789012345E+019` | agree |
| `100000000000000000&""` | `s:100000000000000000` | `s:1E+017` | agree |
| `TYPE(TRUE)` | `n:4.0` | `n:1.0` | agree |
| `ERROR.TYPE(#REF!)` | `n:4.0` | `n:5.0` | agree |
| `SUM(Data!F2:F11)` | `n:22.0` | `n:23.0` | agree |
| `SUM("1",2)` | `n:3.0` | `e:#VALUE!` | agree |
| `MROUND(5,-2)` | `e:#NUM!` | `n:6.0` | agree |
| `POWER(0,0)` | `e:#NUM!` | `n:1.0` | agree |
| `ATAN2(0,0)` | `e:#DIV/0!` | `n:0.0` | agree |
| `SUBTOTAL(2,Data!F2:F11)` | `n:4.0` | `n:6.0` | agree |
| `AVERAGE(Data!F2:F11)` | `n:5.5` | `n:3.83333333333333` | agree |
| `AVERAGEA(1,TRUE,"x")` | `e:#VALUE!` | `n:0.666666666666667` | agree |
| `COUNT(Data!F2:F11)` | `n:4.0` | `n:6.0` | agree |
| `COUNTIF(Data!F2:F11,TRUE)` | `n:1.0` | `n:2.0` | agree |
| `MAX(1,"5",TRUE)` | `n:5.0` | `e:Err:504` | agree |
| `PERCENTRANK(Data!A2:A11,30)` | `n:0.666` | `n:0.667` | agree |
| `PERCENTRANK({1,2,3,4,5,6,7,8,9,10},4.5,2)` | `n:0.38` | `n:0.39` | agree |
| `CONCATENATE("a","b",1,TRUE)` | `s:ab1TRUE` | `s:ab11` | agree |
| `TEXTJOIN("-",FALSE,Data!F4:F6)` | `s:TRUE--5` | `s:1--5` | agree |
| `TEXTJOIN("-",TRUE,Data!F4:F6)` | `s:TRUE-5` | `s:1-5` | agree |
| `LEN(TRUE)` | `n:4.0` | `n:1.0` | agree |
| `FIND("","abc")` | `n:1.0` | `e:#VALUE!` | agree |
| `NUMBERVALUE("3.5%")` | `n:0.035` | `e:#VALUE!` | agree |
| `DOLLAR(-1234.567,-2)` | `s:($1,200)` | `s:-$1,200` | agree |
| `DOLLAR(-0.123,4)` | `s:($0.1230)` | `s:-$0.1230` | agree |
| `CODE("")` | `e:#VALUE!` | `n:0.0` | agree |
| `DATE(108,1,2)` | `n:39449.0` | `e:#VALUE!` | agree |
| `DATE(1900,2,29)` | `n:60.0` | `n:61.0` | agree |
| `DATE(10000,1,1)` | `e:#NUM!` | `n:2958466.0` | agree |
| `DAY(60)` | `n:29.0` | `n:28.0` | agree |
| `DAY(59)` | `n:28.0` | `n:27.0` | agree |
| `YEAR(0)` | `n:1900.0` | `n:1899.0` | agree |
| `MONTH(0)` | `n:1.0` | `n:12.0` | agree |
| `DAY(0)` | `n:0.0` | `n:30.0` | agree |
| `WEEKNUM(DATE(2024,12,31))` | `n:53.0` | `n:1.0` | agree |
| `MATCH(TRUE,Data!F2:F11,0)` | `n:3.0` | `n:1.0` | agree |
| `SUM(OFFSET(Data!A2:A3,1,4,2,2))` | `n:9.0` | `n:10.0` | agree |
| `ADDRESS(2,3,1,FALSE,"[Book1]Sheet1")` | `s:[Book1]Sheet1!R2C3` | `s:'[Book1]Sheet1'!R2C3` | agree |
| `LAMBDA(x,x*2)(5)` | `n:10.0` | `e:Err:509` | not in this Excel |
| `LAMBDA(a,b,a^b)(2,10)` | `n:1024.0` | `e:Err:509` | not in this Excel |
| `LET(f,LAMBDA(x,x+1),f(3))` | `n:4.0` | `e:Err:509` | not in this Excel |
| `LET(rate,0.1,tax,LAMBDA(v,v*rate),tax(Data!A2))` | `n:1.0` | `e:Err:509` | not in this Excel |
| `LAMBDA(x,y,IF(ISOMITTED(y),"Missing second argument",x+y))(1,)` | `s:Missing second argument` | `e:Err:509` | not in this Excel |
| `LAMBDA(x,y,IF(ISOMITTED(y),"Missing second argument",x+y))(1,2)` | `n:3.0` | `e:Err:509` | not in this Excel |

Same to 7 digits only:

| Formula | tinyoffice | LibreOffice | Excel |
|---|---|---|---|
| `RATE(10,-100,1000)` | `n:1.2345334901032218e-17` | `n:6.1185791462466e-11` | close |

An error in both, with different codes:

| Formula | tinyoffice | LibreOffice | Excel |
|---|---|---|---|
| `CHOOSE(4,"a","b","c")` | `e:#VALUE!` | `e:Err:502` | agree |
| `POWER(0,-1)` | `e:#DIV/0!` | `e:#NUM!` | agree |
| `SQRT(-16)` | `e:#NUM!` | `e:Err:502` | agree |
| `LN(0)` | `e:#NUM!` | `e:Err:502` | agree |
| `FACT(-1)` | `e:#NUM!` | `e:Err:502` | agree |
| `MDETERM({1,2})` | `e:#VALUE!` | `e:Err:502` | agree |
| `MODE(1,2,3)` | `e:#N/A` | `e:#VALUE!` | agree |
| `LARGE(Data!A2:A11,11)` | `e:#NUM!` | `e:#VALUE!` | agree |
| `PERCENTILE.EXC(Data!E2:E11,0.01)` | `e:#NUM!` | `e:Err:504` | agree |
| `QUARTILE(Data!A2:A11,5)` | `e:#NUM!` | `e:Err:502` | agree |
| `GAMMA(0)` | `e:#NUM!` | `e:Err:502` | agree |
| `LEFT("abc",-1)` | `e:#VALUE!` | `e:Err:502` | agree |
| `MID("abc",0,1)` | `e:#VALUE!` | `e:Err:502` | agree |
| `VALUE("abc")` | `e:#VALUE!` | `e:Err:502` | agree |
| `TIME(0,-1,0)` | `e:#NUM!` | `e:Err:502` | agree |
| `WEEKDAY(45292,4)` | `e:#NUM!` | `e:Err:502` | agree |
| `DATEDIF(DATE(2024,3,1),DATE(2024,1,1),"D")` | `e:#NUM!` | `e:Err:502` | agree |
| `WORKDAY.INTL(DATE(2012,1,1),30,0)` | `e:#NUM!` | `e:#VALUE!` | agree |
| `DATEVALUE("abc")` | `e:#VALUE!` | `e:Err:502` | agree |
| `VLOOKUP(60,Tbl!A2:C6,4,FALSE)` | `e:#REF!` | `e:Err:502` | agree |
| `VLOOKUP(60,Tbl!A2:C6,0,FALSE)` | `e:#VALUE!` | `e:Err:502` | agree |
| `HLOOKUP("Bolts",Tbl!E1:G3,4)` | `e:#REF!` | `e:Err:502` | agree |
| `OFFSET(Data!A2,-2,0)` | `e:#REF!` | `e:Err:502` | agree |
| `ROWS(OFFSET(Data!A2,0,0,-3,1))` | `e:#REF!` | `e:Err:502` | agree |
| `IRR({100,200})` | `e:#NUM!` | `e:Err:523` | agree |
| `VLOOKUP(1,1,1)` | `e:#N/A` | `e:Err:504` | agree |
| `SQRT(-1)` | `e:#NUM!` | `e:Err:502` | agree |
| `LN(-1)` | `e:#NUM!` | `e:Err:502` | agree |
| `LOG(1,1)` | `e:#DIV/0!` | `e:Err:502` | agree |
| `FACT(171)` | `e:#NUM!` | `e:#VALUE!` | agree |
| `CHOOSE(0,1,2)` | `e:#VALUE!` | `e:Err:502` | agree |
| `REPT("a",-1)` | `e:#VALUE!` | `e:Err:502` | agree |
| `LAMBDA(x,y,x+y)(1)` | `e:#VALUE!` | `e:Err:509` | not in this Excel |

`#NAME?` in LibreOffice:

| Formula | tinyoffice | LibreOffice | Excel |
|---|---|---|---|
| `VALUETOTEXT("abc")` | `s:abc` | `e:#NAME?` | not in this Excel |
| `VALUETOTEXT("abc",1)` | `s:"abc"` | `e:#NAME?` | not in this Excel |
| `VALUETOTEXT(12.5)` | `s:12.5` | `e:#NAME?` | not in this Excel |
| `AVERAGE(Data!A2:A11)+#REF!` | `e:#REF!` | `e:#NAME?` | agree |
| `LET(x,5,LET(y,x+1,x*y))` | `n:30.0` | `e:#NAME?` | not in this Excel |
| `LAMBDA(x,x)` | `e:#VALUE!` | `e:#NAME?` | not in this Excel |
| `SUM(MAP(Data!A2:A11,LAMBDA(a,IF(a>4,a*a,a))))` | `n:15524.5` | `e:#NAME?` | not in this Excel |
| `INDEX(MAP({1,2,3},{10,20,30},LAMBDA(a,b,a*b)),3)` | `n:90.0` | `e:#NAME?` | not in this Excel |
| `MAP({1,2},LAMBDA(a,b,a+b))` | `e:#VALUE!` | `e:#NAME?` | not in this Excel |
| `REDUCE(,Data!A2:A11,LAMBDA(a,b,a+b^2))` | `n:15540.25` | `e:#NAME?` | not in this Excel |
| `REDUCE(1,Data!E2:E11,LAMBDA(a,b,IF(b>5,a*b,a)))` | `n:30240.0` | `e:#NAME?` | not in this Excel |
| `REDUCE(0,Data!E2:E11,LAMBDA(a,n,IF(ISEVEN(n),1+a,a)))` | `n:5.0` | `e:#NAME?` | not in this Excel |
| `REDUCE(0,{1,2},LAMBDA(a,a))` | `e:#VALUE!` | `e:#NAME?` | not in this Excel |
| `INDEX(SCAN(1,{1,2,3;4,5,6},LAMBDA(a,b,a*b)),2,3)` | `n:720.0` | `e:#NAME?` | not in this Excel |
| `INDEX(SCAN("",{"a","b","c";"d","e","f"},LAMBDA(a,b,a&b)),2,2)` | `s:abcde` | `e:#NAME?` | not in this Excel |
| `SUM(BYROW({1,2,3;4,5,6},LAMBDA(r,MAX(r))))` | `n:9.0` | `e:#NAME?` | not in this Excel |
| `INDEX(BYROW({1,2,3;4,5,6},LAMBDA(r,SUMSQ(r))),2)` | `n:77.0` | `e:#NAME?` | not in this Excel |
| `SUM(BYCOL({1,2,3;4,5,6},LAMBDA(c,MAX(c))))` | `n:15.0` | `e:#NAME?` | not in this Excel |
| `INDEX(BYCOL({1,2,3;4,5,6},LAMBDA(c,SUMSQ(c))),1,3)` | `n:45.0` | `e:#NAME?` | not in this Excel |
| `BYROW({1,2;3,4},5)` | `e:#VALUE!` | `e:#NAME?` | not in this Excel |
| `SUM(BYROW(Data!A2:B11,LAMBDA(r,COUNT(r))))` | `n:10.0` | `e:#NAME?` | not in this Excel |
| `SUM(MAKEARRAY(3,3,LAMBDA(r,c,r*c)))` | `n:36.0` | `e:#NAME?` | not in this Excel |
| `MAKEARRAY(0,3,LAMBDA(r,c,r*c))` | `e:#VALUE!` | `e:#NAME?` | not in this Excel |

## Speed and size

Median of 5 runs after one warm-up run. Both are the wall time of the whole process, from start to exit
with the PDF written; LibreOffice is started for each file, as a script that converts one file would.

| Task | tinyoffice | LibreOffice | Pages and paper (tinyoffice / LibreOffice) | PDF bytes (tinyoffice / LibreOffice) |
|---|--:|--:|--:|--:|
| DOCX → PDF (60-section report) | 55 ms | 1,945 ms | 18, A4 / 18, A4 | 64,254 / 718,016 |
| XLSX → PDF (2,000 rows, 8,006 formulas) | 163 ms | 1,472 ms | 42, A4 / 45, Letter | 185,800 / 3,624,756 |
| PPTX → PDF (20 slides) | 19 ms | 1,178 ms | 20, 540 x 960 pt / 20, 540 x 960 pt | 12,320 / 169,181 |

| Size on disk | Bytes | Files |
|---|--:|--:|
| `tinyoffice.exe` | 1,611,776 | 1 |
| LibreOffice install folder | 733,873,922 | 13,805 |
