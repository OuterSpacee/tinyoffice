//! Command-line entry point: the only place that touches the file system,
//! the clock, stdin and stdout.

use std::io::{BufRead, Read, Write};
use std::path::Path;
use tinyoffice::app::{run, Host};
use tinyoffice::{Error, Result};

struct Native;

fn font_dirs() -> Vec<String> {
    let mut dirs: Vec<String> = Vec::new();
    let sep = if cfg!(windows) { ';' } else { ':' };
    if let Ok(v) = std::env::var("TINYOFFICE_FONTS") {
        for p in v.split(sep).filter(|p| !p.is_empty()) {
            if Path::new(p).is_dir() {
                dirs.push(p.to_string());
            }
        }
    }
    let mut roots: Vec<String> = Vec::new();
    if cfg!(windows) {
        let windir = std::env::var("WINDIR").unwrap_or_else(|_| "C:\\Windows".into());
        roots.push(format!("{windir}\\Fonts"));
        if let Ok(l) = std::env::var("LOCALAPPDATA") {
            roots.push(format!("{l}\\Microsoft\\Windows\\Fonts"));
        }
    } else if cfg!(target_os = "macos") {
        roots.extend(["/System/Library/Fonts".to_string(), "/System/Library/Fonts/Supplemental".into(), "/Library/Fonts".into()]);
        if let Ok(h) = std::env::var("HOME") {
            roots.push(format!("{h}/Library/Fonts"));
        }
    } else {
        roots.extend(["/usr/share/fonts".to_string(), "/usr/local/share/fonts".into()]);
        if let Ok(h) = std::env::var("HOME") {
            roots.push(format!("{h}/.local/share/fonts"));
            roots.push(format!("{h}/.fonts"));
        }
    }
    // Font folders on Linux are nested (truetype/dejavu/...): include
    // subfolders a few levels deep.
    fn walk(dir: &Path, depth: u32, out: &mut Vec<String>) {
        if !dir.is_dir() {
            return;
        }
        out.push(dir.to_string_lossy().into_owned());
        if depth == 0 {
            return;
        }
        if let Ok(rd) = std::fs::read_dir(dir) {
            let mut subs: Vec<_> = rd.filter_map(|e| e.ok()).map(|e| e.path()).filter(|p| p.is_dir()).collect();
            subs.sort();
            for s in subs {
                walk(&s, depth - 1, out);
            }
        }
    }
    for r in roots {
        walk(Path::new(&r), if cfg!(windows) { 0 } else { 3 }, &mut dirs);
    }
    dirs
}

impl Host for Native {
    fn read(&self, path: &str) -> Result<Vec<u8>> {
        if path == "-" {
            let mut buf = Vec::new();
            std::io::stdin().read_to_end(&mut buf).map_err(|e| Error::new(format!("stdin: {e}")))?;
            return Ok(buf);
        }
        std::fs::read(path).map_err(|e| Error::new(format!("{path}: {e}")))
    }

    /// Write to a temporary file in the same folder, then rename over the
    /// target, so a failure never leaves a half-written file.
    fn write(&self, path: &str, data: &[u8]) -> Result<()> {
        if path == "-" {
            let mut o = std::io::stdout().lock();
            return o.write_all(data).and_then(|_| o.flush()).map_err(|e| Error::new(format!("stdout: {e}")));
        }
        let target = Path::new(path);
        let dir = match target.parent() {
            Some(d) if !d.as_os_str().is_empty() => d.to_path_buf(),
            _ => Path::new(".").to_path_buf(),
        };
        if !dir.is_dir() {
            return Err(Error::new(format!("{path}: folder {} does not exist", dir.display())));
        }
        let name = target.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "out".into());
        let tmp = dir.join(format!(".{name}.{}.tmp", std::process::id()));
        let res = (|| -> std::io::Result<()> {
            let mut f = std::fs::File::create(&tmp)?;
            f.write_all(data)?;
            f.sync_all()?;
            drop(f);
            std::fs::rename(&tmp, target)
        })();
        if let Err(e) = res {
            let _ = std::fs::remove_file(&tmp);
            return Err(Error::new(format!("{path}: {e}")));
        }
        Ok(())
    }

    fn exists(&self, path: &str) -> bool {
        Path::new(path).exists()
    }

    fn print(&self, text: &str) {
        let mut o = std::io::stdout().lock();
        let _ = o.write_all(text.as_bytes());
        let _ = o.flush();
    }

    fn eprint(&self, text: &str) {
        let _ = std::io::stderr().write_all(text.as_bytes());
    }

    /// Current time as a spreadsheet serial (UTC; set --now for a fixed
    /// or local time).
    fn now(&self) -> Option<f64> {
        let d = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).ok()?;
        Some(25569.0 + d.as_secs_f64() / 86400.0)
    }

    fn font_files(&self) -> Vec<String> {
        let sep = if cfg!(windows) { ';' } else { ':' };
        std::env::var("TINYOFFICE_FONTS").map(|v| v.split(sep).filter(|p| Path::new(p).is_file()).map(String::from).collect()).unwrap_or_default()
    }

    fn font_dirs(&self) -> Vec<String> {
        font_dirs()
    }
}

fn mcp() -> i32 {
    let host = Native;
    let stdin = std::io::stdin();
    let mut line = String::new();
    let mut input = stdin.lock();
    loop {
        line.clear();
        match input.read_line(&mut line) {
            Ok(0) => return 0,
            Ok(_) => {}
            Err(e) => {
                host.eprint(&format!("mcp: {e}\n"));
                return 1;
            }
        }
        let l = line.trim();
        if l.is_empty() {
            continue;
        }
        if let Some(resp) = tinyoffice::mcp::handle(&host, l) {
            let mut o = std::io::stdout().lock();
            let _ = o.write_all(resp.as_bytes());
            let _ = o.write_all(b"\n");
            let _ = o.flush();
        }
    }
}

/// Stack for the work thread: deep LAMBDA recursion needs more than the
/// main thread's (1 MiB on Windows). Only touched pages are committed.
const STACK: usize = 256 << 20;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    fn work(args: &[String]) -> i32 {
        if args.first().map(String::as_str) == Some("mcp") {
            mcp()
        } else {
            run(&Native, args)
        }
    }
    let a = args.clone();
    let code = match std::thread::Builder::new().stack_size(STACK).spawn(move || {
        tinyoffice::formula::set_stack_budget(STACK - (16 << 20));
        work(&a)
    }) {
        Ok(t) => t.join().unwrap_or(1),
        // No thread: work on the main thread with the default budget.
        Err(_) => work(&args),
    };
    std::process::exit(code);
}
