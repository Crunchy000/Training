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
//! {"op": "durable", "db": D, "kind": K, "name": N, "method": M, "args": [...], "opts": {...}}
//!     {"answer": ...}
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

use alloc::boxed::Box;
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

/// A refusal, with Lab's db task's code (db/src/native.rs).
fn refusal(at: usize, e: Error) -> Value {
    let (code, msg) = match e {
        Error::Invalid(m) if ["a non-number", "on a non-array", "cannot traverse", "under a non-object", "cannot set"].iter().any(|w| m.contains(w)) => ("LAB_DOC_TYPE", m),
        Error::Invalid(m) => ("LAB_DOC_QUERY", m),
        Error::Duplicate(m) => ("SQLITE_CONSTRAINT_UNIQUE", format!("a document with {m} is there already")),
        Error::Limit(m) => ("LAB_TOO_BIG", m),
        Error::Precondition => ("LAB_DOC_QUERY", "the document is no longer at that version".to_string()),
        Error::Corrupt(m) => ("LAB_CORRUPT", m),
        Error::Conflict => ("LAB_RETRY", "the batch kept meeting others' writes to the same documents".to_string()),
        Error::Store(m) => ("LAB_RETRY", format!("the store: {m}")),
        Error::Unknown(m) => ("LAB_UNKNOWN", format!("the store did not answer the commit in time: {m}")),
    };
    json!({ "error": msg, "code": code, "at": at })
}

fn space(req: &Value) -> Result<Space, Error> {
    Space::new(TENANT, req["db"].as_str().unwrap_or("main"))
}

fn bad<T>(m: impl Into<String>) -> Result<T, Error> {
    Err(Error::Invalid(m.into()))
}

fn int(v: &Value, what: &str) -> Result<u64, Error> {
    match v.as_u64() {
        Some(n) => Ok(n),
        None => bad(format!("{what} is a whole number, 0 or more")),
    }
}

/// The durable object kinds, as Lab's binding has them (Lab PR 396), on
/// the store's own ready-made methods (docstore/src/objects.rs, `kinds`).
fn durable(o: &Open, req: &Value) -> Result<Value, Error> {
    let sp = space(req)?;
    let kind = req["kind"].as_str().unwrap_or("");
    let name = req["name"].as_str().unwrap_or("");
    let method = req["method"].as_str().unwrap_or("");
    let args = req["args"].as_array().cloned().unwrap_or_default();
    let opts = &req["opts"];
    let arg = |i: usize| args.get(i).cloned().unwrap_or(Value::Null);
    let methods: &[&str] = match kind {
        "counter" => &["add", "get"],
        "sequence" => &["next", "get"],
        "limiter" => &["take", "get"],
        "lock" => &["acquire", "release", "get"],
        "room" => &["merge", "get"],
        "object" => &["apply", "get"],
        _ => return bad(format!("{kind} is not a kind of durable object (counter, sequence, limiter, lock, room, object)")),
    };
    if name.is_empty() || name.len() > 256 {
        return bad("an object's name is a string of 1 to 256 characters");
    }
    // The class the store keeps it under: the kind, or object(KIND, name)'s KIND.
    let class = if kind == "object" {
        let k = opts["kind"].as_str().unwrap_or("");
        if k.is_empty() || k.len() > 64 || !k.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-') {
            return bad("object(kind, name): a kind is 1 to 64 letters, digits, _ and -");
        }
        format!("object:{k}")
    } else {
        kind.to_string()
    };
    if method != "setAlarm" && !methods.contains(&method) {
        return bad(format!("a {kind} has no {method} (it has {}, setAlarm)", methods.join(", ")));
    }
    let mode = match opts["answer"].as_str() {
        None | Some("durable") => Answer::Durable,
        Some("memory") => Answer::Memory,
        Some(_) => return bad("answer is \"durable\" (the default) or \"memory\""),
    };
    if method == "get" {
        let s = block_on(o.objects.peek(&sp, &class, name))??;
        return Ok(match kind {
            "counter" | "sequence" => json!(s.value["n"].as_i64().unwrap_or(0)),
            "room" | "object" if s.value.is_null() => json!({}),
            _ => s.value,
        });
    }
    let m: docstore::objects::Method = match (kind, method) {
        (_, "setAlarm") => {
            let at = arg(0);
            if !at.is_null() && at.as_u64().is_none() {
                return bad("setAlarm takes a time (Unix milliseconds) or null");
            }
            kinds::set_alarm(at.as_u64())
        }
        ("counter", _) => {
            let n = arg(0);
            kinds::counter_add(if n.is_null() { 1 } else { n.as_i64().ok_or_else(|| Error::Invalid("add's amount is a whole number".into()))? })
        }
        ("sequence", _) => kinds::sequence_next(),
        ("limiter", _) => {
            let cost = arg(0);
            let cost = if cost.is_null() { 1 } else { int(&cost, "take's amount")? };
            let cap = int(&opts["capacity"], "a limiter's capacity")?;
            // The store's bucket adds whole tokens a second; a slower rate
            // (perSecond 0.1) is the same bucket in tenths of a token.
            let per = opts["perSecond"].as_f64().filter(|p| *p >= 0.0 && *p <= 1e9).ok_or_else(|| Error::Invalid("a limiter's perSecond is a number, 0 or more".into()))?;
            // (no_std: no f64::round; the rate is under 1e9, so + 0.5 and a cast is.)
            let whole = |x: f64| (x + 0.5) as u64;
            let k = [1u64, 10, 100, 1000].into_iter().find(|k| { let x = per * *k as f64; (x - whole(x) as f64).abs() < 1e-6 }).ok_or_else(|| Error::Invalid("a limiter's perSecond has at most 3 decimal places".into()))?;
            let mut inner = kinds::rate_limit(cap * k, whole(per * k as f64), cost * k);
            Box::new(move |s: &mut docstore::objects::State| {
                let mut v = inner(s)?;
                v["remaining"] = json!(v["remaining"].as_u64().unwrap_or(0) / k);
                Ok(v)
            })
        }
        ("lock", "acquire") => {
            let a = arg(0);
            let holder = a["holder"].as_str().filter(|h| !h.is_empty()).ok_or_else(|| Error::Invalid("acquire({ holder, leaseMs }): a holder is a non-empty string".into()))?;
            kinds::lock_acquire(holder.to_string(), int(&a["leaseMs"], "leaseMs")?)
        }
        ("lock", _) => kinds::lock_release(arg(0).as_str().unwrap_or("").to_string()),
        ("room", _) => {
            if !arg(0).is_object() {
                return bad("merge takes an object: { key: value } (null removes a key)");
            }
            kinds::merge(arg(0))
        }
        _ => {
            let update = arg(0);
            if !update.as_object().is_some_and(|u| !u.is_empty() && u.keys().all(|k| k.starts_with('$'))) {
                return bad("apply takes an update of operators: { $inc: { score: 3 } }");
            }
            let when = arg(1)["when"].clone();
            if !when.is_null() && !when.is_object() {
                return bad("when is a filter on the state: { score: { $lt: 10 } }");
            }
            kinds::apply(update, if when.is_null() { None } else { Some(when) })
        }
    };
    let v = block_on(o.objects.call(&sp, &class, name, mode, m))??;
    Ok(if method == "setAlarm" { json!({ "alarm": v }) } else { v })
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
        "durable" => json!({ "answer": durable(o, req).map_err(fail)? }),
        "show" => show(o, req).map_err(fail)?,
        "drop" => json!({ "keys": block_on(o.db.drop_database(&space(req).map_err(fail)?)).map_err(fail)?.map_err(fail)? }),
        "databases" => json!({ "databases": block_on(o.db.databases(TENANT)).map_err(fail)?.map_err(fail)? }),
        "dump" => {
            let objs = o.env.bucket.objects.borrow();
            json!({ "objects": objs.iter().map(|(k, v)| json!([k, b64(v)])).collect::<Vec<_>>() })
        }
        _ => return Err(refusal(0, Error::Invalid(format!("no such call: {op:?}")))),
    };
    if op == "batch" || op == "durable" || op == "drop" {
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
