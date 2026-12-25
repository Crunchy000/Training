//! Keys. Every tenant's databases share one sorted keyspace; a database's
//! keys all begin with its space, `TENANT 00 DATABASE 00` (the verified
//! `dockeys`: no key is in two spaces), then:
//!
//! ```text
//! c <coll> 00                                  the collection's catalog (its indexes), JSON
//! d <coll> 00 <enc(_id)>                       a document, JSON
//! i <coll> 00 <index> 00 <enc(v)> <enc(_id)>   an index entry; its value the _id as JSON
//! ```
//!
//! `enc` is order-preserving: comparing encodings byte by byte orders
//! values as MongoDB does across types (null < numbers < strings <
//! objects < arrays < booleans), and within a type by value.

use core::cmp::Ordering;

use serde_json::Value;

use crate::dockeys;
use crate::prelude::*;
use crate::Error;

// The order of values of different types, in a sort and in an index
// (matt, 2026-12-25): none (a field a record lacks sorts with null),
// then false and true, numbers (whole and not, by value), text (by its
// bytes: capitals before small letters), lists, objects. A range is
// within one type, and so is an equality, but that 3 is 3.0.
pub const T_NULL: u8 = 0x05;
pub const T_BOOL: u8 = 0x08;
pub const T_NUM: u8 = 0x10;
pub const T_STR: u8 = 0x20;
pub const T_ARR: u8 = 0x30;
pub const T_OBJ: u8 = 0x40;

/// The longest a tenant's, database's, collection's or index's name may be.
pub const MAX_NAME: usize = 64;
/// The deepest a value may nest to be encoded (the task's stack is every
/// tenant's).
pub const MAX_DEPTH: usize = 32;

/// The type bracket a value sorts in.
pub fn type_rank(v: &Value) -> u8 {
    match v {
        Value::Null => T_NULL,
        Value::Number(_) => T_NUM,
        Value::String(_) => T_STR,
        Value::Object(_) => T_OBJ,
        Value::Array(_) => T_ARR,
        Value::Bool(_) => T_BOOL,
    }
}

fn put_escaped(out: &mut Vec<u8>, b: &[u8]) {
    for &c in b {
        if c == 0 {
            out.extend_from_slice(&[0, 0xFF]);
        } else {
            out.push(c);
        }
    }
    out.extend_from_slice(&[0, 0]);
}

fn f64_key(f: f64) -> [u8; 8] {
    let f = if f == 0.0 { 0.0 } else { f }; // -0 == 0
    let b = f.to_bits();
    let b = if b >> 63 == 1 { !b } else { b | (1 << 63) };
    b.to_be_bytes()
}

/// Append `v`'s encoding. Values nested deeper than [`MAX_DEPTH`] encode
/// their deepest levels as null (a document that deep is refused before
/// it is stored: [`check_depth`]).
pub fn enc_value(out: &mut Vec<u8>, v: &Value) {
    enc_at(out, v, 0)
}

fn enc_at(out: &mut Vec<u8>, v: &Value, depth: usize) {
    if depth > MAX_DEPTH {
        out.push(T_NULL);
        return;
    }
    match v {
        Value::Null => out.push(T_NULL),
        Value::Bool(b) => {
            out.push(T_BOOL);
            out.push(*b as u8);
        }
        Value::Number(n) => {
            out.push(T_NUM);
            out.extend_from_slice(&f64_key(n.as_f64().unwrap_or(0.0)));
        }
        Value::String(s) => {
            out.push(T_STR);
            put_escaped(out, s.as_bytes());
        }
        Value::Array(a) => {
            out.push(T_ARR);
            for e in a {
                out.push(1);
                enc_at(out, e, depth + 1);
            }
            out.push(0);
        }
        Value::Object(m) => {
            out.push(T_OBJ);
            for (k, e) in m {
                out.push(1);
                put_escaped(out, k.as_bytes());
                enc_at(out, e, depth + 1);
            }
            out.push(0);
        }
    }
}

pub fn enc(v: &Value) -> Vec<u8> {
    let mut o = Vec::new();
    enc_value(&mut o, v);
    o
}

/// The order `enc` gives, on values directly (sorts, and the model).
pub fn cmp_values(a: &Value, b: &Value) -> Ordering {
    enc(a).cmp(&enc(b))
}

/// Refuse a value nested deeper than [`MAX_DEPTH`].
pub fn check_depth(v: &Value) -> Result<(), Error> {
    fn at(v: &Value, d: usize) -> bool {
        if d > MAX_DEPTH {
            return false;
        }
        match v {
            Value::Array(a) => a.iter().all(|e| at(e, d + 1)),
            Value::Object(m) => m.values().all(|e| at(e, d + 1)),
            _ => true,
        }
    }
    if at(v, 0) {
        Ok(())
    } else {
        Err(Error::Invalid(format!("a document nests at most {MAX_DEPTH} deep")))
    }
}

/// A name of a collection or an index: 1 to [`MAX_NAME`] bytes, no zero.
pub fn check_name(what: &str, s: &str) -> Result<(), Error> {
    if s.is_empty() || s.len() > MAX_NAME || s.as_bytes().contains(&0) {
        return Err(Error::Invalid(format!("a {what} name is 1 to {MAX_NAME} bytes, no NUL: {s:?}")));
    }
    Ok(())
}

/// The keys of one tenant's database: every key here begins with the
/// space, and [`Space::holds`] checks a key against it (the verified
/// `dockeys::within`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Space {
    tenant: String,
    db: String,
    prefix: Vec<u8>,
}

impl Space {
    pub fn new(tenant: &str, db: &str) -> Result<Space, Error> {
        if tenant.len() > MAX_NAME || db.len() > MAX_NAME {
            return Err(Error::Invalid(format!("a tenant's or database's name is at most {MAX_NAME} bytes")));
        }
        match dockeys::space_prefix(tenant.as_bytes(), db.as_bytes()) {
            Some(prefix) => Ok(Space { tenant: tenant.into(), db: db.into(), prefix }),
            None => Err(Error::Invalid(format!("a tenant's and database's name are not empty and hold no NUL: {tenant:?}, {db:?}"))),
        }
    }

    pub fn tenant(&self) -> &str {
        &self.tenant
    }

    pub fn db(&self) -> &str {
        &self.db
    }

    pub fn prefix(&self) -> &[u8] {
        &self.prefix
    }

    /// Whether `key` is this database's.
    pub fn holds(&self, key: &[u8]) -> bool {
        dockeys::within(key, &self.prefix)
    }

    fn with(&self, kind: u8) -> Vec<u8> {
        let mut k = self.prefix.clone();
        k.push(kind);
        k
    }

    fn name(out: &mut Vec<u8>, s: &str) {
        // Checked by `check_name` where the name came in; a zero byte
        // here would only make a key that holds no other name's.
        out.extend_from_slice(s.as_bytes());
        out.push(0);
    }

    pub fn catalog_key(&self, coll: &str) -> Vec<u8> {
        let mut k = self.with(b'c');
        Self::name(&mut k, coll);
        k
    }

    pub fn doc_prefix(&self, coll: &str) -> Vec<u8> {
        let mut k = self.with(b'd');
        Self::name(&mut k, coll);
        k
    }

    pub fn doc_key(&self, coll: &str, id: &Value) -> Vec<u8> {
        let mut k = self.doc_prefix(coll);
        enc_value(&mut k, id);
        k
    }

    pub fn index_prefix(&self, coll: &str, index: &str) -> Vec<u8> {
        let mut k = self.with(b'i');
        Self::name(&mut k, coll);
        Self::name(&mut k, index);
        k
    }

    /// The start of the entries of every index of a collection.
    pub fn indexes_prefix(&self, coll: &str) -> Vec<u8> {
        let mut k = self.with(b'i');
        Self::name(&mut k, coll);
        k
    }

    /// How far the build of this making of an index has come: the key
    /// of the last document it has (`docs::Collection::build_step`).
    pub fn index_cursor(&self, coll: &str, index: &str, made: u64) -> Vec<u8> {
        let mut k = self.index_cursors(coll);
        Self::name(&mut k, index);
        k.extend_from_slice(&made.to_be_bytes());
        k
    }

    /// The start of the keys of a collection's index builds.
    pub fn index_cursors(&self, coll: &str) -> Vec<u8> {
        let mut k = self.with(b'j');
        Self::name(&mut k, coll);
        k
    }

    /// Where a restore says it holds the database (`snapshots`): while
    /// this key has a value, only that restore's transactions write here.
    pub fn restore_key(&self) -> Vec<u8> {
        self.with(b'r')
    }

    /// Every key of one kind (`c`, `d`, `i`) in the database.
    pub fn kind_prefix(&self, kind: u8) -> Vec<u8> {
        self.with(kind)
    }
}

/// The start of every key of a tenant's (for listing its databases).
pub fn tenant_prefix(tenant: &str) -> Result<Vec<u8>, Error> {
    dockeys::tenant_prefix(tenant.as_bytes()).ok_or_else(|| Error::Invalid(format!("a tenant's name is not empty and holds no NUL: {tenant:?}")))
}

/// The tenant a key is of: the bytes before its first zero byte (for every
/// key of tenant `T`'s, exactly `T`: `dockeys::lemma_tenant_end`).
pub fn tenant_of(key: &[u8]) -> &[u8] {
    &key[..dockeys::tenant_end(key)]
}

/// The bytes a key and its value (or tombstone) count for in a tenant's
/// storage.
pub fn stored_bytes(key: &[u8], val: Option<&[u8]>) -> u64 {
    (key.len() + val.map_or(0, |v| v.len())) as u64
}

/// The smallest key greater than every key starting with `p`.
pub fn prefix_end(p: &[u8]) -> Vec<u8> {
    let mut e = p.to_vec();
    while let Some(&last) = e.last() {
        if last == 0xFF {
            e.pop();
        } else {
            if let Some(l) = e.last_mut() {
                *l += 1;
            }
            return e;
        }
    }
    vec![0xFF; 64]
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::vec::Vec as SVec;

    struct Rng(u64);
    impl Rng {
        fn n(&mut self, n: u64) -> u64 {
            self.0 ^= self.0 >> 12;
            self.0 ^= self.0 << 25;
            self.0 ^= self.0 >> 27;
            self.0.wrapping_mul(0x2545_f491_4f6c_dd1d) % n.max(1)
        }
    }

    fn rand_value(r: &mut Rng, depth: u32) -> Value {
        match r.n(if depth > 1 { 5 } else { 7 }) {
            0 => Value::Null,
            1 => json!(r.n(2) == 1),
            2 => json!(r.n(2000) as i64 - 1000),
            3 => json!((r.n(2_000_000) as f64 - 1e6) / 7.0),
            4 => {
                let n = r.n(4);
                Value::String((0..n).map(|_| ['a', 'b', '\0', 'é', 'z'][r.n(5) as usize]).collect())
            }
            5 => Value::Array((0..r.n(3)).map(|_| rand_value(r, depth + 1)).collect()),
            _ => {
                let mut m = serde_json::Map::new();
                for i in 0..r.n(3) {
                    m.insert(format!("k{}", i), rand_value(r, depth + 1));
                }
                Value::Object(m)
            }
        }
    }

    fn naive_cmp(a: &Value, b: &Value) -> Ordering {
        let (ta, tb) = (type_rank(a), type_rank(b));
        if ta != tb {
            return ta.cmp(&tb);
        }
        match (a, b) {
            (Value::Number(x), Value::Number(y)) => x.as_f64().unwrap().partial_cmp(&y.as_f64().unwrap()).unwrap(),
            (Value::String(x), Value::String(y)) => x.as_bytes().cmp(y.as_bytes()),
            (Value::Bool(x), Value::Bool(y)) => x.cmp(y),
            (Value::Array(x), Value::Array(y)) => {
                for (p, q) in x.iter().zip(y) {
                    let c = naive_cmp(p, q);
                    if c != Ordering::Equal {
                        return c;
                    }
                }
                x.len().cmp(&y.len())
            }
            (Value::Object(x), Value::Object(y)) => {
                for ((k1, v1), (k2, v2)) in x.iter().zip(y) {
                    let c = k1.as_bytes().cmp(k2.as_bytes()).then_with(|| naive_cmp(v1, v2));
                    if c != Ordering::Equal {
                        return c;
                    }
                }
                x.len().cmp(&y.len())
            }
            _ => Ordering::Equal,
        }
    }

    #[test]
    fn encoding_preserves_order() {
        let mut r = Rng(7);
        for _ in 0..20000 {
            let a = rand_value(&mut r, 0);
            let b = rand_value(&mut r, 0);
            assert_eq!(enc(&a).cmp(&enc(&b)), naive_cmp(&a, &b), "{a} vs {b}");
        }
    }

    #[test]
    fn index_entries_of_a_value_sort_together() {
        let mut a = enc(&json!("ab"));
        enc_value(&mut a, &json!("zzzz"));
        let mut b = enc(&json!("abc"));
        enc_value(&mut b, &json!(""));
        assert!(a < b);
        assert!(a.starts_with(&enc(&json!("ab"))));
        assert!(!b.starts_with(&enc(&json!("ab"))));
    }

    #[test]
    fn spaces_hold_only_their_own_keys() {
        let names = ["a", "ab", "b", "a\u{1}", "shop", "shop2", "x.y"];
        let mut spaces: SVec<Space> = SVec::new();
        for t in names {
            for d in names {
                spaces.push(Space::new(t, d).unwrap());
            }
        }
        for s in &spaces {
            let keys = [s.catalog_key("c"), s.doc_key("orders", &json!("id")), s.index_prefix("orders", "x_1"), s.kind_prefix(b'd')];
            for k in &keys {
                assert!(s.holds(k));
                assert!(k.starts_with(&tenant_prefix(s.tenant()).unwrap()));
                for o in &spaces {
                    if o != s {
                        assert!(!o.holds(k), "{:?} holds {:?}'s key", o, s);
                    }
                }
            }
        }
        assert!(Space::new("", "d").is_err());
        assert!(Space::new("t", "a\0b").is_err());
        assert!(Space::new(&"t".repeat(65), "d").is_err());
        assert!(check_name("collection", "a\0").is_err());
        let mut deep = json!(1);
        for _ in 0..40 {
            deep = json!([deep]);
        }
        assert!(check_depth(&deep).is_err());
        assert!(check_depth(&json!([[1]])).is_ok());
    }
}
