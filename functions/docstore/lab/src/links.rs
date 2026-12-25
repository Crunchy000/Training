//! Links between tables (matt, 2026-12-25: "linked records sound like
//! foreign keys, we probably need those too"; `DOCSTORE.md`, "Links").
//!
//! A field whose rule has `link` (`fields`) holds the id of a record of
//! the table it names, or a list of ids (at most [`MAX_LINKS`], none
//! twice; an empty list is an empty field). Nothing else is set up: the
//! field has its index like any other, and a filter on it (`{"Customer":
//! "rec..."}`) finds the records that link to one, whether each holds
//! one id or a list.
//!
//! * A write that gives the field an id it did not have is refused
//!   (`Rule`) unless a record of that id is there: read in the write's
//!   own transaction, so a delete of that record at the same time and
//!   this write cannot both commit.
//! * A delete of a record looks for the records that link to it, by
//!   each link field's index, and does what the field's `onDelete`
//!   says: `refuse` (the delete is refused, and says which record links
//!   to it), `clear` (the id is taken out of the field) or `cascade`
//!   (the linking record is deleted too, and what links to it dealt
//!   with the same way). All in the delete's transaction, so a link
//!   written by these rules never names a record that is gone. One call
//!   clears or deletes at most [`MAX_UNLINK`] records this way: past
//!   that it is refused (`Limit`), to be done in parts.
//! * A select or a find that asks (`expand`: link fields' names) gives
//!   each record's linked records alongside it (`"linked": {"Customer":
//!   {the record}}`; a list for a field that holds a list), each read
//!   once a call.
//!
//! A rule holds of what is written from then on: ids a field held
//! before it was made a link are not looked up, and one that names no
//! record expands to nothing.
//!
//! Which fields link to a table is kept in that table's catalog
//! (`docs::Catalog::linked`), written when a link rule is set or taken
//! off: a delete reads it in the key it reads already. At most
//! [`MAX_LINKED_FROM`] fields link to one table.

use alloc::collections::{BTreeMap, BTreeSet, VecDeque};
use serde_json::{json, Map, Value};

use crate::docs::{Catalog, FindOpts, LinkedFrom};
use crate::log::Txn;
use crate::prelude::*;
use crate::store::Env;
use crate::Error;

/// The ids one link field of one record holds, at most.
pub const MAX_LINKS: usize = 100;
/// The link fields that link to one table, at most.
pub const MAX_LINKED_FROM: usize = 64;
/// The records one call's deletes clear or delete besides their own, at
/// most.
pub const MAX_UNLINK: usize = 1000;

/// The link fields among `fields` (a catalog's): (field, table linked
/// to).
pub fn of(fields: &Map<String, Value>) -> Vec<(String, String)> {
    fields.iter().filter_map(|(name, r)| Some((name.clone(), crate::fields::link(r)?.0.to_string()))).collect()
}

/// The ids a link field's value holds: its text, or a list's texts.
/// None: neither.
pub(crate) fn ids(v: &Value) -> Option<Vec<&str>> {
    match v {
        Value::String(s) => Some(vec![s.as_str()]),
        Value::Array(a) => a.iter().map(Value::as_str).collect(),
        _ => None,
    }
}

/// A link field's value without `id`: none if that leaves nothing.
fn without(v: &Value, id: &str) -> Option<Value> {
    match v {
        Value::Array(a) => {
            let rest: Vec<Value> = a.iter().filter(|x| x.as_str() != Some(id)).cloned().collect();
            (!rest.is_empty()).then_some(Value::Array(rest))
        }
        v if v.as_str() == Some(id) => None,
        v => Some(v.clone()),
    }
}

/// Records already read by a call's `expand`: (table, id) and the
/// record, if there is one.
pub(crate) type Seen = BTreeMap<(String, String), Option<Value>>;

impl<E: Env> Txn<E> {
    /// The link fields (`links`: field and table, [`of`]) of a record
    /// of `table` being written with the fields `f`, which were `old`:
    /// each id a field did not hold names a record that is there. An
    /// empty list is an empty field. `own`: the record's id (it may
    /// link to itself as it is made).
    pub(crate) async fn check_links(&mut self, table: &str, links: &[(String, String)], old: Option<&Map<String, Value>>, own: &Value, f: &mut Map<String, Value>) -> Result<(), Error> {
        for (name, target) in links {
            let was = old.and_then(|o| o.get(name));
            let Some(v) = f.get(name).filter(|v| Some(*v) != was) else { continue };
            let Some(now) = ids(v) else {
                return Err(Error::Rule(format!("{name} is a link to {target}: its value is a record's id, or a list of ids, not {v}")));
            };
            if now.is_empty() {
                f.remove(name);
                continue;
            }
            if now.len() > MAX_LINKS {
                return Err(Error::Limit(format!("{name} is a link to {target}, and holds at most {MAX_LINKS} ids: not {}", now.len())));
            }
            let had: BTreeSet<&str> = was.and_then(ids).unwrap_or_default().into_iter().collect();
            let mut all = BTreeSet::new();
            let mut new = Vec::new();
            for id in now {
                if !all.insert(id) {
                    return Err(Error::Rule(format!("{name} links to record {id:?} of {target} twice")));
                }
                if !had.contains(id) && !(target == table && own.as_str() == Some(id)) {
                    new.push(id.to_string());
                }
            }
            if new.is_empty() {
                continue;
            }
            let tcat = self.catalog(target).await?;
            for id in new {
                let there = crate::tables::id_of(tcat.fields.as_ref(), &id) && self.get_versioned_doc(target, &Value::String(id.clone())).await?.is_some();
                if !there {
                    return Err(Error::Rule(format!("{name} is a link to {target}, which has no record {id:?}")));
                }
            }
        }
        Ok(())
    }

    /// Field `name` of `table` links to `now` where it linked to `was`
    /// (none: no link): the tables' catalogs say which fields link to
    /// them. `cat`: `table`'s own, which its caller writes.
    pub(crate) async fn relink(&mut self, table: &str, name: &str, was: Option<&str>, now: Option<&str>, cat: &mut Catalog) -> Result<(), Error> {
        if was == now {
            return Ok(());
        }
        let me = |l: &LinkedFrom| l.table == table && l.field == name;
        for (target, add) in [(was, false), (now, true)] {
            let Some(target) = target else { continue };
            let mut other = if target == table { None } else { Some(self.catalog(target).await?) };
            let c = other.as_mut().unwrap_or(&mut *cat);
            c.linked.retain(|l| !me(l));
            if add {
                if c.linked.len() >= MAX_LINKED_FROM {
                    return Err(Error::Limit(format!("at most {MAX_LINKED_FROM} fields link to one table, and {target} has them")));
                }
                c.linked.push(LinkedFrom { table: table.to_string(), field: name.to_string(), lookups: Vec::new() });
                c.linked.sort();
            }
            if let Some(o) = &other {
                self.put_catalog(target, o)?;
            }
        }
        Ok(())
    }

    /// Record `id` of `table` is about to be deleted: the records that
    /// link to it are dealt with as their link fields' rules say
    /// (refused, cleared, or deleted, and what links to those the same
    /// way). `doomed`: the records this call deletes anyway, which
    /// refuse nothing and are left to their own turn; those deleted
    /// here join it. `left`: how many more records the call may clear
    /// or delete this way. What was done: (records deleted, `{"table",
    /// "id"}`; fields cleared, `{"table", "id", "field"}`).
    pub(crate) async fn unlink(&mut self, table: &str, id: &str, doomed: &mut BTreeSet<(String, String)>, left: &mut usize) -> Result<(Vec<Value>, Vec<Value>), Error> {
        let (mut deleted, mut cleared) = (Vec::new(), Vec::new());
        let mut queue = VecDeque::from([(table.to_string(), id.to_string(), false)]);
        while let Some((t, x, mine)) = queue.pop_front() {
            for LinkedFrom { table: from, field, .. } in self.catalog(&t).await?.linked {
                // (As the linking table's rules are now: the note in
                // this table's catalog may be of a table since dropped.)
                let fcat = self.catalog(&from).await?;
                let on = match fcat.fields.as_ref().and_then(|f| f.get(&field)).and_then(crate::fields::link) {
                    Some((target, on)) if target == t => on.to_string(),
                    _ => continue,
                };
                let q = json!({ format!("f.{field}"): {"$eq": x} });
                let hits = self.find(&from, &q, &FindOpts { limit: Some(*left + doomed.len() + 1), ..FindOpts::default() }).await?;
                for h in hits {
                    let Some(hid) = h["_id"].as_str().map(String::from) else { continue };
                    if doomed.contains(&(from.clone(), hid.clone())) {
                        continue;
                    }
                    if on == "refuse" {
                        return Err(Error::Rule(format!(
                            "record {x:?} of {t} is linked from {from} ({field} of record {hid:?}): delete or unlink that first, or give {field}'s link \"onDelete\": \"clear\" or \"cascade\""
                        )));
                    }
                    if *left == 0 {
                        return Err(Error::Limit(format!(
                            "deleting record {id:?} of {table} would clear or delete more than {MAX_UNLINK} records that link to it: unlink or delete those first, some a call"
                        )));
                    }
                    *left -= 1;
                    if on == "clear" {
                        let mut new = h.clone();
                        if let Some(f) = new.get_mut("f").and_then(Value::as_object_mut) {
                            match f.get(&field).and_then(|v| without(v, &x)) {
                                Some(rest) => f.insert(field.clone(), rest),
                                None => f.remove(&field),
                            };
                        }
                        self.put_record(&from, Some(&h), &mut new).await.map_err(|e| match e {
                            Error::Rule(m) => Error::Rule(format!("record {x:?} of {t} is linked from {from} ({field} of record {hid:?}), which cannot be cleared: {m}")),
                            e => e,
                        })?;
                        cleared.push(json!({"table": from, "id": hid, "field": field}));
                    } else {
                        doomed.insert((from.clone(), hid.clone()));
                        deleted.push(json!({"table": from, "id": hid}));
                        queue.push_back((from.clone(), hid, true));
                    }
                }
            }
            if mine {
                // (As it is now: a link of its own may have been cleared.)
                if let Some((old, _)) = self.get_versioned_doc(&t, &Value::String(x)).await? {
                    self.delete_record(&t, &old).await?;
                }
            }
        }
        Ok((deleted, cleared))
    }

    /// Are `expand`'s names link fields of `table` (whose catalog has
    /// `fields`)? Each with the table it links to.
    pub(crate) fn expanded(table: &str, fields: Option<&Map<String, Value>>, expand: &[String]) -> Result<Vec<(String, String)>, Error> {
        let mut out = Vec::new();
        for name in expand {
            crate::tables::check_field(name)?;
            match fields.and_then(|f| f.get(name)).and_then(crate::fields::link) {
                Some((target, _)) => out.push((name.clone(), target.to_string())),
                None => return Err(Error::Invalid(format!("expand takes link fields, and {name} is not one of {table}'s: give its rule \"link\": {{\"table\": ...}}"))),
            }
        }
        Ok(out)
    }

    /// The records document `doc` links to by the fields `links`
    /// ([`Txn::expanded`]): `{field: the record}`, or a list of records
    /// for a field that holds a list. An id that names no record gives
    /// none. `seen`: those the call has read.
    pub(crate) async fn linked(&mut self, links: &[(String, String)], doc: &Value, seen: &mut Seen) -> Result<Value, Error> {
        let mut out = Map::new();
        for (name, target) in links {
            let Some(v) = doc.get("f").and_then(|f| f.get(name)) else { continue };
            let Some(now) = ids(v) else { continue };
            let mut recs = Vec::new();
            for id in now {
                let k = (target.clone(), id.to_string());
                let rec = match seen.get(&k) {
                    Some(r) => r.clone(),
                    None => {
                        let r = self.get_versioned_doc(target, &Value::String(id.into())).await?.map(|(d, _)| crate::tables::record_json(&d, None));
                        seen.insert(k, r.clone());
                        r
                    }
                };
                recs.extend(rec);
            }
            match v {
                Value::Array(_) => out.insert(name.clone(), Value::Array(recs)),
                _ => out.insert(name.clone(), recs.pop().unwrap_or(Value::Null)),
            };
        }
        Ok(Value::Object(out))
    }
}
