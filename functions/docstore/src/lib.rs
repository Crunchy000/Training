//! Lab's native document store for the page (lab/, Lab's own
//! core/guest/linux/docstore, unchanged). On Lab the db task keeps every
//! document call (`env.DOCS`, `lab_db`) and every durable object in this
//! store, on S3; here the store is an in-memory bucket (the crate's own
//! `store::Bucket`) that the page saves and loads.
//!
//! One export, `call(ptr, len) -> u64`: a request (JSON) in, its answer
//! (JSON) out, as `ptr << 32 | len`; `alloc` and `free` move the bytes.
//! One import, `env.now() -> f64`: the page's clock (Unix ms).
//!
//! ```text
//! {"op": "batch", "db": D, "entries": [{"docs": ...}, ...]}
//!     {"results": [{"columns", "rows", "changes"}, ...]}
//! {"op": "rest", "db": D, "method": M, "target": T, "body": TEXT}
//!     {"status", "body"}: tables of records and singletons (Lab PR 402)
//! {"op": "show", "db": D}      {"collections": {C: [[_id, doc], ...]}, "objects": [{kind, name, state, alarm}]}
//! {"op": "databases"}          {"databases": [D, ...]}
//! {"op": "drop", "db": D}      {"keys": N}  (the whole database)
//! {"op": "dump"}               {"objects": [[key, base64], ...]}  (the bucket)
//! {"op": "load", "objects": [...]}  and  {"op": "clear"}
//! ```
//!
//! A refusal is `{"error", "code", "at"}` (`at`: the entry, from 1), with
//! the codes Lab's db task gives (db/src/native.rs).
#![no_std]
extern crate alloc;

use alloc::format;
use alloc::rc::Rc;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::cell::Cell;
use core::future::Future;
use core::pin::pin;
use core::task::{Context, Poll, RawWaker, RawWakerVTable, Waker};

use docstore::keys::{prefix_end, Space};
use docstore::log::{Db, Opts};
use docstore::objects::{kinds, Answer, Objects};

// Lab's db task's own: its errors (fail.rs) and its REST calls (rest.rs,
// PR 402), as lab/db/ copies them.
#[path = "../lab/db/fail.rs"]
#[allow(dead_code)]
mod fail;
#[path = "../lab/db/rest.rs"]
#[allow(dead_code)]
mod rest;
/// What rest.rs takes from the db task's wire.rs.
mod wire {
    pub const MAX_HEAD: usize = 4096;
    pub const MAX_STATEMENTS: usize = 100;
}
use fail::Fail;
use docstore::store::{Bucket, Env, PutErr};
use docstore::Error;
use serde_json::{json, Map, Value};

/// Every database here is this tenant's (the course has one).
const TENANT: &str = "course";
/// Where the log and its runs sit in the bucket.
const PREFIX: &str = "docs";

// The heap (no_std has none): blocks of a power of two in size, carved
// from pages the memory grows by, and kept on a free list per size when
// freed.
mod heap {
    use core::alloc::{GlobalAlloc, Layout};

    pub struct Heap;
    const CLASSES: usize = 48;
    static mut FREE: [usize; CLASSES] = [0; CLASSES];

    fn class(size: usize) -> usize {
        size.max(16).next_power_of_two().trailing_zeros() as usize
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
            let pages = size.div_ceil(65536);
            let at = core::arch::wasm32::memory_grow(0, pages);
            if at == usize::MAX {
                return core::ptr::null_mut();
            }
            let base = at * 65536;
            if size < 65536 {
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
    fn now() -> f64;
}

/// The store's world: the bucket, the page's clock, and the time slept
/// (a sleep here passes at once and moves the clock on).
#[derive(Default)]
pub struct Page {
    bucket: Bucket,
    slept: Cell<u64>,
    rng: Cell<u64>,
}

impl Env for Page {
    fn now_ms(&self) -> u64 {
        (unsafe { now() } as u64).saturating_add(self.slept.get())
    }
    async fn sleep_ms(&self, ms: u64) {
        self.slept.set(self.slept.get().saturating_add(ms));
    }
    fn random(&self) -> u64 {
        // xorshift64*, seeded from the clock.
        let mut x = self.rng.get();
        if x == 0 {
            x = self.now_ms() | 1;
        }
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.rng.set(x);
        x.wrapping_mul(0x2545_f491_4f6c_dd1d)
    }
    fn unix_ms(&self) -> u64 {
        self.now_ms()
    }
    async fn get(&self, key: &str) -> Result<Option<Vec<u8>>, String> {
        Ok(self.bucket.get(key))
    }
    async fn get_range(&self, key: &str, off: u64, len: u64) -> Result<Option<Vec<u8>>, String> {
        Ok(self.bucket.get_range(key, off, len))
    }
    async fn put(&self, key: &str, body: &[u8], if_absent: bool) -> Result<(), PutErr> {
        self.bucket.put(key, body, if_absent)
    }
    async fn list(&self, prefix: &str) -> Result<Vec<String>, String> {
        Ok(self.bucket.list(prefix))
    }
    async fn delete(&self, key: &str) -> Result<(), String> {
        self.bucket.delete(key);
        Ok(())
    }
}

/// Run a future to its end. Nothing here waits on anything outside (the
/// bucket answers at once), so it is polled until it is done.
fn block_on<T>(f: impl Future<Output = T>) -> Result<T, Error> {
    fn raw() -> RawWaker {
        fn clone(_: *const ()) -> RawWaker {
            raw()
        }
        fn noop(_: *const ()) {}
        static VT: RawWakerVTable = RawWakerVTable::new(clone, noop, noop, noop);
        RawWaker::new(core::ptr::null(), &VT)
    }
    let waker = unsafe { Waker::from_raw(raw()) };
    let mut cx = Context::from_waker(&waker);
    let mut f = pin!(f);
    for _ in 0..1_000_000 {
        if let Poll::Ready(v) = f.as_mut().poll(&mut cx) {
            return Ok(v);
        }
    }
    Err(Error::Store("the store did not finish the call".into()))
}

struct Open {
    env: Rc<Page>,
    db: Db<Page>,
    objects: Objects<Page>,
}

/// Small runs and an early flush, for a course's few documents.
fn opts() -> Opts {
    let mut o = Opts { node: "page".into(), ..Opts::default() };
    o.tree.block_size = 4 << 10;
    o.tree.cache_bytes = 4 << 20;
    o.tree.flush_bytes = 64 << 10;
    o.tree.l1_bytes = 1 << 20;
    o.tree.run_bytes = 1 << 20;
    o.tree.grace_ms = 0;
    o
}

/// Upkeep, as Lab's db task does every so often: flush the log into
/// sorted runs, compact them, delete what they replaced. Then what the
/// newest manifest no longer needs (records it covers, older manifests),
/// which Lab keeps for its history and the page has no use for.
fn upkeep(o: &Open) {
    let _ = block_on(o.db.inner.maintain());
    let m = o.db.inner.view().manifest;
    let log = format!("{PREFIX}/log/");
    let man = format!("{PREFIX}/manifest/");
    for k in o.env.bucket.list(PREFIX) {
        let old = match (k.strip_prefix(&log), k.strip_prefix(&man)) {
            (Some(n), _) => n.parse::<u64>().is_ok_and(|n| n <= m.flushed),
            (_, Some(n)) => n.parse::<u64>().is_ok_and(|n| n < m.number),
            _ => false,
        };
        if old {
            o.env.bucket.delete(&k);
        }
    }
}

static mut OPEN: Option<Open> = None;

fn open_on(env: Rc<Page>) -> Result<&'static Open, Error> {
    let db = block_on(Db::open(env.clone(), PREFIX, opts()))??;
    let objects = Objects::new(Db { inner: db.inner.clone() });
    unsafe {
        OPEN = Some(Open { env, db, objects });
        Ok((*core::ptr::addr_of!(OPEN)).as_ref().unwrap())
    }
}

fn open() -> Result<&'static Open, Error> {
    unsafe {
        if let Some(o) = (*core::ptr::addr_of!(OPEN)).as_ref() {
            return Ok(o);
        }
    }
    open_on(Rc::new(Page::default()))
}

/// A refusal, with Lab's db task's code (db/src/native.rs), as the
/// page's batches take it: {"error", "code", "at"}.
fn refusal(at: usize, e: Error) -> Value {
    let a = db_answer(at, e);
    let b = &a["body"];
    json!({ "error": b["error"].as_str().map(|m| m.strip_prefix(&format!("statement {at}: ")).unwrap_or(m)).unwrap_or(""), "code": b["code"], "at": at })
}

fn space(req: &Value) -> Result<Space, Error> {
    Space::new(TENANT, req["db"].as_str().unwrap_or("main"))
}

/// A REST call on the db link (Lab's db task's main.rs and native.rs, PR
/// 402): tables of records (/v0/BASE/TABLE...) and singletons
/// (/singleton/BASE/KIND/NAME), parsed by the db task's own rest.rs, run
/// on the store. The page has chosen the database (BASE) already.
/// {"status", "body"}.
fn rest_call(o: &Open, req: &Value) -> Value {
    let method = req["method"].as_str().unwrap_or("");
    let target = req["target"].as_str().unwrap_or("");
    let body = req["body"].as_str().unwrap_or("").as_bytes();
    let r: Result<Value, Value> = (|| {
        let sp = space(req).map_err(|e| db_answer(0, e))?;
        if rest::is_singleton(target) {
            let c = rest::parse_singleton(method, target, body).map_err(sql_answer)?;
            let m = kinds::from_json(&c.call).map_err(|e| db_answer(0, e))?;
            let mode = if c.durable { Answer::Durable } else { Answer::Memory };
            return block_on(o.objects.call(&sp, &c.kind, &c.name, mode, m)).map_err(|e| db_answer(0, e))?.map_err(|e| db_answer(0, e));
        }
        let c = rest::parse(method, target, body).map_err(sql_answer)?;
        let n = c.calls.len();
        let mut at = 0usize;
        let calls = &c.calls;
        let outs = block_on(docstore::docs::run(&o.db.inner, &sp, async |t| {
            let mut outs = Vec::with_capacity(calls.len());
            for (i, call) in calls.iter().enumerate() {
                at = i;
                outs.push(docstore::tables::call(t, call).await?);
            }
            Ok(outs)
        }))
        .map_err(|e| db_answer(0, e))?
        .map_err(|e| db_answer(if n > 1 { at + 1 } else { 0 }, e))?;
        Ok(rest::shape(c.shape, outs))
    })();
    match r {
        Ok(v) => json!({ "status": 200, "body": v }),
        Err(e) => e,
    }
}

/// A Fail as the db task answers it (db/src/wire.rs): 400, or 404 for a
/// missing record.
fn sql_answer(f: Fail) -> Value {
    let mut m = Map::new();
    m.insert("error".into(), json!(f.msg));
    m.insert("kind".into(), json!("sql"));
    m.insert("code".into(), json!(f.code));
    if let Some(n) = f.stmt {
        m.insert("statement".into(), json!(n));
    }
    if let Some(h) = f.hint() {
        m.insert("hint".into(), json!(h));
    }
    json!({ "status": if f.code == "LAB_NOT_FOUND" { 404 } else { 400 }, "body": m })
}

/// The store's error as the db task answers it (db/src/native.rs).
fn db_answer(at: usize, e: Error) -> Value {
    let f = |code: &'static str, m: String| {
        let f = Fail::new(code, m);
        sql_answer(if at > 0 { f.at(at) } else { f })
    };
    let other = |kind: &str, code: &str, status: u16, m: String| {
        let mut b = json!({ "error": m, "kind": kind, "code": code });
        if let Some(h) = fail::hint(code, &m) {
            b["hint"] = json!(h);
        }
        json!({ "status": status, "body": b })
    };
    match e {
        Error::Invalid(m) if ["a non-number", "on a non-array", "cannot traverse", "under a non-object", "cannot set"].iter().any(|w| m.contains(w)) => f("LAB_DOC_TYPE", m),
        Error::Invalid(m) => f("LAB_DOC_QUERY", m),
        Error::Duplicate(m) => f("SQLITE_CONSTRAINT_UNIQUE", format!("a document with {m} is there already")),
        Error::Limit(m) if m.contains("may read") => f("LAB_TOO_LONG", m),
        Error::Limit(m) => f("LAB_TOO_BIG", m),
        Error::Quota(m) => f("LAB_QUOTA", m),
        Error::NotFound(m) => f("LAB_NOT_FOUND", m),
        Error::Precondition => f("LAB_DOC_QUERY", "the document is no longer at that version".to_string()),
        Error::Corrupt(m) => f("LAB_CORRUPT", m),
        Error::Busy(m) => other("retry", "LAB_RETRY", 503, m),
        Error::Conflict => other("retry", "LAB_RETRY", 503, "the batch kept meeting others' writes to the same documents".to_string()),
        Error::Store(m) => other("retry", "LAB_RETRY", 503, format!("the store: {m}")),
        Error::Unknown(m) => other("unknown", "LAB_UNKNOWN", 504, format!("the store did not answer the commit in time: {m}")),
    }
}

/// What a database holds, for the page's Databases tab: each collection's
/// documents, and each durable object.
fn show(o: &Open, req: &Value) -> Result<Value, Error> {
    let sp = space(req)?;
    let mut colls = Map::new();
    for c in block_on(o.db.collections(&sp))?? {
        let r = block_on(docstore::wire::batch(&o.db, &sp, &[json!({ "docs": c, "find": {}, "limit": 1000 })]))?;
        let rows = r.map_err(|(_, e)| e)?.remove(0).rows;
        colls.insert(c, Value::Array(rows.into_iter().map(Value::Array).collect()));
    }
    let p = sp.kind_prefix(b'o');
    let hi = prefix_end(&p);
    let found = block_on(docstore::docs::run(&o.db.inner, &sp, async |t| t.scan(&p, &hi, 1000, 4).await))??.0;
    let mut objects = Vec::new();
    for (k, v) in found {
        let rest = &k[p.len()..];
        let mut parts = rest.split(|b| *b == 0);
        let class = String::from_utf8_lossy(parts.next().unwrap_or(&[])).into_owned();
        let name = String::from_utf8_lossy(parts.next().unwrap_or(&[])).into_owned();
        let d: Value = serde_json::from_slice(&v).unwrap_or(Value::Null);
        objects.push(json!({ "kind": class, "name": name, "state": d["state"], "alarm": d["alarm"] }));
    }
    Ok(json!({ "collections": colls, "objects": objects }))
}

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

fn b64(b: &[u8]) -> String {
    let mut s = String::with_capacity(b.len().div_ceil(3) * 4);
    for c in b.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        for i in 0..4 {
            s.push(if i <= c.len() { B64[(n >> (18 - 6 * i) & 63) as usize] as char } else { '=' });
        }
    }
    s
}

fn unb64(s: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(s.len() / 4 * 3);
    let (mut n, mut bits) = (0u32, 0);
    for c in s.bytes() {
        let Some(v) = B64.iter().position(|x| *x == c) else { continue };
        n = n << 6 | v as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((n >> bits) as u8);
        }
    }
    out
}

fn answer(req: &Value) -> Result<Value, Value> {
    let op = req["op"].as_str().unwrap_or("");
    let fail = |e: Error| refusal(0, e);
    match op {
        "load" | "clear" => {
            let env = Rc::new(Page::default());
            if op == "load" {
                for kv in req["objects"].as_array().into_iter().flatten() {
                    let _ = env.bucket.put(kv[0].as_str().unwrap_or(""), &unb64(kv[1].as_str().unwrap_or("")), false);
                }
            }
            open_on(env).map_err(fail)?;
            return Ok(json!({}));
        }
        _ => {}
    }
    let o = open().map_err(fail)?;
    let r = match op {
        "batch" => {
            let sp = space(req).map_err(fail)?;
            let entries = req["entries"].as_array().cloned().unwrap_or_default();
            let outs = block_on(docstore::wire::batch(&o.db, &sp, &entries)).map_err(fail)?.map_err(|(i, e)| refusal(i, e))?;
            json!({ "results": outs.into_iter().map(|x| json!({ "columns": x.columns, "rows": x.rows, "changes": x.changes })).collect::<Vec<_>>() })
        }
        "rest" => rest_call(o, req),
        "show" => show(o, req).map_err(fail)?,
        "drop" => json!({ "keys": block_on(o.db.drop_database(&space(req).map_err(fail)?)).map_err(fail)?.map_err(fail)? }),
        "databases" => json!({ "databases": block_on(o.db.databases(TENANT)).map_err(fail)?.map_err(fail)? }),
        "dump" => {
            let objs = o.env.bucket.objects.borrow();
            json!({ "objects": objs.iter().map(|(k, v)| json!([k, b64(v)])).collect::<Vec<_>>() })
        }
        _ => return Err(refusal(0, Error::Invalid(format!("no such call: {op:?}")))),
    };
    if op == "batch" || op == "rest" || op == "drop" {
        upkeep(o);
    }
    Ok(r)
}

/// Bytes handed to the page: it reads them, then frees them (`free`,
/// with the length).
fn give(b: Vec<u8>) -> u64 {
    let len = b.len();
    let mut v = Vec::with_capacity(len.max(1));
    v.extend_from_slice(&b);
    let ptr = v.as_mut_ptr() as usize;
    core::mem::forget(v);
    ((ptr as u64) << 32) | len as u64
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

#[no_mangle]
pub unsafe extern "C" fn call(ptr: *mut u8, len: usize) -> u64 {
    let input = Vec::from_raw_parts(ptr, len, len.max(1));
    let out = match serde_json::from_slice::<Value>(&input) {
        Err(e) => refusal(0, Error::Invalid(format!("a call that is not JSON ({e})"))),
        Ok(req) => answer(&req).unwrap_or_else(|e| e),
    };
    give(serde_json::to_vec(&out).unwrap_or_default())
}
