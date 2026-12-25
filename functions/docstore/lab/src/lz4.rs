//! LZ4's block format (lz4.github.io/lz4/lz4_Block_format.html), the
//! compressing half only: what Parquet calls LZ4_RAW (`parquet`). Greedy,
//! one candidate a position from a table of 4,096: fast, and about what
//! LZ4's own fastest level gets. No reader here: `tests/lz4.rs` has one,
//! and pyarrow and DuckDB read the files (`tests/parquet_check.py`).

use crate::prelude::*;

/// A match is 4 bytes at least.
const MIN_MATCH: usize = 4;
/// The last 5 bytes are literals, and the last match begins 12 bytes
/// before the end or earlier (the format's rules, for its fast readers).
const LAST_LITERALS: usize = 5;
const MF_LIMIT: usize = 12;
const HASH_BITS: u32 = 12;

/// `src` as one LZ4 block.
pub fn compress(src: &[u8]) -> Vec<u8> {
    let n = src.len();
    let mut out = Vec::with_capacity(n / 2 + 16);
    // Where each hash of 4 bytes was last seen, plus one (0: not yet).
    let mut seen = vec![0u32; 1 << HASH_BITS];
    let four = |i: usize| u32::from_le_bytes([src[i], src[i + 1], src[i + 2], src[i + 3]]);
    let hash = |v: u32| (v.wrapping_mul(2_654_435_761) >> (32 - HASH_BITS)) as usize;
    let (mut anchor, mut i) = (0, 0);
    if n > MF_LIMIT {
        while i < n - MF_LIMIT {
            let v = four(i);
            let h = hash(v);
            let cand = seen[h] as usize;
            seen[h] = i as u32 + 1;
            if cand > 0 && i - (cand - 1) <= 0xFFFF && four(cand - 1) == v {
                let c = cand - 1;
                let mut m = MIN_MATCH;
                while i + m < n - LAST_LITERALS && src[c + m] == src[i + m] {
                    m += 1;
                }
                sequence(&mut out, &src[anchor..i], Some((i - c, m)));
                i += m;
                anchor = i;
                // The position just before, so a run goes on matching.
                if i < n - MF_LIMIT {
                    seen[hash(four(i - 2))] = (i - 2) as u32 + 1;
                }
                continue;
            }
            i += 1;
        }
    }
    sequence(&mut out, &src[anchor..], None);
    out
}

/// A sequence: its token, its literals, then the match (its offset back
/// and its length), which the last has none of.
fn sequence(out: &mut Vec<u8>, lit: &[u8], m: Option<(usize, usize)>) {
    let ml = m.map_or(0, |(_, len)| len - MIN_MATCH);
    out.push(((lit.len().min(15) as u8) << 4) | ml.min(15) as u8);
    more(out, lit.len());
    out.extend_from_slice(lit);
    if let Some((off, _)) = m {
        out.extend_from_slice(&(off as u16).to_le_bytes());
        more(out, ml);
    }
}

/// A length's bytes after its token's 15: 255s, then the rest.
fn more(out: &mut Vec<u8>, n: usize) {
    if n >= 15 {
        let mut r = n - 15;
        while r >= 255 {
            out.push(255);
            r -= 255;
        }
        out.push(r as u8);
    }
}
