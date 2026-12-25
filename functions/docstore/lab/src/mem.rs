//! The memtable: the writes of every record since the last flush, as a
//! persistent map (a snapshot is a copy of a few pointers).
//!
//! Layers of sorted maps, newest last, each shared by the snapshots that
//! hold it and never changed once made. A record's writes become a new
//! layer; a layer at least half the size of the one below it merges into
//! it (a new map), so there are about log2(n) layers and each write is
//! copied about log2(n) times.

use alloc::collections::BTreeMap;
use alloc::sync::Arc;
use core::ops::Bound;

use crate::prelude::*;

/// A value, or a tombstone.
pub type Val = Option<Arc<Vec<u8>>>;
type Layer = BTreeMap<Vec<u8>, (u64, Val)>;

#[derive(Clone, Default)]
pub struct Mem {
    layers: Vec<Arc<Layer>>,
}

impl Mem {
    pub fn is_empty(&self) -> bool {
        self.layers.iter().all(|l| l.is_empty())
    }

    pub fn layers(&self) -> usize {
        self.layers.len()
    }

    /// The latest (seq, value) of `key`.
    pub fn get(&self, key: &[u8]) -> Option<(u64, Val)> {
        self.layers.iter().rev().find_map(|l| l.get(key).cloned())
    }

    /// Add one record's writes (each at `seq`).
    pub fn insert_all(&mut self, seq: u64, writes: &BTreeMap<Vec<u8>, Val>) {
        if writes.is_empty() {
            return;
        }
        let layer: Layer = writes.iter().map(|(k, v)| (k.clone(), (seq, v.clone()))).collect();
        self.layers.push(Arc::new(layer));
        while self.layers.len() >= 2 {
            let n = self.layers.len();
            if self.layers[n - 1].len() * 2 < self.layers[n - 2].len() {
                break;
            }
            let (Some(top), Some(below)) = (self.layers.pop(), self.layers.pop()) else { break };
            let mut merged: Layer = (*below).clone();
            for (k, v) in top.iter() {
                merged.insert(k.clone(), v.clone());
            }
            self.layers.push(Arc::new(merged));
        }
    }

    /// Up to `max` entries with `lo` (inclusive or not) <= key < `hi`, in
    /// key order, the latest version of each.
    pub fn range(&self, lo: Bound<&[u8]>, hi: &[u8], max: usize) -> Vec<(Vec<u8>, u64, Val)> {
        // An empty range (a map's `range` would panic at lo > hi).
        match lo {
            Bound::Included(l) if l > hi => return Vec::new(),
            Bound::Excluded(l) if l >= hi => return Vec::new(),
            _ => {}
        }
        let mut iters: Vec<_> = self
            .layers
            .iter()
            .map(|l| l.range::<[u8], _>((lo, Bound::Excluded(hi))).peekable())
            .collect();
        let mut out = Vec::new();
        while out.len() < max {
            // The lowest key; of equal keys the newest layer's (last).
            let mut best: Option<(usize, &Vec<u8>)> = None;
            for (i, it) in iters.iter_mut().enumerate() {
                if let Some((k, _)) = it.peek() {
                    if best.is_none_or(|(_, b)| *k <= b) {
                        best = Some((i, k));
                    }
                }
            }
            let Some((bi, key)) = best else { break };
            let key = key.clone();
            let mut val = None;
            for (i, it) in iters.iter_mut().enumerate() {
                if it.peek().is_some_and(|(k, _)| **k == key) {
                    let (_, v) = it.next().unwrap_or_else(|| unreachable!());
                    if i == bi {
                        val = Some(v.clone());
                    }
                }
            }
            if let Some((s, v)) = val {
                out.push((key, s, v));
            }
        }
        out
    }

    /// `range` from the highest key down: up to `max` entries with `lo`
    /// <= key < `hi`, the latest version of each.
    pub fn range_rev(&self, lo: &[u8], hi: &[u8], max: usize) -> Vec<(Vec<u8>, u64, Val)> {
        if lo >= hi {
            return Vec::new();
        }
        let mut iters: Vec<_> = self
            .layers
            .iter()
            .map(|l| l.range::<[u8], _>((Bound::Included(lo), Bound::Excluded(hi))).rev().peekable())
            .collect();
        let mut out = Vec::new();
        while out.len() < max {
            // The highest key; of equal keys the newest layer's (last).
            let mut best: Option<(usize, &Vec<u8>)> = None;
            for (i, it) in iters.iter_mut().enumerate() {
                if let Some((k, _)) = it.peek() {
                    if best.is_none_or(|(_, b)| *k >= b) {
                        best = Some((i, k));
                    }
                }
            }
            let Some((bi, key)) = best else { break };
            let key = key.clone();
            let mut val = None;
            for (i, it) in iters.iter_mut().enumerate() {
                if it.peek().is_some_and(|(k, _)| **k == key) {
                    let (_, v) = it.next().unwrap_or_else(|| unreachable!());
                    if i == bi {
                        val = Some(v.clone());
                    }
                }
            }
            if let Some((s, v)) = val {
                out.push((key, s, v));
            }
        }
        out
    }

    /// Every entry, in key order (a flush).
    pub fn all(&self) -> Vec<(Vec<u8>, u64, Val)> {
        self.range(Bound::Unbounded, &[0xFF; 1024], usize::MAX)
    }

    /// Keep only what was written after record `seq` (the runs hold the
    /// rest now); the bytes it then holds.
    pub fn drop_through(&mut self, seq: u64) -> usize {
        let mut keep: Layer = BTreeMap::new();
        let mut bytes = 0;
        for (k, s, v) in self.all() {
            if s > seq {
                bytes += k.len() + v.as_ref().map_or(0, |x| x.len()) + 48;
                keep.insert(k, (s, v));
            }
        }
        self.layers = if keep.is_empty() { Vec::new() } else { vec![Arc::new(keep)] };
        bytes
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layers_act_as_one_map() {
        let mut m = Mem::default();
        let mut model: BTreeMap<Vec<u8>, (u64, Val)> = BTreeMap::new();
        let mut snaps: Vec<(Mem, BTreeMap<Vec<u8>, (u64, Val)>)> = Vec::new();
        let mut x: u64 = 12345;
        for seq in 1..2000u64 {
            let mut w = BTreeMap::new();
            for _ in 0..(seq % 7 + 1) {
                x = x.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                let k = format!("k{:03}", (x >> 33) % 500).into_bytes();
                let v = if (x >> 20) % 5 == 0 { None } else { Some(Arc::new(seq.to_le_bytes().to_vec())) };
                w.insert(k, v);
            }
            m.insert_all(seq, &w);
            for (k, v) in w {
                model.insert(k, (seq, v));
            }
            if seq % 300 == 0 {
                snaps.push((m.clone(), model.clone()));
            }
        }
        assert!(m.layers() < 16, "{} layers", m.layers());
        // Each layer less than half the one below it (so about log2(n)).
        for w in m.layers.windows(2) {
            assert!(w[1].len() * 2 < w[0].len(), "{} over {}", w[1].len(), w[0].len());
        }
        for (mm, md) in snaps.iter().chain(core::iter::once(&(m.clone(), model.clone()))) {
            let all = mm.all();
            assert_eq!(all.len(), md.len());
            for ((k, s, v), (mk, (ms, mv))) in all.iter().zip(md.iter()) {
                assert_eq!((k, s, v), (mk, ms, mv));
            }
            let r = mm.range(Bound::Excluded(b"k100".as_slice()), b"k200", 30);
            let want: Vec<_> = md.range::<[u8], _>((Bound::Excluded(b"k100".as_slice()), Bound::Excluded(b"k200".as_slice()))).take(30).collect();
            assert_eq!(r.len(), want.len());
            for ((k, s, _), (wk, (ws, _))) in r.iter().zip(want) {
                assert_eq!((k, s), (wk, ws));
            }
            for (k, e) in md.iter() {
                assert_eq!(mm.get(k).as_ref(), Some(e));
            }
        }
        let n = m.drop_through(1500);
        assert!(n > 0);
        assert!(m.all().iter().all(|(_, s, _)| *s > 1500));
        assert_eq!(m.all().len(), model.values().filter(|(s, _)| *s > 1500).count());
    }

    #[test]
    fn a_layer_half_the_one_below_merges() {
        let w = |ks: &[&str]| ks.iter().map(|k| (k.as_bytes().to_vec(), None)).collect::<BTreeMap<_, Val>>();
        let mut m = Mem::default();
        assert!(m.is_empty());
        assert_eq!(m.layers(), 0);
        m.insert_all(1, &w(&[]));
        assert!(m.is_empty());
        m.insert_all(1, &w(&["a", "b", "c"]));
        assert!(!m.is_empty());
        assert_eq!(m.layers(), 1);
        m.insert_all(2, &w(&["d"]));
        assert_eq!(m.layers(), 2, "1 is less than half of 3");
        m.insert_all(3, &w(&["e"]));
        assert_eq!(m.layers(), 1, "1 over 1 merges, then 2 over 3");
        let mut m = Mem::default();
        m.insert_all(1, &w(&["a", "b"]));
        m.insert_all(2, &w(&["c"]));
        assert_eq!(m.layers(), 1, "1 is half of 2");
    }
}
