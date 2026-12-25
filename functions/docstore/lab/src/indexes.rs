//! The indexes of a table's fields (matt, 2026-12-25: "let's index field
//! with opt-outs", and of a long value "refuse it, cap length to 1KB
//! unless index is dropped"; `DOCSTORE.md`, "Indexes").
//!
//! Every field of a table has an index, unless its rule says `"index":
//! false` (`fields`; `"unique": true` is an index too, that refuses a
//! second record with a value). A table's first record names its
//! fields' indexes, ready (`tables`), and every write keeps them, in its
//! own transaction. What is done here, in the background ([`step`]), is
//! the rest: a field first seen in a table that has records, a rule
//! that says index again, a table from before fields had indexes. The
//! records there already are given their entries
//! [`crate::docs::BUILD_BATCH`] a transaction, how far it has come kept
//! in the database, so a node that stops loses a batch at most and any
//! node goes on, and the indexes of one table that are waiting are
//! filled in one reading of its records. A batch that a write to one of
//! its records undoes is done again; a record made meanwhile undoes
//! none (its own write gives it its entries), so a table that grows
//! without end is still built to its end. Until an index is ready no
//! query reads by it (`describe` says `"building": true`).
//!
//! What an index is for: a filter on its field (an equality, `in`, a
//! range) reads the records that match and no others, and a page sorted
//! by its field, lowest first, reads that page and no more. What it
//! costs: an entry beside each record's write (the same put of the log)
//! and the entries' bytes in the tenant's storage, so a table's records
//! take about twice the room; and a value of the field is at most
//! [`crate::fields::INDEXED_BYTES`] (`fields::apply` refuses a longer
//! one). A table has at most [`MAX_INDEXES`]: a field first seen after
//! that has none, until another's is taken off.
//!
//! An index that cannot be built (a record there already has a longer
//! value; the tenant's storage is full) is dropped and its field's rule
//! says `"index": false` and why (`"indexRefused"`). A rule that says
//! `"index": false` has its index dropped here.
//!
//! The state here is one node's memory: the tables whose catalog a call
//! saw to differ from its rules, or left so, told once the call has
//! committed (`log::Txn::note_index_work`: before then the catalog is as
//! it was, and a step would find nothing to do). Lost at a restart, and
//! told again by the next call on the table.

use alloc::collections::{BTreeMap, VecDeque};
use core::cell::RefCell;

use serde_json::Value;

use crate::docs::{Built, IndexSpec};
use crate::keys::Space;
use crate::log::Db;
use crate::prelude::*;
use crate::store::Env;
use crate::Error;

/// The indexes a table has at most (unique ones among them): each is an
/// entry more beside every record written.
pub const MAX_INDEXES: usize = 32;
/// How long a table whose indexes could not be worked on is left alone.
pub const RETRY_MS: u64 = 60_000;
/// A batch of a build waits while this many of the node's commits do:
/// the calls come first.
pub const BUSY: usize = 32;
/// The tables remembered at once.
const REMEMBERED: usize = 1024;

/// How a query uses an index.
#[derive(Debug, Clone)]
pub struct IndexOpts {
    /// The most ids a query takes from an index when it needs every match
    /// before the first (to sort them, or to give them in id order); past
    /// it, it reads the documents in order, as with no index.
    pub ids: usize,
}

impl Default for IndexOpts {
    fn default() -> Self {
        IndexOpts { ids: 4096 }
    }
}

/// (the space's prefix, the table)
type Key = (Vec<u8>, String);

#[derive(Default)]
struct State {
    spaces: BTreeMap<Vec<u8>, Space>,
    /// Tables whose indexes are not what their rules declare, first come
    /// first.
    tables: VecDeque<Key>,
    /// Tables that could not be worked on: not before this time (ms).
    failed: BTreeMap<Key, u64>,
    /// What a step did beyond the one thing it answers.
    done: VecDeque<Did>,
}

/// The tables one node's calls saw with work for [`step`].
#[derive(Default)]
pub struct Work {
    s: RefCell<State>,
}

/// What [`step`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Did {
    /// A field's index is ready: every record has its entry.
    Built { tenant: String, db: String, table: String, field: String },
    /// A field's index, which its rule no longer asks for, is gone.
    Dropped { tenant: String, db: String, table: String, field: String },
    /// A field's index could not be built, and its rule says `"index":
    /// false`; or (no field) the table could not be worked on, and is
    /// left alone a while.
    NotBuilt { tenant: String, db: String, table: String, field: String, why: String },
    /// A field's unique rule holds of every record: its index is ready.
    Unique { tenant: String, db: String, table: String, field: String },
    /// A field's unique rule could not be kept, and was taken off.
    NotUnique { tenant: String, db: String, table: String, field: String, why: String },
    /// A step towards one of those: a batch of a build, an index named.
    Some,
}

impl Work {
    /// A call saw that `table`'s indexes are not what its rules declare
    /// (`docs::Catalog::index_work`).
    pub fn look(&self, sp: &Space, table: &str) {
        let k = (sp.prefix().to_vec(), table.to_string());
        let mut s = self.s.borrow_mut();
        if s.tables.contains(&k) || s.tables.len() >= REMEMBERED {
            return;
        }
        s.spaces.entry(sp.prefix().to_vec()).or_insert_with(|| sp.clone());
        s.tables.push_back(k);
    }

    /// Is there anything for [`step`] to do?
    pub fn pending(&self) -> bool {
        let s = self.s.borrow();
        !s.tables.is_empty() || !s.done.is_empty()
    }
}

/// A field as a table's user knows it (`f.Status` is `Status`).
fn shown(field: &str) -> String {
    field.strip_prefix("f.").unwrap_or(field).to_string()
}

/// What one look at a table did.
enum Looked {
    /// Its indexes are what its rules declare.
    Nothing,
    /// A step taken; there may be more.
    Step(Vec<Did>),
    /// The node is busy with its calls: later.
    Later,
}

/// Field `name`'s rule no longer asks for the index that could not
/// be, and says why: `unique` comes off (the field has a plain index,
/// like any, if it was only that two records share a value: `shared`),
/// or the rule says `"index": false`.
async fn refuse<E: Env>(db: &Db<E>, sp: &Space, table: &str, name: &str, unique: bool, shared: bool, why: &str) {
    // Lost to an error: the index is asked for again, and refused again.
    let _ = crate::docs::run(&db.inner, sp, async |t| {
        let mut c = t.catalog(table).await?;
        let Some(Value::Object(r)) = c.fields.as_mut().and_then(|f| f.get_mut(name)) else { return Ok(()) };
        // (Not the rule the index was begun for: left as it is.)
        if crate::fields::wants_index(&Value::Object(r.clone())) != Some(unique) {
            return Ok(());
        }
        if unique {
            r.remove("unique");
            r.insert("uniqueRefused".into(), Value::String(why.into()));
        }
        if !(unique && shared) {
            r.insert("index".into(), Value::Bool(false));
            r.insert("indexRefused".into(), Value::String(why.into()));
        }
        t.put_catalog(table, &c)
    })
    .await;
}

/// This making of an index cannot be: it is dropped, and its field's
/// rule says why.
async fn refused<E: Env>(db: &Db<E>, sp: &Space, table: &str, i: &IndexSpec, e: &Error) -> Did {
    let (tenant, dbn, field) = (sp.tenant().to_string(), sp.db().to_string(), shown(&i.field));
    let why = match e {
        Error::Duplicate(m) => format!("two records have {}", m.strip_prefix("f.").unwrap_or(m).split(" while building ").next().unwrap_or(m)),
        Error::Rule(m) => m.clone(),
        e => format!("{e:?}"),
    };
    if let Ok(coll) = db.collection(sp, table) {
        let _ = coll.drop_made(&i.name, Some(i.made)).await;
    }
    refuse(db, sp, table, &field, i.unique, matches!(e, Error::Duplicate(_)), &why).await;
    if i.unique {
        Did::NotUnique { tenant, db: dbn, table: table.to_string(), field, why }
    } else {
        Did::NotBuilt { tenant, db: dbn, table: table.to_string(), field, why }
    }
}

/// One step of making `table`'s indexes what its rules declare.
async fn look<E: Env>(db: &Db<E>, sp: &Space, table: &str) -> Result<Looked, Error> {
    let cat = crate::docs::run(&db.inner, sp, async |t| t.catalog(table).await).await?;
    let Some(fields) = cat.fields.as_ref() else { return Ok(Looked::Nothing) };
    let coll = db.collection(sp, table)?;
    let (tenant, dbn) = (sp.tenant().to_string(), sp.db().to_string());
    let of = |i: &IndexSpec| i.field.strip_prefix("f.").map(String::from);
    // One no rule asks for, or of the other kind: gone (a unique one
    // that is whole stays as a plain one: its entries are the same).
    for i in &cat.indexes {
        let Some(name) = of(i) else { continue };
        match (fields.get(&name).and_then(crate::fields::wants_index), i.unique) {
            (Some(u), have) if u == have => {}
            (Some(false), true) if i.ready => {
                let (n, made) = (i.name.clone(), i.made);
                crate::docs::run(&db.inner, sp, async |t| {
                    let mut c = t.catalog(table).await?;
                    if let Some(i) = c.indexes.iter_mut().find(|i| i.name == n && i.made == made && i.unique) {
                        i.unique = false;
                        t.put_catalog(table, &c)?;
                    }
                    Ok(())
                })
                .await?;
                return Ok(Looked::Step(Vec::new()));
            }
            (want, _) => {
                coll.drop_made(&i.name, Some(i.made)).await?;
                let dropped = Did::Dropped { tenant, db: dbn, table: table.to_string(), field: name };
                return Ok(Looked::Step(if want.is_none() { vec![dropped] } else { Vec::new() }));
            }
        }
    }
    // One a rule asks for that is not there: named, so that writes keep
    // it from here.
    for (name, r) in fields {
        let Some(unique) = crate::fields::wants_index(r) else { continue };
        if !cat.indexes.iter().any(|i| of(i).as_deref() == Some(name.as_str())) {
            coll.begin_index(&format!("f.{name}"), unique).await?;
            return Ok(Looked::Step(Vec::new()));
        }
    }
    // Those not ready: a batch of their records.
    if !cat.indexes.iter().any(|i| !i.ready) {
        return Ok(Looked::Nothing);
    }
    if db.inner.waiting() >= BUSY {
        return Ok(Looked::Later);
    }
    let spec = |name: &str, made: Option<u64>| cat.indexes.iter().find(|i| i.name == name && made.is_none_or(|m| i.made == m));
    match coll.build_step().await {
        Ok(Built::More) => Ok(Looked::Step(Vec::new())),
        Ok(Built::Ready(names)) => Ok(Looked::Step(
            names
                .iter()
                .filter_map(|n| spec(n, None))
                .map(|i| {
                    let (table, field) = (table.to_string(), shown(&i.field));
                    if i.unique {
                        Did::Unique { tenant: tenant.clone(), db: dbn.clone(), table, field }
                    } else {
                        Did::Built { tenant: tenant.clone(), db: dbn.clone(), table, field }
                    }
                })
                .collect(),
        )),
        Ok(Built::Refused { name, made, why }) => match spec(&name, Some(made)) {
            Some(i) => Ok(Looked::Step(vec![refused(db, sp, table, i, &why).await])),
            None => Ok(Looked::Step(Vec::new())),
        },
        // The tenant has no room for the entries: none of those being
        // built can be.
        Err(e @ (Error::Quota(_) | Error::Limit(_))) => {
            let mut did = Vec::new();
            for i in cat.indexes.iter().filter(|i| !i.ready) {
                did.push(refused(db, sp, table, i, &e).await);
            }
            Ok(Looked::Step(did))
        }
        Err(e) => Err(e),
    }
}

/// Do one thing towards the indexes the tables' rules declare: name one,
/// a batch of a build, drop one no longer asked for. None: nothing to
/// do. Call it now and then, beside the calls.
pub async fn step<E: Env>(db: &Db<E>) -> Option<Did> {
    loop {
        let (sp, k) = {
            let mut s = db.inner.indexes.s.borrow_mut();
            if let Some(d) = s.done.pop_front() {
                return Some(d);
            }
            let k = s.tables.pop_front()?;
            let now = db.inner.tree.env.unix_ms();
            if s.failed.get(&k).is_some_and(|until| now < *until) {
                continue;
            }
            s.failed.remove(&k);
            match s.spaces.get(&k.0).cloned() {
                Some(sp) => (sp, k),
                None => continue,
            }
        };
        match look(db, &sp, &k.1).await {
            Ok(Looked::Nothing) => {
                let mut s = db.inner.indexes.s.borrow_mut();
                if !s.tables.iter().any(|t| t.0 == k.0) {
                    s.spaces.remove(&k.0);
                }
            }
            Ok(Looked::Step(did)) => {
                let mut s = db.inner.indexes.s.borrow_mut();
                // More to do, after the other tables' turns.
                s.tables.push_back(k);
                s.done.extend(did);
                return Some(s.done.pop_front().unwrap_or(Did::Some));
            }
            Ok(Looked::Later) => {
                db.inner.indexes.s.borrow_mut().tables.push_back(k);
                return None;
            }
            // The store, or others' writes: left alone a while, then
            // asked again by the next call on the table.
            Err(e) => {
                let now = db.inner.tree.env.unix_ms();
                let mut s = db.inner.indexes.s.borrow_mut();
                if s.failed.len() >= REMEMBERED {
                    s.failed.clear();
                }
                s.failed.insert(k.clone(), now.saturating_add(RETRY_MS));
                return Some(Did::NotBuilt { tenant: sp.tenant().to_string(), db: sp.db().to_string(), table: k.1, field: String::new(), why: format!("{e:?}") });
            }
        }
    }
}
