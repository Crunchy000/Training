//! The tree: the memtable (the records since the last flush) over levels of
//! sorted runs in the store, named by a numbered manifest.
//!
//! ```text
//! PREFIX/manifest/00000000000000000007   the runs of each level, and the log record they cover up to
//! PREFIX/run/NODE-N-RAND                 a sorted run (never changed)
//! PREFIX/log/00000000000000000123        a commit record (log.rs)
//! ```
//!
//! A manifest is put only if its number is free, so of two nodes flushing
//! or compacting at once exactly one wins and the other drops its work.
//! A run no manifest names any more is deleted a grace period later, so a
//! reader still on the old manifest finds it; one that finds it gone all
//! the same is told `Conflict`, and runs again on the newer manifest.

use alloc::collections::{BTreeMap, BTreeSet};
use alloc::rc::Rc;
use alloc::sync::Arc;
use core::cell::{Cell, RefCell};
use core::ops::Bound;

use crate::mem::Mem;
use crate::prelude::*;
use crate::sst::*;
use crate::store::{checked, par_map, retry, Env, PutErr};
use crate::{sha256, Error};

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Manifest {
    pub number: u64,
    /// Every log record up to here is in the runs.
    pub flushed: u64,
    pub flushed_hash: [u8; 32],
    /// levels[0] newest first, may overlap; levels[1..] sorted, disjoint.
    pub levels: Vec<Vec<RunInfo>>,
}

/// A manifest that names each run's meta sum; one of before (`M1`) names none.
const MAGIC: &[u8; 8] = b"DOCSTM2\n";
const MAGIC_V1: &[u8; 8] = b"DOCSTM1\n";

impl Manifest {
    pub fn encode(&self) -> Vec<u8> {
        let mut o = MAGIC.to_vec();
        o.extend_from_slice(&self.number.to_le_bytes());
        o.extend_from_slice(&self.flushed.to_le_bytes());
        o.extend_from_slice(&self.flushed_hash);
        put_varint(&mut o, self.levels.len() as u64);
        for l in &self.levels {
            put_varint(&mut o, l.len() as u64);
            for r in l {
                put_bytes(&mut o, r.id.as_bytes());
                for v in [r.size, r.meta_off, r.meta_len, r.entries, r.max_seq] {
                    put_varint(&mut o, v);
                }
                put_bytes(&mut o, &r.min_key);
                put_bytes(&mut o, &r.max_key);
                put_bytes(&mut o, r.meta_sum.as_ref().map_or(&[][..], |s| &s[..]));
            }
        }
        let h = sha256(&[&o]);
        o.extend_from_slice(&h);
        o
    }

    pub fn decode(b: &[u8]) -> Option<Manifest> {
        if b.len() < 8 + 16 + 32 + 32 || (&b[..8] != MAGIC && &b[..8] != MAGIC_V1) {
            return None;
        }
        let v2 = &b[..8] == MAGIC;
        let (body, h) = b.split_at(b.len() - 32);
        if sha256(&[body]).as_slice() != h {
            return None;
        }
        let mut p = 8;
        let u64_at = |p: &mut usize| -> Option<u64> {
            let mut w = [0u8; 8];
            w.copy_from_slice(body.get(*p..*p + 8)?);
            *p += 8;
            Some(u64::from_le_bytes(w))
        };
        let number = u64_at(&mut p)?;
        let flushed = u64_at(&mut p)?;
        let mut flushed_hash = [0u8; 32];
        flushed_hash.copy_from_slice(body.get(p..p + 32)?);
        p += 32;
        let nl = get_varint(body, &mut p)? as usize;
        if nl > 64 {
            return None;
        }
        let mut levels = Vec::new();
        for _ in 0..nl {
            let nr = get_varint(body, &mut p)? as usize;
            let mut l = Vec::new();
            for _ in 0..nr.min(body.len()) {
                let id = String::from_utf8(get_bytes(body, &mut p)?.to_vec()).ok()?;
                let mut v = [0u64; 5];
                for x in v.iter_mut() {
                    *x = get_varint(body, &mut p)?;
                }
                let min_key = get_bytes(body, &mut p)?.to_vec();
                let max_key = get_bytes(body, &mut p)?.to_vec();
                let meta_sum = match v2 {
                    false => None,
                    true => match get_bytes(body, &mut p)? {
                        [] => None,
                        s => Some(<[u8; 32]>::try_from(s).ok()?),
                    },
                };
                l.push(RunInfo { id, size: v[0], meta_off: v[1], meta_len: v[2], entries: v[3], max_seq: v[4], min_key, max_key, meta_sum });
            }
            levels.push(l);
        }
        Some(Manifest { number, flushed, flushed_hash, levels })
    }

    pub fn level_bytes(&self, l: usize) -> u64 {
        self.levels.get(l).map_or(0, |v| v.iter().map(|r| r.size).sum())
    }

    pub fn runs(&self) -> impl Iterator<Item = &RunInfo> {
        self.levels.iter().flatten()
    }
}

/// A consistent snapshot: a manifest, the memtable over it, and the log
/// position both reflect. A copy is a few pointers.
#[derive(Clone)]
pub struct View {
    pub manifest: Arc<Manifest>,
    pub mem: Mem,
    pub tail: u64,
    pub tail_hash: [u8; 32],
    pub mem_bytes: usize,
}

#[derive(Debug, Clone)]
pub struct TreeOpts {
    pub block_size: usize,
    pub bloom_bits: usize,
    pub cache_bytes: usize,
    /// Flush the memtable once it holds this much.
    pub flush_bytes: usize,
    /// Merge level 0 into level 1 once it has this many runs.
    pub l0_runs: usize,
    pub l1_bytes: u64,
    pub level_ratio: u64,
    pub run_bytes: usize,
    /// How long a run no manifest names is kept, ms.
    pub grace_ms: u64,
    pub fetch_parallel: usize,
}

impl Default for TreeOpts {
    fn default() -> Self {
        TreeOpts {
            block_size: 64 << 10,
            bloom_bits: 10,
            cache_bytes: 64 << 20,
            flush_bytes: 16 << 20,
            l0_runs: 4,
            l1_bytes: 256 << 20,
            level_ratio: 10,
            run_bytes: 64 << 20,
            grace_ms: 600_000,
            fetch_parallel: 32,
        }
    }
}

#[derive(Default, Debug, Clone)]
pub struct TreeStats {
    pub flushes: u64,
    pub compactions: u64,
    pub manifest_lost: u64,
    pub bytes_flushed: u64,
    pub bytes_compacted: u64,
    pub bytes_compacted_out: u64,
    pub blocks_fetched: u64,
}

pub struct Tree<E: Env> {
    pub env: Rc<E>,
    pub prefix: String,
    pub opts: TreeOpts,
    pub cache: BlockCache,
    metas: RefCell<BTreeMap<String, Arc<RunMeta>>>,
    doomed: RefCell<Vec<(u64, String)>>,
    pub stats: RefCell<TreeStats>,
    node: String,
    counter: Cell<u64>,
}

pub fn seq_name(n: u64) -> String {
    format!("{:020}", n)
}

impl<E: Env> Tree<E> {
    pub fn new(env: Rc<E>, prefix: &str, node: &str, opts: TreeOpts) -> Tree<E> {
        Tree {
            env,
            prefix: prefix.to_string(),
            cache: BlockCache::new(opts.cache_bytes),
            opts,
            metas: RefCell::new(BTreeMap::new()),
            doomed: RefCell::new(Vec::new()),
            stats: RefCell::new(TreeStats::default()),
            node: node.to_string(),
            counter: Cell::new(0),
        }
    }

    pub fn key(&self, rest: &str) -> String {
        format!("{}/{}", self.prefix, rest)
    }

    /// The newest manifest in the store (a LIST, then a GET), or an empty one.
    pub async fn load_latest_manifest(&self) -> Result<Manifest, Error> {
        let env = &*self.env;
        let prefix = self.key("manifest/");
        let names = retry(env, || env.list(&prefix)).await?;
        for name in names.iter().rev() {
            if let Some(m) = checked(env, || format!("manifest {name}"), || env.get(name), Manifest::decode).await? {
                return Ok(m);
            }
        }
        Ok(Manifest::default())
    }

    /// The newest manifest after `m`, if any was written (a GET of the next
    /// number, which finds nothing when there is none).
    pub async fn newer_manifest(&self, m: &Manifest) -> Result<Option<Manifest>, Error> {
        let env = &*self.env;
        let mut found = None;
        let mut n = m.number + 1;
        loop {
            let key = self.key(&format!("manifest/{}", seq_name(n)));
            let Some(m) = checked(env, || format!("manifest {n}"), || env.get(&key), Manifest::decode).await? else { break };
            found = Some(m);
            n += 1;
        }
        Ok(found)
    }

    pub async fn meta(&self, r: &RunInfo) -> Result<Arc<RunMeta>, Error> {
        if let Some(m) = self.metas.borrow().get(&r.id) {
            return Ok(m.clone());
        }
        let env = &*self.env;
        let key = self.key(&r.id);
        let m = checked(env, || format!("run meta {}", r.id), || env.get_range(&key, r.meta_off, r.meta_len), |b| {
            if r.check_meta(b) {
                RunMeta::decode(b)
            } else {
                None
            }
        })
        .await?
        .ok_or(Error::Conflict)?;
        let m = Arc::new(m);
        self.metas.borrow_mut().insert(r.id.clone(), m.clone());
        Ok(m)
    }

    /// Load every run's meta, as on open or after a new manifest; forget
    /// those of runs it does not name.
    pub async fn load_metas(&self, m: &Manifest) -> Result<(), Error> {
        let need: Vec<RunInfo> = {
            let have = self.metas.borrow();
            m.runs().filter(|r| !have.contains_key(&r.id)).cloned().collect()
        };
        par_map(&need, self.opts.fetch_parallel, |i| {
            let r = &need[i];
            async move { self.meta(r).await.map(|_| ()) }
        })
        .await?;
        let live: BTreeSet<&str> = m.runs().map(|r| r.id.as_str()).collect();
        self.metas.borrow_mut().retain(|k, _| live.contains(k.as_str()));
        Ok(())
    }

    /// The bytes of `tenant`'s entries in the runs of `m` (each run's meta
    /// counts them as it is written).
    pub fn runs_tenant_bytes(&self, m: &Manifest, tenant: &[u8]) -> u64 {
        let metas = self.metas.borrow();
        m.runs().filter_map(|r| metas.get(&r.id)).map(|x| x.tenant_bytes(tenant)).sum()
    }

    pub fn meta_bytes(&self) -> usize {
        self.metas.borrow().values().map(|m| m.mem_bytes()).sum()
    }

    async fn block(&self, r: &RunInfo, m: &RunMeta, i: usize) -> Result<Arc<Vec<Entry>>, Error> {
        let id: Arc<str> = Arc::from(r.id.as_str());
        if let Some(b) = self.cache.get(&id, i as u32) {
            return Ok(b);
        }
        let Some(&(_, off, len)) = m.blocks.get(i) else {
            return Err(Error::Corrupt(format!("block {} of {}", i, r.id)));
        };
        let env = &*self.env;
        let key = self.key(&r.id);
        let what = || format!("block {} of {}", i, r.id);
        let entries = checked(env, what, || env.get_range(&key, off, len as u64), |raw| if m.check_block(i, raw) { decode_entries(raw) } else { None })
            .await?
            .ok_or(Error::Conflict)?;
        self.stats.borrow_mut().blocks_fetched += 1;
        let entries = Arc::new(entries);
        self.cache.insert(&id, i as u32, entries.clone(), len as usize + entries.len() * 48);
        Ok(entries)
    }

    fn cached(&self, r: &RunInfo, i: usize) -> bool {
        let id: Arc<str> = Arc::from(r.id.as_str());
        self.cache.get(&id, i as u32).is_some()
    }

    /// The runs a point read looks in, in order of precedence.
    fn runs_for<'a>(&self, m: &'a Manifest, key: &[u8]) -> Vec<&'a RunInfo> {
        let mut out = Vec::new();
        for (li, l) in m.levels.iter().enumerate() {
            if li == 0 {
                out.extend(l.iter().filter(|r| r.min_key.as_slice() <= key && key <= r.max_key.as_slice()));
            } else {
                let i = l.partition_point(|r| r.max_key.as_slice() < key);
                if let Some(r) = l.get(i) {
                    if r.min_key.as_slice() <= key {
                        out.push(r);
                    }
                }
            }
        }
        out
    }

    /// The latest (seq, value) of each key, None if never written; a
    /// tombstone is Some((seq, None)). Blocks that miss the cache are
    /// fetched at once, one round per run a key's filter sends it to.
    pub async fn get_many(&self, v: &View, keys: &[Vec<u8>]) -> Result<Vec<Option<(u64, Val)>>, Error> {
        let mut out: Vec<Option<(u64, Val)>> = vec![None; keys.len()];
        let mut pending: Vec<(usize, Vec<(RunInfo, Arc<RunMeta>, usize)>)> = Vec::new();
        for (i, k) in keys.iter().enumerate() {
            if let Some(e) = v.mem.get(k) {
                out[i] = Some(e);
                continue;
            }
            let mut c = Vec::new();
            for r in self.runs_for(&v.manifest, k) {
                let m = self.meta(r).await?;
                if !m.bloom.may_contain(k) {
                    continue;
                }
                if let Some(b) = m.block_for(k) {
                    c.push((r.clone(), m, b));
                }
            }
            c.reverse(); // pop() takes the most recent first
            if !c.is_empty() {
                pending.push((i, c));
            }
        }
        while !pending.is_empty() {
            let mut want: Vec<(RunInfo, Arc<RunMeta>, usize)> = Vec::new();
            let mut seen = BTreeSet::new();
            for (_, c) in &pending {
                if let Some((r, m, b)) = c.last() {
                    if !self.cached(r, *b) && seen.insert((r.id.clone(), *b)) {
                        want.push((r.clone(), m.clone(), *b));
                    }
                }
            }
            par_map(&want, self.opts.fetch_parallel, |i| {
                let (r, m, b) = &want[i];
                async move { self.block(r, m, *b).await.map(|_| ()) }
            })
            .await?;
            let mut next = Vec::new();
            for (i, mut c) in pending {
                let Some((r, m, b)) = c.pop() else { continue };
                let blk = self.block(&r, &m, b).await?;
                let k = &keys[i];
                match blk.binary_search_by(|e| e.key.as_slice().cmp(k)) {
                    Ok(j) => out[i] = Some((blk[j].seq, blk[j].val.clone())),
                    Err(_) if !c.is_empty() => next.push((i, c)),
                    Err(_) => {}
                }
            }
            pending = next;
        }
        Ok(out)
    }

    pub async fn get(&self, v: &View, key: &[u8]) -> Result<Option<(u64, Val)>, Error> {
        Ok(self.get_many(v, &[key.to_vec()]).await?.pop().flatten())
    }

    /// Entries with lo <= key < hi in key order, the latest version of
    /// each, tombstones included (the caller skips them). `ahead`: how many
    /// blocks the first miss of a run reads at once (a scan resumed where
    /// an earlier one stopped reads more).
    pub async fn scan<'a>(&'a self, v: &View, lo: &[u8], hi: &[u8], ahead: usize) -> Result<Scan<'a, E>, Error> {
        let mut sources = vec![Source::Mem(MemSource { buf: Vec::new(), pos: 0, after: None, done: false })];
        for l in v.manifest.levels.iter() {
            for r in l {
                if r.max_key.as_slice() < lo || r.min_key.as_slice() >= hi {
                    continue;
                }
                let m = self.meta(r).await?;
                let start = m.block_for(lo).unwrap_or(0);
                sources.push(Source::Run(RunCursor { run: r.clone(), meta: m, first: start, blk: start, pos: 0, cur: None, ahead: ahead.clamp(1, 16) }));
            }
        }
        Ok(Scan { tree: self, view: v.clone(), lo: lo.to_vec(), hi: hi.to_vec(), sources, heads: Vec::new(), started: false, rev: false })
    }

    /// `scan` from the highest key down: the entries with lo <= key < hi
    /// in the reverse of key order.
    pub async fn scan_rev<'a>(&'a self, v: &View, lo: &[u8], hi: &[u8], ahead: usize) -> Result<Scan<'a, E>, Error> {
        let mut sources = vec![Source::Mem(MemSource { buf: Vec::new(), pos: 0, after: None, done: false })];
        for l in v.manifest.levels.iter() {
            for r in l {
                if r.max_key.as_slice() < lo || r.min_key.as_slice() >= hi {
                    continue;
                }
                let m = self.meta(r).await?;
                // The last block that begins below `hi`.
                let Some(start) = m.blocks.partition_point(|b| b.0.as_slice() < hi).checked_sub(1) else { continue };
                sources.push(Source::Run(RunCursor { run: r.clone(), meta: m, first: start, blk: start, pos: 0, cur: None, ahead: ahead.clamp(1, 16) }));
            }
        }
        Ok(Scan { tree: self, view: v.clone(), lo: lo.to_vec(), hi: hi.to_vec(), sources, heads: Vec::new(), started: false, rev: true })
    }

    fn new_run_id(&self) -> String {
        let n = self.counter.get();
        self.counter.set(n + 1);
        format!("run/{}-{:06}-{:08x}", self.node, n, self.env.random() as u32)
    }

    /// Cut sorted entries into runs of about `run_bytes` and put them.
    async fn write_runs(&self, entries: impl Iterator<Item = (Vec<u8>, u64, Val)>, run_bytes: usize) -> Result<Vec<RunInfo>, Error> {
        let mut bodies = Vec::new();
        let mut b = RunBuilder::new(self.opts.block_size, self.opts.bloom_bits);
        for (k, s, v) in entries {
            b.add(&k, s, &v);
            if b.len() >= run_bytes {
                let full = core::mem::replace(&mut b, RunBuilder::new(self.opts.block_size, self.opts.bloom_bits));
                bodies.push(full.finish(self.new_run_id()));
            }
        }
        if !b.is_empty() {
            bodies.push(b.finish(self.new_run_id()));
        }
        let infos: Vec<RunInfo> = bodies.iter().map(|(_, i, _)| i.clone()).collect();
        {
            let mut metas = self.metas.borrow_mut();
            for (_, i, m) in &bodies {
                metas.insert(i.id.clone(), Arc::new(RunMeta { blocks: m.blocks.clone(), bloom: m.bloom.clone(), tenants: m.tenants.clone(), sums: m.sums.clone() }));
            }
        }
        let items: Vec<(String, Vec<u8>)> = bodies.into_iter().map(|(body, i, _)| (i.id, body)).collect();
        let env = &*self.env;
        par_map(&items, 8, |i| {
            let (id, body) = &items[i];
            async move {
                let key = self.key(id);
                retry(env, || async { env.put(&key, body, false).await.map_err(|e| format!("{e:?}")) }).await
            }
        })
        .await?;
        Ok(infos)
    }

    /// Try to store `m` as the next manifest. false: another node got that
    /// number first.
    async fn put_manifest(&self, m: &Manifest) -> Result<bool, Error> {
        let env = &*self.env;
        let key = self.key(&format!("manifest/{}", seq_name(m.number)));
        let body = m.encode();
        for _ in 0..50 {
            match env.put(&key, &body, true).await {
                Ok(()) => return Ok(true),
                Err(PutErr::Exists) => {
                    // Ours, from a put whose answer was lost? Then it stored.
                    // Read until it checks out: one damaged on the way and
                    // taken for another node's would have our runs, which
                    // it names, deleted.
                    let got = checked(env, || format!("manifest {}", m.number), || env.get(&key), |b| Manifest::decode(b).map(|_| b.to_vec())).await?;
                    if got.as_deref() == Some(body.as_slice()) {
                        return Ok(true);
                    }
                    self.stats.borrow_mut().manifest_lost += 1;
                    return Ok(false);
                }
                Err(PutErr::Other(_)) => env.sleep_ms(5).await,
            }
        }
        Err(Error::Store(format!("manifest {}: the store did not answer", m.number)))
    }

    /// Write the memtable of `v` (every record up to v.tail) as one level-0
    /// run, and a manifest naming it. None if another node's manifest got
    /// there first (the caller adopts that one and tries later).
    pub async fn flush(&self, v: &View) -> Result<Option<Manifest>, Error> {
        if v.mem.is_empty() || v.tail <= v.manifest.flushed {
            return Ok(None);
        }
        let entries = v.mem.all().into_iter();
        let infos = self.write_runs(entries, usize::MAX).await?;
        let mut m = (*v.manifest).clone();
        m.number += 1;
        m.flushed = v.tail;
        m.flushed_hash = v.tail_hash;
        if m.levels.is_empty() {
            m.levels.push(Vec::new());
        }
        let mut l0 = infos.clone();
        l0.append(&mut m.levels[0]);
        m.levels[0] = l0;
        let bytes: u64 = infos.iter().map(|i| i.size).sum();
        if self.put_manifest(&m).await? {
            let mut s = self.stats.borrow_mut();
            s.flushes += 1;
            s.bytes_flushed += bytes;
            Ok(Some(m))
        } else {
            self.doom(infos.iter().map(|i| i.id.clone()));
            Ok(None)
        }
    }

    /// One compaction step if a level is over its budget. Some(manifest)
    /// once one stored.
    pub async fn compact(&self, cur: &Manifest) -> Result<Option<Manifest>, Error> {
        let o = &self.opts;
        let mut plan: Option<(usize, Vec<RunInfo>, Vec<RunInfo>)> = None; // (out level, upper inputs, lower inputs)
        if cur.levels.first().map_or(0, |l| l.len()) >= o.l0_runs {
            let upper = cur.levels[0].clone();
            let lo = upper.iter().map(|r| r.min_key.clone()).min().unwrap_or_default();
            let hi = upper.iter().map(|r| r.max_key.clone()).max().unwrap_or_default();
            let lower = overlapping(cur.levels.get(1), &lo, &hi);
            plan = Some((1, upper, lower));
        } else {
            let mut budget = o.l1_bytes;
            for li in 1..cur.levels.len() {
                if cur.level_bytes(li) > budget {
                    // The run whose range overlaps least below, as a cheap
                    // stand-in for RocksDB's "min overlapping ratio".
                    let pick = cur.levels[li]
                        .iter()
                        .min_by_key(|r| overlapping(cur.levels.get(li + 1), &r.min_key, &r.max_key).iter().map(|x| x.size).sum::<u64>());
                    if let Some(pick) = pick {
                        let pick = pick.clone();
                        let lower = overlapping(cur.levels.get(li + 1), &pick.min_key, &pick.max_key);
                        plan = Some((li + 1, vec![pick], lower));
                    }
                    break;
                }
                budget = budget.saturating_mul(o.level_ratio);
            }
        }
        let Some((out_level, upper, lower)) = plan else { return Ok(None) };
        let bottom = out_level + 1 >= cur.levels.len() || cur.levels[out_level + 1..].iter().all(|l| l.is_empty());

        // Read every input whole (one GET each), each block checked
        // against the run's meta (a run that does not check out is read
        // again, and never merged), and merge, newest first.
        let inputs: Vec<RunInfo> = upper.iter().chain(lower.iter()).cloned().collect();
        let env = &*self.env;
        let mut metas = Vec::new();
        for r in &inputs {
            metas.push(self.meta(r).await?);
        }
        let metas = &metas;
        let lists = par_map(&inputs, 8, |i| {
            let r = &inputs[i];
            async move {
                let key = self.key(&r.id);
                checked(env, || format!("run {}", r.id), || env.get(&key), |b| run_entries(r, &metas[i], b)).await?.ok_or(Error::Conflict)
            }
        })
        .await?;
        let in_bytes: u64 = inputs.iter().map(|r| r.size).sum();
        let merged = merge_lists(lists).filter(move |(_, _, v)| !(bottom && v.is_none()));
        let outs = self.write_runs(merged, self.opts.run_bytes).await?;

        let mut m = cur.clone();
        m.number += 1;
        while m.levels.len() <= out_level {
            m.levels.push(Vec::new());
        }
        let gone: BTreeSet<&str> = inputs.iter().map(|r| r.id.as_str()).collect();
        for l in m.levels.iter_mut() {
            l.retain(|r| !gone.contains(r.id.as_str()));
        }
        m.levels[out_level].extend(outs.iter().cloned());
        m.levels[out_level].sort_by(|a, b| a.min_key.cmp(&b.min_key));
        if self.put_manifest(&m).await? {
            let mut s = self.stats.borrow_mut();
            s.compactions += 1;
            s.bytes_compacted += in_bytes;
            s.bytes_compacted_out += outs.iter().map(|r| r.size).sum::<u64>();
            drop(s);
            self.doom(inputs.iter().map(|r| r.id.clone()));
            Ok(Some(m))
        } else {
            self.doom(outs.iter().map(|r| r.id.clone()));
            Ok(None)
        }
    }

    fn doom(&self, ids: impl Iterator<Item = String>) {
        let now = self.env.now_ms();
        self.doomed.borrow_mut().extend(ids.map(|i| (now, i)));
    }

    /// Delete runs doomed at least a grace period ago.
    pub async fn reap(&self) {
        let now = self.env.now_ms();
        let ready: Vec<String> = {
            let mut d = self.doomed.borrow_mut();
            let g = self.opts.grace_ms;
            let (r, keep): (Vec<_>, Vec<_>) = d.drain(..).partition(|(t, _)| now.saturating_sub(*t) >= g);
            *d = keep;
            r.into_iter().map(|(_, i)| i).collect()
        };
        for id in ready {
            let _ = self.env.delete(&self.key(&id)).await;
            self.metas.borrow_mut().remove(&id);
        }
    }
}

fn overlapping(level: Option<&Vec<RunInfo>>, lo: &[u8], hi: &[u8]) -> Vec<RunInfo> {
    level.map_or(Vec::new(), |l| l.iter().filter(|r| !(r.max_key.as_slice() < lo || r.min_key.as_slice() > hi)).cloned().collect())
}

/// Merge sorted lists, earlier lists taking precedence on equal keys.
fn merge_lists(lists: Vec<Vec<Entry>>) -> impl Iterator<Item = (Vec<u8>, u64, Val)> {
    let mut iters: Vec<core::iter::Peekable<alloc::vec::IntoIter<Entry>>> = lists.into_iter().map(|l| l.into_iter().peekable()).collect();
    core::iter::from_fn(move || {
        let mut best: Option<(usize, Vec<u8>)> = None;
        for (i, it) in iters.iter_mut().enumerate() {
            if let Some(e) = it.peek() {
                if best.as_ref().is_none_or(|(_, k)| e.key < *k) {
                    best = Some((i, e.key.clone()));
                }
            }
        }
        let (b, _) = best?;
        let e = iters[b].next()?;
        for it in iters.iter_mut() {
            while it.peek().is_some_and(|x| x.key == e.key) {
                it.next();
            }
        }
        Some((e.key, e.seq, e.val))
    })
}

struct MemSource {
    buf: Vec<(Vec<u8>, u64, Val)>,
    pos: usize,
    after: Option<Vec<u8>>,
    done: bool,
}

struct RunCursor {
    run: RunInfo,
    meta: Arc<RunMeta>,
    /// The block the scan started in (the one entry search within).
    first: usize,
    blk: usize,
    pos: usize,
    cur: Option<Arc<Vec<Entry>>>,
    ahead: usize,
}

enum Source {
    Mem(MemSource),
    Run(RunCursor),
}

/// A merging scan over the memtable and every run that overlaps the range.
pub struct Scan<'a, E: Env> {
    tree: &'a Tree<E>,
    view: View,
    lo: Vec<u8>,
    hi: Vec<u8>,
    sources: Vec<Source>,
    heads: Vec<Option<(Vec<u8>, u64, Val)>>,
    started: bool,
    /// From the highest key down (`Tree::scan_rev`): a run's `blk` then
    /// counts down (past 0 it wraps, which is past the end), and `pos`
    /// is how many of the block's entries are still to come.
    rev: bool,
}

impl<'a, E: Env> Scan<'a, E> {
    async fn advance(&mut self, i: usize) -> Result<Option<(Vec<u8>, u64, Val)>, Error> {
        if self.rev {
            return self.advance_rev(i).await;
        }
        let tree = self.tree;
        match &mut self.sources[i] {
            Source::Mem(m) => loop {
                if m.pos < m.buf.len() {
                    m.pos += 1;
                    return Ok(Some(m.buf[m.pos - 1].clone()));
                }
                if m.done {
                    return Ok(None);
                }
                let start = match &m.after {
                    None => Bound::Included(self.lo.as_slice()),
                    Some(a) => Bound::Excluded(a.as_slice()),
                };
                m.buf = self.view.mem.range(start, &self.hi, 256);
                m.pos = 0;
                m.done = m.buf.len() < 256;
                m.after = m.buf.last().map(|e| e.0.clone());
                if m.buf.is_empty() {
                    return Ok(None);
                }
            },
            Source::Run(c) => loop {
                if c.blk >= c.meta.blocks.len() {
                    return Ok(None);
                }
                if c.cur.is_none() {
                    if c.meta.blocks[c.blk].0.as_slice() >= self.hi.as_slice() {
                        return Ok(None);
                    }
                    if !tree.cached(&c.run, c.blk) {
                        // Read ahead: the next few blocks in the range at
                        // once, twice as many each miss, up to 16.
                        let mut want = Vec::new();
                        for b in c.blk..(c.blk + c.ahead).min(c.meta.blocks.len()) {
                            if c.meta.blocks[b].0.as_slice() >= self.hi.as_slice() {
                                break;
                            }
                            want.push(b);
                        }
                        let (run, meta) = (&c.run, &c.meta);
                        let want = &want;
                        par_map(want, tree.opts.fetch_parallel, |i| async move { tree.block(run, meta, want[i]).await.map(|_| ()) }).await?;
                        c.ahead = (c.ahead * 2).min(16);
                    }
                    let blk = tree.block(&c.run, &c.meta, c.blk).await?;
                    c.pos = if c.blk == c.first { blk.partition_point(|e| e.key.as_slice() < self.lo.as_slice()) } else { 0 };
                    c.cur = Some(blk);
                }
                let Some(blk) = c.cur.as_ref() else { continue };
                if c.pos < blk.len() {
                    let e = &blk[c.pos];
                    c.pos += 1;
                    if e.key.as_slice() >= self.hi.as_slice() {
                        c.blk = c.meta.blocks.len();
                        return Ok(None);
                    }
                    return Ok(Some((e.key.clone(), e.seq, e.val.clone())));
                }
                c.cur = None;
                c.blk += 1;
            },
        }
    }

    /// `advance`, of a scan from the highest key down.
    async fn advance_rev(&mut self, i: usize) -> Result<Option<(Vec<u8>, u64, Val)>, Error> {
        let tree = self.tree;
        // May block `b` of a run hold a key at or past `lo`? (Its keys
        // are below the next block's first.)
        let reaches = |meta: &RunMeta, b: usize, lo: &[u8]| meta.blocks.get(b + 1).is_none_or(|next| next.0.as_slice() > lo);
        match &mut self.sources[i] {
            Source::Mem(m) => loop {
                if m.pos < m.buf.len() {
                    m.pos += 1;
                    return Ok(Some(m.buf[m.pos - 1].clone()));
                }
                if m.done {
                    return Ok(None);
                }
                let end = m.after.as_deref().unwrap_or(self.hi.as_slice());
                m.buf = self.view.mem.range_rev(&self.lo, end, 256);
                m.pos = 0;
                m.done = m.buf.len() < 256;
                m.after = m.buf.last().map(|e| e.0.clone());
                if m.buf.is_empty() {
                    return Ok(None);
                }
            },
            Source::Run(c) => loop {
                if c.blk >= c.meta.blocks.len() {
                    return Ok(None);
                }
                if c.cur.is_none() {
                    if !reaches(&c.meta, c.blk, &self.lo) {
                        c.blk = usize::MAX;
                        return Ok(None);
                    }
                    if !tree.cached(&c.run, c.blk) {
                        // Read ahead, as forwards: the few blocks before
                        // this one that are in the range, at once.
                        let mut want = Vec::new();
                        for b in (c.blk.saturating_sub(c.ahead - 1)..=c.blk).rev() {
                            if !reaches(&c.meta, b, &self.lo) {
                                break;
                            }
                            want.push(b);
                        }
                        let (run, meta) = (&c.run, &c.meta);
                        let want = &want;
                        par_map(want, tree.opts.fetch_parallel, |i| async move { tree.block(run, meta, want[i]).await.map(|_| ()) }).await?;
                        c.ahead = (c.ahead * 2).min(16);
                    }
                    let blk = tree.block(&c.run, &c.meta, c.blk).await?;
                    c.pos = if c.blk == c.first { blk.partition_point(|e| e.key.as_slice() < self.hi.as_slice()) } else { blk.len() };
                    c.cur = Some(blk);
                }
                let Some(blk) = c.cur.as_ref() else { continue };
                if c.pos > 0 {
                    c.pos -= 1;
                    let e = &blk[c.pos];
                    if e.key.as_slice() < self.lo.as_slice() {
                        c.blk = usize::MAX;
                        return Ok(None);
                    }
                    return Ok(Some((e.key.clone(), e.seq, e.val.clone())));
                }
                c.cur = None;
                c.blk = c.blk.wrapping_sub(1);
            },
        }
    }

    /// The next (key, seq, value-or-tombstone).
    pub async fn next_entry(&mut self) -> Result<Option<(Vec<u8>, u64, Val)>, Error> {
        if !self.started {
            self.started = true;
            // Each run's first block, all at once: one round trip however
            // many runs the range spans.
            let tree = self.tree;
            let firsts: Vec<(&RunInfo, &Arc<RunMeta>, usize)> = self
                .sources
                .iter()
                .filter_map(|s| match s {
                    Source::Run(c) if c.blk < c.meta.blocks.len() && (self.rev || c.meta.blocks[c.blk].0.as_slice() < self.hi.as_slice()) && !tree.cached(&c.run, c.blk) => Some((&c.run, &c.meta, c.blk)),
                    _ => None,
                })
                .collect();
            let firsts = &firsts;
            par_map(firsts, tree.opts.fetch_parallel, |i| async move {
                let (r, m, b) = firsts[i];
                tree.block(r, m, b).await.map(|_| ())
            })
            .await?;
            for i in 0..self.sources.len() {
                let h = self.advance(i).await?;
                self.heads.push(h);
            }
        }
        // Lowest key (highest, from the top down); on a tie the first
        // source (mem, then level 0 newest first, then deeper levels) wins.
        let mut best: Option<usize> = None;
        for i in 0..self.heads.len() {
            if let Some(h) = &self.heads[i] {
                let better = match best {
                    None => true,
                    Some(b) => self.heads[b].as_ref().is_some_and(|x| if self.rev { h.0 > x.0 } else { h.0 < x.0 }),
                };
                if better {
                    best = Some(i);
                }
            }
        }
        let Some(b) = best else { return Ok(None) };
        let Some(out) = self.heads[b].clone() else { return Ok(None) };
        for i in 0..self.heads.len() {
            if self.heads[i].as_ref().is_some_and(|h| h.0 == out.0) {
                self.heads[i] = self.advance(i).await?;
            }
        }
        Ok(Some(out))
    }
}

/// Every entry of run `r` from its whole body `b`, block by block, each
/// checked against the run's meta; None if any does not check out.
fn run_entries(r: &RunInfo, m: &RunMeta, b: &[u8]) -> Option<Vec<Entry>> {
    if b.len() as u64 != r.size || !r.check_meta(b.get(r.meta_off as usize..(r.meta_off as usize).checked_add(r.meta_len as usize)?)?) {
        return None;
    }
    let mut v = Vec::with_capacity((r.entries as usize).min(1 << 20));
    for (i, (_, off, len)) in m.blocks.iter().enumerate() {
        let blk = b.get(*off as usize..(*off as usize).checked_add(*len as usize)?)?;
        if !m.check_block(i, blk) {
            return None;
        }
        v.extend(decode_entries(blk)?);
    }
    Some(v)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `b` with its magic changed to `magic` and its own sum made again.
    fn as_magic(b: &[u8], magic: &[u8; 8], drop_last: bool) -> Vec<u8> {
        let mut body = b[..b.len() - 32].to_vec();
        body[..8].copy_from_slice(magic);
        if drop_last {
            body.pop();
        }
        let h = sha256(&[&body]);
        body.extend_from_slice(&h);
        body
    }

    #[test]
    fn manifests_old_and_new_read_and_no_other() {
        // The smallest: no runs.
        let empty = Manifest { number: 3, flushed: 9, flushed_hash: [7; 32], levels: vec![] };
        let b = empty.encode();
        assert_eq!(Manifest::decode(&b), Some(empty.clone()));
        assert_eq!(Manifest::decode(&as_magic(&b, MAGIC_V1, false)), Some(empty.clone()), "a DOCSTM1 manifest");
        assert_eq!(Manifest::decode(&as_magic(&b, b"DOCSTM3\n", false)), None, "another magic, its sum right");
        // One run without a meta sum: DOCSTM1 is the same less the sum's
        // (empty) bytes, the last of the body.
        let r = RunInfo {
            id: "n-1".into(),
            size: 100,
            meta_off: 60,
            meta_len: 40,
            min_key: b"a".to_vec(),
            max_key: b"b".to_vec(),
            entries: 2,
            max_seq: 9,
            meta_sum: None,
        };
        let one = Manifest { levels: vec![vec![r.clone()]], ..empty.clone() };
        let b = one.encode();
        assert_eq!(Manifest::decode(&b), Some(one.clone()));
        assert_eq!(Manifest::decode(&as_magic(&b, MAGIC_V1, true)), Some(one.clone()));
        let summed = Manifest { levels: vec![vec![RunInfo { meta_sum: Some([5; 32]), ..r }]], ..empty };
        assert_eq!(Manifest::decode(&summed.encode()), Some(summed));
        // At most 64 levels.
        let deep = |n| Manifest { levels: vec![vec![]; n], ..Manifest::default() };
        assert_eq!(Manifest::decode(&deep(64).encode()), Some(deep(64)));
        assert_eq!(Manifest::decode(&deep(65).encode()), None);
    }

    #[test]
    fn compaction_reads_only_a_whole_run() {
        let mut b = RunBuilder::new(256, 10);
        for i in 0..100u32 {
            b.add(format!("k{i:04}").as_bytes(), i as u64, &Some(Arc::new(vec![7; 20])));
        }
        let (body, info, meta) = b.finish("r".into());
        assert_eq!(run_entries(&info, &meta, &body).map(|v| v.len()), Some(100));
        // Every block and the meta check out, but the run is not the size
        // its manifest says.
        let mut longer = body.clone();
        longer.push(0);
        assert!(run_entries(&info, &meta, &longer).is_none());
        let mut flipped = body.clone();
        flipped[info.meta_off as usize] ^= 1;
        assert!(run_entries(&info, &meta, &flipped).is_none());
    }
}
