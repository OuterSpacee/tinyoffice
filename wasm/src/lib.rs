//! WebAssembly build: a plain C ABI over the command-line logic. The
//! JavaScript side supplies file access (real files in Node, an in-memory
//! map anywhere) through a handful of imported functions.

use std::cell::RefCell;
use tinyoffice::app::Host;
use tinyoffice::{Error, Result};

#[link(wasm_import_module = "tinyoffice")]
extern "C" {
    /// Look up a file; returns its length (and keeps the bytes ready for
    /// `take`) or -1 when it does not exist.
    fn js_read(path: *const u8, path_len: usize) -> i32;
    /// Copy the bytes prepared by the last `js_read`/`js_font_dirs` call.
    fn js_take(dst: *mut u8);
    fn js_write(path: *const u8, path_len: usize, data: *const u8, data_len: usize) -> i32;
    fn js_exists(path: *const u8, path_len: usize) -> i32;
    fn js_print(ptr: *const u8, len: usize, to_stderr: i32);
    /// Current time as a spreadsheet serial number, or NaN.
    fn js_now() -> f64;
    /// Font folders, newline-separated (prepared for `take`); returns the length.
    fn js_font_dirs() -> i32;
}

fn take(len: i32) -> Option<Vec<u8>> {
    if len < 0 {
        return None;
    }
    let mut buf = vec![0u8; len as usize];
    // SAFETY: buf has exactly `len` bytes, the size the host prepared.
    unsafe { js_take(buf.as_mut_ptr()) };
    Some(buf)
}

struct JsHost;

impl Host for JsHost {
    fn read(&self, path: &str) -> Result<Vec<u8>> {
        // SAFETY: pointer and length describe a live &str.
        let n = unsafe { js_read(path.as_ptr(), path.len()) };
        take(n).ok_or_else(|| Error::new(format!("{path}: file not found")))
    }
    fn write(&self, path: &str, data: &[u8]) -> Result<()> {
        // SAFETY: pointers and lengths describe live slices.
        let r = unsafe { js_write(path.as_ptr(), path.len(), data.as_ptr(), data.len()) };
        if r == 0 {
            Ok(())
        } else {
            Err(Error::new(format!("{path}: could not write")))
        }
    }
    fn exists(&self, path: &str) -> bool {
        // SAFETY: pointer and length describe a live &str.
        unsafe { js_exists(path.as_ptr(), path.len()) == 1 }
    }
    fn print(&self, text: &str) {
        // SAFETY: pointer and length describe a live &str.
        unsafe { js_print(text.as_ptr(), text.len(), 0) }
    }
    fn eprint(&self, text: &str) {
        // SAFETY: pointer and length describe a live &str.
        unsafe { js_print(text.as_ptr(), text.len(), 1) }
    }
    fn now(&self) -> Option<f64> {
        // SAFETY: no arguments.
        let v = unsafe { js_now() };
        if v.is_finite() {
            Some(v)
        } else {
            None
        }
    }
    fn font_dirs(&self) -> Vec<String> {
        // SAFETY: no arguments.
        let n = unsafe { js_font_dirs() };
        take(n).map(|b| String::from_utf8_lossy(&b).lines().filter(|l| !l.is_empty()).map(String::from).collect()).unwrap_or_default()
    }
}

thread_local! {
    static KEEP: RefCell<Vec<Vec<u8>>> = const { RefCell::new(Vec::new()) };
}

/// Allocate `len` bytes for the caller to fill (freed with `dealloc`).
#[no_mangle]
pub extern "C" fn alloc(len: usize) -> *mut u8 {
    let mut v = vec![0u8; len.max(1)];
    let p = v.as_mut_ptr();
    KEEP.with(|k| k.borrow_mut().push(v));
    p
}

#[no_mangle]
pub extern "C" fn dealloc(ptr: *mut u8) {
    KEEP.with(|k| k.borrow_mut().retain(|v| !std::ptr::eq(v.as_ptr(), ptr)));
}

/// Stack that LAMBDA recursion may use: the 16 MiB set in build.rs, less
/// room for everything else.
const STACK_BUDGET: usize = 12 << 20;

fn input(ptr: *const u8, len: usize) -> String {
    tinyoffice::formula::set_stack_budget(STACK_BUDGET);
    // SAFETY: the caller passes a buffer it obtained from `alloc` and filled.
    let bytes = unsafe { std::slice::from_raw_parts(ptr, len) };
    String::from_utf8_lossy(bytes).into_owned()
}

/// Run a command line given as a JSON array of strings; returns the exit code.
#[no_mangle]
pub extern "C" fn run(ptr: *const u8, len: usize) -> i32 {
    let text = input(ptr, len);
    let args: Vec<String> = match tinyoffice::json::Json::parse(&text) {
        Ok(tinyoffice::json::Json::Arr(a)) => a.iter().map(|x| x.to_text()).collect(),
        _ => {
            JsHost.eprint("error: arguments must be a JSON array of strings\n");
            return 2;
        }
    };
    tinyoffice::app::run(&JsHost, &args)
}

/// Handle one MCP (JSON-RPC) message; the response, if any, is printed
/// to stdout. Returns 1 when a response was printed.
#[no_mangle]
pub extern "C" fn mcp(ptr: *const u8, len: usize) -> i32 {
    let line = input(ptr, len);
    match tinyoffice::mcp::handle(&JsHost, line.trim()) {
        Some(r) => {
            JsHost.print(&r);
            JsHost.print("\n");
            1
        }
        None => 0,
    }
}
