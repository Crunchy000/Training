//! Sorted runs: immutable objects of sorted (key, seq, value | tombstone)
//! entries in blocks, with a block index and a Bloom filter at the end. The
//! manifest names each run's meta range, so opening a run is one ranged GET
//! and reading a key is at most one more (one block), unless the block is
//! cached.
//!
//! Checked end to end: the manifest (itself hashed) holds the SHA-256 of
//! each run's meta, and the meta the SHA-256 of each block, so bytes the
//! store damaged, at rest or on the way, or a range it cut short, are
//! refused, never taken for entries (`RunMeta::check_block`,
//! `RunInfo::check_meta`). A run written before the sums has none, and is
//! checked only for its lengths; its next compaction writes it with them.

use alloc::collections::BTreeMap;
use alloc::sync::Arc;
use core::cell::RefCell;

use crate::prelude::*;

pub use crate::mem::Val;

#[derive(Debug, Clone)]
pub struct Entry {
    pub key: Vec<u8>,
    pub seq: u64,
    pub val: Val,
}

pub fn put_varint(out: &mut Vec<u8>, mut v: u64) {
    while v >= 0x80 {
        out.push((v as u8) | 0x80);
        v >>= 7;
    }
    out.push(v as u8);
}

pub fn get_varint(b: &[u8], p: &mut usize) -> Option<u64> {
    let mut v = 0u64;
    let mut s = 0;
    loop {
        let c = *b.get(*p)?;
        *p += 1;
        v |= ((c & 0x7F) as u64) << s;
        if c < 0x80 {
            return Some(v);
        }
        s += 7;
        if s > 63 {
            return None;
        }
    }
}

pub fn get_bytes<'a>(b: &'a [u8], p: &mut usize) -> Option<&'a [u8]> {
    let n = get_varint(b, p)? as usize;
    let s = b.get(*p..p.checked_add(n)?)?;
    *p += n;
    Some(s)
}

pub fn put_bytes(out: &mut Vec<u8>, s: &[u8]) {
    put_varint(out, s.len() as u64);
    out.extend_from_slice(s);
}

fn get_u64(b: &[u8], p: &mut usize) -> Option<u64> {
    let s = b.get(*p..p.checked_add(8)?)?;
    *p += 8;
    let mut w = [0u8; 8];
    w.copy_from_slice(s);
    Some(u64::from_le_bytes(w))
}

pub fn encode_entry(out: &mut Vec<u8>, key: &[u8], seq: u64, val: &Val) {
    put_bytes(out, key);
    out.extend_from_slice(&seq.to_le_bytes());
    match val {
        Some(v) => {
            out.push(0);
            put_bytes(out, v);
        }
        None => out.push(1),
    }
}

pub fn decode_entries(b: &[u8]) -> Option<Vec<Entry>> {
    let mut p = 0;
    let mut out = Vec::new();
    while p < b.len() {
        let key = get_bytes(b, &mut p)?.to_vec();
        let seq = get_u64(b, &mut p)?;
        let kind = *b.get(p)?;
        p += 1;
        let val = if kind == 0 { Some(Arc::new(get_bytes(b, &mut p)?.to_vec())) } else { None };
        out.push(Entry { key, seq, val });
    }
    Some(out)
}

fn hash64(key: &[u8], seed: u64) -> u64 {
    let mut h = seed ^ 0x9E37_79B9_7F4A_7C15 ^ (key.len() as u64).wrapping_mul(0xFF51_AFD7_ED55_8CCD);
    for c in key.chunks(8) {
        let mut w = [0u8; 8];
        w[..c.len()].copy_from_slice(c);
        h ^= u64::from_le_bytes(w);
        h = h.wrapping_mul(0xC4CE_B9FE_1A85_EC53);
        h ^= h >> 29;
    }
    h ^= h >> 33;
    h = h.wrapping_mul(0xFF51_AFD7_ED55_8CCD);
    h ^ (h >> 33)
}

#[derive(Debug, Clone)]
pub struct Bloom {
    bits: Vec<u8>,
    k: u32,
}

impl Bloom {
    pub fn build(keys: &[&[u8]], bits_per_key: usize) -> Bloom {
        let nbits = (keys.len() * bits_per_key).max(64);
        let mut bits = vec![0u8; nbits.div_ceil(8)];
        let k = ((bits_per_key * 69 + 50) / 100).clamp(1, 30) as u32;
        let n = (bits.len() * 8) as u64;
        for key in keys {
            let (h1, h2) = (hash64(key, 1), hash64(key, 2) | 1);
            for i in 0..k as u64 {
                let b = h1.wrapping_add(i.wrapping_mul(h2)) % n;
                bits[(b / 8) as usize] |= 1 << (b % 8);
            }
        }
        Bloom { bits, k }
    }
    pub fn may_contain(&self, key: &[u8]) -> bool {
        let n = (self.bits.len() * 8) as u64;
        if n == 0 {
            return true;
        }
        let (h1, h2) = (hash64(key, 1), hash64(key, 2) | 1);
        (0..self.k as u64).all(|i| {
            let b = h1.wrapping_add(i.wrapping_mul(h2)) % n;
            self.bits[(b / 8) as usize] & (1 << (b % 8)) != 0
        })
    }
    pub fn bytes(&self) -> usize {
        self.bits.len()
    }
}

/// What the manifest says about a run.
#[derive(Debug, Clone, PartialEq)]
pub struct RunInfo {
    pub id: String,
    pub size: u64,
    pub meta_off: u64,
    pub meta_len: u64,
    pub min_key: Vec<u8>,
    pub max_key: Vec<u8>,
    pub entries: u64,
    pub max_seq: u64,
    /// SHA-256 of the meta (`meta_off`, `meta_len`), if the run has one.
    pub meta_sum: Option<[u8; 32]>,
}

impl RunInfo {
    /// Whether `b` is the run's meta as written: its length, and its sum
    /// where the run has one.
    pub fn check_meta(&self, b: &[u8]) -> bool {
        b.len() as u64 == self.meta_len && self.meta_sum.is_none_or(|s| crate::sha256(&[b]) == s)
    }
}

/// A run's block index and filter, held in memory while the run is live.
#[derive(Debug)]
pub struct RunMeta {
    pub blocks: Vec<(Vec<u8>, u64, u32)>, // first key, offset, length
    pub bloom: Bloom,
    /// The bytes of each tenant's entries in the run (keys and values,
    /// tombstones' keys), by tenant, sorted. A run written before these
    /// were kept has none.
    pub tenants: Vec<(Vec<u8>, u64)>,
    /// SHA-256 of each block, in order; none in a run written before the
    /// sums were kept.
    pub sums: Vec<[u8; 32]>,
}

impl RunMeta {
    pub fn decode(b: &[u8]) -> Option<RunMeta> {
        let mut p = 0;
        let n = get_varint(b, &mut p)? as usize;
        let mut blocks = Vec::with_capacity(n.min(b.len()));
        for _ in 0..n {
            let k = get_bytes(b, &mut p)?.to_vec();
            let off = get_varint(b, &mut p)?;
            let len = get_varint(b, &mut p)? as u32;
            blocks.push((k, off, len));
        }
        let k = get_varint(b, &mut p)?.min(30) as u32;
        let bits = get_bytes(b, &mut p)?.to_vec();
        let mut tenants = Vec::new();
        if p < b.len() {
            let n = get_varint(b, &mut p)? as usize;
            for _ in 0..n.min(b.len()) {
                let t = get_bytes(b, &mut p)?.to_vec();
                let bytes = get_varint(b, &mut p)?;
                tenants.push((t, bytes));
            }
            if !tenants.windows(2).all(|w| w[0].0 < w[1].0) {
                return None;
            }
        }
        let mut sums = Vec::new();
        if p < b.len() {
            if get_varint(b, &mut p)? != n as u64 {
                return None;
            }
            for _ in 0..n {
                let mut s = [0u8; 32];
                s.copy_from_slice(b.get(p..p.checked_add(32)?)?);
                p += 32;
                sums.push(s);
            }
        }
        if p != b.len() {
            return None;
        }
        Some(RunMeta { blocks, bloom: Bloom { bits, k }, tenants, sums })
    }
    /// Whether `raw` is block `i` as written: its length, and its sum where
    /// the run has them.
    pub fn check_block(&self, i: usize, raw: &[u8]) -> bool {
        let Some(&(_, _, len)) = self.blocks.get(i) else { return false };
        raw.len() == len as usize && (self.sums.is_empty() || self.sums.get(i).is_some_and(|s| crate::sha256(&[raw]) == *s))
    }
    /// The bytes of `tenant`'s entries in the run.
    pub fn tenant_bytes(&self, tenant: &[u8]) -> u64 {
        self.tenants.binary_search_by(|(t, _)| t.as_slice().cmp(tenant)).map_or(0, |i| self.tenants[i].1)
    }
    /// The block that would hold `key`, if any.
    pub fn block_for(&self, key: &[u8]) -> Option<usize> {
        let i = self.blocks.partition_point(|(f, _, _)| f.as_slice() <= key);
        if i == 0 {
            None
        } else {
            Some(i - 1)
        }
    }
    pub fn mem_bytes(&self) -> usize {
        self.bloom.bytes() + self.blocks.iter().map(|b| b.0.len() + 24).sum::<usize>() + self.tenants.iter().map(|t| t.0.len() + 32).sum::<usize>() + self.sums.len() * 32
    }
}

/// Builds one run from entries given in key order.
pub struct RunBuilder {
    pub block_size: usize,
    pub bloom_bits: usize,
    data: Vec<u8>,
    cur: Vec<u8>,
    cur_first: Option<Vec<u8>>,
    blocks: Vec<(Vec<u8>, u64, u32)>,
    sums: Vec<[u8; 32]>,
    keys: Vec<Vec<u8>>,
    min_key: Option<Vec<u8>>,
    max_key: Vec<u8>,
    max_seq: u64,
    tenants: Vec<(Vec<u8>, u64)>,
}

impl RunBuilder {
    pub fn new(block_size: usize, bloom_bits: usize) -> RunBuilder {
        RunBuilder {
            block_size,
            bloom_bits,
            data: Vec::new(),
            cur: Vec::new(),
            cur_first: None,
            blocks: Vec::new(),
            sums: Vec::new(),
            keys: Vec::new(),
            min_key: None,
            max_key: Vec::new(),
            max_seq: 0,
            tenants: Vec::new(),
        }
    }
    pub fn add(&mut self, key: &[u8], seq: u64, val: &Val) {
        debug_assert!(self.min_key.is_none() || key > self.max_key.as_slice());
        if self.cur_first.is_none() {
            self.cur_first = Some(key.to_vec());
        }
        if self.min_key.is_none() {
            self.min_key = Some(key.to_vec());
        }
        self.max_key = key.to_vec();
        self.max_seq = self.max_seq.max(seq);
        // Keys come in order, so a tenant's are side by side.
        let t = crate::keys::tenant_of(key);
        let b = crate::keys::stored_bytes(key, val.as_deref().map(|v| v.as_slice()));
        match self.tenants.last_mut() {
            Some((last, n)) if last.as_slice() == t => *n += b,
            _ => self.tenants.push((t.to_vec(), b)),
        }
        self.keys.push(key.to_vec());
        encode_entry(&mut self.cur, key, seq, val);
        if self.cur.len() >= self.block_size {
            self.finish_block();
        }
    }
    fn finish_block(&mut self) {
        if let Some(first) = self.cur_first.take() {
            self.blocks.push((first, self.data.len() as u64, self.cur.len() as u32));
            self.sums.push(crate::sha256(&[&self.cur]));
            self.data.append(&mut self.cur);
        }
    }
    /// Bytes so far, for splitting outputs at a target size.
    pub fn len(&self) -> usize {
        self.data.len() + self.cur.len()
    }
    pub fn is_empty(&self) -> bool {
        self.keys.is_empty()
    }
    pub fn finish(mut self, id: String) -> (Vec<u8>, RunInfo, RunMeta) {
        self.finish_block();
        let refs: Vec<&[u8]> = self.keys.iter().map(|k| k.as_slice()).collect();
        let bloom = Bloom::build(&refs, self.bloom_bits);
        let mut meta = Vec::new();
        put_varint(&mut meta, self.blocks.len() as u64);
        for (k, off, len) in &self.blocks {
            put_bytes(&mut meta, k);
            put_varint(&mut meta, *off);
            put_varint(&mut meta, *len as u64);
        }
        put_varint(&mut meta, bloom.k as u64);
        put_bytes(&mut meta, &bloom.bits);
        put_varint(&mut meta, self.tenants.len() as u64);
        for (t, n) in &self.tenants {
            put_bytes(&mut meta, t);
            put_varint(&mut meta, *n);
        }
        put_varint(&mut meta, self.sums.len() as u64);
        for s in &self.sums {
            meta.extend_from_slice(s);
        }
        let meta_sum = Some(crate::sha256(&[&meta]));
        let meta_off = self.data.len() as u64;
        let meta_len = meta.len() as u64;
        let mut body = self.data;
        body.extend_from_slice(&meta);
        let info = RunInfo {
            id,
            size: body.len() as u64,
            meta_off,
            meta_len,
            min_key: self.min_key.unwrap_or_default(),
            max_key: self.max_key,
            entries: self.keys.len() as u64,
            max_seq: self.max_seq,
            meta_sum,
        };
        (body, info, RunMeta { blocks: self.blocks, bloom, tenants: self.tenants, sums: self.sums })
    }
}

/// A byte-budgeted LRU of decoded blocks, shared by every run.
pub struct BlockCache {
    inner: RefCell<CacheInner>,
}

struct CacheInner {
    budget: usize,
    used: usize,
    tick: u64,
    map: BTreeMap<(Arc<str>, u32), (Arc<Vec<Entry>>, u64, usize)>,
    order: BTreeMap<u64, (Arc<str>, u32)>,
    pub hits: u64,
    pub misses: u64,
}

impl BlockCache {
    pub fn new(budget: usize) -> BlockCache {
        BlockCache {
            inner: RefCell::new(CacheInner {
                budget,
                used: 0,
                tick: 0,
                map: BTreeMap::new(),
                order: BTreeMap::new(),
                hits: 0,
                misses: 0,
            }),
        }
    }
    pub fn get(&self, run: &Arc<str>, blk: u32) -> Option<Arc<Vec<Entry>>> {
        let mut c = self.inner.borrow_mut();
        c.tick += 1;
        let t = c.tick;
        let k = (run.clone(), blk);
        if let Some((v, old, _)) = c.map.get_mut(&k) {
            let v = v.clone();
            let o = core::mem::replace(old, t);
            c.order.remove(&o);
            c.order.insert(t, k);
            c.hits += 1;
            Some(v)
        } else {
            c.misses += 1;
            None
        }
    }
    pub fn insert(&self, run: &Arc<str>, blk: u32, v: Arc<Vec<Entry>>, bytes: usize) {
        let mut c = self.inner.borrow_mut();
        if bytes > c.budget {
            return;
        }
        c.tick += 1;
        let t = c.tick;
        let k = (run.clone(), blk);
        if let Some((_, old, b)) = c.map.remove(&k) {
            c.order.remove(&old);
            c.used -= b;
        }
        c.map.insert(k.clone(), (v, t, bytes));
        c.order.insert(t, k);
        c.used += bytes;
        while c.used > c.budget {
            let Some((_, k)) = c.order.pop_first() else { break };
            if let Some((_, _, b)) = c.map.remove(&k) {
                c.used -= b;
            }
        }
    }
    pub fn used(&self) -> usize {
        self.inner.borrow().used
    }
    pub fn clear(&self) {
        let mut c = self.inner.borrow_mut();
        c.map.clear();
        c.order.clear();
        c.used = 0;
    }
    pub fn hit_miss(&self) -> (u64, u64) {
        let c = self.inner.borrow();
        (c.hits, c.misses)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn run_round_trip_and_bloom() {
        let mut b = RunBuilder::new(512, 10);
        let n = 5000u32;
        for i in 0..n {
            let k = format!("key{:08}", i * 2);
            let v = if i % 7 == 0 { None } else { Some(Arc::new(vec![i as u8; 20])) };
            b.add(k.as_bytes(), i as u64, &v);
        }
        let (body, info, meta) = b.finish("r".into());
        assert_eq!(info.entries, n as u64);
        let m2 = RunMeta::decode(&body[info.meta_off as usize..(info.meta_off + info.meta_len) as usize]).unwrap();
        assert_eq!(m2.blocks.len(), meta.blocks.len());
        let mut all = Vec::new();
        for (_, off, len) in &m2.blocks {
            all.extend(decode_entries(&body[*off as usize..*off as usize + *len as usize]).unwrap());
        }
        assert_eq!(all.len(), n as usize);
        for (i, e) in all.iter().enumerate() {
            assert_eq!(e.key, format!("key{:08}", i * 2).as_bytes());
            assert_eq!(e.val.is_none(), i % 7 == 0);
            assert!(m2.bloom.may_contain(&e.key));
            // The block index finds it.
            let bi = m2.block_for(&e.key).unwrap();
            let (_, off, len) = &m2.blocks[bi];
            let blk = decode_entries(&body[*off as usize..*off as usize + *len as usize]).unwrap();
            assert!(blk.iter().any(|x| x.key == e.key));
        }
        let fp = (0..n).filter(|i| m2.bloom.may_contain(format!("key{:08}", i * 2 + 1).as_bytes())).count();
        assert!(fp < (n as usize) / 50, "false positives {fp}");
    }

    #[test]
    fn a_meta_without_tenants_or_sums_reads() {
        // No blocks, k = 3, no filter bits: the format before tenants' bytes.
        let m = RunMeta::decode(&[0, 3, 0]).expect("an old meta");
        assert!(m.blocks.is_empty() && m.tenants.is_empty() && m.sums.is_empty());
        assert_eq!(m.bloom.k, 3);
        // With tenants' bytes but no sums: the format before sums.
        let m = RunMeta::decode(&[0, 3, 0, 1, 1, b'a', 5]).expect("a meta before sums");
        assert_eq!(m.tenants, vec![(b"a".to_vec(), 5)]);
        assert!(m.sums.is_empty());
        // A tenant twice is refused.
        assert!(RunMeta::decode(&[0, 3, 0, 2, 1, b'a', 5, 1, b'a', 6]).is_none());
    }

    #[test]
    fn blocks_and_meta_checked() {
        let mut b = RunBuilder::new(256, 10);
        for i in 0..400u32 {
            b.add(format!("k{i:06}").as_bytes(), i as u64, &Some(Arc::new(vec![7; 30])));
        }
        let (body, info, meta) = b.finish("r".into());
        let mb = &body[info.meta_off as usize..(info.meta_off + info.meta_len) as usize];
        assert!(info.check_meta(mb));
        let m = RunMeta::decode(mb).unwrap();
        assert_eq!(m.sums.len(), m.blocks.len());
        assert_eq!(m.sums, meta.sums);
        for (i, (_, off, len)) in m.blocks.iter().enumerate() {
            let blk = &body[*off as usize..(*off + *len as u64) as usize];
            assert!(m.check_block(i, blk));
            // Cut short, a byte longer, a bit flipped anywhere: refused.
            assert!(!m.check_block(i, &blk[..blk.len() - 1]));
            assert!(!m.check_block(i, &[blk, &[0]].concat()));
            for at in [0, blk.len() / 2, blk.len() - 1] {
                let mut bad = blk.to_vec();
                bad[at] ^= 4;
                assert!(!m.check_block(i, &bad));
            }
            assert!(!m.check_block(i + 1000, blk));
        }
        // The meta: any bit of it, or its length.
        for at in 0..mb.len() {
            let mut bad = mb.to_vec();
            bad[at] ^= 1 << (at % 8);
            assert!(!info.check_meta(&bad), "meta damaged at {at} passed");
        }
        assert!(!info.check_meta(&mb[..mb.len() - 1]));
        // A meta with more bytes after its sums, or sums for fewer blocks, is not one.
        assert!(RunMeta::decode(&[mb, &[0]].concat()).is_none());
        // A run from before the sums: no meta sum, no block sums; its blocks
        // are checked for their lengths alone.
        let old = RunMeta { blocks: m.blocks.clone(), bloom: m.bloom.clone(), tenants: m.tenants.clone(), sums: Vec::new() };
        let (_, off, len) = old.blocks[0];
        let blk = &body[off as usize..(off + len as u64) as usize];
        assert!(old.check_block(0, blk));
        assert!(!old.check_block(0, &blk[..blk.len() - 1]));
        let info_old = RunInfo { meta_sum: None, ..info.clone() };
        assert!(info_old.check_meta(mb) && !info_old.check_meta(&mb[1..]));
    }
}
