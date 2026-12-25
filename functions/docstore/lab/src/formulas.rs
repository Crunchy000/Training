//! Formula fields (matt, 2026-12-25: "formulas are a proven pattern in
//! airtable", "I think start with CEL"; `DOCSTORE.md`, "Formula
//! fields").
//!
//! A field whose rule has `"formula": "Price * Qty"` is worked out by
//! the store from the record's other fields, each time the record is
//! written, and stored: a filter on it, a sort, its index, a rollup and
//! a Parquet file read it like any field. The text is a part of CEL
//! (`cel`: what is taken, and where it differs). A field is named
//! bare where its name is an identifier (`Qty`), else through the map
//! of them (`fields["Unit price"]`); one with no value is `null`.
//!
//! A formula whose text is none, or that names (bare) a field the table
//! has not, is refused when its rule is set: that is when a mistake in
//! it is said. Once set, a formula that cannot be worked out of a
//! record (a field it needs has no value, a text where a number is
//! needed, a division by zero) leaves the field with no value in that
//! record: the write is not refused for it. Setting the rule answers
//! with a sample, the table's first records worked out: how many gave
//! an error, and the first.
//!
//! A formula may read other formula fields (worked out first; ones
//! that read each other are refused) and lookup fields (`lookups`,
//! which are set before them, and whose refresh works the formulas out
//! again). A formula set on a table that has records, or changed, is
//! filled by the node's task, the same way a lookup is (`describe`
//! says `"refreshing": true` meanwhile).
//!
//! A write may give a formula field the value it has; any other value
//! is refused (`Rule`).

use serde_json::{Map, Value};

use crate::cel::Formula;
use crate::prelude::*;
use crate::Error;

/// The formula fields a table has, at most: each is worked out on
/// every write of a record.
pub const MAX_FORMULAS: usize = 16;
/// The records a rule's sample is worked out of, at most.
pub const SAMPLE: usize = 20;

/// The formula fields among `fields` (a catalog's): (field, its text).
pub fn of(fields: &Map<String, Value>) -> Vec<(String, String)> {
    fields.iter().filter_map(|(name, r)| crate::fields::formula(r).map(|t| (name.clone(), t.to_string()))).collect()
}

/// The formulas in the order they are worked out: one that reads
/// another after it. An error: one that is no formula, or ones that
/// read each other.
pub fn ordered(fields: &Map<String, Value>) -> Result<Vec<(String, Formula)>, String> {
    let mut left = Vec::new();
    for (name, text) in of(fields) {
        let f = Formula::parse(&text).map_err(|e| format!("{name}'s formula is not one: {e}"))?;
        // The formulas it reads (any of them, where it reads the map
        // by a name worked out).
        let r = f.reads();
        let needs: Vec<String> = of(fields).into_iter().map(|(n, _)| n).filter(|n| (r.any && *n != name) || r.all().any(|x| x == n)).collect();
        left.push((name, f, needs));
    }
    let mut out: Vec<(String, Formula)> = Vec::new();
    while !left.is_empty() {
        let Some(i) = left.iter().position(|(_, _, needs)| needs.iter().all(|n| out.iter().any(|(o, _)| o == n))) else {
            return Err(match left.iter().find(|(name, _, needs)| needs.contains(name)) {
                Some((name, _, _)) => format!("{name}'s formula reads {name} itself"),
                None => format!("the formulas of {} read one another: one of them is worked out first, of fields that are not", left.iter().map(|(n, _, _)| n.as_str()).collect::<Vec<_>>().join(", ")),
            });
        };
        let (name, f, _) = left.remove(i);
        out.push((name, f));
    }
    Ok(out)
}

/// Is the formula of field `name`, among a table's `fields` as they
/// will be, one to set? Its text is one, the fields it names bare are
/// the table's, and no formulas read each other.
pub fn check(table: &str, name: &str, fields: &Map<String, Value>) -> Result<(), Error> {
    let Some(text) = fields.get(name).and_then(crate::fields::formula) else { return Ok(()) };
    if of(fields).len() > MAX_FORMULAS {
        return Err(Error::Limit(format!("a table has at most {MAX_FORMULAS} formula fields")));
    }
    let f = Formula::parse(text).map_err(|e| Error::Invalid(format!("{name}'s formula is not one: {e}")))?;
    // (A table whose list of fields is full may have others.)
    if fields.len() < crate::fields::MAX_SEEN {
        if let Some(n) = f.reads().bare.iter().find(|n| !fields.contains_key(n.as_str())) {
            let mut known: Vec<&str> = fields.keys().map(String::as_str).filter(|k| *k != name).take(21).collect();
            let more = known.len() > 20;
            known.truncate(20);
            return Err(Error::Invalid(format!(
                "{name}'s formula names {n}, which is not a field of {table} (its fields: {}{}). A field the table is yet to have is named {}[\"{n}\"]",
                known.join(", "),
                if more { ", ..." } else { "" },
                crate::cel::FIELDS
            )));
        }
    }
    ordered(fields).map(|_| ()).map_err(Error::Invalid)
}

/// Is field `name` of a table with `fields` worked out of a lookup: a
/// lookup itself, or a formula that reads one (through other formulas
/// too)? Such a field is not looked up by another table: a lookup
/// keeps a field one link away.
pub fn from_lookup(fields: &Map<String, Value>, name: &str) -> bool {
    fn walk(fields: &Map<String, Value>, name: &str, seen: &mut Vec<String>) -> bool {
        let Some(rule) = fields.get(name) else { return false };
        if crate::fields::lookup(rule).is_some() {
            return true;
        }
        let Some(Ok(f)) = crate::fields::formula(rule).map(Formula::parse) else { return false };
        if seen.iter().any(|s| s == name) {
            return false;
        }
        seen.push(name.to_string());
        let r = f.reads();
        (r.any && fields.values().any(|r| crate::fields::lookup(r).is_some())) || r.all().any(|n| walk(fields, n, seen))
    }
    walk(fields, name, &mut Vec::new())
}

/// The formula fields of a record of `table` (whose catalog has
/// `fields`) being written with the fields `f`, which were `old`: each
/// worked out of `f`, one that cannot be left with no value. `given`:
/// a value the write gives one that is neither what it was nor what it
/// is worked out to be is refused (a call's write; not the store's
/// own).
pub fn set(table: &str, fields: &Map<String, Value>, old: Option<&Map<String, Value>>, f: &mut Map<String, Value>, given: bool) -> Result<(), Error> {
    if !fields.values().any(|r| crate::fields::formula(r).is_some()) {
        return Ok(());
    }
    // (Rules that are no formulas, or read each other, are not set:
    // `check`. If they are there all the same, the fields are left.)
    let Ok(order) = ordered(fields) else { return Ok(()) };
    for (name, formula) in order {
        let was = old.and_then(|o| o.get(&name));
        let gave = f.remove(&name).filter(|g| given && Some(g) != was);
        let now = value(fields, &name, &formula, f).unwrap_or(None);
        if gave.is_some() && gave != now {
            let text = fields.get(&name).and_then(crate::fields::formula).unwrap_or_default();
            return Err(Error::Rule(format!("{name} is a formula ({text}): the store writes it, and a write of {table} gives it no other value")));
        }
        if let Some(v) = now {
            f.insert(name, v);
        }
    }
    Ok(())
}

/// What `formula`, field `name`'s, is of a record's fields `f`: none
/// where it is `null`; an error where it cannot be worked out.
fn value(fields: &Map<String, Value>, name: &str, formula: &Formula, f: &Map<String, Value>) -> Result<Option<Value>, String> {
    let v = formula.eval(f)?;
    // (An index's entry holds so much of a text.)
    match (&v, fields.get(name).and_then(crate::fields::wants_index)) {
        (Some(v), Some(_)) if crate::fields::too_long(v).is_some() => {
            Err(format!("the text is longer than an index holds ({} bytes): give the field \"index\": false to keep it", crate::fields::INDEXED_BYTES))
        }
        _ => Ok(v),
    }
}

/// What field `name`'s formula is of a record with the fields `f`, the
/// table's other formulas worked out first: for a rule's sample.
pub fn sample(fields: &Map<String, Value>, name: &str, f: &Map<String, Value>) -> Result<Option<Value>, String> {
    let order = ordered(fields)?;
    let mut f = f.clone();
    for (n, formula) in order {
        f.remove(&n);
        let v = value(fields, &n, &formula, &f);
        if n == name {
            return v;
        }
        if let Ok(Some(v)) = v {
            f.insert(n, v);
        }
    }
    Ok(None)
}
