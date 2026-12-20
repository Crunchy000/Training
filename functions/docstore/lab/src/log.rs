//! The log and optimistic commits (`DOCSTORE.md`, "Commits").
//!
//! Every write is in a numbered record, `PREFIX/log/SEQ`, put only if no
//! object has that number, each holding the SHA-256 of the one before
//! (the chain). A transaction reads from a snapshot and buffers its
//! writes; its commit joins the node's next group, which is checked
//! against every record the transaction did not see (a key it read, or a
//! key inside a range it scanned, written since: refused, `Conflict`) and
//! against the group's earlier transactions, then put as one record at the
//! next number. A put refused because the number is taken means another
//! node's record is there: read it (and any after), check again, put at the
//! next. Any node may write; nothing is leased.
//!
//! One task at a time puts a group (the leader: whichever commit found
//! none in flight); commits that arrive meanwhile wait for the next. With
//! `min_put_gap` the leader first waits until a gap has passed since the
//! node's last put, so a node puts at most once a gap however busy, and
//! reads the next number before it puts (a GET that finds nothing costs a
//! tenth of a refused PUT).

use alloc::collections::{BTreeMap, VecDeque};
use alloc::rc::Rc;
use alloc::sync::Arc;
use core::cell::{Cell, RefCell};
use core::future::Future;
use core::ops::Bound;
use core::pin::Pin;
use core::task::{Context, Poll, Waker};

use crate::keys::Space;
use crate::lsm::{seq_name, Manifest, Tree, TreeOpts, View};
use crate::mem::{Mem, Val};
use crate::prelude::*;
use crate::sst::{get_bytes, get_varint, put_bytes, put_varint};
use crate::store::{retry, Env, PutErr};
use crate::{sha256, Error};

#[derive(Debug, Clone)]
pub struct Opts {
    /// This node's name, in each record it writes.
    pub node: String,
    pub tree: TreeOpts,
    /// The most transactions, and bytes of writes, in one record.
    pub group_max: usize,
    pub group_bytes: usize,
    /// Recent records whose keys are kept for checking commits; a
    /// transaction older than all of them is refused (`Conflict`).
    pub ring: usize,
    /// How long a put may stay unanswered before its commits are "unknown".
    pub put_deadline_ms: u64,
    /// At most one record put per this many ms (None: as soon as the last
    /// put is answered).
    pub min_put_gap_ms: Option<u64>,
    /// Look for another node's newer manifest this often, ms.
    pub manifest_poll_ms: u64,
}

impl Default for Opts {
    fn default() -> Self {
        Opts {
            node: "node".into(),
            tree: TreeOpts::default(),
            group_max: 4096,
            group_bytes: 4 << 20,
            ring: 4096,
            put_deadline_ms: 5000,
            min_put_gap_ms: None,
            manifest_poll_ms: 5000,
        }
    }
}

const MAGIC: &[u8; 8] = b"DOCSTL1\n";

/// A record as stored.
#[derive(Debug, Clone)]
pub struct Record {
    pub seq: u64,
    pub prev: [u8; 32],
    pub node: String,
    pub nonce: u64,
    pub txns: u32,
    pub writes: Vec<(Vec<u8>, Val)>,
    pub hash: [u8; 32],
}

impl Record {
    pub fn encode(seq: u64, prev: &[u8; 32], node: &str, nonce: u64, txns: u32, writes: &BTreeMap<Vec<u8>, Val>) -> (Vec<u8>, [u8; 32]) {
        let mut o = MAGIC.to_vec();
        o.extend_from_slice(&seq.to_le_bytes());
        o.extend_from_slice(prev);
        put_bytes(&mut o, node.as_bytes());
        o.extend_from_slice(&nonce.to_le_bytes());
        put_varint(&mut o, txns as u64);
        put_varint(&mut o, writes.len() as u64);
        for (k, v) in writes {
            put_bytes(&mut o, k);
            match v {
                Some(v) => {
                    o.push(0);
                    put_bytes(&mut o, v);
                }
                None => o.push(1),
            }
        }
        let h = sha256(&[&o]);
        o.extend_from_slice(&h);
        (o, h)
    }

    pub fn decode(b: &[u8]) -> Option<Record> {
        if b.len() < 8 + 8 + 32 + 32 || &b[..8] != MAGIC {
            return None;
        }
        let (body, h) = b.split_at(b.len() - 32);
        let hash = sha256(&[body]);
        if hash.as_slice() != h {
            return None;
        }
        let u64_at = |p: &mut usize| -> Option<u64> {
            let mut w = [0u8; 8];
            w.copy_from_slice(body.get(*p..*p + 8)?);
            *p += 8;
            Some(u64::from_le_bytes(w))
        };
        let mut p = 8;
        let seq = u64_at(&mut p)?;
        let mut prev = [0u8; 32];
        prev.copy_from_slice(body.get(p..p + 32)?);
        p += 32;
        let node = String::from_utf8(get_bytes(body, &mut p)?.to_vec()).ok()?;
        let nonce = u64_at(&mut p)?;
        let txns = get_varint(body, &mut p)? as u32;
        let n = get_varint(body, &mut p)? as usize;
        let mut writes = Vec::with_capacity(n.min(body.len()));
        for _ in 0..n {
            let k = get_bytes(body, &mut p)?.to_vec();
            let kind = *body.get(p)?;
            p += 1;
            let v = if kind == 0 { Some(Arc::new(get_bytes(body, &mut p)?.to_vec())) } else { None };
            writes.push((k, v));
        }
        Some(Record { seq, prev, node, nonce, txns, writes, hash })
    }
}

/// What a transaction read, for checking it against newer records.
#[derive(Debug, Default, Clone)]
pub struct ReadSet {
    pub keys: Vec<Vec<u8>>,
    /// [lo, hi) ranges a scan covered.
    pub ranges: Vec<(Vec<u8>, Vec<u8>)>,
}

impl ReadSet {
    /// Did any of `written` (sorted) land in what was read?
    pub fn hit(&self, written: &[Vec<u8>]) -> bool {
        self.keys.iter().any(|k| written.binary_search(k).is_ok())
            || self.ranges.iter().any(|(lo, hi)| {
                let i = written.partition_point(|w| w < lo);
                i < written.len() && written[i] < *hi
            })
    }
}

/// A commit's answer, filled in by the group's leader.
#[derive(Default)]
struct Slot {
    answer: Option<Result<u64, Error>>,
    waker: Option<Waker>,
}

struct Pending {
    start: u64,
    reads: ReadSet,
    writes: BTreeMap<Vec<u8>, Val>,
    slot: Rc<RefCell<Slot>>,
}

#[derive(Default, Debug, Clone)]
pub struct DbStats {
    pub commits: u64,
    pub conflicts: u64,
    pub unknown: u64,
    pub records_own: u64,
    pub records_foreign: u64,
    pub lost_races: u64,
    pub group_txns_max: u64,
}

pub struct Inner<E: Env> {
    pub tree: Tree<E>,
    pub opts: Opts,
    view: RefCell<View>,
    /// Keys each recent record wrote (sorted), for validation.
    ring: RefCell<VecDeque<(u64, Arc<Vec<Vec<u8>>>)>>,
    queue: RefCell<VecDeque<Pending>>,
    /// A group is being put.
    leading: Cell<bool>,
    /// The log is being read (`catch_up`): one reader at a time.
    reading: Cell<bool>,
    /// Flush, compaction: one at a time.
    maintaining: Cell<bool>,
    last_put_ms: Cell<Option<u64>>,
    polled_ms: Cell<Option<u64>>,
    pub stats: RefCell<DbStats>,
}

/// A database's log and tree, open on this node.
#[derive(Clone)]
pub struct Db<E: Env> {
    pub inner: Rc<Inner<E>>,
}

impl<E: Env> Db<E> {
    /// Open (or create) the log at `prefix`: the newest manifest, its runs'
    /// block indexes and filters, then every record after it.
    pub async fn open(env: Rc<E>, prefix: &str, opts: Opts) -> Result<Db<E>, Error> {
        let tree = Tree::new(env, prefix, &opts.node, opts.tree.clone());
        // The newest manifest and its runs' indexes; a run gone meanwhile
        // (compacted away by another node, and past its grace) means a
        // newer manifest: look again.
        let mut tries = 0;
        let m = loop {
            let m = tree.load_latest_manifest().await?;
            match tree.load_metas(&m).await {
                Ok(()) => break m,
                Err(Error::Conflict) if tries < 100 => tries += 1,
                Err(e) => return Err(e),
            }
        };
        let view = View { tail: m.flushed, tail_hash: m.flushed_hash, manifest: Arc::new(m), mem: Mem::default(), mem_bytes: 0 };
        let inner = Rc::new(Inner {
            tree,
            opts,
            view: RefCell::new(view),
            ring: RefCell::new(VecDeque::new()),
            queue: RefCell::new(VecDeque::new()),
            leading: Cell::new(false),
            reading: Cell::new(false),
            maintaining: Cell::new(false),
            last_put_ms: Cell::new(None),
            polled_ms: Cell::new(None),
            stats: RefCell::new(DbStats::default()),
        });
        // A record past the tail means one is missing (or unreadable):
        // refuse rather than let the next commit fill the gap. Others may
        // be committing meanwhile, so a record listed past the tail is
        // first looked for again; only one that stays missing is refused.
        let env = &*inner.tree.env;
        let prefix = format!("{}/log/", inner.tree.prefix);
        let mut tail = inner.catch_up().await?;
        loop {
            let names = retry(env, || env.list(&prefix)).await?;
            let last: u64 = names.last().and_then(|l| l.rsplit('/').next()).and_then(|x| x.parse().ok()).unwrap_or(0);
            if last <= tail {
                break;
            }
            let again = inner.catch_up().await?;
            if again == tail {
                return Err(Error::Corrupt(format!("log record {} is missing or unreadable ({} records follow it)", tail + 1, last - tail)));
            }
            tail = again;
        }
        Ok(Db { inner })
    }

    pub fn begin(&self, space: Option<Space>) -> Txn<E> {
        self.inner.begin(space)
    }
}

impl<E: Env> Inner<E> {
    pub fn view(&self) -> View {
        self.view.borrow().clone()
    }

    pub fn begin(self: &Rc<Self>, space: Option<Space>) -> Txn<E> {
        let bound = space.as_ref().map(|s| s.prefix().to_vec());
        let view = self.view();
        Txn { db: self.clone(), space, bound, start: view.tail, view, reads: ReadSet::default(), writes: BTreeMap::new(), latest: false }
    }

    /// A transaction on every database of `tenant` (listing them): keys
    /// outside the tenant's are refused.
    pub fn begin_tenant(self: &Rc<Self>, tenant: &str) -> Result<Txn<E>, Error> {
        let bound = Some(crate::keys::tenant_prefix(tenant)?);
        let view = self.view();
        Ok(Txn { db: self.clone(), space: None, bound, start: view.tail, view, reads: ReadSet::default(), writes: BTreeMap::new(), latest: false })
    }

    pub fn log_key(&self, seq: u64) -> String {
        format!("{}/log/{}", self.tree.prefix, seq_name(seq))
    }

    /// Read the records other nodes wrote since this node last looked.
    pub async fn refresh(&self) -> Result<u64, Error> {
        self.catch_up().await
    }

    /// Apply records after the tail until one is missing; the new tail.
    /// One GET at first (usually there is nothing new, and a GET that finds
    /// nothing still costs), doubling to sixteen at once while every number
    /// asked for is there. One task reads at a time; another that asks
    /// meanwhile waits for it and then reads on from where it got.
    pub async fn catch_up(&self) -> Result<u64, Error> {
        while self.reading.get() {
            self.tree.env.sleep_ms(1).await;
        }
        self.reading.set(true);
        let r = self.catch_up_inner().await;
        self.reading.set(false);
        r
    }

    async fn catch_up_inner(&self) -> Result<u64, Error> {
        let env = &*self.tree.env;
        let mut batch = 1u64;
        loop {
            let start = self.view.borrow().tail;
            let keys: Vec<String> = (start + 1..=start + batch).map(|s| self.log_key(s)).collect();
            let keys = &keys;
            let got = crate::store::par_map(keys, 16, |i| async move { retry(env, || env.get(&keys[i])).await }).await?;
            for (i, b) in got.into_iter().enumerate() {
                let Some(b) = b else { break };
                let r = Record::decode(&b).ok_or_else(|| Error::Corrupt(format!("log record {} does not check out", start + 1 + i as u64)))?;
                if r.seq != start + 1 + i as u64 {
                    return Err(Error::Corrupt(format!("log record {} holds number {}", start + 1 + i as u64, r.seq)));
                }
                // Applied meanwhile: this node's own, put while we read
                // (the one record there can be at its number).
                if r.seq <= self.view.borrow().tail {
                    continue;
                }
                self.apply(r)?;
            }
            let end = self.view.borrow().tail;
            if end < start + batch {
                return Ok(end);
            }
            batch = (batch * 2).min(16);
        }
    }

    fn apply(&self, r: Record) -> Result<(), Error> {
        let mut v = self.view.borrow_mut();
        if r.seq != v.tail + 1 {
            return Err(Error::Corrupt(format!("record {} after {}", r.seq, v.tail)));
        }
        if r.prev != v.tail_hash {
            return Err(Error::Corrupt(format!("record {} does not follow {}", r.seq, v.tail)));
        }
        let mut keys = Vec::with_capacity(r.writes.len());
        let mut add = 0usize;
        let mut w = BTreeMap::new();
        for (k, val) in r.writes {
            add += k.len() + val.as_ref().map_or(0, |x| x.len()) + 48;
            keys.push(k.clone());
            w.insert(k, val);
        }
        v.mem.insert_all(r.seq, &w);
        keys.sort();
        v.tail = r.seq;
        v.tail_hash = r.hash;
        v.mem_bytes += add;
        drop(v);
        {
            let mut s = self.stats.borrow_mut();
            if r.node == self.opts.node {
                s.records_own += 1;
            } else {
                s.records_foreign += 1;
            }
        }
        let mut ring = self.ring.borrow_mut();
        ring.push_back((r.seq, Arc::new(keys)));
        while ring.len() > self.opts.ring {
            ring.pop_front();
        }
        Ok(())
    }

    /// Does a transaction that started at `start` conflict with a record
    /// after it, up to `tail`?
    fn stale(&self, start: u64, reads: &ReadSet, tail: u64) -> bool {
        if start >= tail {
            return false;
        }
        let ring = self.ring.borrow();
        match ring.front() {
            Some((first, _)) if *first <= start + 1 => {}
            _ => return true, // too old to check: refuse
        }
        ring.iter().filter(|(s, _)| *s > start).any(|(_, keys)| reads.hit(keys))
    }

    async fn submit(&self, start: u64, reads: ReadSet, writes: BTreeMap<Vec<u8>, Val>) -> Result<u64, Error> {
        let slot = Rc::new(RefCell::new(Slot::default()));
        self.queue.borrow_mut().push_back(Pending { start, reads, writes, slot: slot.clone() });
        loop {
            if let Some(a) = slot.borrow_mut().answer.take() {
                return a;
            }
            if !self.leading.get() {
                self.leading.set(true);
                let r = self.lead().await;
                self.leading.set(false);
                // Whoever waits first leads the next group.
                if let Some(p) = self.queue.borrow().front() {
                    if let Some(w) = p.slot.borrow_mut().waker.take() {
                        w.wake();
                    }
                }
                if let Err(e) = r {
                    // The group's own transactions were answered; this is
                    // for ours, if it was not among them.
                    if let Some(a) = slot.borrow_mut().answer.take() {
                        return a;
                    }
                    return Err(e);
                }
                continue;
            }
            Wait(slot.clone(), false).await;
        }
    }

    /// Put one group: everything queued now (up to the limits).
    async fn lead(&self) -> Result<(), Error> {
        let env = &*self.tree.env;
        if let (Some(gap), Some(last)) = (self.opts.min_put_gap_ms, self.last_put_ms.get()) {
            let due = last + gap;
            let now = env.now_ms();
            if due > now {
                env.sleep_ms(due - now).await;
            }
        }
        let mut batch: Vec<Pending> = {
            let mut q = self.queue.borrow_mut();
            let mut bytes = 0;
            let mut out = Vec::new();
            while let Some(p) = q.front() {
                let b: usize = p.writes.iter().map(|(k, v)| k.len() + v.as_ref().map_or(0, |x| x.len())).sum();
                if !out.is_empty() && (out.len() >= self.opts.group_max || bytes + b > self.opts.group_bytes) {
                    break;
                }
                bytes += b;
                if let Some(p) = q.pop_front() {
                    out.push(p);
                }
            }
            out
        };
        let answer = |p: Pending, a: Result<u64, Error>| {
            let mut s = p.slot.borrow_mut();
            s.answer = Some(a);
            if let Some(w) = s.waker.take() {
                w.wake();
            }
        };
        if self.opts.min_put_gap_ms.is_some() {
            if let Err(e) = self.catch_up().await {
                for p in batch.drain(..) {
                    answer(p, Err(e.clone()));
                }
                return Err(e);
            }
        }
        let nonce = env.random();
        let mut tries = 0;
        loop {
            tries += 1;
            let (tail, tail_hash) = {
                let v = self.view.borrow();
                (v.tail, v.tail_hash)
            };
            // Each against the records it has not seen, and against the
            // group's earlier transactions.
            let mut writes: BTreeMap<Vec<u8>, Val> = BTreeMap::new();
            let mut keep = Vec::new();
            for p in batch.drain(..) {
                let group_keys: Vec<Vec<u8>> = writes.keys().cloned().collect();
                if self.stale(p.start, &p.reads, tail) || p.reads.hit(&group_keys) {
                    self.stats.borrow_mut().conflicts += 1;
                    answer(p, Err(Error::Conflict));
                    continue;
                }
                for (k, v) in &p.writes {
                    writes.insert(k.clone(), v.clone());
                }
                keep.push(p);
            }
            batch = keep;
            if batch.is_empty() {
                return Ok(());
            }
            let seq = tail + 1;
            let (body, _) = Record::encode(seq, &tail_hash, &self.opts.node, nonce, batch.len() as u32, &writes);
            let key = self.log_key(seq);
            let t0 = env.now_ms();
            self.last_put_ms.set(Some(t0));
            let outcome = loop {
                match env.put(&key, &body, true).await {
                    Ok(()) => break Ok(true),
                    Err(PutErr::Exists) => break Ok(false),
                    Err(PutErr::Other(e)) => {
                        // Did it store? Ours (same node, same nonce) means yes.
                        match retry(env, || env.get(&key)).await {
                            Ok(Some(b)) => match Record::decode(&b) {
                                Some(r) if r.node == self.opts.node && r.nonce == nonce => break Ok(true),
                                _ => break Ok(false),
                            },
                            Ok(None) if env.now_ms().saturating_sub(t0) < self.opts.put_deadline_ms => {
                                env.sleep_ms(5).await;
                                continue;
                            }
                            _ => break Err(Error::Unknown(e)),
                        }
                    }
                }
            };
            match outcome {
                Ok(true) => {
                    let n = batch.len() as u64;
                    let r = Record::decode(&body).ok_or_else(|| Error::Corrupt("own record".into()))?;
                    // Another task may have read our record in meanwhile.
                    let applied = self.view.borrow().tail >= seq;
                    if !applied {
                        if let Err(e) = self.apply(r) {
                            for p in batch.drain(..) {
                                answer(p, Err(e.clone()));
                            }
                            return Err(e);
                        }
                    }
                    {
                        let mut s = self.stats.borrow_mut();
                        s.commits += n;
                        s.group_txns_max = s.group_txns_max.max(n);
                    }
                    for p in batch.drain(..) {
                        answer(p, Ok(seq));
                    }
                    return Ok(());
                }
                Ok(false) => {
                    // Another node's record has this number: read what was
                    // missed, then check again.
                    self.stats.borrow_mut().lost_races += 1;
                    if let Err(e) = self.catch_up().await {
                        for p in batch.drain(..) {
                            answer(p, Err(e.clone()));
                        }
                        return Err(e);
                    }
                    if tries > 1000 {
                        for p in batch.drain(..) {
                            answer(p, Err(Error::Conflict));
                        }
                        return Ok(());
                    }
                }
                Err(e) => {
                    // The record may yet appear at that number; whoever
                    // reads the log then applies it. Its transactions are
                    // told the outcome is unknown.
                    self.stats.borrow_mut().unknown += batch.len() as u64;
                    for p in batch.drain(..) {
                        answer(p, Err(e.clone()));
                    }
                    return Ok(());
                }
            }
        }
    }

    /// One round of upkeep: adopt any newer manifest (every
    /// `manifest_poll_ms`), flush if the memtable is big, compact while a
    /// level is over budget, delete runs past their grace. The db task
    /// calls it every so often.
    pub async fn maintain(&self) -> Result<(), Error> {
        if self.maintaining.replace(true) {
            return Ok(());
        }
        let r = self.maintain_inner(false).await;
        self.maintaining.set(false);
        r
    }

    async fn maintain_inner(&self, force: bool) -> Result<(), Error> {
        let now = self.tree.env.now_ms();
        let due = force || self.polled_ms.get().is_none_or(|t| now.saturating_sub(t) >= self.opts.manifest_poll_ms);
        if due {
            self.polled_ms.set(Some(now));
            self.adopt_newer().await?;
        }
        let v = self.view();
        if force || v.mem_bytes >= self.opts.tree.flush_bytes {
            match self.tree.flush(&v).await? {
                Some(m) => self.adopt(m).await?,
                None => self.adopt_newer().await?,
            }
        }
        for _ in 0..if force { 64 } else { 8 } {
            let m = self.view().manifest;
            match self.tree.compact(&m).await? {
                Some(m) => self.adopt(m).await?,
                None => break,
            }
        }
        self.tree.reap().await;
        Ok(())
    }

    /// Flush and compact now (tests).
    pub async fn flush_and_compact(&self) -> Result<(), Error> {
        while self.maintaining.replace(true) {
            self.tree.env.sleep_ms(1).await;
        }
        let r = self.maintain_inner(true).await;
        self.maintaining.set(false);
        r
    }

    pub async fn adopt_newer(&self) -> Result<(), Error> {
        let cur = self.view().manifest;
        if let Some(m) = self.tree.newer_manifest(&cur).await? {
            self.adopt(m).await?;
        }
        Ok(())
    }

    /// Use manifest `m`: catch the log up to what it covers, then drop from
    /// the memtable what its runs now hold.
    async fn adopt(&self, m: Manifest) -> Result<(), Error> {
        self.tree.load_metas(&m).await?;
        if self.view.borrow().tail < m.flushed {
            self.catch_up().await?;
        }
        let mut v = self.view.borrow_mut();
        if m.number <= v.manifest.number {
            return Ok(());
        }
        if v.tail < m.flushed {
            return Err(Error::Corrupt(format!("manifest covers {} past the log's tail {}", m.flushed, v.tail)));
        }
        if m.flushed > v.manifest.flushed {
            let bytes = v.mem.drop_through(m.flushed);
            v.mem_bytes = bytes;
        }
        v.manifest = Arc::new(m);
        Ok(())
    }
}

/// Waits for a commit's answer, or for a wake (the leader stepping down:
/// this one may lead the next group); either way the caller looks again.
struct Wait(Rc<RefCell<Slot>>, bool);

impl Future for Wait {
    type Output = ();
    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        if self.1 || self.0.borrow().answer.is_some() {
            return Poll::Ready(());
        }
        self.0.borrow_mut().waker = Some(cx.waker().clone());
        self.1 = true;
        Poll::Pending
    }
}

/// A transaction: reads from a snapshot, writes buffered until commit.
/// With a space, every key it reads or writes must be that database's
/// (the verified `dockeys::within`): a key outside is refused, and the
/// transaction can then commit nothing.
pub struct Txn<E: Env> {
    db: Rc<Inner<E>>,
    pub space: Option<Space>,
    /// Every key read or written starts with this (a database's or a
    /// tenant's prefix, from `dockeys`); `None`: any key (upkeep only).
    bound: Option<Vec<u8>>,
    pub start: u64,
    view: View,
    pub reads: ReadSet,
    pub writes: BTreeMap<Vec<u8>, Val>,
    /// Set by an operation meant to act on the latest state (an update or
    /// delete): if it ends up writing nothing, its commit still checks the
    /// log's tail, so "matched nothing" is never the answer of a stale node.
    pub latest: bool,
}

impl<E: Env> Txn<E> {
    fn check(&self, key: &[u8]) -> Result<(), Error> {
        match &self.bound {
            Some(b) if !crate::dockeys::within(key, b) => Err(Error::Invalid("a key outside the request's database".into())),
            _ => Ok(()),
        }
    }

    fn check_range(&self, lo: &[u8], hi: &[u8]) -> Result<(), Error> {
        if let Some(b) = &self.bound {
            // [lo, hi) is inside if lo is and hi is at most the bound's end.
            let end = crate::keys::prefix_end(b);
            if !crate::dockeys::within(lo, b) || hi > end.as_slice() {
                return Err(Error::Invalid("a range outside the request's database".into()));
            }
        }
        Ok(())
    }

    /// The value at `key` (own writes first) and the record that wrote it.
    pub async fn get_versioned(&mut self, key: &[u8]) -> Result<Option<(u64, Arc<Vec<u8>>)>, Error> {
        self.check(key)?;
        if let Some(v) = self.writes.get(key) {
            return Ok(v.clone().map(|v| (u64::MAX, v)));
        }
        self.reads.keys.push(key.to_vec());
        Ok(self.db.tree.get(&self.view, key).await?.and_then(|(s, v)| v.map(|v| (s, v))))
    }

    pub async fn get(&mut self, key: &[u8]) -> Result<Option<Arc<Vec<u8>>>, Error> {
        Ok(self.get_versioned(key).await?.map(|(_, v)| v))
    }

    /// Several keys at once (store reads at once).
    pub async fn get_many(&mut self, keys: &[Vec<u8>]) -> Result<Vec<Option<Arc<Vec<u8>>>>, Error> {
        let mut out = vec![None; keys.len()];
        let mut need = Vec::new();
        let mut idx = Vec::new();
        for (i, k) in keys.iter().enumerate() {
            self.check(k)?;
            if let Some(v) = self.writes.get(k) {
                out[i] = v.clone();
            } else {
                self.reads.keys.push(k.clone());
                need.push(k.clone());
                idx.push(i);
            }
        }
        for (i, r) in idx.into_iter().zip(self.db.tree.get_many(&self.view, &need).await?) {
            out[i] = r.and_then(|(_, v)| v);
        }
        Ok(out)
    }

    /// Up to `max` live entries with lo <= key < hi, own writes included,
    /// and whether the range has more; the range is recorded as read only
    /// as far as was returned. `ahead`: blocks read at once from a run's
    /// first miss (a scan that continues an earlier one).
    pub async fn scan(&mut self, lo: &[u8], hi: &[u8], max: usize, ahead: usize) -> Result<(Vec<(Vec<u8>, Arc<Vec<u8>>)>, bool), Error> {
        self.check_range(lo, hi)?;
        if lo >= hi {
            return Ok((Vec::new(), false));
        }
        let mut out: Vec<(Vec<u8>, Arc<Vec<u8>>)> = Vec::new();
        let tree = &self.db.tree;
        let mut sc = tree.scan(&self.view, lo, hi, ahead).await?;
        let own: Vec<(Vec<u8>, Val)> = self.writes.range::<[u8], _>((Bound::Included(lo), Bound::Excluded(hi))).map(|(k, v)| (k.clone(), v.clone())).collect();
        let mut own = own.into_iter().peekable();
        let mut tree_head = sc.next_entry().await?;
        let mut more = false;
        loop {
            let take_own = match (own.peek(), &tree_head) {
                (None, None) => break,
                (Some(_), None) => true,
                (None, Some(_)) => false,
                (Some((ok, _)), Some((tk, _, _))) => ok.as_slice() <= tk.as_slice(),
            };
            let (k, v) = if take_own {
                let Some((k, v)) = own.next() else { break };
                if tree_head.as_ref().is_some_and(|(tk, _, _)| *tk == k) {
                    tree_head = sc.next_entry().await?;
                }
                (k, v)
            } else {
                let Some((k, _, v)) = tree_head.take() else { break };
                tree_head = sc.next_entry().await?;
                (k, v)
            };
            if let Some(v) = v {
                if out.len() == max {
                    more = true;
                    break;
                }
                out.push((k, v));
            }
        }
        // Recorded as read: [lo, hi) when exhausted, else [lo, last] (as
        // [lo, last + 0x00), which holds no key but `last` past it).
        let end = match (more, out.last()) {
            (true, Some((last, _))) => {
                let mut e = last.clone();
                e.push(0);
                e
            }
            _ => hi.to_vec(),
        };
        self.reads.ranges.push((lo.to_vec(), end));
        Ok((out, more))
    }

    pub fn put(&mut self, key: Vec<u8>, val: Vec<u8>) -> Result<(), Error> {
        self.check(&key)?;
        self.writes.insert(key, Some(Arc::new(val)));
        Ok(())
    }

    pub fn del(&mut self, key: Vec<u8>) -> Result<(), Error> {
        self.check(&key)?;
        self.writes.insert(key, None);
        Ok(())
    }

    /// Bytes of writes so far (a call's limit).
    pub fn write_bytes(&self) -> usize {
        self.writes.iter().map(|(k, v)| k.len() + v.as_ref().map_or(0, |x| x.len())).sum()
    }

    /// Commit: the log number of the record that holds it. A read-only
    /// transaction is answered at once (its snapshot was consistent).
    pub async fn commit(self) -> Result<u64, Error> {
        if self.writes.is_empty() {
            if self.latest {
                return self.commit_read_only_checked().await;
            }
            return Ok(self.start);
        }
        self.db.submit(self.start, self.reads, self.writes).await
    }

    /// Commit a read-only transaction as serializable at the log's current
    /// tail: read the records since its snapshot (one GET that finds
    /// nothing when there are none) and check it against them.
    pub async fn commit_read_only_checked(self) -> Result<u64, Error> {
        let tail = self.db.refresh().await?;
        if self.db.stale(self.start, &self.reads, tail) {
            return Err(Error::Conflict);
        }
        Ok(tail)
    }

    pub fn db(&self) -> &Rc<Inner<E>> {
        &self.db
    }
}
