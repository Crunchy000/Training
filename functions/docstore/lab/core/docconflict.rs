//! The document store's conflict check (`guest/linux/docstore`, `log.rs`,
//! `DOCSTORE.md`): at commit, a transaction is refused if a record put
//! after its snapshot wrote any key it read, or any key in a range its
//! scans covered. A check that missed one would let a commit go in on a
//! stale read: a lost update, money made or lost, two increments that
//! became one. A check that found one where there is none only makes a
//! commit run again.
//!
//! Proven: `hit(keys, ranges, written)`, for `written` strictly sorted in
//! the store's byte order (`lex_lt`, Rust's order on `[u8]`), answers
//! exactly whether some written key is one of `keys` or lies in some
//! `[lo, hi)` of `ranges` (`hits`): it misses no conflict and invents
//! none. It looks each read key and each range's start up by binary
//! search (`first_not_below`), so a key or range costs `log n`
//! comparisons, as the unverified check it replaces did. `is_sorted`
//! answers exactly whether a list is strictly sorted, and the order is a
//! strict total one (`lemma_lex_irreflexive`, `lemma_lex_transitive`,
//! `lemma_lex_total`), which is what the search's answer rests on. Also:
//! no index is out of bounds, no arithmetic overflows, every loop ends.
//!
//! Trusted (as for `dockeys`): that Rust's order on `[u8]` is `lex_lt`,
//! so that the store's `sort` and `dedup` of a record's keys give a list
//! `sorted` holds of (`docstore::log::Sorted`, the only way to a list
//! `hit` is given).

#![allow(unused_imports)]

use alloc::vec::Vec;
use vstd::prelude::*;

verus! {


/// No key sorts before itself.
pub proof fn lemma_lex_irreflexive(a: Seq<u8>)
    ensures
        !crate::dockeys::lex_lt(a, a),
    decreases a.len(),
{
    if a.len() > 0 {
        lemma_lex_irreflexive(a.drop_first());
    }
}

/// The order is transitive.
pub proof fn lemma_lex_transitive(a: Seq<u8>, b: Seq<u8>, c: Seq<u8>)
    requires
        crate::dockeys::lex_lt(a, b),
        crate::dockeys::lex_lt(b, c),
    ensures
        crate::dockeys::lex_lt(a, c),
    decreases a.len(),
{
    if a.len() > 0 && a[0] == b[0] && b[0] == c[0] {
        lemma_lex_transitive(a.drop_first(), b.drop_first(), c.drop_first());
    }
}

/// Of two keys, one sorts before the other, or they are one.
pub proof fn lemma_lex_total(a: Seq<u8>, b: Seq<u8>)
    ensures
        a == b || crate::dockeys::lex_lt(a, b) || crate::dockeys::lex_lt(b, a),
    decreases a.len(),
{
    if a.len() > 0 && b.len() > 0 && a[0] == b[0] {
        lemma_lex_total(a.drop_first(), b.drop_first());
        if a.drop_first() == b.drop_first() {
            assert forall|i: int| 0 <= i < a.len() implies #[trigger] a[i] == b[i] by {
                if i > 0 {
                    assert(a[i] == a.drop_first()[i - 1]);
                    assert(b[i] == b.drop_first()[i - 1]);
                }
            }
            assert(a =~= b);
        }
    } else if a.len() == 0 && b.len() == 0 {
        assert(a =~= b);
    }
}

/// Every key before every later one: strictly sorted, so no key twice.
pub open spec fn sorted(w: Seq<Vec<u8>>) -> bool {
    forall|i: int, j: int| 0 <= i < j < w.len() ==> crate::dockeys::lex_lt(#[trigger] w[i]@, #[trigger] w[j]@)
}

/// `k` is in `[lo, hi)`.
pub open spec fn in_range(k: Seq<u8>, lo: Seq<u8>, hi: Seq<u8>) -> bool {
    !crate::dockeys::lex_lt(k, lo) && crate::dockeys::lex_lt(k, hi)
}

/// Some key of `w` is `k`.
pub open spec fn key_hit(k: Seq<u8>, w: Seq<Vec<u8>>) -> bool {
    exists|j: int| 0 <= j < w.len() && #[trigger] w[j]@ == k
}

/// Some key of `w` is in `[lo, hi)`.
pub open spec fn range_hit(lo: Seq<u8>, hi: Seq<u8>, w: Seq<Vec<u8>>) -> bool {
    exists|j: int| 0 <= j < w.len() && in_range(#[trigger] w[j]@, lo, hi)
}

/// A transaction that read `keys` and scanned `ranges` conflicts with a
/// record that wrote `w`.
pub open spec fn hits(keys: Seq<Vec<u8>>, ranges: Seq<(Vec<u8>, Vec<u8>)>, w: Seq<Vec<u8>>) -> bool {
    (exists|i: int| 0 <= i < keys.len() && key_hit(#[trigger] keys[i]@, w))
        || (exists|i: int| 0 <= i < ranges.len() && range_hit(#[trigger] ranges[i].0@, ranges[i].1@, w))
}

/// Whether `a` sorts before `b`.
pub fn lt(a: &[u8], b: &[u8]) -> (r: bool)
    ensures
        r == crate::dockeys::lex_lt(a@, b@),
{
    let mut i: usize = 0;
    assert(a@.subrange(0, a@.len() as int) =~= a@);
    assert(b@.subrange(0, b@.len() as int) =~= b@);
    while i < a.len() && i < b.len()
        invariant
            i <= a@.len(),
            i <= b@.len(),
            crate::dockeys::lex_lt(a@, b@) == crate::dockeys::lex_lt(a@.subrange(i as int, a@.len() as int), b@.subrange(i as int, b@.len() as int)),
        decreases a@.len() - i,
    {
        let ghost sa = a@.subrange(i as int, a@.len() as int);
        let ghost sb = b@.subrange(i as int, b@.len() as int);
        assert(sa[0] == a@[i as int]);
        assert(sb[0] == b@[i as int]);
        if a[i] != b[i] {
            return a[i] < b[i];
        }
        assert(sa.drop_first() =~= a@.subrange(i + 1, a@.len() as int));
        assert(sb.drop_first() =~= b@.subrange(i + 1, b@.len() as int));
        i = i + 1;
    }
    i < b.len()
}

/// Whether `a` and `b` are one key.
pub fn same(a: &[u8], b: &[u8]) -> (r: bool)
    ensures
        r == (a@ == b@),
{
    if a.len() != b.len() {
        return false;
    }
    let mut i: usize = 0;
    while i < a.len()
        invariant
            a@.len() == b@.len(),
            i <= a@.len(),
            forall|j: int| 0 <= j < i ==> a@[j] == b@[j],
        decreases a@.len() - i,
    {
        if a[i] != b[i] {
            return false;
        }
        i = i + 1;
    }
    assert(a@ =~= b@);
    true
}

/// Whether `w` is strictly sorted.
pub fn is_sorted(w: &[Vec<u8>]) -> (r: bool)
    ensures
        r == sorted(w@),
{
    if w.len() < 2 {
        return true;
    }
    let mut i: usize = 1;
    while i < w.len()
        invariant
            1 <= i <= w@.len(),
            forall|j: int, k: int| 0 <= j < k < i ==> crate::dockeys::lex_lt(#[trigger] w@[j]@, #[trigger] w@[k]@),
        decreases w@.len() - i,
    {
        if !lt(w[i - 1].as_slice(), w[i].as_slice()) {
            assert(!sorted(w@)) by {
                assert(!crate::dockeys::lex_lt(w@[i - 1]@, w@[i as int]@));
            }
            return false;
        }
        assert forall|j: int, k: int| 0 <= j < k < i + 1 implies crate::dockeys::lex_lt(#[trigger] w@[j]@, #[trigger] w@[k]@) by {
            if k == i && j < i - 1 {
                lemma_lex_transitive(w@[j]@, w@[i - 1]@, w@[k]@);
            }
        }
        i = i + 1;
    }
    true
}

/// The first place in `w` whose key does not sort before `x` (`w.len()`
/// if none): every key before it sorts before `x`, none from it does.
pub fn first_not_below(w: &[Vec<u8>], x: &[u8]) -> (r: usize)
    requires
        sorted(w@),
    ensures
        r <= w@.len(),
        forall|j: int| 0 <= j < r ==> crate::dockeys::lex_lt(#[trigger] w@[j]@, x@),
        forall|j: int| r <= j < w@.len() ==> !crate::dockeys::lex_lt(#[trigger] w@[j]@, x@),
{
    let mut lo: usize = 0;
    let mut hi: usize = w.len();
    while lo < hi
        invariant
            sorted(w@),
            lo <= hi <= w@.len(),
            forall|j: int| 0 <= j < lo ==> crate::dockeys::lex_lt(#[trigger] w@[j]@, x@),
            forall|j: int| hi <= j < w@.len() ==> !crate::dockeys::lex_lt(#[trigger] w@[j]@, x@),
        decreases hi - lo,
    {
        let mid = lo + (hi - lo) / 2;
        if lt(w[mid].as_slice(), x) {
            assert forall|j: int| 0 <= j < mid + 1 implies crate::dockeys::lex_lt(#[trigger] w@[j]@, x@) by {
                if j < mid {
                    assert(crate::dockeys::lex_lt(w@[j]@, w@[mid as int]@));
                    lemma_lex_transitive(w@[j]@, w@[mid as int]@, x@);
                }
            }
            lo = mid + 1;
        } else {
            assert forall|j: int| mid <= j < w@.len() implies !crate::dockeys::lex_lt(#[trigger] w@[j]@, x@) by {
                if j > mid && crate::dockeys::lex_lt(w@[j]@, x@) {
                    assert(crate::dockeys::lex_lt(w@[mid as int]@, w@[j]@));
                    lemma_lex_transitive(w@[mid as int]@, w@[j]@, x@);
                }
            }
            hi = mid;
        }
    }
    lo
}

/// Whether some key of `written` is `k`.
pub fn key_in(k: &[u8], written: &[Vec<u8>]) -> (r: bool)
    requires
        sorted(written@),
    ensures
        r == key_hit(k@, written@),
{
    let p = first_not_below(written, k);
    if p < written.len() && same(written[p].as_slice(), k) {
        assert(written@[p as int]@ == k@);
        return true;
    }
    assert forall|j: int| 0 <= j < written@.len() implies #[trigger] written@[j]@ != k@ by {
        if written@[j]@ == k@ {
            if j < p {
                lemma_lex_irreflexive(k@);
            } else if j > p {
                assert(crate::dockeys::lex_lt(written@[p as int]@, written@[j]@));
            }
        }
    }
    false
}

/// Whether some key of `written` is in `[lo, hi)`.
pub fn range_in(lo: &[u8], hi: &[u8], written: &[Vec<u8>]) -> (r: bool)
    requires
        sorted(written@),
    ensures
        r == range_hit(lo@, hi@, written@),
{
    let p = first_not_below(written, lo);
    if p < written.len() && lt(written[p].as_slice(), hi) {
        assert(in_range(written@[p as int]@, lo@, hi@));
        return true;
    }
    assert forall|j: int| 0 <= j < written@.len() implies !in_range(#[trigger] written@[j]@, lo@, hi@) by {
        if j > p && crate::dockeys::lex_lt(written@[j]@, hi@) {
            assert(crate::dockeys::lex_lt(written@[p as int]@, written@[j]@));
            lemma_lex_transitive(written@[p as int]@, written@[j]@, hi@);
        }
    }
    false
}

/// Whether a transaction that read `keys` and scanned `ranges` conflicts
/// with a record that wrote `written`: exactly `hits`.
pub fn hit(keys: &[Vec<u8>], ranges: &[(Vec<u8>, Vec<u8>)], written: &[Vec<u8>]) -> (r: bool)
    requires
        sorted(written@),
    ensures
        r == hits(keys@, ranges@, written@),
{
    let mut i: usize = 0;
    while i < keys.len()
        invariant
            sorted(written@),
            i <= keys@.len(),
            forall|j: int| 0 <= j < i ==> !key_hit(#[trigger] keys@[j]@, written@),
        decreases keys@.len() - i,
    {
        if key_in(keys[i].as_slice(), written) {
            assert(key_hit(keys@[i as int]@, written@));
            return true;
        }
        i = i + 1;
    }
    let mut i: usize = 0;
    while i < ranges.len()
        invariant
            sorted(written@),
            i <= ranges@.len(),
            forall|j: int| 0 <= j < keys@.len() ==> !key_hit(#[trigger] keys@[j]@, written@),
            forall|j: int| 0 <= j < i ==> !range_hit(#[trigger] ranges@[j].0@, ranges@[j].1@, written@),
        decreases ranges@.len() - i,
    {
        if range_in(ranges[i].0.as_slice(), ranges[i].1.as_slice(), written) {
            assert(range_hit(ranges@[i as int].0@, ranges@[i as int].1@, written@));
            return true;
        }
        i = i + 1;
    }
    false
}

} // verus!
