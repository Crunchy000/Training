//! Record details: when a record was made and last changed, and by whom,
//! and its number in its table (matt, 2026-12-25: "last modified, created
//! by, auto number"; `core/DOCSTORE.md`, "Record details").
//!
//! The store keeps the details on every record, beside its fields, with
//! nothing to set up: `c`, when it was made (ms); `m`, when a call last
//! changed a field of it (none: never since it was made); `b`, who made
//! it, and `u`, who last changed it (each as the caller was named to the
//! transaction, `Txn::by`: none where it was not).
//!
//! A field shows one of them: its rule has `"auto"`, one of [`KINDS`],
//! and the store writes the field as the record is written, so it is
//! filtered, sorted, indexed, read by a formula and exported as any
//! field is:
//!
//! - `createdTime`, `modifiedTime`: a time, as a record's `createdTime`
//!   is answered. A record is changed when a call gives one of its fields
//!   another value: not by a write that leaves it as it was, and not by
//!   the store's own fields (a lookup the task brings up to date, a
//!   formula, another detail).
//! - `createdBy`, `modifiedBy`: the caller's name (`fn:orders`, a
//!   function; `key:acme`, a request a tenant's key signed;
//!   `account:...`, a person signed in to the console), or no value.
//! - `number`: 1 for the table's first record, 2 for the next, and so
//!   on: no two records of a table have the same, and a deleted
//!   record's is not given again. The count is a key of its own (kind
//!   `n`, the table and the field), read and written by the transaction
//!   that makes a record, so two that make records at once are not both
//!   stored: the second is run again (`docs::run`).
//!
//! A rule set on a table that has records is filled by the node's task
//! (`lookups`), of the details each record has: one made before its
//! table kept them has its `createdTime` (it is also when it was last
//! changed, as far as is known) and nobody's name; numbers are given in
//! the order of the records' ids, which for the store's own ids is the
//! order they were made in.

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use serde_json::{json, Map, Value};

use crate::keys::Space;
use crate::log::Txn;
use crate::store::Env;
use crate::Error;

/// What a field's `"auto"` may be.
pub const KINDS: [&str; 5] = ["createdTime", "modifiedTime", "createdBy", "modifiedBy", "number"];

/// The longest a caller's name is kept (`Txn::by`).
pub const MAX_BY: usize = 128;

const KIND: u8 = b'n';

/// Where the count of `table`'s auto number `field` is.
pub(crate) fn count_key(s: &Space, table: &str, field: &str) -> Vec<u8> {
    let mut k = s.kind_prefix(KIND);
    k.extend_from_slice(table.as_bytes());
    k.push(0);
    k.extend_from_slice(field.as_bytes());
    k
}

/// The fields of a catalog's `fields` that show a detail: (name, which).
pub fn of(fields: &Map<String, Value>) -> Vec<(String, String)> {
    fields.iter().filter_map(|(n, r)| Some((n.clone(), crate::fields::auto(r)?.to_string()))).collect()
}

/// A rule's `auto` as given, checked.
pub fn check(a: &Value) -> Result<&str, Error> {
    match a.as_str().filter(|a| KINDS.contains(a)) {
        Some(a) => Ok(a),
        None => Err(Error::Invalid(format!("a field's auto is one of {}, not {a}", KINDS.join(", ")))),
    }
}

/// Is field `name` of a table one a call's write gives its value (not a
/// lookup, a formula or a detail, which the store writes)?
fn given(fields: &Map<String, Value>, name: &str) -> bool {
    !fields.get(name).is_some_and(|r| crate::fields::lookup(r).is_some() || crate::fields::formula(r).is_some() || crate::fields::auto(r).is_some())
}

/// Did a write that made a record's fields `new` of `old` change one a
/// call gives? (As they are kept: a date given again with another
/// offset is the same date.)
fn changed(fields: &Map<String, Value>, old: &Map<String, Value>, new: &Map<String, Value>) -> bool {
    let differ = |new: &Map<String, Value>| old.iter().any(|(k, v)| given(fields, k) && new.get(k) != Some(v)) || new.iter().any(|(k, _)| given(fields, k) && !old.contains_key(k));
    if !differ(new) {
        return false;
    }
    let mut kept = new.clone();
    match crate::fields::apply(fields, Some(old), &mut kept) {
        Ok(()) => differ(&kept),
        // (Refused, further on.)
        Err(_) => true,
    }
}

/// A record's detail `kind` (not its number), of its document.
fn detail(doc: &Value, kind: &str) -> Option<Value> {
    let made = doc.get("c").and_then(Value::as_u64).unwrap_or(0);
    let text = |k: &str| doc.get(k).and_then(Value::as_str).map(|s| json!(s));
    match kind {
        "createdTime" => Some(json!(crate::tables::iso_time(made))),
        "modifiedTime" => Some(json!(crate::tables::iso_time(doc.get("m").and_then(Value::as_u64).unwrap_or(made)))),
        "createdBy" => text("b"),
        // (Never changed: whoever made it.)
        "modifiedBy" if doc.get("m").is_none() => text("b"),
        "modifiedBy" => text("u"),
        _ => None,
    }
}

impl<E: Env> Txn<E> {
    /// The details of record `new` (which was `old`) of `table`, kept on
    /// it, and the fields that show them, set. `task`: the node's task is
    /// bringing the record up to date, which changes none of its
    /// details; else a call's write, which may give a detail's field the
    /// value it has or comes to, and no other.
    pub(crate) async fn set_details(&mut self, table: &str, fields: &Map<String, Value>, old: Option<&Value>, new: &mut Value, task: bool) -> Result<(), Error> {
        let empty = Map::new();
        let was = old.and_then(|o| o.get("f")).and_then(Value::as_object);
        if !task {
            let by = self.by.as_ref().map(|b| json!(b.chars().take(MAX_BY).collect::<String>()));
            match old {
                None => {
                    if let Some(by) = by {
                        new["b"] = by;
                    }
                }
                Some(o) => {
                    for k in ["m", "b", "u"] {
                        if let Some(v) = o.get(k) {
                            new[k] = v.clone();
                        }
                    }
                    if changed(fields, was.unwrap_or(&empty), new.get("f").and_then(Value::as_object).unwrap_or(&empty)) {
                        let made = new.get("c").and_then(Value::as_u64).unwrap_or(0);
                        new["m"] = json!(self.db().tree.env.unix_ms().max(made));
                        match (by, new.as_object_mut()) {
                            (Some(by), _) => new["u"] = by,
                            (None, Some(n)) => drop(n.remove("u")),
                            (None, None) => {}
                        }
                    }
                }
            }
        }
        let autos = of(fields);
        if autos.is_empty() {
            return Ok(());
        }
        let sp = self.sp()?.clone();
        for (name, kind) in autos {
            let had = was.and_then(|w| w.get(&name));
            let gave = new.get_mut("f").and_then(Value::as_object_mut).and_then(|f| f.remove(&name)).filter(|g| !task && Some(g) != had);
            let now = match kind.as_str() {
                // A record's number is its own for as long as it is there.
                "number" => match had.filter(|h| h.is_u64()) {
                    Some(h) => Some(h.clone()),
                    None => {
                        let k = count_key(&sp, table, &name);
                        let last = match self.get(&k).await? {
                            Some(b) => core::str::from_utf8(&b).ok().and_then(|s| s.parse::<u64>().ok()).ok_or_else(|| Error::Corrupt(format!("the count of {table}'s {name}")))?,
                            None => 0,
                        };
                        let n = last.checked_add(1).ok_or_else(|| Error::Limit(format!("{table}'s {name} has no number left")))?;
                        self.put(k, n.to_string().into_bytes())?;
                        Some(json!(n))
                    }
                },
                _ => detail(new, &kind),
            };
            if gave.is_some() && gave != now {
                return Err(Error::Rule(format!("{name} is the record's {kind}: the store writes it, and a write of {table} gives it no other value")));
            }
            if let (Some(v), Some(f)) = (now, new.get_mut("f").and_then(Value::as_object_mut)) {
                f.insert(name, v);
            }
        }
        Ok(())
    }
}
