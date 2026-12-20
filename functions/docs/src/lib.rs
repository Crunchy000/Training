//! Lab's document calls for the page. Lab's db task turns a batch's
//! `{"docs": COLL, ...}` entries into SQL and runs it on the database
//! (src/lab/docs.rs, Lab's own, unchanged); here the database is the
//! page's (sql.js), reached through one import:
//!
//!   env.exec(ptr, len) -> u64      {"sql": TEXT, "params": [...]} in,
//!                                  {"columns", "rows", "changes", "last_row_id"}
//!                                  or {"error", "code"} out (ptr << 32 | len)
//!
//! and one export: `run(ptr, len) -> u64`, an entry in, its result
//! (`{"columns", "rows", "changes", "last_row_id"}`) or its error
//! (`{"error", "code", "hint"}`) out. `alloc` and `free` move the bytes.
#![no_std]
extern crate alloc;

use alloc::string::String;
use alloc::vec::Vec;
use serde_json::{json, Map, Value as J};

#[path = "lab/fail.rs"]
#[allow(dead_code)]
mod fail;
#[path = "lab/docs.rs"]
#[allow(dead_code)]
mod docs;

/// What docs.rs takes from the db task's `sql`.
mod sql {
    use alloc::string::String;
    use alloc::vec::Vec;

    #[derive(Clone, Debug, PartialEq)]
    #[allow(dead_code)]
    pub enum Value {
        Null,
        Int(i64),
        Real(f64),
        Text(String),
        Blob(Vec<u8>),
    }

    #[derive(Clone, Debug, PartialEq, Default)]
    pub struct Out {
        pub columns: Vec<String>,
        pub rows: Vec<Vec<Value>>,
        pub changes: i64,
        pub last_row_id: i64,
        pub count: Option<u64>,
    }
}

use fail::Fail;
use sql::{Out, Value};

// The heap (no_std has none): blocks of a power of two in size, carved
// from pages the memory grows by, and kept on a free list per size when
// freed, so the page's many calls reuse them.
mod heap {
    use core::alloc::{GlobalAlloc, Layout};

    pub struct Heap;
    const CLASSES: usize = 48; // 16 B .. 2^47 B, powers of two
    static mut FREE: [usize; CLASSES] = [0; CLASSES];

    fn class(size: usize) -> usize {
        let s = size.max(16).next_power_of_two();
        s.trailing_zeros() as usize
    }

    unsafe impl GlobalAlloc for Heap {
        unsafe fn alloc(&self, l: Layout) -> *mut u8 {
            let c = class(l.size().max(l.align()));
            let head = FREE[c];
            if head != 0 {
                FREE[c] = *(head as *const usize);
                return head as *mut u8;
            }
            let size = 1usize << c;
            // Whole pages for big blocks, else carve from a page-aligned run.
            let pages = size.div_ceil(65536);
            let at = core::arch::wasm32::memory_grow(0, pages);
            if at == usize::MAX {
                return core::ptr::null_mut();
            }
            let base = at * 65536;
            if size < 65536 {
                // The rest of the page goes on the free list of this class.
                let mut p = base + size;
                while p + size <= base + 65536 {
                    *(p as *mut usize) = FREE[c];
                    FREE[c] = p;
                    p += size;
                }
            }
            base as *mut u8
        }
        unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
            let c = class(l.size().max(l.align()));
            *(p as *mut usize) = FREE[c];
            FREE[c] = p as usize;
        }
    }
}

#[global_allocator]
static HEAP: heap::Heap = heap::Heap;

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    core::arch::wasm32::unreachable()
}

#[link(wasm_import_module = "env")]
extern "C" {
    fn exec(ptr: *const u8, len: usize) -> u64;
}

/// Bytes handed to the host: it reads them, then frees them.
fn give(b: Vec<u8>) -> u64 {
    let len = b.len();
    let mut v = Vec::with_capacity(len.max(1));
    v.extend_from_slice(&b);
    let ptr = v.as_mut_ptr() as usize;
    core::mem::forget(v);
    ((ptr as u64) << 32) | len as u64
}

/// Bytes the host put at `ptr` (from `alloc`), taken back.
unsafe fn take(ptr: *mut u8, len: usize) -> Vec<u8> {
    Vec::from_raw_parts(ptr, len, len.max(1))
}

#[no_mangle]
pub extern "C" fn alloc(len: usize) -> *mut u8 {
    let mut v = Vec::<u8>::with_capacity(len.max(1));
    let p = v.as_mut_ptr();
    core::mem::forget(v);
    p
}

#[no_mangle]
pub unsafe extern "C" fn free(ptr: *mut u8, len: usize) {
    drop(Vec::from_raw_parts(ptr, 0, len.max(1)));
}

fn to_json(v: &Value) -> J {
    match v {
        Value::Null => J::Null,
        Value::Int(i) => J::from(*i),
        Value::Real(x) => serde_json::Number::from_f64(*x).map(J::Number).unwrap_or(J::Null),
        Value::Text(t) => J::String(t.clone()),
        Value::Blob(_) => J::Null,
    }
}

fn from_json(v: &J) -> Value {
    match v {
        J::Null => Value::Null,
        J::Bool(b) => Value::Int(*b as i64),
        J::Number(n) => match n.as_i64() {
            Some(i) => Value::Int(i),
            None => Value::Real(n.as_f64().unwrap_or(0.0)),
        },
        J::String(s) => Value::Text(s.clone()),
        _ => Value::Null,
    }
}

/// A code that the page sent, as the `&'static str` a Fail holds.
fn code_of(c: &str) -> &'static str {
    // The codes sql.js's messages can be read as (platform.js), and the rest.
    for k in [
        "SQLITE_ERROR",
        "SQLITE_CONSTRAINT",
        "SQLITE_CONSTRAINT_UNIQUE",
        "SQLITE_CONSTRAINT_PRIMARYKEY",
        "SQLITE_CONSTRAINT_CHECK",
        "SQLITE_CONSTRAINT_NOTNULL",
        "SQLITE_CONSTRAINT_FOREIGNKEY",
        "SQLITE_TOOBIG",
        "LAB_TOO_LONG",
    ] {
        if k == c {
            return k;
        }
    }
    "SQLITE_ERROR"
}

struct Page;

impl docs::Exec for Page {
    fn exec(&mut self, sql: String, params: Vec<Value>) -> Result<Out, Fail> {
        let req = json!({ "sql": sql, "params": params.iter().map(to_json).collect::<Vec<_>>() });
        let b = serde_json::to_vec(&req).map_err(|_| Fail::from("a call that would not serialize"))?;
        let r = unsafe { exec(b.as_ptr(), b.len()) };
        let a = unsafe { take((r >> 32) as usize as *mut u8, (r & 0xffff_ffff) as usize) };
        let j: J = serde_json::from_slice(&a).map_err(|_| Fail::from("an answer from the page that is not JSON"))?;
        if let Some(e) = j.get("error").and_then(J::as_str) {
            return Err(Fail::new(code_of(j.get("code").and_then(J::as_str).unwrap_or("")), e));
        }
        let columns = j["columns"].as_array().map(|c| c.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default();
        let rows = j["rows"].as_array().map(|rs| rs.iter().map(|r| r.as_array().map(|r| r.iter().map(from_json).collect()).unwrap_or_default()).collect()).unwrap_or_default();
        Ok(Out { columns, rows, changes: j["changes"].as_i64().unwrap_or(0), last_row_id: j["last_row_id"].as_i64().unwrap_or(0), count: None })
    }
}

#[no_mangle]
pub unsafe extern "C" fn run(ptr: *mut u8, len: usize) -> u64 {
    let input = take(ptr, len);
    let answer = match serde_json::from_slice::<J>(&input) {
        Err(e) => json!({ "error": alloc::format!("a document call that is not JSON ({e})"), "code": "LAB_DOC_QUERY" }),
        Ok(entry) => match docs::parse(&entry).and_then(|op| docs::run(&mut Page, &op)) {
            Ok(o) => json!({
                "columns": o.columns,
                "rows": o.rows.iter().map(|r| r.iter().map(to_json).collect::<Vec<_>>()).collect::<Vec<_>>(),
                "changes": o.changes,
                "last_row_id": o.last_row_id,
            }),
            Err(f) => {
                let mut m = Map::new();
                m.insert("error".into(), J::String(f.msg.clone()));
                m.insert("code".into(), J::String(f.code.into()));
                if let Some(h) = f.hint() {
                    m.insert("hint".into(), J::String(h.into()));
                }
                J::Object(m)
            }
        },
    };
    give(serde_json::to_vec(&answer).unwrap_or_default())
}
