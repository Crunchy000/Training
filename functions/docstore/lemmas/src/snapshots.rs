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
//! A restore makes a database hold exactly what a snapshot held, or what
//! the database held at a time: the newest snapshot at or before that
//! time, then every log record after it up to the time, for the
//! database's keys. (Records carry the time their node put them; the log
//! is kept.) So any moment since a database's oldest snapshot can be had
//! back, and a restore can itself be undone by restoring to the moment
//! before it. It writes only what differs, in transactions of up to 500
//! keys: not atomic as a whole (a crash midway leaves part; doing it again
//! finishes it), and writers should be paused meanwhile.

use alloc::collections::BTreeMap;
use alloc::rc::Rc;
use alloc::sync::Arc;
use serde_json::{json, Value};

use crate::docs::run;
use crate::keys::{prefix_end, Space};
use crate::log::{Inner, Record};
use crate::prelude::*;
use crate::sst::{get_bytes, put_bytes};
use crate::store::{retry, Env, PutErr};
use crate::{sha256, Error};

/// The most snapshots one database keeps.
pub const MAX_SNAPSHOTS: usize = 16;
/// About how much one part holds.
const PART_BYTES: usize = 4 << 20;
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

fn decode_meta(b: &[u8]) -> Option<Info> {
    let v: Value = serde_json::from_slice(b).ok()?;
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
        if let Some(b) = retry(env, || env.get(n)).await? {
            out.push(decode_meta(&b).ok_or_else(|| Error::Corrupt(format!("snapshot {n}")))?);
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
    let meta = serde_json::to_vec(&json!({"name": info.name, "seq": info.seq, "ms": info.ms, "keys": keys, "bytes": bytes, "parts": parts, "take": take})).unwrap_or_default();
    let key = format!("{d}{name}/meta");
    for _ in 0..50 {
        match env.put(&key, &meta, true).await {
            Ok(()) => return Ok(info),
            Err(PutErr::Exists) => {
                // Ours, from a put whose answer was lost? Then it stored.
                let got = retry(env, || env.get(&key)).await?;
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
    let mut sc = db.tree.scan(&view, &p, &prefix_end(&p), 16).await?;
    let (mut keys, mut bytes, mut parts) = (0u64, 0u64, 0u64);
    let mut part: Vec<(Vec<u8>, Arc<Vec<u8>>)> = Vec::new();
    let mut part_bytes = 0usize;
    loop {
        let e = sc.next_entry().await?;
        if let Some((k, _, Some(v))) = &e {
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
    retry(env, || env.delete(&meta)).await?;
    let under = format!("{d}{name}/");
    for k in retry(env, || env.list(&under)).await? {
        retry(env, || env.delete(&k)).await?;
    }
    Ok(())
}

/// Every snapshot of `space` deleted (its database is being deleted).
pub async fn delete_all<E: Env>(db: &Rc<Inner<E>>, space: &Space) -> Result<u64, Error> {
    let env = &*db.tree.env;
    let d = dir(db, space);
    let names = retry(env, || env.list(&d)).await?;
    // Metas first.
    for k in names.iter().filter(|n| n.ends_with("/meta")).chain(names.iter().filter(|n| !n.ends_with("/meta"))) {
        retry(env, || env.delete(k)).await?;
    }
    Ok(names.iter().filter(|n| n.ends_with("/meta")).count() as u64)
}

async fn record<E: Env>(db: &Inner<E>, seq: u64) -> Result<Record, Error> {
    let env = &*db.tree.env;
    let key = db.log_key(seq);
    let b = retry(env, || env.get(&key)).await?.ok_or_else(|| Error::Corrupt(format!("log record {seq} is missing")))?;
    Record::decode(&b).ok_or_else(|| Error::Corrupt(format!("log record {seq} does not check out")))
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
    let b = retry(env, || env.get(&key)).await?.ok_or_else(|| Error::Corrupt(format!("snapshot {name}: part {i} is missing")))?;
    decode_part(&b).ok_or_else(|| Error::Corrupt(format!("snapshot {name}: part {i} does not check out")))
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
    let mut over = BTreeMap::new();
    let mut seq = snap.seq;
    while seq < upto {
        let n = (upto - seq).min(16);
        let got = crate::store::par_map(&(seq + 1..=seq + n).collect::<Vec<u64>>(), 16, |i| record(db, seq + 1 + i as u64)).await?;
        for r in got {
            for (k, v) in r.writes {
                if from.holds(&k) {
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
            let done = run(db, to, async |t| {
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
        let got = run(db, to, async |t| {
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
            out.deleted += run(db, to, async |t| {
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
    Ok(out)
}
