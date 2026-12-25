//! Lab's native document store for the page (lab/, Lab's own
//! core/guest/linux/docstore, unchanged). On Lab the db task keeps every
//! table and singleton call (`env.TABLES`, `lemmas_db`) and every
//! automation in this store, on S3; here the store is an in-memory bucket
//! (the crate's own `store::Bucket`) that the page saves and loads.
//!
//! One export, `call(ptr, len) -> u64`: a request (JSON) in, its answer
//! (JSON) out, as `ptr << 32 | len`; `alloc` and `free` move the bytes.
//! One import, `env.now() -> f64`: the page's clock (Unix ms).
//!
//! ```text
//! {"op": "rest", "db": D, "method": M, "target": T, "body": TEXT | "body64": B64, "by": "fn:NAME",
//!  "lines": REGISTRY, "key": K}
//!     {"status", "body", "wire"}: tables of records, attachments, singletons and automations,
//!     answered as the db task answers a run ("wire": those bytes, base64)
//! {"op": "jobs", "lines": REGISTRY, "keys": {D: K}}
//!     {"jobs": [{"id", "db", "function", "request" (base64), "automation"} | {"id", "db", "function", "refused"}]}:
//!     the automations' events due now, each a request for its function
//! {"op": "finish", "id": ID, "status": N, "ms": MS}   {}: how the function answered the event
//! {"op": "show", "db": D}      {"collections": {C: [document, ...]}, "objects": [{kind, name, state, alarm}]}
//! {"op": "databases"}          {"databases": [D, ...]}
//! {"op": "drop", "db": D}      {"keys": N}  (the whole database)
//! {"op": "dump"}               {"objects": [[key, base64], ...]}  (the bucket)
//! {"op": "load", "objects": [...]}  and  {"op": "clear"}
//! ```
//!
//! An automation's function is checked as Lab's db task checks it
//! (`autos::may_call`), against registry lines the page writes in Lab's
//! shape (`NAME tenant=0 db db=shop`), where a database D of the page is
//! Lab's key K (`NAME`, a function's own; `0.shop`, the tenant's).
//!
//! A refusal is the db task's: `{"error", "kind", "code", "hint"}`
//! (db/src/wire.rs).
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
use docstore::automations::{Automations, Job, Outcome};
use docstore::objects::Objects;

// Lab's db task's own, as lab/db/ copies them: its REST calls (rest.rs),
// running them on the store (native.rs), its errors (fail.rs) and its
// answers (wire.rs).
#[path = "../lab/db/fail.rs"]
#[allow(dead_code)]
mod fail;
#[path = "../lab/db/native.rs"]
#[allow(dead_code)]
mod native;
#[path = "../lab/db/rest.rs"]
#[allow(dead_code)]
mod rest;
#[path = "../lab/db/wire.rs"]
#[allow(dead_code)]
mod wire;
#[path = "../lab/db/autos.rs"]
#[allow(dead_code)]
mod autos;
/// What native.rs and autos.rs take from the db task's admin.rs
/// (snapshots are the lemmas tool's, not a function's: the page has no
/// use for them).
#[allow(dead_code)]
mod admin {
    pub enum Snap {
        Take(Option<alloc::string::String>),
        List,
        Delete(alloc::string::String),
        Parquet(alloc::string::String),
        Restore(docstore::snapshots::From),
        Unlock,
    }
    /// A database's name (admin.rs's own).
    pub fn is_db_name(n: &str) -> bool {
        !n.is_empty() && n.len() <= 32 && n.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    }
}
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
    autos: Automations<Page>,
    /// Events handed to the page and not yet answered, by id.
    jobs: core::cell::RefCell<alloc::collections::BTreeMap<String, Job>>,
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

/// Upkeep, as Lab's db task does every so often: the tables' indexes,
/// rollups and lookup fields brought up to date (its index_task), then
/// flush the log into sorted runs, compact them, delete what they
/// replaced. Then what the newest manifest no longer needs (records it
/// covers, older manifests), which Lab keeps for its history and the page
/// has no use for.
fn upkeep(o: &Open) {
    for _ in 0..256 {
        if block_on(docstore::indexes::step(&o.db)).ok().flatten().is_none() {
            break;
        }
    }
    for _ in 0..256 {
        if block_on(docstore::rollups::step(&o.db)).ok().flatten().is_none() {
            break;
        }
    }
    for _ in 0..256 {
        if block_on(docstore::lookups::step(&o.db)).ok().flatten().is_none() {
            break;
        }
    }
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
    let autos = Automations::new(Db { inner: db.inner.clone() }, auto_registry()?);
    unsafe {
        OPEN = Some(Open { env, db, objects, autos, jobs: Default::default() });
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

/// Where the databases that have automations are listed (Lab's db task's
/// own: a space no tenant's begins with).
fn auto_registry() -> Result<Space, Error> {
    Space::new("_lab", "automations")
}

fn space(req: &Value) -> Result<Space, Error> {
    Space::new(TENANT, req["db"].as_str().unwrap_or("main"))
}

/// A REST call on the db link, as Lab's db task's main.rs runs it: tables
/// of records (/v0/BASE/TABLE...), attachments (/attachments/BASE/ID),
/// singletons (/singleton/BASE/KIND/NAME) and automations
/// (/automations/BASE..., /events/BASE/ID), parsed by its rest.rs and
/// autos.rs and run by its native.rs. The page has chosen the database
/// (BASE) already. {"status", "body", "wire"}.
fn rest_call(o: &Open, req: &Value) -> Value {
    let method = req["method"].as_str().unwrap_or("");
    let target = req["target"].as_str().unwrap_or("");
    let bytes;
    let body = match req["body64"].as_str() {
        Some(b) => {
            bytes = unb64(b);
            &bytes[..]
        }
        None => req["body"].as_str().unwrap_or("").as_bytes(),
    };
    let by = req["by"].as_str();
    let a = match space(req) {
        Err(e) => native::answer(0, e),
        Ok(sp) if autos::is_auto(target) => match autos::parse(method, target, body) {
            Ok(c) => {
                // A function it names must be the tenant's, with the
                // database on its line (main.rs's auto_call).
                let lines = req["lines"].as_str().unwrap_or("");
                let key = req["key"].as_str().unwrap_or("");
                match c.op.function().map(|f| autos::may_call(lines, "0", key, f)) {
                    Some(Err(f)) => wire::Answer::Fail(f),
                    _ => block_on(autos::run(&o.autos, &sp, &c.op)).unwrap_or_else(|e| native::answer(0, e)),
                }
            }
            Err(f) => wire::Answer::Fail(f),
        },
        Ok(sp) if rest::is_singleton(target) => match rest::parse_singleton(method, target, body) {
            Ok(c) => block_on(native::singleton(&o.objects, &sp, &c)).unwrap_or_else(|e| native::answer(0, e)),
            Err(f) => wire::Answer::Fail(f),
        },
        Ok(sp) => match rest::parse(method, target, body) {
            Ok(c) => match block_on(native::tables_by(&o.db, &sp, &c.calls, by)) {
                Ok(r) => native::tables_answer(r, c.shape),
                Err(e) => native::answer(0, e),
            },
            Err(f) => wire::Answer::Fail(f),
        },
    };
    let status: u16 = wire::status(&a).split(' ').next().and_then(|n| n.parse().ok()).unwrap_or(500);
    let body: Value = serde_json::from_slice(&wire::encode_answer(&a)).unwrap_or(Value::Null);
    json!({ "status": status, "body": body, "wire": b64(&wire::http_answer(&a)) })
}

/// The automations' events due now (main.rs's auto_task: those the
/// commits made, then a sweep for schedules, alarms and tries again),
/// each with the request that takes it to its function, or why that
/// function may not have it (then it has failed already).
fn jobs(o: &Open, req: &Value) -> Result<Value, Error> {
    let mut jobs = block_on(o.autos.born(64))?;
    jobs.extend(block_on(o.autos.sweep(20))??);
    let lines = req["lines"].as_str().unwrap_or("");
    let mut out = Vec::new();
    for job in jobs {
        let db = job.space.db().to_string();
        let key = req["keys"][&db].as_str().unwrap_or("");
        let f = job.action_name().to_string();
        match autos::may_call(lines, "0", key, &f) {
            Ok(name) => {
                out.push(json!({ "id": job.id, "db": db, "function": f, "automation": job.automation, "request": b64(&autos::request(&job, &name)) }));
                o.jobs.borrow_mut().insert(job.id.clone(), job);
            }
            Err(e) => {
                let _ = block_on(o.autos.finish(&job, &Outcome::Failed(e.msg.clone()), 0));
                out.push(json!({ "id": job.id, "db": db, "function": f, "automation": job.automation, "refused": e.msg }));
            }
        }
    }
    Ok(json!({ "jobs": out }))
}

/// How a function answered an event (`autos::outcome` of its status).
fn finish(o: &Open, req: &Value) -> Result<Value, Error> {
    let id = req["id"].as_str().unwrap_or("");
    let Some(job) = o.jobs.borrow_mut().remove(id) else {
        return Err(Error::NotFound(format!("no event {id} waiting for its answer")));
    };
    let status = req["status"].as_u64().unwrap_or(0);
    let out = autos::outcome(format!("HTTP/1.1 {status} -\r\n").as_bytes()).unwrap_or(Outcome::Retry("no answer".into()));
    block_on(o.autos.finish(&job, &out, req["ms"].as_u64().unwrap_or(0)))??;
    Ok(json!({}))
}

fn refusal(e: Error) -> Value {
    let b: Value = serde_json::from_slice(&wire::encode_answer(&native::answer(0, e))).unwrap_or(Value::Null);
    b
}

/// What a database holds, for the page's Databases tab: each collection's
/// documents, and each durable object.
fn show(o: &Open, req: &Value) -> Result<Value, Error> {
    let sp = space(req)?;
    let mut colls = Map::new();
    for c in block_on(o.db.collections(&sp))?? {
        let opts = docstore::docs::FindOpts { limit: Some(1000), ..Default::default() };
        let docs = block_on(docstore::docs::run(&o.db.inner, &sp, async |t| t.find(&c, &json!({}), &opts).await))??;
        colls.insert(c, Value::Array(docs));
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
    let fail = refusal;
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
        "rest" => rest_call(o, req),
        "jobs" => jobs(o, req).map_err(fail)?,
        "finish" => finish(o, req).map_err(fail)?,
        "show" => show(o, req).map_err(fail)?,
        "drop" => json!({ "keys": block_on(o.db.drop_database(&space(req).map_err(fail)?)).map_err(fail)?.map_err(fail)? }),
        "databases" => json!({ "databases": block_on(o.db.databases(TENANT)).map_err(fail)?.map_err(fail)? }),
        "dump" => {
            let objs = o.env.bucket.objects.borrow();
            json!({ "objects": objs.iter().map(|(k, v)| json!([k, b64(v)])).collect::<Vec<_>>() })
        }
        _ => return Err(refusal(Error::Invalid(format!("no such call: {op:?}")))),
    };
    if op == "rest" || op == "drop" || op == "finish" {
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
        Err(e) => refusal(Error::Invalid(format!("a call that is not JSON ({e})"))),
        Ok(req) => answer(&req).unwrap_or_else(|e| e),
    };
    give(serde_json::to_vec(&out).unwrap_or_default())
}
