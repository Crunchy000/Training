//! Where each tenant's documents sit in the document store's one shared
//! keyspace (`guest/linux/docstore`, `DOCSTORE.md`).
//!
//! Every key of tenant `T`'s database `D` begins with `space(T, D)`: `T`,
//! a zero byte, `D`, a zero byte. Names hold no zero byte (`space_prefix`
//! refuses one that does), so a name and its zero end mark are never the
//! start of another name and its end mark.
//!
//! Proven: `space_prefix` and `tenant_prefix` build exactly `space(T, D)`
//! and `tenant(T)` or refuse; `within`
//! answers exactly whether a key begins with a prefix; and no key begins
//! with the spaces of two different (tenant, database) pairs
//! (`lemma_spaces_disjoint`), nor with the tenant prefixes of two different
//! tenants (`lemma_tenants_disjoint`). So a request whose every key passed
//! `within(key, space(T, D))` touched nothing of any other tenant's, or of
//! any other database of its own tenant's. And `tenant_end` finds where a
//! key's tenant name ends (`lemma_tenant_end`: exactly at the end of `T`
//! for every key of `T`'s), so the bytes a tenant stores are counted as
//! that tenant's and no other's. `range_within(lo, hi, p)` passes a
//! range only when every key at or past `lo` and before `hi`, in the
//! store's byte order (`lex_lt`, Rust's order on `[u8]`), begins with
//! `p` (`range_in`), and every key of `p`'s lies in `[p, bump(p))`
//! (`lemma_prefix_is_range`), so the order is not an empty one that
//! would pass any range. Also: no index is out of bounds,
//! no arithmetic overflows, nothing panics, every loop ends.

#![allow(unused_imports)]

use alloc::vec::Vec;
use vstd::prelude::*;


verus! {

/// No byte of `s` is zero.
pub open spec fn no_nul(s: Seq<u8>) -> bool {
    forall|i: int| 0 <= i < s.len() ==> s[i] != 0u8
}

/// A name and its end mark.
pub open spec fn named(s: Seq<u8>) -> Seq<u8> {
    s.push(0u8)
}

/// The start of every key of tenant `t`.
pub open spec fn tenant(t: Seq<u8>) -> Seq<u8> {
    named(t)
}

/// The start of every key of tenant `t`'s database `d`.
pub open spec fn space(t: Seq<u8>, d: Seq<u8>) -> Seq<u8> {
    named(t) + named(d)
}

/// `p` is the start of `k`.
pub open spec fn starts(k: Seq<u8>, p: Seq<u8>) -> bool {
    p.len() <= k.len() && k.subrange(0, p.len() as int) =~= p
}

/// Two different names never both start one key: whichever is shorter
/// (or where they first differ), the key has one byte there, and only one
/// of the two can have it.
pub proof fn lemma_named_apart(a: Seq<u8>, b: Seq<u8>, k: Seq<u8>)
    requires
        no_nul(a),
        no_nul(b),
        a != b,
        starts(k, named(a)),
    ensures
        !starts(k, named(b)),
{
    if starts(k, named(b)) {
        assert(k.subrange(0, named(a).len() as int) =~= named(a));
        assert(k.subrange(0, named(b).len() as int) =~= named(b));
        if a.len() < b.len() {
            // k[a.len()] is a's end mark, and b's byte there.
            assert(named(a)[a.len() as int] == 0u8);
            assert(k[a.len() as int] == named(a)[a.len() as int]);
            assert(k[a.len() as int] == named(b)[a.len() as int]);
            assert(named(b)[a.len() as int] == b[a.len() as int]);
        } else if b.len() < a.len() {
            assert(named(b)[b.len() as int] == 0u8);
            assert(k[b.len() as int] == named(b)[b.len() as int]);
            assert(k[b.len() as int] == named(a)[b.len() as int]);
            assert(named(a)[b.len() as int] == a[b.len() as int]);
        } else {
            assert forall|i: int| #![auto] 0 <= i < a.len() implies a[i] == b[i] by {
                assert(k[i] == named(a)[i]);
                assert(k[i] == named(b)[i]);
            }
            assert(a =~= b);
        }
    }
}

/// What follows a start that is there.
proof fn lemma_rest(k: Seq<u8>, p: Seq<u8>, q: Seq<u8>)
    requires
        starts(k, p + q),
    ensures
        starts(k, p),
        starts(k.subrange(p.len() as int, k.len() as int), q),
{
    assert(k.subrange(0, (p + q).len() as int) =~= p + q);
    assert forall|i: int| #![auto] 0 <= i < p.len() implies k.subrange(0, p.len() as int)[i] == p[i] by {
        assert(k[i] == (p + q)[i]);
    }
    assert(k.subrange(0, p.len() as int) =~= p);
    let r = k.subrange(p.len() as int, k.len() as int);
    assert forall|i: int| #![auto] 0 <= i < q.len() implies r.subrange(0, q.len() as int)[i] == q[i] by {
        assert(r[i] == k[p.len() + i]);
        assert(k[p.len() + i] == (p + q)[p.len() + i]);
    }
    assert(r.subrange(0, q.len() as int) =~= q);
}

/// No key is in two tenants' ranges.
pub proof fn lemma_tenants_disjoint(t1: Seq<u8>, t2: Seq<u8>, k: Seq<u8>)
    requires
        no_nul(t1),
        no_nul(t2),
        t1 != t2,
        starts(k, tenant(t1)),
    ensures
        !starts(k, tenant(t2)),
{
    lemma_named_apart(t1, t2, k);
}

/// No key is in two databases' ranges, of one tenant or of two.
pub proof fn lemma_spaces_disjoint(t1: Seq<u8>, d1: Seq<u8>, t2: Seq<u8>, d2: Seq<u8>, k: Seq<u8>)
    requires
        no_nul(t1),
        no_nul(d1),
        no_nul(t2),
        no_nul(d2),
        t1 != t2 || d1 != d2,
        starts(k, space(t1, d1)),
    ensures
        !starts(k, space(t2, d2)),
{
    lemma_rest(k, named(t1), named(d1));
    if starts(k, space(t2, d2)) {
        lemma_rest(k, named(t2), named(d2));
        if t1 != t2 {
            lemma_named_apart(t1, t2, k);
        } else {
            assert(named(t1) == named(t2));
            let r = k.subrange(named(t1).len() as int, k.len() as int);
            lemma_named_apart(d1, d2, r);
        }
    }
}

/// A database's keys are its tenant's.
pub proof fn lemma_space_in_tenant(t: Seq<u8>, d: Seq<u8>, k: Seq<u8>)
    requires
        starts(k, space(t, d)),
    ensures
        starts(k, tenant(t)),
{
    lemma_rest(k, named(t), named(d));
}

/// `space(t, d)`, or `None` if either name is empty or holds a zero byte.
pub fn space_prefix(t: &[u8], d: &[u8]) -> (r: Option<Vec<u8>>)
    ensures
        r.is_some() <==> (t@.len() > 0 && d@.len() > 0 && no_nul(t@) && no_nul(d@)),
        r.is_some() ==> r.unwrap()@ == space(t@, d@),
{
    if t.len() == 0 || d.len() == 0 {
        return None;
    }
    let mut out: Vec<u8> = Vec::new();
    let mut i: usize = 0;
    while i < t.len()
        invariant
            i <= t@.len(),
            out@ == t@.subrange(0, i as int),
            no_nul(t@.subrange(0, i as int)),
        decreases t@.len() - i,
    {
        if t[i] == 0 {
            proof {
                assert(!no_nul(t@)) by { assert(t@[i as int] == 0u8); }
            }
            return None;
        }
        out.push(t[i]);
        i = i + 1;
        proof {
            assert(out@ =~= t@.subrange(0, i as int));
            assert forall|j: int| #![auto] 0 <= j < i implies t@.subrange(0, i as int)[j] != 0u8 by {
                if j < i - 1 {
                    assert(t@.subrange(0, i as int)[j] == t@.subrange(0, i - 1)[j]);
                }
            }
        }
    }
    proof { assert(t@.subrange(0, t@.len() as int) =~= t@); }
    out.push(0u8);
    let mid = out.len();
    let mut j: usize = 0;
    while j < d.len()
        invariant
            j <= d@.len(),
            mid == t@.len() + 1,
            no_nul(t@),
            out@ == named(t@) + d@.subrange(0, j as int),
            no_nul(d@.subrange(0, j as int)),
        decreases d@.len() - j,
    {
        if d[j] == 0 {
            proof {
                assert(!no_nul(d@)) by { assert(d@[j as int] == 0u8); }
            }
            return None;
        }
        out.push(d[j]);
        j = j + 1;
        proof {
            assert(out@ =~= named(t@) + d@.subrange(0, j as int));
            assert forall|x: int| #![auto] 0 <= x < j implies d@.subrange(0, j as int)[x] != 0u8 by {
                if x < j - 1 {
                    assert(d@.subrange(0, j as int)[x] == d@.subrange(0, j - 1)[x]);
                }
            }
        }
    }
    proof { assert(d@.subrange(0, d@.len() as int) =~= d@); }
    out.push(0u8);
    proof { assert(out@ =~= space(t@, d@)); }
    Some(out)
}

/// `tenant(t)`, or `None` if the name is empty or holds a zero byte.
pub fn tenant_prefix(t: &[u8]) -> (r: Option<Vec<u8>>)
    ensures
        r.is_some() <==> (t@.len() > 0 && no_nul(t@)),
        r.is_some() ==> r.unwrap()@ == tenant(t@),
{
    if t.len() == 0 {
        return None;
    }
    let mut out: Vec<u8> = Vec::new();
    let mut i: usize = 0;
    while i < t.len()
        invariant
            i <= t@.len(),
            out@ == t@.subrange(0, i as int),
            no_nul(t@.subrange(0, i as int)),
        decreases t@.len() - i,
    {
        if t[i] == 0 {
            proof {
                assert(!no_nul(t@)) by { assert(t@[i as int] == 0u8); }
            }
            return None;
        }
        out.push(t[i]);
        i = i + 1;
        proof {
            assert(out@ =~= t@.subrange(0, i as int));
            assert forall|j: int| #![auto] 0 <= j < i implies t@.subrange(0, i as int)[j] != 0u8 by {
                if j < i - 1 {
                    assert(t@.subrange(0, i as int)[j] == t@.subrange(0, i - 1)[j]);
                }
            }
        }
    }
    proof { assert(t@.subrange(0, t@.len() as int) =~= t@); }
    out.push(0u8);
    proof { assert(out@ =~= tenant(t@)); }
    Some(out)
}

/// Whether `key` begins with `prefix`.
pub fn within(key: &[u8], prefix: &[u8]) -> (r: bool)
    ensures
        r == starts(key@, prefix@),
{
    if prefix.len() > key.len() {
        return false;
    }
    let mut i: usize = 0;
    while i < prefix.len()
        invariant
            prefix@.len() <= key@.len(),
            i <= prefix@.len(),
            forall|j: int| 0 <= j < i ==> key@[j] == prefix@[j],
        decreases prefix@.len() - i,
    {
        if key[i] != prefix[i] {
            proof {
                assert(key@.subrange(0, prefix@.len() as int)[i as int] != prefix@[i as int]);
            }
            return false;
        }
        i = i + 1;
    }
    proof {
        assert(key@.subrange(0, prefix@.len() as int) =~= prefix@);
    }
    true
}

/// Where a key's tenant name ends: its first zero byte (or its length).
pub fn tenant_end(key: &[u8]) -> (r: usize)
    ensures
        r <= key@.len(),
        forall|i: int| 0 <= i < r ==> key@[i] != 0u8,
        r < key@.len() ==> key@[r as int] == 0u8,
{
    let mut i: usize = 0;
    while i < key.len()
        invariant
            i <= key@.len(),
            forall|j: int| 0 <= j < i ==> key@[j] != 0u8,
        decreases key@.len() - i,
    {
        if key[i] == 0 {
            return i;
        }
        i = i + 1;
    }
    i
}

/// For every key of tenant `t`'s, `tenant_end` is the end of `t`: the
/// bytes before it are `t`.
pub proof fn lemma_tenant_end(k: Seq<u8>, t: Seq<u8>, r: int)
    requires
        no_nul(t),
        starts(k, tenant(t)),
        0 <= r <= k.len(),
        forall|i: int| 0 <= i < r ==> k[i] != 0u8,
        r < k.len() ==> k[r] == 0u8,
    ensures
        r == t.len(),
        k.subrange(0, r) =~= t,
{
    assert(k.subrange(0, tenant(t).len() as int) =~= tenant(t));
    assert(k[t.len() as int] == tenant(t)[t.len() as int]);
    assert(k[t.len() as int] == 0u8);
    if r < t.len() {
        assert(k[r] == tenant(t)[r]);
        assert(tenant(t)[r] == t[r]);
    }
    assert(r == t.len());
    assert forall|i: int| #![auto] 0 <= i < r implies k.subrange(0, r)[i] == t[i] by {
        assert(k[i] == tenant(t)[i]);
    }
}

/// `a` sorts before `b`, byte by byte, a shorter key before every longer
/// one it starts (the order of Rust's `[u8]`, which the store's runs and
/// scans keep).
pub open spec fn lex_lt(a: Seq<u8>, b: Seq<u8>) -> bool
    decreases a.len(),
{
    if b.len() == 0 {
        false
    } else if a.len() == 0 {
        true
    } else if a[0] != b[0] {
        a[0] < b[0]
    } else {
        lex_lt(a.drop_first(), b.drop_first())
    }
}

/// The first key past every key that starts with `p` (for a `p` whose
/// last byte is under 255): `p` with its last byte one more.
pub open spec fn bump(p: Seq<u8>) -> Seq<u8> {
    p.update(p.len() - 1, (p[p.len() - 1] + 1) as u8)
}

/// Every key of the range `[lo, hi)` starts with `p`.
pub open spec fn range_in(lo: Seq<u8>, hi: Seq<u8>, p: Seq<u8>) -> bool {
    forall|k: Seq<u8>| !lex_lt(k, lo) && lex_lt(k, hi) ==> #[trigger] starts(k, p)
}

/// Starting with a non-empty `p` is starting with its first byte and then
/// the rest of it.
proof fn lemma_starts_first(k: Seq<u8>, p: Seq<u8>)
    requires
        p.len() > 0,
    ensures
        starts(k, p) <==> (k.len() > 0 && k[0] == p[0] && starts(k.drop_first(), p.drop_first())),
{
    if starts(k, p) {
        assert(k[0] == k.subrange(0, p.len() as int)[0]);
        assert(k.drop_first().subrange(0, p.len() - 1) =~= k.subrange(0, p.len() as int).drop_first());
    }
    if k.len() > 0 && k[0] == p[0] && starts(k.drop_first(), p.drop_first()) {
        assert forall|i: int| 0 <= i < p.len() implies #[trigger] k.subrange(0, p.len() as int)[i] == p[i] by {
            if i > 0 {
                assert(k.drop_first().subrange(0, p.len() - 1)[i - 1] == p.drop_first()[i - 1]);
            }
        }
        assert(k.subrange(0, p.len() as int) =~= p);
    }
}

/// A key at or past `lo` and before `hi`, both of which start with `p`,
/// starts with `p`.
proof fn lemma_between_starts(lo: Seq<u8>, hi: Seq<u8>, p: Seq<u8>, k: Seq<u8>)
    requires
        starts(lo, p),
        starts(hi, p),
        !lex_lt(k, lo),
        lex_lt(k, hi),
    ensures
        starts(k, p),
    decreases p.len(),
{
    if p.len() == 0 {
        assert(k.subrange(0, 0) =~= p);
    } else {
        lemma_starts_first(lo, p);
        lemma_starts_first(hi, p);
        lemma_starts_first(k, p);
        // k is not empty (lo is not, and k is not before it), and its first
        // byte is neither under lo's nor over hi's, which are both p's.
        assert(k.len() > 0);
        assert(k[0] == p[0]);
        lemma_between_starts(lo.drop_first(), hi.drop_first(), p.drop_first(), k.drop_first());
    }
}

/// A key at or past `lo`, which starts with `p`, and before `bump(p)`
/// starts with `p`.
proof fn lemma_below_bump(lo: Seq<u8>, p: Seq<u8>, k: Seq<u8>)
    requires
        p.len() > 0,
        p[p.len() - 1] < 255u8,
        starts(lo, p),
        !lex_lt(k, lo),
        lex_lt(k, bump(p)),
    ensures
        starts(k, p),
    decreases p.len(),
{
    lemma_starts_first(lo, p);
    lemma_starts_first(k, p);
    assert(k.len() > 0);
    if p.len() == 1 {
        // k's first byte is at least p's, under p's + 1, so p's.
        assert(bump(p)[0] == (p[0] + 1) as u8);
        assert(bump(p).drop_first().len() == 0);
        assert(k[0] >= lo[0]);
        assert(k[0] <= bump(p)[0]);
        if k[0] == bump(p)[0] {
            assert(!lex_lt(k.drop_first(), bump(p).drop_first()));
        }
        assert(k[0] == p[0]);
        assert(k.drop_first().subrange(0, 0) =~= p.drop_first());
    } else {
        assert(bump(p)[0] == p[0]);
        assert(k[0] == p[0]);
        assert(bump(p).drop_first() =~= bump(p.drop_first()));
        lemma_below_bump(lo.drop_first(), p.drop_first(), k.drop_first());
    }
}

/// A key that starts with `p` is not before `p`.
pub proof fn lemma_starts_not_before(k: Seq<u8>, p: Seq<u8>)
    requires
        starts(k, p),
    ensures
        !lex_lt(k, p),
    decreases p.len(),
{
    if p.len() > 0 {
        lemma_starts_first(k, p);
        lemma_starts_not_before(k.drop_first(), p.drop_first());
    }
}

/// The order is not empty: every key that starts with `p` lies in
/// `[p, bump(p))`, so a range check that holds for that range is a check
/// on all of `p`'s keys, not one that holds of no key.
pub proof fn lemma_prefix_is_range(k: Seq<u8>, p: Seq<u8>)
    requires
        p.len() > 0,
        p[p.len() - 1] < 255u8,
        starts(k, p),
    ensures
        !lex_lt(k, p),
        lex_lt(k, bump(p)),
    decreases p.len(),
{
    lemma_starts_not_before(k, p);
    lemma_starts_first(k, p);
    if p.len() == 1 {
        assert(bump(p)[0] == (p[0] + 1) as u8);
    } else {
        assert(bump(p)[0] == p[0]);
        assert(bump(p).drop_first() =~= bump(p.drop_first()));
        lemma_prefix_is_range(k.drop_first(), p.drop_first());
    }
}

/// Whether `hi` is `bump(prefix)`.
pub fn is_bump(hi: &[u8], prefix: &[u8]) -> (r: bool)
    ensures
        r == (prefix@.len() > 0 && prefix@[prefix@.len() - 1] < 255u8 && hi@ =~= bump(prefix@)),
{
    let n = prefix.len();
    if n == 0 || hi.len() != n || prefix[n - 1] == 255 || hi[n - 1] != prefix[n - 1] + 1 {
        proof {
            if n > 0 && hi@.len() == n && prefix@[n - 1] < 255u8 {
                assert(bump(prefix@)[n - 1] == (prefix@[n - 1] + 1) as u8);
            }
        }
        return false;
    }
    let mut i: usize = 0;
    while i + 1 < n
        invariant
            n == prefix@.len(),
            n == hi@.len(),
            n > 0,
            i < n,
            forall|j: int| 0 <= j < i ==> hi@[j] == prefix@[j],
        decreases n - i,
    {
        if hi[i] != prefix[i] {
            proof {
                assert(bump(prefix@)[i as int] == prefix@[i as int]);
            }
            return false;
        }
        i = i + 1;
    }
    proof {
        assert forall|j: int| 0 <= j < n implies #[trigger] hi@[j] == bump(prefix@)[j] by {}
        assert(hi@ =~= bump(prefix@));
    }
    true
}

/// Whether every key from `lo` (included) to `hi` (excluded) starts with
/// `prefix`: true when `lo` does, and `hi` does too or is the first key
/// past them all (`bump`). Every non-empty range a transaction scans
/// within a database or a tenant is one of these (their prefixes end in
/// a zero byte, so `bump` is their end).
pub fn range_within(lo: &[u8], hi: &[u8], prefix: &[u8]) -> (r: bool)
    ensures
        r ==> range_in(lo@, hi@, prefix@),
        r ==> starts(lo@, prefix@),
{
    if !within(lo, prefix) {
        return false;
    }
    if within(hi, prefix) {
        proof {
            assert forall|k: Seq<u8>| !lex_lt(k, lo@) && lex_lt(k, hi@) implies #[trigger] starts(k, prefix@) by {
                lemma_between_starts(lo@, hi@, prefix@, k);
            }
        }
        return true;
    }
    if is_bump(hi, prefix) {
        proof {
            assert forall|k: Seq<u8>| !lex_lt(k, lo@) && lex_lt(k, hi@) implies #[trigger] starts(k, prefix@) by {
                lemma_below_bump(lo@, prefix@, k);
            }
        }
        return true;
    }
    false
}

} // verus!
