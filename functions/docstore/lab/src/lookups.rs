//! Lookup fields (matt, 2026-12-25: "can we add the lookup thing", and
//! of when it is brought up to date "background updates, if we were
//! just going to fetch at query time why have an explicit lookup";
//! `DOCSTORE.md`, "Lookup fields").
//!
//! A field whose rule has `"lookup": {"link": "Customer", "field":
//! "Name"}` (`fields`) keeps, on each record, the `Name` of the record
//! its `Customer` link names (`links`). It is a stored field like any
//! other: a filter on it, a page sorted by it, its index, a rollup
//! grouped by it and a Parquet file all read it from the record, with
//! no join. Where the link holds one id the field is that record's
//! value; where it holds a list, the list of their values, in the
//! link's order (a value that is itself a list gives its items). A
//! linked record without the field gives nothing, and a record that
//! links to none has no value.
//!
//! The store writes it, at two moments:
//!
//! * As the record is made, and as its link is written: in that
//!   write's own transaction, from the linked records as they are.
//! * When a linked record's field changes: the write of the linked
//!   record notes it in the database (a key of its own, in the same
//!   commit), and the node's task ([`step`]) goes through the records
//!   that link to it, by the link field's index, [`BATCH`] a
//!   transaction, and writes each its new value. Until it has, those
//!   records hold the value as it was: a lookup is at most as old as
//!   the task is behind (`describe` says `"refreshing": true` of the
//!   field while a note is waiting). A note is kept until its records
//!   are done, whichever node does them and whatever stops on the way;
//!   a field that changes again meanwhile begins the note again.
//!
//! A lookup set on a table that has records, or changed, is filled the
//! same way, the table's records a batch a transaction.
//!
//! A write may give a lookup field the value it has (a record given
//! back as it was read); any other value is refused (`Rule`): the field
//! is the store's. A text too long for the field's index
//! (`fields::INDEXED_BYTES`) is left out of it; give the field
//! `"index": false` to keep such values.
//!
//! What is not done: a lookup of a field that is itself a lookup (two
//! links away), which is refused when either rule is set.

use alloc::collections::{BTreeMap, VecDeque};
use core::cell::{Cell, RefCell};

use serde_json::{json, Map, Value};

use crate::docs::{Catalog, FindOpts};
use crate::keys::Space;
use crate::log::{Db, Txn};
use crate::prelude::*;
use crate::store::Env;
use crate::Error;

/// The lookup fields a table has, at most: each is a read of the linked
/// records as a record's link is written.
pub const MAX_LOOKUPS: usize = 16;
/// The records one transaction of the task brings up to date (as a
/// rollup's build takes: a node's commits are paced, so the task goes
/// about as fast as a batch a commit) ...
pub const BATCH: usize = 500;
/// ... or fewer: no more are begun once it has written this much.
pub const BATCH_BYTES: u64 = 1 << 20;
/// How long a database whose notes could not be worked on, or that had
/// none, is left alone by the calls that would have it looked at again.
pub const RETRY_MS: u64 = 60_000;
/// A batch waits while this many of the node's commits do.
pub const BUSY: usize = 32;
const REMEMBERED: usize = 1024;

const KIND: u8 = b'l';

/// Where the notes of a database are.
fn notes(s: &Space) -> Vec<u8> {
    s.kind_prefix(KIND)
}

/// The note that record `id` of `table` changed a field that is looked
/// up.
fn record_note(s: &Space, table: &str, id: &str) -> Vec<u8> {
    let mut k = record_notes(s, table);
    k.extend_from_slice(id.as_bytes());
    k
}

fn record_notes(s: &Space, table: &str) -> Vec<u8> {
    let mut k = notes(s);
    k.push(b'r');
    k.extend_from_slice(table.as_bytes());
    k.push(0);
    k
}

/// The note that `table`'s lookup fields are to be filled, of every
/// record.
fn table_note(s: &Space, table: &str) -> Vec<u8> {
    let mut k = notes(s);
    k.push(b't');
    k.extend_from_slice(table.as_bytes());
    k.push(0);
    k
}

/// The lookup fields among `fields` (a catalog's): (field, the link
/// field it goes through, the linked record's field).
pub fn of(fields: &Map<String, Value>) -> Vec<(String, String, String)> {
    fields.iter().filter_map(|(name, r)| crate::fields::lookup(r).map(|(l, f)| (name.clone(), l.to_string(), f.to_string()))).collect()
}

/// What [`step`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Did {
    /// A table's lookup fields are filled, of every record.
    Filled { tenant: String, db: String, table: String },
    /// The records that link to a record hold its fields as they are
    /// now.
    Refreshed { tenant: String, db: String, table: String, id: String },
    /// A record whose lookups could not be written (the write is one
    /// the store refuses: `why`) and are left as they were.
    Skipped { tenant: String, db: String, table: String, id: String, why: String },
    /// A database's notes could not be worked on, and are left a while.
    Failed { tenant: String, db: String, why: String },
    /// A batch towards one of those.
    Some,
}

#[derive(Default)]
struct State {
    spaces: BTreeMap<Vec<u8>, Space>,
    /// Databases that may have notes, first come first.
    queue: VecDeque<Vec<u8>>,
    /// When a database was last found with no note, or failed (ms).
    looked: BTreeMap<Vec<u8>, u64>,
}

/// The databases one node's calls saw with lookups to bring up to date:
/// its memory, lost at a restart, and told again by the calls on their
/// tables. The notes themselves are in the database.
#[derive(Default)]
pub struct Work {
    s: RefCell<State>,
}

impl Work {
    /// A note was written in `sp`.
    pub fn look(&self, sp: &Space) {
        let mut s = self.s.borrow_mut();
        let k = sp.prefix().to_vec();
        if s.queue.contains(&k) || s.queue.len() >= REMEMBERED {
            return;
        }
        s.spaces.entry(k.clone()).or_insert_with(|| sp.clone());
        s.queue.push_back(k);
    }

    /// A call read a table of `sp` that has lookups, or is looked up:
    /// there may be notes another node, or this one before it began
    /// again, left. Looked for once in a while.
    pub fn may_look(&self, sp: &Space, now: u64) {
        let fresh = self.s.borrow().looked.get(sp.prefix()).is_some_and(|at| now < at.saturating_add(RETRY_MS));
        if !fresh {
            self.look(sp);
        }
    }

    /// Is there anything for [`step`] to do?
    pub fn pending(&self) -> bool {
        !self.s.borrow().queue.is_empty()
    }
}

impl<E: Env> Txn<E> {
    /// What a lookup of `source` through a link to `target` that holds
    /// `link` is: the linked record's value, or the list of the linked
    /// records' values. `indexed`: the lookup field has an index, which
    /// holds no text longer than `fields::INDEXED_BYTES`.
    async fn looked_up(&mut self, target: &str, link: Option<&Value>, source: &str, indexed: bool) -> Result<Option<Value>, Error> {
        let Some(link) = link else { return Ok(None) };
        let Some(ids) = crate::links::ids(link) else { return Ok(None) };
        // (What an index's entry holds: a longer text is left out.)
        let fits = |v: &Value| !indexed || crate::fields::entry_bytes(v) <= crate::fields::INDEXED_BYTES;
        let (mut vals, mut list) = (Vec::new(), link.is_array());
        for id in ids {
            let Some((doc, _)) = self.get_versioned_doc(target, &Value::String(id.into())).await? else { continue };
            match doc.get("f").and_then(|f| f.get(source)) {
                Some(Value::Array(a)) => {
                    list = true;
                    vals.extend(a.iter().filter(|v| fits(v)).cloned());
                }
                Some(v) if !v.is_null() && fits(v) => vals.push(v.clone()),
                _ => {}
            }
        }
        Ok(match list {
            true => (!vals.is_empty()).then_some(Value::Array(vals)),
            false => vals.pop(),
        })
    }

    /// The lookup fields of a record of `table` (whose catalog has
    /// `fields`) being written with the fields `f`, which were `old`:
    /// each as the linked records are now where the record is made or
    /// its link changes, else as it was. A value given that is neither
    /// is refused.
    pub(crate) async fn set_lookups(&mut self, table: &str, fields: &Map<String, Value>, old: Option<&Map<String, Value>>, f: &mut Map<String, Value>) -> Result<(), Error> {
        for (name, link, source) in of(fields) {
            // (Its link's rule gone: a field like any other.)
            let Some((target, _)) = fields.get(&link).and_then(crate::fields::link) else { continue };
            let was = old.and_then(|o| o.get(&name)).cloned();
            let given = f.get(&name).filter(|g| Some(*g) != was.as_ref()).cloned();
            let linked = f.get(&link).cloned();
            let now = if old.is_none() || linked.as_ref() != old.and_then(|o| o.get(&link)) || given.is_some() {
                let indexed = fields.get(&name).is_some_and(|r| crate::fields::wants_index(r).is_some());
                self.looked_up(target, linked.as_ref(), &source, indexed).await?
            } else {
                was
            };
            if given.is_some() && given != now {
                return Err(Error::Rule(format!("{name} is a lookup, {source} of the record of {target} that {link} links to: the store writes it, and a write of {table} gives it no other value")));
            }
            match now {
                Some(v) => f.insert(name, v),
                None => f.remove(&name),
            };
        }
        Ok(())
    }

    /// Record `new` of `table` (whose catalog is `cat`) was `old`: if a
    /// field that a linking table looks up changed, a note that the
    /// records linking to it are to be brought up to date.
    pub(crate) fn note_lookups(&mut self, table: &str, cat: &Catalog, old: &Value, new: &Value) -> Result<(), Error> {
        let of = |d: &Value, k: &str| d.get("f").and_then(|f| f.get(k)).cloned();
        let changed = cat.linked.iter().flat_map(|l| l.lookups.iter()).any(|s| of(old, s) != of(new, s));
        let Some(id) = new["_id"].as_str().filter(|_| changed) else { return Ok(()) };
        let sp = self.sp()?.clone();
        // (Its number: a batch that began on the note before finds
        // another in its place, and begins again.)
        let n = self.db().tree.env.random();
        self.put(record_note(&sp, table, id), serde_json::to_vec(&json!({"table": table, "id": id, "n": n})).unwrap_or_default())?;
        self.after_commit(move |db| db.lookups.look(&sp));
        Ok(())
    }

    /// `table`'s lookup fields are to be filled, of every record there
    /// is: a note for the task.
    pub(crate) fn note_fill(&mut self, table: &str) -> Result<(), Error> {
        let sp = self.sp()?.clone();
        let n = self.db().tree.env.random();
        self.put(table_note(&sp, table), serde_json::to_vec(&json!({"table": table, "n": n})).unwrap_or_default())?;
        self.after_commit(move |db| db.lookups.look(&sp));
        Ok(())
    }

    /// A call read `cat`, a table's catalog: if the table has lookups or
    /// is looked up, the node's task looks for notes once in a while.
    pub(crate) fn lookup_work(&mut self, cat: &Catalog) -> Result<(), Error> {
        let has = cat.linked.iter().any(|l| !l.lookups.is_empty()) || cat.fields.as_ref().is_some_and(|f| f.values().any(|r| crate::fields::lookup(r).is_some() || crate::fields::auto(r).is_some() || crate::fields::formula(r).is_some()));
        if has {
            let sp = self.sp()?.clone();
            let now = self.db().tree.env.unix_ms();
            self.after_commit(move |db| db.lookups.may_look(&sp, now));
        }
        Ok(())
    }

    /// Is a note waiting that would change `table`'s lookup fields: its
    /// own fill, or (`targets`: the tables its lookups read) a record
    /// of one of those?
    pub(crate) async fn lookups_waiting(&mut self, table: &str, targets: &[String]) -> Result<bool, Error> {
        let sp = self.sp()?.clone();
        if self.get(&table_note(&sp, table)).await?.is_some() {
            return Ok(true);
        }
        for t in targets {
            let p = record_notes(&sp, t);
            if !self.scan(&p, &crate::keys::prefix_end(&p), 1, 1).await?.0.is_empty() {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Field `name` of `table` is a lookup of `now` where it was of
    /// `was` (each: the link field it goes through, the linked record's
    /// field; none: no lookup). The tables linked to note which of
    /// their fields are looked up, and a lookup that is new or changed
    /// is filled (was a note made for it: are there records?). `fields`: `table`'s rules as they will be. `cat`:
    /// `table`'s catalog, which its caller writes.
    pub(crate) async fn relookup(&mut self, table: &str, name: &str, was: Option<(String, String)>, now: Option<(String, String)>, fields: &Map<String, Value>, cat: &mut Catalog) -> Result<bool, Error> {
        if was == now {
            return Ok(false);
        }
        let lookups = of(fields);
        if let Some((link, source)) = &now {
            if lookups.len() > MAX_LOOKUPS {
                return Err(Error::Limit(format!("a table has at most {MAX_LOOKUPS} lookup fields")));
            }
            let Some((target, _)) = fields.get(link).and_then(crate::fields::link) else {
                return Err(Error::Invalid(format!("a lookup goes through a link field of its table, and {link} is not one of {table}'s: give it a rule with \"link\": {{\"table\": ...}} first")));
            };
            // (One link away: a lookup of a lookup would be two.)
            let tcat = if target == table { cat.clone() } else { self.catalog(target).await? };
            let trule = tcat.fields.as_ref().and_then(|f| f.get(source));
            if target != table && trule.is_some_and(|r| crate::fields::lookup(r).is_some()) || (target == table && fields.get(source).is_some_and(|r| crate::fields::lookup(r).is_some())) {
                return Err(Error::Invalid(format!("{source} of {target} is itself a lookup: a lookup keeps a field that is written, one link away")));
            }
            // (Nor a formula worked out of one.)
            if crate::formulas::from_lookup(if target == table { fields } else { tcat.fields.as_ref().unwrap_or(fields) }, source) {
                return Err(Error::Invalid(format!("{source} of {target} is a formula worked out of a lookup: a lookup keeps a field that is one link away")));
            }
            if cat.linked.iter().any(|l| l.lookups.iter().any(|s| s == name)) {
                return Err(Error::Invalid(format!("{name} is looked up by another table's lookup field: a lookup keeps a field that is written, one link away")));
            }
            let indexed = fields.get(name).is_some_and(|r| crate::fields::wants_index(r).is_some());
            let source_indexed = if target == table { fields.get(source) } else { trule }.is_none_or(|r| crate::fields::wants_index(r).is_some() || crate::fields::is_primary(r));
            if indexed && !source_indexed {
                return Err(Error::Invalid(format!(
                    "{source} of {target} has no index, so its text may be longer than an index holds ({} bytes): give this lookup \"index\": false as well",
                    crate::fields::INDEXED_BYTES
                )));
            }
        }
        // What each linked table is told is looked up through each link:
        // as the rules are now.
        let mut touched: Vec<String> = Vec::new();
        for (link, _) in was.iter().chain(now.iter()) {
            if !touched.contains(link) {
                touched.push(link.clone());
            }
        }
        for link in touched {
            let Some((target, _)) = fields.get(&link).and_then(crate::fields::link) else { continue };
            let mut sources: Vec<String> = lookups.iter().filter(|(_, l, _)| *l == link).map(|(_, _, s)| s.clone()).collect();
            sources.sort();
            sources.dedup();
            let mut other = if target == table { None } else { Some(self.catalog(target).await?) };
            let c = other.as_mut().unwrap_or(&mut *cat);
            match c.linked.iter_mut().find(|l| l.table == table && l.field == link) {
                Some(l) => l.lookups = sources,
                // (A link from before tables noted what links to them.)
                None if !sources.is_empty() => {
                    c.linked.push(crate::docs::LinkedFrom { table: table.to_string(), field: link.clone(), lookups: sources });
                    c.linked.sort();
                }
                None => {}
            }
            if let Some(o) = &other {
                self.put_catalog(target, o)?;
            }
        }
        // The records there are (none: nothing to fill).
        let p = self.sp()?.doc_prefix(table);
        let fill = now.is_some() && !self.scan(&p, &crate::keys::prefix_end(&p), 1, 1).await?.0.is_empty();
        if fill {
            self.note_fill(table)?;
        }
        Ok(fill)
    }

    /// The lookup fields of the record that is document `doc` of
    /// `table`, as the records it links to are now, and its formula
    /// fields: written, if any differs. Was it?
    async fn refresh(&mut self, table: &str, doc: &Value) -> Result<bool, Error> {
        let cat = self.catalog(table).await?;
        let Some(fields) = cat.fields.as_ref() else { return Ok(false) };
        let mut new = doc.clone();
        if !new.get("f").is_some_and(Value::is_object) {
            return Ok(false);
        }
        for (name, link, source) in of(fields) {
            let Some(f) = new.get_mut("f").and_then(Value::as_object_mut) else { continue };
            let Some((target, _)) = fields.get(&link).and_then(crate::fields::link) else { continue };
            let indexed = fields.get(&name).is_some_and(|r| crate::fields::wants_index(r).is_some());
            let linked = f.get(&link).cloned();
            match self.looked_up(target, linked.as_ref(), &source, indexed).await? {
                Some(v) => f.insert(name, v),
                None => f.remove(&name),
            };
        }
        // ... the fields that show its details (`details`), and its
        // formulas, of those (`formulas`).
        self.set_details(table, fields, Some(doc), &mut new, true).await?;
        if let Some(f) = new.get_mut("f").and_then(Value::as_object_mut) {
            crate::formulas::set(table, fields, doc.get("f").and_then(Value::as_object), f, false)?;
        }
        if new == *doc {
            return Ok(false);
        }
        self.put_record_as(table, Some(doc), &mut new, true).await?;
        Ok(true)
    }

    /// A batch of the first note of the database, `most` records of it
    /// (fewer if they are big): what was done, or None if there is no
    /// note. `skip`: the batch's records are passed over, left as they
    /// are. `refused` is set where the error is of a record's write,
    /// one the store refuses as it would a call's.
    async fn note_step(&mut self, most: usize, skip: bool, refused: &Cell<bool>) -> Result<Option<Did>, Error> {
        let sp = self.sp()?.clone();
        let p = notes(&sp);
        let Some((key, _)) = self.scan_keys(&p, &crate::keys::prefix_end(&p), 1, 1).await?.0.into_iter().next() else { return Ok(None) };
        // (Read as a key of its own: a write of the note meanwhile and
        // this batch do not both commit.)
        let Some(b) = self.get(&key).await? else { return Ok(Some(Did::Some)) };
        let mut note: Value = serde_json::from_slice(&b).map_err(|e| Error::Corrupt(format!("a lookup's note: {e}")))?;
        let table = note["table"].as_str().unwrap_or_default().to_string();
        let (tenant, db) = (sp.tenant().to_string(), sp.db().to_string());
        let id = note.get("id").and_then(Value::as_str).map(String::from);
        // Where its records are: a table's fill, the table's; a
        // record's, the records that link to it, by each link whose
        // table looks a field of it up (read by the link's index).
        let places: Vec<(String, Value)> = match &id {
            None => vec![(table.clone(), json!({}))],
            Some(id) => self.catalog(&table).await?.linked.into_iter().filter(|l| !l.lookups.is_empty()).map(|l| (l.table, json!({ format!("f.{}", l.field): {"$eq": id} }))).collect(),
        };
        // Each in the order of its records' ids, from where the note
        // has come to.
        let mut at = note.get("link").and_then(Value::as_u64).unwrap_or(0) as usize;
        let mut from = note.get("after").and_then(Value::as_str).map(String::from);
        let (mut left, mut skipped) = (most, None);
        while at < places.len() && left > 0 && self.used.write_bytes < BATCH_BYTES {
            let (t, q) = &places[at];
            let q = match &from {
                Some(a) => json!({"$and": [q, {"_id": {"$gt": a}}]}),
                None => q.clone(),
            };
            let docs = self.find(t, &q, &FindOpts { sort: Some(json!([["_id", 1]])), limit: Some(left + 1), ..FindOpts::default() }).await?;
            let mut done = 0;
            for d in docs.iter().take(left) {
                match skip {
                    true => skipped = Some((t.clone(), d["_id"].as_str().unwrap_or_default().to_string())),
                    false => {
                        if let Err(e) = self.refresh(t, d).await {
                            refused.set(matches!(e, Error::Rule(_) | Error::Limit(_) | Error::Invalid(_) | Error::Duplicate(_)));
                            return Err(e);
                        }
                    }
                }
                done += 1;
                from = d["_id"].as_str().map(String::from);
                if self.used.write_bytes >= BATCH_BYTES {
                    break;
                }
            }
            left -= done;
            if done == docs.len() {
                // The last of this place.
                at += 1;
                from = None;
            } else {
                left = 0;
            }
        }
        let did = match skipped {
            Some((table, id)) => Did::Skipped { tenant: tenant.clone(), db: db.clone(), table, id, why: String::new() },
            None => Did::Some,
        };
        if at < places.len() {
            note["link"] = json!(at);
            note["after"] = json!(from);
            self.put(key, serde_json::to_vec(&note).unwrap_or_default())?;
            return Ok(Some(did));
        }
        self.del(key)?;
        Ok(Some(match (did, id) {
            (Did::Some, Some(id)) => Did::Refreshed { tenant, db, table, id },
            (Did::Some, None) => Did::Filled { tenant, db, table },
            (did, _) => did,
        }))
    }
}

/// Do one thing towards the lookups being as the linked records are: a
/// batch of the records a note is of. None: nothing to do. Call it now
/// and then, beside the calls.
pub async fn step<E: Env>(db: &Db<E>) -> Option<Did> {
    loop {
        let (sp, k) = {
            let mut s = db.inner.lookups.s.borrow_mut();
            let k = s.queue.pop_front()?;
            match s.spaces.get(&k).cloned() {
                Some(sp) => (sp, k),
                None => continue,
            }
        };
        if db.inner.waiting() >= BUSY {
            db.inner.lookups.s.borrow_mut().queue.push_back(k);
            return None;
        }
        let now = db.inner.tree.env.unix_ms();
        // (A record's write that the store refuses, as it would a
        // call's: to see which record's it is, they are written one at
        // a time; and that one is passed over, so that the rest are
        // brought up to date.)
        let refused = Cell::new(false);
        let batch = async |most: usize, skip: bool| {
            refused.set(false);
            crate::docs::run(&db.inner, &sp, async |t| t.note_step(most, skip, &refused).await).await
        };
        let mut r = batch(BATCH, false).await;
        if refused.get() {
            r = batch(1, false).await;
        }
        if let (true, Err(e)) = (refused.get(), &r) {
            let why = format!("{e}");
            r = batch(1, true).await.map(|d| match d {
                Some(Did::Skipped { tenant, db, table, id, .. }) => Some(Did::Skipped { tenant, db, table, id, why }),
                d => d,
            });
        }
        let mut s = db.inner.lookups.s.borrow_mut();
        if s.looked.len() >= REMEMBERED {
            s.looked.clear();
        }
        match r {
            Ok(None) => {
                s.looked.insert(k.clone(), now);
                if !s.queue.contains(&k) {
                    s.spaces.remove(&k);
                }
            }
            Ok(Some(did)) => {
                // More to do, after the other databases' turns.
                if !s.queue.contains(&k) {
                    s.queue.push_back(k);
                }
                return Some(did);
            }
            Err(e) => {
                if !s.queue.contains(&k) {
                    s.spaces.remove(&k);
                }
                s.looked.insert(k, now);
                return Some(Did::Failed { tenant: sp.tenant().to_string(), db: sp.db().to_string(), why: format!("{e:?}") });
            }
        }
    }
}
