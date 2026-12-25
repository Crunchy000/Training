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
use crate::store::{checked, retry, Env, PutErr};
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
    /// put is answered), unless a full record waits (`group_max` or
    /// `group_bytes`): that is put as soon as the last put is answered.
    pub min_put_gap_ms: Option<u64>,
    /// Look for another node's newer manifest this often, ms.
    pub manifest_poll_ms: u64,
    /// The most bytes one tenant may store (keys and values, counted as an
    /// upper bound: `Inner::usage`); a commit that writes a value while
    /// the tenant is over is refused (`Limit`), one that only deletes is
    /// not. None: no limit.
    pub tenant_bytes: Option<u64>,
    /// One tenant's share of a record: past this many transactions, or
    /// bytes of writes, its other transactions wait for the next record
    /// (a transaction is always taken if it is the tenant's first).
    pub tenant_group_txns: usize,
    pub tenant_group_bytes: usize,
    /// The most transactions of one tenant waiting on this node to be put;
    /// another waits up to `tenant_wait_ms` for room, then is refused
    /// (`Busy`).
    pub tenant_queue: usize,
    pub tenant_wait_ms: u64,
    /// What one transaction (one call, or one batch of calls) may do.
    pub call: CallLimits,
    /// How queries use indexes (`indexes`).
    pub index: crate::indexes::IndexOpts,
}

/// Limits on one transaction: entries read (each key a get looks up and
/// each live entry a scan returns), bytes of the values read, bytes of
/// writes (keys and values). Past one, the call is refused (`Limit`).
#[derive(Debug, Clone)]
pub struct CallLimits {
    pub read_keys: u64,
    pub read_bytes: u64,
    pub write_bytes: u64,
}

impl Default for CallLimits {
    fn default() -> Self {
        CallLimits { read_keys: 200_000, read_bytes: 64 << 20, write_bytes: 4 << 20 }
    }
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
            tenant_bytes: None,
            tenant_group_txns: 1024,
            tenant_group_bytes: 1 << 20,
            tenant_queue: 4096,
            tenant_wait_ms: 5000,
            call: CallLimits::default(),
            index: crate::indexes::IndexOpts::default(),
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
    /// When its node put it, ms since 1970 by that node's clock (0: a
    /// record from before records carried one, or no clock).
    pub ms: u64,
    pub hash: [u8; 32],
}

impl Record {
    pub fn encode(seq: u64, prev: &[u8; 32], node: &str, nonce: u64, txns: u32, writes: &BTreeMap<Vec<u8>, Val>, ms: u64) -> (Vec<u8>, [u8; 32]) {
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
        // The time, after the writes: a record without one ends there.
        o.extend_from_slice(&ms.to_le_bytes());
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
        let ms = if p < body.len() { u64_at(&mut p)? } else { 0 };
        Some(Record { seq, prev, node, nonce, txns, writes, ms, hash })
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
    /// Did any of `written` land in what was read: is any of it a key
    /// read, or in a range scanned? Exactly that, proven
    /// (`docconflict::hit`, for a list `Sorted` holds).
    pub fn hit(&self, written: &Sorted) -> bool {
        crate::docconflict::hit(&self.keys, &self.ranges, &written.0)
    }
}

/// Keys written, strictly sorted: the only form the conflict check
/// takes. Made by Rust's `sort` and `dedup`, trusted to give the order
/// `docconflict` is proven over (Rust's order on `[u8]` is `lex_lt`),
/// and checked with the verified `is_sorted` in debug builds and tests.
#[derive(Debug, Default, Clone)]
pub struct Sorted(Vec<Vec<u8>>);

impl Sorted {
    pub fn new(mut keys: Vec<Vec<u8>>) -> Sorted {
        keys.sort();
        keys.dedup();
        debug_assert!(crate::docconflict::is_sorted(&keys));
        Sorted(keys)
    }
    pub fn keys(&self) -> &[Vec<u8>] {
        &self.0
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
    tenant: Vec<u8>,
    bytes: usize,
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
    /// Transactions left for a later record (the record full).
    pub deferred: u64,
    /// Records put before their gap was up, a full record waiting.
    pub early_puts: u64,
    /// Refused: a tenant over its storage, its queue, a call's limits.
    pub over_quota: u64,
    pub over_queue: u64,
    pub over_call: u64,
    /// Refused at commit: a transaction that was refused a key outside
    /// its bound, or (none should be) holds one no earlier check caught.
    pub outside: u64,
}

pub struct Inner<E: Env> {
    pub tree: Tree<E>,
    pub opts: Opts,
    view: RefCell<View>,
    /// Keys each recent record wrote (sorted), for validation.
    ring: RefCell<VecDeque<(u64, Arc<Sorted>)>>,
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
    /// Each tenant's transactions in the queue, and the bytes of all of
    /// them.
    queued: RefCell<BTreeMap<Vec<u8>, usize>>,
    queued_bytes: Cell<usize>,
    /// The time and count of the last record id made here (`tables`).
    pub id_clock: Cell<(u64, u64)>,
    /// The bytes each tenant's writes in the memtable came to (every
    /// write counted, so an upper bound), and each record's share of
    /// them, to take away when a manifest covers the record.
    mem_usage: RefCell<BTreeMap<Vec<u8>, u64>>,
    mem_recs: RefCell<VecDeque<(u64, Vec<(Vec<u8>, u64)>)>>,
    /// The tables whose indexes this node's calls saw to differ from
    /// what their rules declare (`indexes`).
    pub indexes: crate::indexes::Work,
    /// The databases with lookup fields to bring up to date (`lookups`).
    pub lookups: crate::lookups::Work,
    /// The events this node's commits queued, to send now (`automations`).
    pub born: crate::automations::Born,
    /// The rollups this node is to build, fold and clear away (`rollups`).
    pub totals: crate::rollups::Work,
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
            queued: RefCell::new(BTreeMap::new()),
            queued_bytes: Cell::new(0),
            id_clock: Cell::new((0, 0)),
            mem_usage: RefCell::new(BTreeMap::new()),
            mem_recs: RefCell::new(VecDeque::new()),
            indexes: crate::indexes::Work::default(),
            lookups: crate::lookups::Work::default(),
            born: crate::automations::Born::default(),
            totals: crate::rollups::Work::default(),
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

    pub fn begin(&self, space: Space) -> Txn<E> {
        self.inner.begin(space)
    }
}

impl<E: Env> Inner<E> {
    pub fn view(&self) -> View {
        self.view.borrow().clone()
    }

    /// A transaction on one database: every key it reads or writes is
    /// that database's (`Txn::check`, `Txn::gate`). There is no other kind
    /// but `begin_tenant`'s, bound to one tenant's keys.
    pub fn begin(self: &Rc<Self>, space: Space) -> Txn<E> {
        let bound = space.prefix().to_vec();
        let view = self.view();
        Txn { db: self.clone(), space: Some(space), bound, refused: Default::default(), start: view.tail, view, reads: ReadSet::default(), writes: BTreeMap::new(), latest: false, used: Used::default(), restoring: None, hold: None, born: Vec::new(), after: Vec::new(), catalog: None, by: None }
    }

    /// A transaction on every database of `tenant` (listing them): keys
    /// outside the tenant's are refused.
    pub fn begin_tenant(self: &Rc<Self>, tenant: &str) -> Result<Txn<E>, Error> {
        let bound = crate::keys::tenant_prefix(tenant)?;
        let view = self.view();
        Ok(Txn { db: self.clone(), space: None, bound, refused: Default::default(), start: view.tail, view, reads: ReadSet::default(), writes: BTreeMap::new(), latest: false, used: Used::default(), restoring: None, hold: None, born: Vec::new(), after: Vec::new(), catalog: None, by: None })
    }

    /// The bytes `tenant` stores, as an upper bound: its entries in every
    /// run (an old version or a tombstone counts until compaction drops
    /// it) and every write of its in the memtable.
    pub fn usage(&self, tenant: &[u8]) -> u64 {
        let m = self.view.borrow().manifest.clone();
        self.tree.runs_tenant_bytes(&m, tenant) + self.mem_usage.borrow().get(tenant).copied().unwrap_or(0)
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
            let got = crate::store::par_map(keys, 16, |i| async move {
                checked(env, || format!("log record {} does not check out", start + 1 + i as u64), || env.get(&keys[i]), Record::decode).await
            })
            .await?;
            for (i, r) in got.into_iter().enumerate() {
                let Some(r) = r else { break };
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
        let mut per: Vec<(Vec<u8>, u64)> = Vec::new();
        for (k, val) in r.writes {
            add += k.len() + val.as_ref().map_or(0, |x| x.len()) + 48;
            // The record's writes are in key order: a tenant's side by side.
            let t = crate::keys::tenant_of(&k);
            let b = crate::keys::stored_bytes(&k, val.as_deref().map(|v| v.as_slice()));
            match per.last_mut() {
                Some((last, n)) if last.as_slice() == t => *n += b,
                _ => per.push((t.to_vec(), b)),
            }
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
            let mut u = self.mem_usage.borrow_mut();
            for (t, b) in &per {
                *u.entry(t.clone()).or_insert(0) += b;
            }
            self.mem_recs.borrow_mut().push_back((r.seq, per));
        }
        {
            let mut s = self.stats.borrow_mut();
            if r.node == self.opts.node {
                s.records_own += 1;
            } else {
                s.records_foreign += 1;
            }
        }
        let mut ring = self.ring.borrow_mut();
        ring.push_back((r.seq, Arc::new(Sorted::new(keys))));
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

    async fn submit(&self, start: u64, reads: ReadSet, writes: BTreeMap<Vec<u8>, Val>, tenant: Vec<u8>) -> Result<u64, Error> {
        let bytes: usize = writes.iter().map(|(k, v)| k.len() + v.as_ref().map_or(0, |x| x.len())).sum();
        // A tenant's queue full: wait for room (each record put takes some
        // out), and only if none comes in time refuse.
        let env = &*self.tree.env;
        let t0 = env.now_ms();
        loop {
            let full = self.queued.borrow().get(&tenant).is_some_and(|n| *n >= self.opts.tenant_queue);
            if !full {
                break;
            }
            if env.now_ms().saturating_sub(t0) >= self.opts.tenant_wait_ms {
                self.stats.borrow_mut().over_queue += 1;
                return Err(Error::Busy(format!("{} of this tenant's commits already wait on this node: try again shortly", self.opts.tenant_queue)));
            }
            env.sleep_ms(5).await;
        }
        *self.queued.borrow_mut().entry(tenant.clone()).or_insert(0) += 1;
        self.queued_bytes.set(self.queued_bytes.get() + bytes);
        let slot = Rc::new(RefCell::new(Slot::default()));
        self.queue.borrow_mut().push_back(Pending { start, reads, writes, slot: slot.clone(), tenant, bytes });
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

    /// A whole record's worth waits.
    fn record_full(&self) -> bool {
        self.queue.borrow().len() >= self.opts.group_max || self.queued_bytes.get() >= self.opts.group_bytes
    }

    /// The commits waiting to be put: how busy the node is with its
    /// calls (work beside them waits while they are many).
    pub fn waiting(&self) -> usize {
        self.queue.borrow().len()
    }

    /// Put one group: everything queued now (up to the limits).
    async fn lead(&self) -> Result<(), Error> {
        let env = &*self.tree.env;
        // One record a gap; but a full record waiting goes at once, so a
        // busy node puts more often rather than letting its queue grow.
        if let (Some(gap), Some(last)) = (self.opts.min_put_gap_ms, self.last_put_ms.get()) {
            let due = last + gap;
            loop {
                let now = env.now_ms();
                if now >= due {
                    break;
                }
                if self.record_full() {
                    self.stats.borrow_mut().early_puts += 1;
                    break;
                }
                env.sleep_ms((due - now).min(5)).await;
            }
        }
        // Everything queued, in order, up to the record's limits, each
        // tenant first up to its share, so one tenant's flood cannot push
        // another's commit out of the record; then the room left goes to
        // those past their share, in order, so one busy tenant still fills
        // a record.
        let mut batch: Vec<Pending> = {
            let mut q = self.queue.borrow_mut();
            let mut bytes = 0;
            let mut out = Vec::new();
            let mut per: BTreeMap<Vec<u8>, (usize, usize)> = BTreeMap::new();
            let mut later: VecDeque<Pending> = VecDeque::new();
            while let Some(p) = q.pop_front() {
                let b = p.bytes;
                if !out.is_empty() && (out.len() >= self.opts.group_max || bytes + b > self.opts.group_bytes) {
                    q.push_front(p);
                    break;
                }
                let share = per.entry(p.tenant.clone()).or_insert((0, 0));
                if share.0 > 0 && (share.0 >= self.opts.tenant_group_txns || share.1 + b > self.opts.tenant_group_bytes) {
                    later.push_back(p);
                    continue;
                }
                share.0 += 1;
                share.1 += b;
                bytes += b;
                out.push(p);
            }
            let mut left = VecDeque::new();
            for p in later {
                if out.len() < self.opts.group_max && bytes + p.bytes <= self.opts.group_bytes {
                    bytes += p.bytes;
                    out.push(p);
                } else {
                    left.push_back(p);
                }
            }
            self.stats.borrow_mut().deferred += left.len() as u64;
            while let Some(p) = left.pop_back() {
                q.push_front(p);
            }
            self.queued_bytes.set(self.queued_bytes.get().saturating_sub(bytes));
            let mut queued = self.queued.borrow_mut();
            for p in &out {
                if let Some(n) = queued.get_mut(&p.tenant) {
                    *n -= 1;
                    if *n == 0 {
                        queued.remove(&p.tenant);
                    }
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
                let group_keys = Sorted::new(writes.keys().cloned().collect());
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
            let (body, _) = Record::encode(seq, &tail_hash, &self.opts.node, nonce, batch.len() as u32, &writes, self.tree.env.unix_ms());
            let key = self.log_key(seq);
            let t0 = env.now_ms();
            self.last_put_ms.set(Some(t0));
            let outcome = loop {
                match env.put(&key, &body, true).await {
                    Ok(()) => break Ok(true),
                    Err(PutErr::Exists) => break Ok(false),
                    Err(PutErr::Other(e)) => {
                        // Did it store? Ours (same node, same nonce) means yes.
                        // (Read until it checks out: one damaged on the way
                        // and taken for another node's would be our commit
                        // answered as not applied.)
                        match checked(env, || format!("log record {seq} does not check out"), || env.get(&key), Record::decode).await {
                            Ok(Some(r)) => break Ok(r.node == self.opts.node && r.nonce == nonce),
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
            // The records the runs now hold no longer count from the memtable.
            let mut recs = self.mem_recs.borrow_mut();
            let mut u = self.mem_usage.borrow_mut();
            while recs.front().is_some_and(|(s, _)| *s <= m.flushed) {
                let Some((_, per)) = recs.pop_front() else { break };
                for (t, b) in per {
                    if let Some(n) = u.get_mut(&t) {
                        *n = n.saturating_sub(b);
                        if *n == 0 {
                            u.remove(&t);
                        }
                    }
                }
            }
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
/// Every key it reads or writes must start with its bound, a database's
/// prefix or (`begin_tenant`) a tenant's, built by the verified
/// `dockeys`: each read is checked before the store is asked
/// (`check`, `check_range`, the verified `dockeys::within` and
/// `dockeys::range_within`), each write as it is buffered, and the whole
/// read and write set again at commit (`gate`), the one way to the log.
/// A key outside is refused, and the transaction can then commit
/// nothing. The fields that hold keys are private to this module.
pub struct Txn<E: Env> {
    db: Rc<Inner<E>>,
    space: Option<Space>,
    /// Every key read or written starts with this (a database's or a
    /// tenant's prefix, from `dockeys`).
    bound: Vec<u8>,
    /// Refused a key or range outside the bound: it commits nothing.
    refused: core::cell::Cell<bool>,
    pub start: u64,
    view: View,
    reads: ReadSet,
    writes: BTreeMap<Vec<u8>, Val>,
    /// Set by an operation meant to act on the latest state (an update or
    /// delete): if it ends up writing nothing, its commit still checks the
    /// log's tail, so "matched nothing" is never the answer of a stale node.
    pub latest: bool,
    /// What it has done so far, against `Opts::call`.
    pub used: Used,
    /// A restore's transaction: the restore's token (`snapshots`).
    pub restoring: Option<String>,
    /// What a restore's hold on the database was at this transaction's
    /// view, once looked at (`hold`).
    hold: Option<Val>,
    /// The keys of the events it queued for this node to send once it is
    /// stored (`automations`).
    born: Vec<Vec<u8>>,
    /// What this transaction has for the node's background tasks, told
    /// once it has committed (`after_commit`).
    after: Vec<Box<dyn FnOnce(&Inner<E>)>>,
    /// The catalog of the collection it last read one of (`docs`): a call
    /// on a table reads it at each step, and it is one read.
    pub(crate) catalog: Option<(String, crate::docs::Catalog)>,
    /// Who the call is from, as whoever runs the transaction names them
    /// (the db task: a function, a tenant's key, a person's account):
    /// kept on the records it makes and changes (`details`).
    pub by: Option<String>,
}

/// A transaction's reads and writes so far (see `CallLimits`).
#[derive(Debug, Clone, Default)]
pub struct Used {
    pub read_keys: u64,
    pub read_bytes: u64,
    pub write_bytes: u64,
}

impl<E: Env> Txn<E> {
    /// The database it is bound to (none: a tenant-wide one).
    pub fn space(&self) -> Option<&Space> {
        self.space.as_ref()
    }

    /// The tenant whose keys it may touch.
    pub fn tenant(&self) -> &[u8] {
        crate::keys::tenant_of(&self.bound)
    }

    fn over(&self, what: &str, limit: u64) -> Error {
        self.db.stats.borrow_mut().over_call += 1;
        Error::Limit(format!("a call may {what} at most {limit}: split it into smaller calls"))
    }

    fn read(&mut self, keys: u64, bytes: u64) -> Result<(), Error> {
        let c = &self.db.opts.call;
        self.used.read_keys += keys;
        self.used.read_bytes += bytes;
        if self.used.read_keys > c.read_keys {
            return Err(self.over("read entries", c.read_keys));
        }
        if self.used.read_bytes > c.read_bytes {
            return Err(self.over("read bytes", c.read_bytes));
        }
        Ok(())
    }

    fn wrote(&mut self, bytes: u64) -> Result<(), Error> {
        self.used.write_bytes += bytes;
        let c = self.db.opts.call.write_bytes;
        if self.used.write_bytes > c {
            return Err(self.over("write bytes", c));
        }
        Ok(())
    }

    fn check(&self, key: &[u8]) -> Result<(), Error> {
        if crate::dockeys::within(key, &self.bound) {
            Ok(())
        } else {
            self.refused.set(true);
            Err(Error::Invalid("a key outside the request's database".into()))
        }
    }

    /// `[lo, hi)` within the bound (verified: every key of a range
    /// `range_within` passes starts with the bound). An empty range
    /// (`hi <= lo`) reads nothing; its `lo` must still be inside.
    fn check_range(&self, lo: &[u8], hi: &[u8]) -> Result<(), Error> {
        if !crate::dockeys::within(lo, &self.bound) || (lo < hi && !crate::dockeys::range_within(lo, hi, &self.bound)) {
            self.refused.set(true);
            return Err(Error::Invalid("a range outside the request's database".into()));
        }
        Ok(())
    }

    /// Every key and range read and every key written, against the bound
    /// once more: the last check before the log, so a read or write that
    /// some path recorded without `check` cannot commit, nor can a
    /// transaction that was refused one (whatever its caller did with the
    /// refusal).
    fn gate(&self) -> Result<(), Error> {
        let b = self.bound.as_slice();
        let keys_in = self.reads.keys.iter().all(|k| crate::dockeys::within(k, b));
        let ranges_in = self.reads.ranges.iter().all(|(lo, hi)| crate::dockeys::within(lo, b) && (lo >= hi || crate::dockeys::range_within(lo, hi, b)));
        let writes_in = self.writes.keys().all(|k| crate::dockeys::within(k, b));
        if keys_in && ranges_in && writes_in && !self.refused.get() {
            Ok(())
        } else {
            self.db.stats.borrow_mut().outside += 1;
            Err(Error::Invalid("a transaction touched a key outside its database".into()))
        }
    }

    /// The value at `key` (own writes first) and the record that wrote it.
    pub async fn get_versioned(&mut self, key: &[u8]) -> Result<Option<(u64, Arc<Vec<u8>>)>, Error> {
        self.check(key)?;
        self.not_being_restored().await?;
        if let Some(v) = self.writes.get(key) {
            return Ok(v.clone().map(|v| (u64::MAX, v)));
        }
        self.reads.keys.push(key.to_vec());
        let r = self.db.tree.get(&self.view, key).await?.and_then(|(s, v)| v.map(|v| (s, v)));
        self.read(1, r.as_ref().map_or(0, |(_, v)| v.len() as u64))?;
        Ok(r)
    }

    pub async fn get(&mut self, key: &[u8]) -> Result<Option<Arc<Vec<u8>>>, Error> {
        Ok(self.get_versioned(key).await?.map(|(_, v)| v))
    }

    /// Several keys at once (store reads at once).
    pub async fn get_many(&mut self, keys: &[Vec<u8>]) -> Result<Vec<Option<Arc<Vec<u8>>>>, Error> {
        self.not_being_restored().await?;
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
        let mut bytes = 0;
        for (i, r) in idx.into_iter().zip(self.db.tree.get_many(&self.view, &need).await?) {
            out[i] = r.and_then(|(_, v)| v);
            bytes += out[i].as_ref().map_or(0, |v| v.len() as u64);
        }
        self.read(need.len() as u64, bytes)?;
        Ok(out)
    }

    /// Up to `max` live entries with lo <= key < hi, own writes included,
    /// and whether the range has more; the range is recorded as read only
    /// as far as was returned. `ahead`: blocks read at once from a run's
    /// first miss (a scan that continues an earlier one).
    pub async fn scan(&mut self, lo: &[u8], hi: &[u8], max: usize, ahead: usize) -> Result<(Vec<(Vec<u8>, Arc<Vec<u8>>)>, bool), Error> {
        self.scan_as(lo, hi, max, ahead, true, false).await
    }

    /// `scan` from the highest key down: up to `max` live entries with
    /// lo <= key < hi in the reverse of key order, and whether the range
    /// has more below them; recorded as read from the last returned up.
    pub async fn scan_rev(&mut self, lo: &[u8], hi: &[u8], max: usize, ahead: usize) -> Result<(Vec<(Vec<u8>, Arc<Vec<u8>>)>, bool), Error> {
        self.scan_as(lo, hi, max, ahead, true, true).await
    }

    /// `scan`, but only the keys returned are recorded as read, not the
    /// range: a key that comes to be among them meanwhile is no conflict.
    /// For a transaction that changes just what it found (a rollup's
    /// additions folded into its total, while more are written).
    pub async fn scan_keys(&mut self, lo: &[u8], hi: &[u8], max: usize, ahead: usize) -> Result<(Vec<(Vec<u8>, Arc<Vec<u8>>)>, bool), Error> {
        self.scan_as(lo, hi, max, ahead, false, false).await
    }

    async fn scan_as(&mut self, lo: &[u8], hi: &[u8], max: usize, ahead: usize, range: bool, rev: bool) -> Result<(Vec<(Vec<u8>, Arc<Vec<u8>>)>, bool), Error> {
        self.check_range(lo, hi)?;
        self.not_being_restored().await?;
        if lo >= hi {
            return Ok((Vec::new(), false));
        }
        let mut out: Vec<(Vec<u8>, Arc<Vec<u8>>)> = Vec::new();
        let tree = &self.db.tree;
        let mut sc = if rev { tree.scan_rev(&self.view, lo, hi, ahead).await? } else { tree.scan(&self.view, lo, hi, ahead).await? };
        let mut own: Vec<(Vec<u8>, Val)> = self.writes.range::<[u8], _>((Bound::Included(lo), Bound::Excluded(hi))).map(|(k, v)| (k.clone(), v.clone())).collect();
        if rev {
            own.reverse();
        }
        let mut own = own.into_iter().peekable();
        let mut tree_head = sc.next_entry().await?;
        let mut more = false;
        loop {
            let take_own = match (own.peek(), &tree_head) {
                (None, None) => break,
                (Some(_), None) => true,
                (None, Some(_)) => false,
                (Some((ok, _)), Some((tk, _, _))) => {
                    if rev {
                        ok.as_slice() >= tk.as_slice()
                    } else {
                        ok.as_slice() <= tk.as_slice()
                    }
                }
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
        // [lo, last + 0x00), which holds no key but `last` past it); from
        // the top down, [last, hi).
        let (start, end) = match (more, out.last()) {
            (true, Some((last, _))) if rev => (last.clone(), hi.to_vec()),
            (true, Some((last, _))) => {
                let mut e = last.clone();
                e.push(0);
                (lo.to_vec(), e)
            }
            _ => (lo.to_vec(), hi.to_vec()),
        };
        if range {
            self.reads.ranges.push((start, end));
        } else {
            self.reads.keys.extend(out.iter().map(|(k, _)| k.clone()));
        }
        let bytes = out.iter().map(|(_, v)| v.len() as u64).sum();
        self.read(out.len() as u64, bytes)?;
        Ok((out, more))
    }

    pub fn put(&mut self, key: Vec<u8>, val: Vec<u8>) -> Result<(), Error> {
        self.check(&key)?;
        self.wrote((key.len() + val.len()) as u64)?;
        self.writes.insert(key, Some(Arc::new(val)));
        Ok(())
    }

    pub fn del(&mut self, key: Vec<u8>) -> Result<(), Error> {
        self.check(&key)?;
        self.wrote(key.len() as u64)?;
        self.writes.insert(key, None);
        Ok(())
    }

    /// Bytes of writes so far (a call's limit).
    pub fn write_bytes(&self) -> usize {
        self.writes.iter().map(|(k, v)| k.len() + v.as_ref().map_or(0, |x| x.len())).sum()
    }

    /// Commit: the log number of the record that holds it. A read-only
    /// transaction is answered at once (its snapshot was consistent).
    pub async fn commit(mut self) -> Result<u64, Error> {
        self.gate()?;
        let after = core::mem::take(&mut self.after);
        let db = self.db.clone();
        let r = self.commit_stored().await;
        // Told only now: a background task reads what the transaction
        // wrote, and before the commit is stored would find nothing
        // changed, and nothing to do.
        if r.is_ok() {
            for f in after {
                f(&db);
            }
        }
        r
    }

    async fn commit_stored(mut self) -> Result<u64, Error> {
        if self.writes.is_empty() {
            if self.latest {
                return self.commit_read_only_checked().await;
            }
            return Ok(self.start);
        }
        self.held_for_a_restore().await?;
        let tenant = self.tenant().to_vec();
        // Over its storage, a tenant may still delete.
        if let Some(q) = self.db.opts.tenant_bytes {
            if self.writes.values().any(|v| v.is_some()) {
                let add: u64 = self.writes.iter().map(|(k, v)| crate::keys::stored_bytes(k, v.as_deref().map(|v| v.as_slice()))).sum();
                let have = self.db.usage(&tenant);
                if have + add > q {
                    self.db.stats.borrow_mut().over_quota += 1;
                    return Err(Error::Quota(format!(
                        "the tenant stores about {have} bytes, and this would take it past its {q}: deletes still go through (their space counts again once the store compacts)"
                    )));
                }
            }
        }
        let born = core::mem::take(&mut self.born);
        let r = self.db.submit(self.start, self.reads, self.writes, tenant).await;
        // Its events, for this node to send now (a commit not known to
        // be stored leaves them to the sweep).
        if r.is_ok() && !born.is_empty() {
            self.db.born.add(born);
        }
        r
    }

    /// Something for the node's background tasks (`indexes`,
    /// `rollups`: a table whose indexes are not what its rules declare,
    /// a rollup to build, additions to fold), as this transaction read
    /// or leaves it: `tell` is called once it has committed, and not if
    /// it does not. (A task told before then reads the store as it was,
    /// finds nothing to do, and forgets what it was told.)
    pub fn after_commit(&mut self, tell: impl FnOnce(&Inner<E>) + 'static) {
        self.after.push(Box::new(tell));
    }

    /// An event this transaction queued, for this node to send once the
    /// commit is stored (`automations`).
    pub fn note_born(&mut self, key: Vec<u8>) {
        self.born.push(key);
    }

    /// What a restore's hold on this transaction's database is at its
    /// view (none: not held), read once and then kept. The key is among
    /// what the transaction read, so a restore that begins before its
    /// commit conflicts with it. Where a run of the view is gone (the
    /// node's manifest is behind), the newer manifest is taken.
    async fn hold(&mut self) -> Result<Val, Error> {
        if let Some(h) = &self.hold {
            return Ok(h.clone());
        }
        let Some(key) = self.space.as_ref().map(Space::restore_key) else { return Ok(None) };
        self.check(&key)?;
        for _ in 0..8 {
            match self.db.tree.get_many(&self.view, core::slice::from_ref(&key)).await {
                Ok(mut v) => {
                    let h = v.pop().flatten().and_then(|(_, v)| v);
                    self.reads.keys.push(key);
                    self.hold = Some(h.clone());
                    return Ok(h);
                }
                Err(Error::Conflict) => {
                    self.db.adopt_newer().await?;
                    if !self.moved_to_now() {
                        return Err(Error::Conflict);
                    }
                }
                Err(e) => return Err(e),
            }
        }
        Err(Error::Conflict)
    }

    /// A transaction that has read nothing yet (but the hold), begun again
    /// at the node's view of now: whether it was (one that has read is not
    /// moved; what it has written, it wrote without reading, and keeps).
    fn moved_to_now(&mut self) -> bool {
        let hold = self.space.as_ref().map(Space::restore_key);
        if !self.reads.ranges.is_empty() || self.reads.keys.iter().any(|k| Some(k) != hold.as_ref()) {
            return false;
        }
        self.reads.keys.clear();
        let v = self.db.view();
        self.start = v.tail;
        self.view = v;
        self.hold = None;
        true
    }

    /// The refusal of a transaction that met a hold not its own, decided
    /// on what the hold is now: where it has changed since this
    /// transaction's view (a restore done since, say), `Conflict`, and the
    /// transaction is run again and looks again.
    async fn refused(&mut self, held: &Val) -> Error {
        let Some(key) = self.space.as_ref().map(Space::restore_key) else { return Error::Conflict };
        let tail = match self.db.refresh().await {
            Ok(t) => t,
            Err(e) => return e,
        };
        if self.db.stale(self.start, &ReadSet { keys: vec![key], ranges: Vec::new() }, tail) {
            return Error::Conflict;
        }
        Error::Busy(match (held, &self.restoring) {
            (Some(h), None) => {
                let since = serde_json::from_slice::<serde_json::Value>(h).ok().and_then(|j| j["ms"].as_u64()).map(crate::tables::iso_time).unwrap_or_default();
                format!("the database is being restored (since {since}): it takes no other reads or writes until that is done; if the restore stopped, run it again, or take its hold off (lemmas db unlock)")
            }
            (_, Some(_)) => "another restore of the database began, or this one's hold was taken off: nothing more of this one is written".into(),
            _ => "a write to the key a restore holds a database by".into(),
        })
    }

    /// A database being restored is not read (it is part one state, part
    /// another) but by the restore: before a transaction's first read of
    /// a database, the hold is looked at, and the read refused, `Busy`,
    /// if a restore holds it. A view from before the restore reads what
    /// was there before it; one that has any of the restore's writes has
    /// its hold too; so no read sees part of a restore.
    async fn not_being_restored(&mut self) -> Result<(), Error> {
        if self.restoring.is_some() || self.space.is_none() {
            return Ok(());
        }
        for _ in 0..8 {
            let held = self.hold().await?;
            if held.is_none() {
                return Ok(());
            }
            // (Held at an old view, let go of since, and nothing read yet:
            // looked at again at the view of now.)
            match self.refused(&held).await {
                Error::Conflict if self.moved_to_now() => {}
                e => return Err(e),
            }
        }
        Err(Error::Conflict)
    }

    /// A database being restored takes writes from that restore alone
    /// (`snapshots::restore`): a write to a database reads the key where a
    /// restore says it holds it (so a restore that begins meanwhile
    /// conflicts with this commit, which then runs again and finds it),
    /// and is refused, `Busy`, while another holds it.
    async fn held_for_a_restore(&mut self) -> Result<(), Error> {
        let Some(key) = self.space.as_ref().map(Space::restore_key) else { return Ok(()) };
        // What is stored there, whatever this transaction writes to it.
        let mine = self.writes.get(&key).cloned();
        let held = self.hold().await?;
        let token = |v: &[u8]| serde_json::from_slice::<serde_json::Value>(v).ok().and_then(|j| j["token"].as_str().map(String::from));
        let ok = match (&held, &self.restoring, &mine) {
            // Taking the hold (a restore begins, or takes over one that
            // stopped), or letting go of it and writing nothing else.
            (_, Some(_), Some(Some(_))) => true,
            (Some(h), Some(t), Some(None)) => self.writes.len() == 1 && (t.is_empty() || token(h).as_deref() == Some(t.as_str())),
            (None, None, None) => true,
            (Some(h), Some(t), None) => token(h).as_deref() == Some(t.as_str()),
            // A restore whose hold is gone, or anyone writing the key.
            _ => false,
        };
        if ok {
            return Ok(());
        }
        Err(self.refused(&held).await)
    }

    /// Commit a read-only transaction as serializable at the log's current
    /// tail: read the records since its snapshot (one GET that finds
    /// nothing when there are none) and check it against them.
    async fn commit_read_only_checked(self) -> Result<u64, Error> {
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
