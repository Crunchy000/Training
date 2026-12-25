//! Snapshots of one database, and a database as it was at a time
//! (`DOCSTORE.md`, "Snapshots and restores").
//!
//! A snapshot is every key of a database as of one log record, copied out
//! of the tree into objects of its own:
//!
//! ```text
//! PREFIX/snap/HEX/NAME/part-TAKE-00000   entries (key within the database, value), about 4 MiB each
//! PREFIX/snap/HEX/NAME/meta               its record, time, counts and parts; put last, only if absent
//! ```
//!
//! HEX is the database's prefix in the keyspace (`dockeys`), so two
//! databases' snapshots are apart as their keys are. TAKE is random, the
//! meta names it: two nodes taking one name at once write parts apart,
//! and the one whose meta is put is the snapshot. A snapshot names
//! nothing in the tree: compaction goes on as before, and deleting one is
//! deleting its objects.
//!
//! A snapshot's tables can be written as Parquet files (`parquet`), for
//! DuckDB and the like to read from the bucket:
//!
//! ```text
//! PREFIX/parquet/TENANT/DATABASE/NAME/TABLE/part-00000.parquet   up to about 4 MiB of records each
//! PREFIX/parquet/TENANT/DATABASE/NAME/manifest.json              the tables, their files, rows and columns; put last
//! ```
//!
//! (each of TENANT, DATABASE and TABLE with every byte but letters,
//! digits, `-`, `_` and an inner `.` as `%XX`, so none holds a `/`).
//!
//! A restore makes a database hold exactly what a snapshot held, or what
//! the database held at a time: the newest snapshot at or before that
//! time, then every log record after it up to the time, for the
//! database's keys. (Records carry the time their node put them; the log
//! is kept.) So any moment since a database's oldest snapshot can be had
//! back, and a restore can itself be undone by restoring to the moment
//! before it. It writes only what differs, in transactions of up to 500
//! keys, so it is not one commit; but while it runs the database takes
//! no other writes. The restore first puts its token at the database's
//! `restore_key`; every write to a database reads that key at its commit
//! (`Txn::commit`) and is refused, `Busy`, while another's token is
//! there, and the restore takes it off with its last transaction. A
//! restore that stops midway (a crash, the quota) leaves the database
//! held, part restored: doing it again takes the hold over and finishes
//! it, and `unlock` lets go of it as it is. Reads are refused as writes
//! are (`Txn::not_being_restored`, at a transaction's first read): a
//! view from before the restore reads what was there before it, and one
//! with any of the restore's writes has its hold too, so no read sees
//! part of a restore. A snapshot can still be taken of a held database
//! (it is how to keep what a stopped restore left, before unlocking).

use alloc::collections::BTreeMap;
use alloc::rc::Rc;
use alloc::sync::Arc;
use serde_json::{json, Value};

use crate::docs::run_with;
use crate::keys::{prefix_end, Space};
use crate::log::{Inner, Record};
use crate::prelude::*;
use crate::sst::{get_bytes, put_bytes};
use crate::store::{checked, retry, Env, PutErr};
use crate::{sha256, Error};

/// The most snapshots one database keeps.
pub const MAX_SNAPSHOTS: usize = 16;
/// About how much one part holds.
const PART_BYTES: usize = 4 << 20;
/// About how much of records' JSON one Parquet file holds.
pub const PARQUET_BYTES: usize = 4 << 20;
/// The most keys, and bytes of writes, one transaction of a restore takes.
const CHUNK_KEYS: usize = 500;
const CHUNK_BYTES: usize = 1 << 20;
const MAGIC: &[u8; 8] = b"DOCSTS1\n";

/// A snapshot, as its meta says.
#[derive(Debug, Clone, PartialEq)]
pub struct Info {
    pub name: String,
    /// The log record it is as of, and when it was taken (ms since 1970).
    pub seq: u64,
    pub ms: u64,
    pub keys: u64,
    pub bytes: u64,
    pub parts: u64,
    /// Which taking of the name its parts are of.
    pub take: String,
}

impl Info {
    pub fn json(&self) -> Value {
        json!({"name": self.name, "record": self.seq, "time": crate::tables::iso_time(self.ms), "ms": self.ms, "keys": self.keys, "bytes": self.bytes})
    }
}

/// What a restore did.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Restored {
    /// The snapshot it began from, and the log record it is as of.
    pub snapshot: String,
    pub seq: u64,
    /// Log records read after the snapshot (a restore to a time).
    pub replayed: u64,
    pub written: u64,
    pub deleted: u64,
    pub unchanged: u64,
}

impl Restored {
    pub fn json(&self) -> Value {
        json!({"snapshot": self.snapshot, "record": self.seq, "replayed": self.replayed, "written": self.written, "deleted": self.deleted, "unchanged": self.unchanged})
    }
}

/// What to restore.
#[derive(Debug, Clone, PartialEq)]
pub enum From {
    /// The snapshot of this name.
    Name(String),
    /// The database as it was at this time, ms since 1970.
    At(u64),
}

fn bad(m: impl Into<String>) -> Error {
    Error::Invalid(m.into())
}

/// A snapshot's name: 1 to 32 of `a-z`, `0-9`, `-`.
pub fn check_name(name: &str) -> Result<(), Error> {
    if name.is_empty() || name.len() > 32 || !name.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-') {
        return Err(bad("a snapshot's name is 1 to 32 of a-z, 0-9 and -"));
    }
    Ok(())
}

fn hex(b: &[u8]) -> String {
    let mut s = String::with_capacity(b.len() * 2);
    for x in b {
        s.push_str(&format!("{x:02x}"));
    }
    s
}

/// Where `space`'s snapshots are: `PREFIX/snap/HEX/`.
fn dir<E: Env>(db: &Inner<E>, space: &Space) -> String {
    db.tree.key(&format!("snap/{}/", hex(space.prefix())))
}

fn part_key(dir: &str, name: &str, take: &str, i: u64) -> String {
    format!("{dir}{name}/part-{take}-{i:05}")
}

fn encode_part(entries: &[(Vec<u8>, Arc<Vec<u8>>)]) -> Vec<u8> {
    let mut o = MAGIC.to_vec();
    for (k, v) in entries {
        put_bytes(&mut o, k);
        put_bytes(&mut o, v);
    }
    let h = sha256(&[&o]);
    o.extend_from_slice(&h);
    o
}

fn decode_part(b: &[u8]) -> Option<Vec<(Vec<u8>, Vec<u8>)>> {
    if b.len() < 8 + 32 || &b[..8] != MAGIC {
        return None;
    }
    let (body, h) = b.split_at(b.len() - 32);
    if sha256(&[body]).as_slice() != h {
        return None;
    }
    let mut p = 8;
    let mut out = Vec::new();
    while p < body.len() {
        let k = get_bytes(body, &mut p)?.to_vec();
        let v = get_bytes(body, &mut p)?.to_vec();
        out.push((k, v));
    }
    Some(out)
}

fn hex_sum(b: &[u8]) -> String {
    sha256(&[b]).iter().map(|x| format!("{x:02x}")).collect()
}

/// A snapshot's meta: its fields as JSON, a newline, and the hex SHA-256
/// of the JSON, so a meta damaged where it is stored (a number of a
/// field changed, a field's name) is refused rather than restored from.
fn encode_meta(info: &Info) -> Vec<u8> {
    let mut o = serde_json::to_vec(&json!({"name": info.name, "seq": info.seq, "ms": info.ms, "keys": info.keys, "bytes": info.bytes, "parts": info.parts, "take": info.take})).unwrap_or_default();
    let sum = hex_sum(&o);
    o.push(b'\n');
    o.extend_from_slice(sum.as_bytes());
    o
}

/// A meta, if it checks out. One written before metas carried a sum is
/// JSON alone (a damaged one with a sum never is: its last 65 bytes are
/// not JSON), and is taken as it reads.
fn decode_meta(b: &[u8]) -> Option<Info> {
    let json = match b.len().checked_sub(65) {
        Some(n) if b[n] == b'\n' => {
            let (j, sum) = (&b[..n], &b[n + 1..]);
            if sum != hex_sum(j).as_bytes() {
                return None;
            }
            j
        }
        _ => b,
    };
    let v: Value = serde_json::from_slice(json).ok()?;
    Some(Info {
        name: v.get("name")?.as_str()?.to_string(),
        seq: v.get("seq")?.as_u64()?,
        ms: v.get("ms")?.as_u64()?,
        keys: v.get("keys")?.as_u64()?,
        bytes: v.get("bytes")?.as_u64()?,
        parts: v.get("parts")?.as_u64()?,
        take: v.get("take")?.as_str().filter(|t| !t.is_empty() && t.bytes().all(|c| c.is_ascii_hexdigit()))?.to_string(),
    })
}

/// `space`'s snapshots, oldest first.
pub async fn list<E: Env>(db: &Rc<Inner<E>>, space: &Space) -> Result<Vec<Info>, Error> {
    let env = &*db.tree.env;
    let d = dir(db, space);
    let names = retry(env, || env.list(&d)).await?;
    let mut out = Vec::new();
    for n in names.iter().filter(|n| n.ends_with("/meta")) {
        if let Some(i) = checked(env, || format!("snapshot {n}"), || env.get(n), decode_meta).await? {
            out.push(i);
        }
    }
    out.sort_by(|a, b| (a.seq, a.ms, &a.name).cmp(&(b.seq, b.ms, &b.name)));
    Ok(out)
}

/// Take a snapshot of `space` as it is now, under `name`. `Duplicate`: the
/// name is taken; `Limit`: it has `MAX_SNAPSHOTS` already; `Conflict`
/// (certainly nothing kept under the name): the tree moved on under a
/// long copy, try again.
pub async fn take<E: Env>(db: &Rc<Inner<E>>, space: &Space, name: &str) -> Result<Info, Error> {
    take_parts(db, space, name, PART_BYTES).await
}

/// `take`, with parts of about `part_bytes` (tests make many small ones).
#[doc(hidden)]
pub async fn take_parts<E: Env>(db: &Rc<Inner<E>>, space: &Space, name: &str, part_bytes_max: usize) -> Result<Info, Error> {
    check_name(name)?;
    let env = &*db.tree.env;
    let d = dir(db, space);
    let have = list(db, space).await?;
    if have.iter().any(|i| i.name == name) {
        return Err(Error::Duplicate(format!("the name {name}")));
    }
    if have.len() >= MAX_SNAPSHOTS {
        return Err(Error::Limit(format!("a database keeps at most {MAX_SNAPSHOTS} snapshots: delete one first")));
    }
    // The copy; again where a run it was reading went (compacted away
    // under a long copy, or this node's manifest was behind).
    let take = format!("{:016x}", env.random());
    let mut written = 0u64;
    let mut tries = 0;
    let (seq, ms, keys, bytes, parts) = loop {
        match copy(db, space, &d, name, &take, part_bytes_max, &mut written).await {
            Err(Error::Conflict) if tries < 4 => {
                tries += 1;
                db.adopt_newer().await?;
            }
            Ok(c) => break c,
            Err(e) => {
                // Nothing is kept under the name.
                for i in 0..written {
                    let _ = env.delete(&part_key(&d, name, &take, i)).await;
                }
                return Err(e);
            }
        }
    };
    // Parts of a longer copy that was given up.
    for i in parts..written {
        let key = part_key(&d, name, &take, i);
        retry(env, || env.delete(&key)).await?;
    }
    let info = Info { name: name.to_string(), seq, ms, keys, bytes, parts, take: take.clone() };
    let meta = encode_meta(&info);
    let key = format!("{d}{name}/meta");
    for _ in 0..50 {
        match env.put(&key, &meta, true).await {
            Ok(()) => return Ok(info),
            Err(PutErr::Exists) => {
                // Ours, from a put whose answer was lost? Then it stored.
                // (Read until it checks out: one damaged on the way and
                // taken for another's would have our parts deleted.)
                let got = checked(env, || format!("snapshot {name}"), || env.get(&key), |b| decode_meta(b).map(|_| b.to_vec())).await?;
                if got.as_deref() == Some(meta.as_slice()) {
                    return Ok(info);
                }
                // Another took the name meanwhile: its parts are its own.
                for i in 0..parts {
                    let _ = env.delete(&part_key(&d, name, &take, i)).await;
                }
                return Err(Error::Duplicate(format!("the name {name}")));
            }
            Err(PutErr::Other(_)) => env.sleep_ms(5).await,
        }
    }
    Err(Error::Store(format!("snapshot {name}: the store did not answer")))
}

/// `space` as of one record, into parts under `name`: the record, the
/// time, and the keys, bytes and parts. `written`: the most parts put, by this and
/// earlier goes.
async fn copy<E: Env>(db: &Rc<Inner<E>>, space: &Space, d: &str, name: &str, take: &str, part_bytes_max: usize, written: &mut u64) -> Result<(u64, u64, u64, u64, u64), Error> {
    let env = &*db.tree.env;
    // Everything every node has committed, as of one record.
    db.refresh().await?;
    let view = db.view();
    let ms = env.unix_ms();
    let p = space.prefix().to_vec();
    let hold = space.restore_key();
    let mut sc = db.tree.scan(&view, &p, &prefix_end(&p), 16).await?;
    let (mut keys, mut bytes, mut parts) = (0u64, 0u64, 0u64);
    let mut part: Vec<(Vec<u8>, Arc<Vec<u8>>)> = Vec::new();
    let mut part_bytes = 0usize;
    loop {
        let e = sc.next_entry().await?;
        // (Not a restore's hold on the database, if one is running.)
        if let Some((k, _, Some(v))) = e.as_ref().filter(|(k, _, _)| *k != hold) {
            if !space.holds(k) {
                return Err(Error::Corrupt("a key outside the database in its own range".into()));
            }
            keys += 1;
            bytes += (k.len() + v.len()) as u64;
            part_bytes += k.len() - p.len() + v.len();
            part.push((k[p.len()..].to_vec(), v.clone()));
        }
        if part_bytes >= part_bytes_max || (e.is_none() && !part.is_empty()) {
            let body = encode_part(&part);
            let key = part_key(d, name, take, parts);
            retry(env, || async { env.put(&key, &body, false).await.map_err(|e| format!("{e:?}")) }).await?;
            parts += 1;
            *written = (*written).max(parts);
            part.clear();
            part_bytes = 0;
        }
        if e.is_none() {
            return Ok((view.tail, ms, keys, bytes, parts));
        }
    }
}

/// Delete snapshot `name` of `space` (its meta first, so that no restore
/// begins from one being deleted). `NotFound`: there is none.
pub async fn delete<E: Env>(db: &Rc<Inner<E>>, space: &Space, name: &str) -> Result<(), Error> {
    check_name(name)?;
    let env = &*db.tree.env;
    let d = dir(db, space);
    let meta = format!("{d}{name}/meta");
    if retry(env, || env.get(&meta)).await?.is_none() {
        return Err(Error::NotFound(format!("no snapshot {name} of the database")));
    }
    // Not from under a restore of the database that reads it.
    if held(db, space).await?.is_some_and(|h| h["snapshot"] == name) {
        return Err(Error::Busy(format!("the database is being restored from snapshot {name}: it can be deleted once that is done; if the restore stopped, run it again, or take its hold off (lemmas db unlock)")));
    }
    retry(env, || env.delete(&meta)).await?;
    let under = format!("{d}{name}/");
    let tables = format!("{}{name}/", parquet_dir(db, space));
    for k in retry(env, || env.list(&under)).await?.into_iter().chain(retry(env, || env.list(&tables)).await?) {
        retry(env, || env.delete(&k)).await?;
    }
    Ok(())
}

/// Every snapshot of `space` deleted (its database is being deleted).
pub async fn delete_all<E: Env>(db: &Rc<Inner<E>>, space: &Space) -> Result<u64, Error> {
    let env = &*db.tree.env;
    let d = dir(db, space);
    let names = retry(env, || env.list(&d)).await?;
    let pq = parquet_dir(db, space);
    let tables = retry(env, || env.list(&pq)).await?;
    // Metas first.
    for k in names.iter().filter(|n| n.ends_with("/meta")).chain(names.iter().filter(|n| !n.ends_with("/meta"))).chain(&tables) {
        retry(env, || env.delete(k)).await?;
    }
    Ok(names.iter().filter(|n| n.ends_with("/meta")).count() as u64)
}

/// A name as one part of an object's key: letters, digits, `-`, `_` and
/// an inner `.` as they are, every other byte `%XX`. No two names give
/// the same, and none gives a `/`, `.` or `..`.
pub fn path_part(s: &str) -> String {
    let mut out = String::new();
    for (i, c) in s.bytes().enumerate() {
        if c.is_ascii_alphanumeric() || c == b'-' || c == b'_' || (c == b'.' && i > 0 && i + 1 < s.len()) {
            out.push(c as char);
        } else {
            out.push_str(&format!("%{c:02X}"));
        }
    }
    out
}

/// Where `space`'s tables as Parquet are: `PREFIX/parquet/TENANT/DATABASE/`.
pub fn parquet_dir<E: Env>(db: &Inner<E>, space: &Space) -> String {
    db.tree.key(&format!("parquet/{}/{}/", path_part(space.tenant()), path_part(space.db())))
}

/// Snapshot `name`'s tables written as Parquet files (`crate::parquet`),
/// each file of about `file_bytes` of records: the manifest, which is
/// also stored beside them, last. Done before: the manifest there is.
/// `NotFound`: no such snapshot.
///
/// ```text
/// {"snapshot": NAME, "record": N, "time": "...", "key": "PREFIX/parquet/T/DB/NAME/",
///  "tables": [{"table": "Tasks", "rows": 120, "bytes": 9120, "files": ["Tasks/part-00000.parquet"],
///              "columns": {"_id": "string", "_createdTime": "timestamp", "Points": "int64"}}]}
/// ```
///
/// A column's type is of its file (`parquet::infer`); where a table's
/// files differ, the manifest names each type, `int64|double`. A field
/// with a rule in the snapshot's catalog of the table is what the rule
/// says, in every file (`parquet::hinted`).
pub async fn parquet<E: Env>(db: &Rc<Inner<E>>, space: &Space, name: &str, file_bytes: usize) -> Result<Value, Error> {
    check_name(name)?;
    let env = &*db.tree.env;
    let snap = list(db, space).await?.into_iter().find(|i| i.name == name).ok_or_else(|| Error::NotFound(format!("no snapshot {name} of the database")))?;
    let d = dir(db, space);
    let out = format!("{}{name}/", parquet_dir(db, space));
    let manifest = format!("{out}manifest.json");
    if let Some(m) = retry(env, || env.get(&manifest)).await? {
        // Of this taking of the name (not one deleted and taken again).
        if let Some(v) = serde_json::from_slice::<Value>(&m).ok().filter(|v| v["take"] == snap.take.as_str()) {
            return Ok(v);
        }
        for k in retry(env, || env.list(&out)).await? {
            retry(env, || env.delete(&k)).await?;
        }
    }
    struct Table {
        name: String,
        rows: u64,
        bytes: u64,
        files: Vec<String>,
        columns: BTreeMap<String, Vec<&'static str>>,
        /// The rules of its fields, from its catalog in the snapshot.
        rules: Option<serde_json::Map<String, Value>>,
    }
    // (A table's catalog is at a key before every record's.)
    let mut rules: BTreeMap<String, serde_json::Map<String, Value>> = BTreeMap::new();
    let mut tables: Vec<Table> = Vec::new();
    // The records of one table waiting to be a file.
    let mut docs: Vec<Value> = Vec::new();
    let mut held = 0usize;
    async fn flush<E: Env>(env: &E, out: &str, t: &mut Table, docs: &mut Vec<Value>) -> Result<(), Error> {
        let cols = crate::parquet::columns_with(docs, t.rules.as_ref());
        let body = crate::parquet::file(&cols, docs.len()).ok_or_else(|| Error::Limit(format!("table {}: a column of a Parquet file is over 2 GiB", t.name)))?;
        let rel = format!("{}/part-{:05}.parquet", path_part(&t.name), t.files.len());
        let key = format!("{out}{rel}");
        retry(env, || async { env.put(&key, &body, false).await.map_err(|e| format!("{e:?}")) }).await?;
        t.rows += docs.len() as u64;
        t.bytes += body.len() as u64;
        t.files.push(rel);
        for (n, c) in &cols {
            let kinds = t.columns.entry(n.clone()).or_default();
            if !kinds.contains(&c.kind()) {
                kinds.push(c.kind());
            }
        }
        docs.clear();
        Ok(())
    }
    for i in 0..snap.parts {
        for (k, v) in load_part(db, &d, &snap, i).await? {
            // A catalog's key: c, its table, a zero byte.
            if let Some(table) = k.strip_prefix(b"c").and_then(|r| r.strip_suffix(&[0])).and_then(|t| core::str::from_utf8(t).ok()) {
                if let Some(f) = serde_json::from_slice::<Value>(&v).ok().and_then(|c| c.get("fields").and_then(Value::as_object).cloned()) {
                    rules.insert(table.to_string(), f);
                }
                continue;
            }
            // A record's key: d, its table, a zero byte, its id.
            let Some(table) = k.strip_prefix(b"d").and_then(|r| r.split(|c| *c == 0).next()).and_then(|t| core::str::from_utf8(t).ok()) else { continue };
            if tables.last().is_none_or(|t| t.name != table) || held >= file_bytes {
                if let Some(t) = tables.last_mut().filter(|_| !docs.is_empty()) {
                    flush(env, &out, t, &mut docs).await?;
                }
                held = 0;
                if tables.last().is_none_or(|t| t.name != table) {
                    tables.push(Table { name: table.to_string(), rows: 0, bytes: 0, files: Vec::new(), columns: BTreeMap::new(), rules: rules.remove(table) });
                }
            }
            held += v.len();
            docs.push(serde_json::from_slice(&v).map_err(|_| Error::Corrupt(format!("snapshot {name}: a record of table {table} is not JSON")))?);
        }
    }
    if let Some(t) = tables.last_mut().filter(|_| !docs.is_empty()) {
        flush(env, &out, t, &mut docs).await?;
    }
    let m = json!({
        "snapshot": snap.name, "take": snap.take, "record": snap.seq, "time": crate::tables::iso_time(snap.ms), "key": out,
        "tables": tables.iter().map(|t| json!({
            "table": t.name, "rows": t.rows, "bytes": t.bytes, "files": t.files,
            "columns": t.columns.iter().map(|(n, k)| (n.clone(), Value::String(k.join("|")))).collect::<serde_json::Map<String, Value>>(),
        })).collect::<Vec<_>>(),
    });
    let body = serde_json::to_vec(&m).unwrap_or_default();
    retry(env, || async { env.put(&manifest, &body, false).await.map_err(|e| format!("{e:?}")) }).await?;
    Ok(m)
}

async fn record<E: Env>(db: &Inner<E>, seq: u64) -> Result<Record, Error> {
    let env = &*db.tree.env;
    let key = db.log_key(seq);
    checked(env, || format!("log record {seq} does not check out"), || env.get(&key), Record::decode)
        .await?
        .ok_or_else(|| Error::Corrupt(format!("log record {seq} is missing")))
}

/// The last log record put at or before `ms` (0: none was): the first
/// whose time is past `ms`, less one. Nodes' clocks order records only as
/// well as they agree; a record without a time counts as before any.
pub async fn seq_at<E: Env>(db: &Rc<Inner<E>>, ms: u64) -> Result<u64, Error> {
    let tail = db.refresh().await?;
    let (mut lo, mut hi) = (1u64, tail + 1);
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        if record(db, mid).await?.ms > ms {
            hi = mid;
        } else {
            lo = mid + 1;
        }
    }
    Ok(lo - 1)
}

/// The entries of a snapshot's part, sorted.
async fn load_part<E: Env>(db: &Inner<E>, d: &str, snap: &Info, i: u64) -> Result<Vec<(Vec<u8>, Vec<u8>)>, Error> {
    let env = &*db.tree.env;
    let name = &snap.name;
    let key = part_key(d, name, &snap.take, i);
    checked(env, || format!("snapshot {name}: part {i} does not check out"), || env.get(&key), decode_part)
        .await?
        .ok_or_else(|| Error::Corrupt(format!("snapshot {name}: part {i} is missing")))
}

/// What a database held as of a record: a snapshot's parts, under the
/// writes of the records after it (`over`: key within the database, its
/// value or `None` for deleted), in key order, a part at a time.
struct Held<'a, E: Env> {
    db: &'a Inner<E>,
    dir: String,
    snap: Info,
    over: BTreeMap<Vec<u8>, Option<Arc<Vec<u8>>>>,
    part: u64,
    /// Keys of `over` below this are given already.
    from: Option<Vec<u8>>,
    done: bool,
}

impl<E: Env> Held<'_, E> {
    /// The next entries, in key order (empty: no more).
    async fn next(&mut self) -> Result<Vec<(Vec<u8>, Arc<Vec<u8>>)>, Error> {
        while !self.done {
            // This part's entries, and how far `over` goes with them: up
            // to the part's last key, or all of it after the last part.
            let (entries, upto) = if self.part < self.snap.parts {
                let e = load_part(self.db, &self.dir, &self.snap, self.part).await?;
                self.part += 1;
                if e.is_empty() {
                    return Err(Error::Corrupt(format!("snapshot {}: an empty part", self.snap.name)));
                }
                let last = e.last().map(|(k, _)| k.clone());
                (e, if self.part < self.snap.parts { last } else { None })
            } else {
                (Vec::new(), None)
            };
            if upto.is_none() {
                self.done = true;
            }
            let lo = self.from.clone().unwrap_or_default();
            let mut merged: BTreeMap<Vec<u8>, Option<Arc<Vec<u8>>>> = entries.into_iter().map(|(k, v)| (k, Some(Arc::new(v)))).collect();
            let over = match &upto {
                Some(hi) => self.over.range::<Vec<u8>, _>((core::ops::Bound::Included(&lo), core::ops::Bound::Included(hi))),
                None => self.over.range::<Vec<u8>, _>((core::ops::Bound::Included(&lo), core::ops::Bound::Unbounded)),
            };
            for (k, v) in over {
                merged.insert(k.clone(), v.clone());
            }
            if let Some(hi) = upto {
                let mut next = hi;
                next.push(0);
                self.from = Some(next);
            }
            let out: Vec<(Vec<u8>, Arc<Vec<u8>>)> = merged.into_iter().filter_map(|(k, v)| v.map(|v| (k, v))).collect();
            if !out.is_empty() {
                return Ok(out);
            }
        }
        Ok(Vec::new())
    }
}

/// Make `to` hold what `from` held in snapshot `what`, or at a time.
/// `NotFound`: no such snapshot, or none at or before the time.
pub async fn restore<E: Env>(db: &Rc<Inner<E>>, from: &Space, what: &From, to: &Space) -> Result<Restored, Error> {
    let have = list(db, from).await?;
    let d = dir(db, from);
    let (snap, upto) = match what {
        From::Name(n) => {
            check_name(n)?;
            let s = have.into_iter().find(|i| &i.name == n).ok_or_else(|| Error::NotFound(format!("no snapshot {n} of the database")))?;
            let seq = s.seq;
            (s, seq)
        }
        From::At(ms) => {
            let seq = seq_at(db, *ms).await?;
            let Some(s) = have.iter().rev().find(|i| i.seq <= seq).cloned() else {
                let first = have.first().map_or("it has none: take one, and any time after it can be had back".to_string(), |i| format!("its oldest, {}, is of {}", i.name, crate::tables::iso_time(i.ms)));
                return Err(Error::NotFound(format!("no snapshot of the database at or before {}: {first}", crate::tables::iso_time(*ms))));
            };
            (s, seq)
        }
    };
    // The records after the snapshot, for this database's keys.
    let p = from.prefix().to_vec();
    let from_hold = from.restore_key();
    let mut over = BTreeMap::new();
    let mut seq = snap.seq;
    while seq < upto {
        let n = (upto - seq).min(16);
        let got = crate::store::par_map(&(seq + 1..=seq + n).collect::<Vec<u64>>(), 16, |i| record(db, seq + 1 + i as u64)).await?;
        for r in got {
            for (k, v) in r.writes {
                if from.holds(&k) && k != from_hold {
                    over.insert(k[p.len()..].to_vec(), v);
                }
            }
        }
        seq += n;
    }
    // Every part read and checked before anything is changed: a snapshot
    // that is damaged or short restores nothing.
    let mut keys = 0u64;
    for i in 0..snap.parts {
        keys += load_part(db, &d, &snap, i).await?.len() as u64;
    }
    if keys != snap.keys {
        return Err(Error::Corrupt(format!("snapshot {}: {keys} keys in its parts, {} in its meta", snap.name, snap.keys)));
    }
    // A transaction of the restore is within a call's limits.
    // (Where what is there now is large, a transaction that reads past a
    // limit is done again with half the keys.)
    let mut chunk_keys = CHUNK_KEYS.min((db.opts.call.read_keys / 2).max(1) as usize);
    let chunk_bytes = CHUNK_BYTES.min((db.opts.call.write_bytes / 2) as usize);
    let mut out = Restored { snapshot: snap.name.clone(), seq: upto, replayed: upto - snap.seq, ..Default::default() };
    // From here `to` takes no writes but this restore's: its token at the
    // database's hold, which every other write's commit reads.
    let token = format!("{:016x}", db.tree.env.random());
    let hold = to.restore_key();
    let mine = || {
        let mut t = db.begin(to.clone());
        t.restoring = Some(token.clone());
        Ok(t)
    };
    let ours = serde_json::to_vec(&json!({"token": token, "ms": db.tree.env.unix_ms(), "snapshot": snap.name, "record": upto})).unwrap_or_default();
    run_with(db, mine, async |t| t.put(hold.clone(), ours.clone())).await?;
    let tp = to.prefix().to_vec();
    let full = |k: &[u8]| {
        let mut f = tp.clone();
        f.extend_from_slice(k);
        f
    };

    // First what it held: written where it differs.
    let mut held = Held { db, dir: d.clone(), snap: snap.clone(), over: over.clone(), part: 0, from: None, done: false };
    loop {
        let entries = held.next().await?;
        if entries.is_empty() {
            break;
        }
        let mut i = 0;
        while i < entries.len() {
            let mut j = i;
            let mut bytes = 0;
            while j < entries.len() && j - i < chunk_keys && (j == i || bytes + entries[j].0.len() + entries[j].1.len() <= chunk_bytes) {
                bytes += entries[j].0.len() + entries[j].1.len();
                j += 1;
            }
            let chunk = &entries[i..j];
            let keys: Vec<Vec<u8>> = chunk.iter().map(|(k, _)| full(k)).collect();
            let done = run_with(db, mine, async |t| {
                let now = t.get_many(&keys).await?;
                let (mut w, mut same) = (0u64, 0u64);
                for ((k, have), (_, want)) in keys.iter().zip(now).zip(chunk) {
                    if have.as_deref() == Some(&**want) {
                        same += 1;
                    } else {
                        t.put(k.clone(), want.to_vec())?;
                        w += 1;
                    }
                }
                Ok((w, same))
            })
            .await;
            let (w, same) = match done {
                Err(Error::Limit(_)) if j - i > 1 => {
                    chunk_keys = (j - i) / 2;
                    continue;
                }
                r => r?,
            };
            out.written += w;
            out.unchanged += same;
            i = j;
        }
    }

    // Then what it did not hold: deleted, a page of the database at a time
    // beside what it held, both in key order.
    let mut held = Held { db, dir: d, snap, over, part: 0, from: None, done: false };
    let mut want: Vec<Vec<u8>> = Vec::new();
    let mut wi = 0;
    let mut more_held = true;
    let mut lo = tp.clone();
    let hi = prefix_end(&tp);
    loop {
        let got = run_with(db, mine, async |t| {
            let (page, more) = t.scan(&lo, &hi, chunk_keys, 8).await?;
            Ok((page.into_iter().map(|(k, _)| k).collect::<Vec<_>>(), more))
        })
        .await;
        let (page, more) = match got {
            Err(Error::Limit(_)) if chunk_keys > 1 => {
                chunk_keys /= 2;
                continue;
            }
            r => r?,
        };
        let mut gone = Vec::new();
        for k in &page {
            let rest = &k[tp.len()..];
            if *k == hold {
                continue;
            }
            // Up to the held key at or past this one.
            loop {
                while wi < want.len() && want[wi].as_slice() < rest {
                    wi += 1;
                }
                if wi < want.len() || !more_held {
                    break;
                }
                want = held.next().await?.into_iter().map(|(k, _)| k).collect();
                wi = 0;
                more_held = !want.is_empty();
            }
            if !(wi < want.len() && want[wi].as_slice() == rest) {
                gone.push(k.clone());
            }
        }
        let mut i = 0;
        while i < gone.len() {
            let mut j = i;
            let mut bytes = 0;
            while j < gone.len() && (j == i || bytes + gone[j].len() <= chunk_bytes) {
                bytes += gone[j].len();
                j += 1;
            }
            let chunk = &gone[i..j];
            out.deleted += run_with(db, mine, async |t| {
                let mut n = 0u64;
                // Only what is still there (it was read a transaction ago).
                for (k, v) in chunk.iter().zip(t.get_many(chunk).await?) {
                    if v.is_some() {
                        t.del(k.clone())?;
                        n += 1;
                    }
                }
                Ok(n)
            })
            .await?;
            i = j;
        }
        match (more, page.last()) {
            (true, Some(last)) => {
                lo = last.clone();
                lo.push(0);
            }
            _ => break,
        }
    }
    // Done: the hold off, if it is still this restore's.
    run_with(db, mine, async |t| {
        if !t.get(&hold).await?.is_some_and(|v| *v == ours) {
            return Err(Error::Busy("another restore of the database began, or this one's hold was taken off".into()));
        }
        t.del(hold.clone())
    })
    .await?;
    Ok(out)
}

/// The restore that holds `space`, if one does: `{"since", "snapshot", "record"}`.
pub async fn held<E: Env>(db: &Rc<Inner<E>>, space: &Space) -> Result<Option<Value>, Error> {
    let key = space.restore_key();
    db.refresh().await?;
    // (Read as a restore reads: a held database gives no other read.)
    let begin = || {
        let mut t = db.begin(space.clone());
        t.restoring = Some(String::new());
        Ok(t)
    };
    let v = run_with(db, begin, async |t| t.get(&key).await).await?;
    Ok(v.map(|v| {
        let j: Value = serde_json::from_slice(&v).unwrap_or_default();
        json!({"since": crate::tables::iso_time(j["ms"].as_u64().unwrap_or(0)), "snapshot": j["snapshot"], "record": j["record"]})
    }))
}

/// Let go of a restore's hold on `space`, as the database is (after a
/// restore that stopped and will not be run again): whether one held it.
/// A restore still running writes nothing more.
pub async fn unlock<E: Env>(db: &Rc<Inner<E>>, space: &Space) -> Result<bool, Error> {
    let key = space.restore_key();
    db.refresh().await?;
    let begin = || {
        let mut t = db.begin(space.clone());
        t.restoring = Some(String::new());
        Ok(t)
    };
    run_with(db, begin, async |t| {
        let was = t.get(&key).await?.is_some();
        if was {
            t.del(key.clone())?;
        }
        Ok(was)
    })
    .await
}
