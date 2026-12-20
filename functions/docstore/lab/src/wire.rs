//! The db task's document calls (`guest/linux/db/src/wire.rs`, the
//! entries with `"docs"`), served by the native store: the same request
//! and the same answer as when they run as SQL on SQLite, so a function's
//! runtime (`env.DOCS`, `lab_db`) needs no change.
//!
//! ```text
//! {"docs": "users", "insert": "[{\"name\": \"ada\"}]"}        rows: [[_id], ...]
//! {"docs": "users", "find": {...}, "sort": [["age", -1]], "skip": 0, "limit": 10}
//!                                                             rows: [[_id, "{...}"], ...] (the document's JSON text without _id)
//! {"docs": "users", "count": {...}}                           rows: [[n]]
//! {"docs": "users", "update": {...}, "with": {...}, "many": false, "upsert": false}
//!                                                             rows: [[matched, modified, upserted _id or null]]
//! {"docs": "users", "replace": {...}, "with": "{...}", "upsert": false}   as update
//! {"docs": "users", "delete": {...}, "many": false}           rows: [[deleted]]
//! {"docs": "users", "index": [["age", 1]], "unique": false}   rows: [[name]]
//! {"docs": "users", "drop_index": "age_1"}                    rows: [[0 or 1]]
//! {"docs": "users", "drop": true}                             rows: [[0 or 1]]
//! ```
//!
//! A batch of them is one transaction, all or nothing, as on SQLite;
//! except that an index made or dropped, or a collection dropped, is built
//! in steps of its own, and so is a batch alone.

use alloc::rc::Rc;
use serde_json::{json, Map, Value};

use crate::docs::{run, FindOpts};
use crate::keys::Space;
use crate::log::{Db, Txn};
use crate::prelude::*;
use crate::query;
use crate::store::Env;
use crate::Error;

/// The most entries in a batch (as the db task's `MAX_STATEMENTS`).
pub const MAX_ENTRIES: usize = 100;
/// The most documents a find answers.
pub const MAX_FIND: usize = 10_000;

/// One entry's answer, as the db task's `sql::Out`.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Out {
    pub columns: Vec<String>,
    pub rows: Vec<Vec<Value>>,
    pub changes: i64,
}

fn out(cols: &[&str], row: Vec<Value>, changes: i64) -> Out {
    Out { columns: cols.iter().map(|c| c.to_string()).collect(), rows: vec![row], changes }
}

fn bad(m: impl Into<String>) -> Error {
    Error::Invalid(m.into())
}

/// A parsed entry.
#[derive(Debug, Clone)]
enum Call {
    Insert(Vec<Value>),
    Find { filter: Value, sort: Option<Value>, skip: usize, limit: Option<usize> },
    Count(Value),
    Update { filter: Value, with: Value, many: bool, upsert: bool },
    Replace { filter: Value, with: Value, upsert: bool },
    Delete { filter: Value, many: bool },
    Index { field: String, unique: bool },
    DropIndex(String),
    Drop,
}

impl Call {
    /// Built in steps of its own (not inside a batch's transaction).
    fn alone(&self) -> bool {
        matches!(self, Call::Index { .. } | Call::DropIndex(_) | Call::Drop)
    }
}

fn parse(e: &Value) -> Result<(String, Call), Error> {
    let o = e.as_object().ok_or_else(|| bad("a document call is an object"))?;
    let coll = o.get("docs").and_then(Value::as_str).ok_or_else(|| bad("\"docs\" is the collection's name, a string"))?;
    crate::keys::check_name("collection", coll)?;
    const VERBS: &[&str] = &["insert", "find", "count", "update", "replace", "delete", "index", "drop_index", "drop"];
    let verbs: Vec<&str> = VERBS.iter().copied().filter(|v| o.contains_key(*v)).collect();
    let verb = match verbs.as_slice() {
        [v] => *v,
        [] => return Err(bad(format!("a document call says what to do: one of {}", VERBS.join(", ")))),
        _ => return Err(bad(format!("a document call does one thing, not {}", verbs.join(" and ")))),
    };
    let allowed: &[&str] = match verb {
        "find" => &["sort", "skip", "limit"],
        "update" => &["with", "many", "upsert"],
        "replace" => &["with", "upsert"],
        "delete" => &["many"],
        "index" => &["unique"],
        _ => &[],
    };
    for k in o.keys() {
        if k != "docs" && k != verb && !allowed.contains(&k.as_str()) {
            return Err(bad(format!("a {verb} call has no \"{k}\"")));
        }
    }
    let flag = |k: &str| match o.get(k) {
        None | Some(Value::Null) => Ok(false),
        Some(Value::Bool(b)) => Ok(*b),
        Some(_) => Err(bad(format!("\"{k}\" is true or false"))),
    };
    let count = |k: &str| match o.get(k) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => v.as_u64().map(|n| Some(n as usize)).ok_or_else(|| bad(format!("\"{k}\" is a whole number"))),
    };
    let filter = |v: &Value| -> Result<Value, Error> {
        crate::keys::check_depth(v)?;
        query::parse_filter(v)?;
        Ok(v.clone())
    };
    let text = |v: Option<&Value>, what: &str| -> Result<Value, Error> {
        let s = v.and_then(Value::as_str).ok_or_else(|| bad(what.to_string()))?;
        let v: Value = serde_json::from_str(s).map_err(|e| bad(format!("{what}: {e}")))?;
        crate::keys::check_depth(&v)?;
        Ok(v)
    };
    let v = &o[verb];
    let call = match verb {
        "insert" => match text(Some(v), "insert takes the JSON text of an array of documents")? {
            Value::Array(a) if !a.is_empty() => Call::Insert(a),
            _ => return Err(bad("insert takes the JSON text of an array of documents")),
        },
        "find" => {
            let sort = match o.get("sort") {
                None | Some(Value::Null) => None,
                Some(s) => Some(sort_of(s)?),
            };
            // 0, as MongoDB's, is no limit.
            Call::Find { filter: filter(v)?, sort, skip: count("skip")?.unwrap_or(0), limit: count("limit")?.filter(|n| *n > 0) }
        }
        "count" => Call::Count(filter(v)?),
        "update" => {
            let with = o.get("with").cloned().ok_or_else(|| bad("an update call takes \"with\": the update, {\"$set\": {...}}"))?;
            crate::keys::check_depth(&with)?;
            if !query::is_operator_update(&with) {
                return Err(bad("an update is of operators: {\"$set\": {...}}"));
            }
            Call::Update { filter: filter(v)?, with, many: flag("many")?, upsert: flag("upsert")? }
        }
        "replace" => {
            let with = text(o.get("with"), "a replace call takes \"with\": the JSON text of the new document")?;
            if !with.is_object() || query::is_operator_update(&with) {
                return Err(bad("a replacement is a document, without operators"));
            }
            Call::Replace { filter: filter(v)?, with, upsert: flag("upsert")? }
        }
        "delete" => Call::Delete { filter: filter(v)?, many: flag("many")? },
        "index" => {
            let keys = sort_of(v)?;
            let m = keys.as_object().cloned().unwrap_or_default();
            if m.len() != 1 {
                return Err(bad("an index here is on one field (compound indexes are to come)"));
            }
            let (field, dir) = m.into_iter().next().ok_or_else(|| bad("an index is on one field"))?;
            if dir != json!(1) {
                return Err(bad("an index here is ascending (it serves both orders)"));
            }
            Call::Index { field, unique: flag("unique")? }
        }
        "drop_index" => Call::DropIndex(v.as_str().filter(|n| !n.is_empty() && n.len() <= 1024).ok_or_else(|| bad("drop_index takes the index's name, as index gave it"))?.to_string()),
        _ => {
            if v != &Value::Bool(true) {
                return Err(bad("drop takes true"));
            }
            Call::Drop
        }
    };
    Ok((coll.to_string(), call))
}

/// `[["age", -1], ["name", 1]]` or `{"age": -1}` to a sort object.
fn sort_of(v: &Value) -> Result<Value, Error> {
    let mut m = Map::new();
    match v {
        Value::Array(a) => {
            for p in a {
                let (Some(f), Some(d)) = (p.get(0).and_then(Value::as_str), p.get(1).and_then(Value::as_i64)) else {
                    return Err(bad("a sort is [[field, 1 or -1], ...]"));
                };
                if d != 1 && d != -1 {
                    return Err(bad("a sort's direction is 1 or -1"));
                }
                m.insert(f.to_string(), json!(d));
            }
        }
        Value::Object(o) => {
            for (k, d) in o {
                m.insert(k.clone(), d.clone());
            }
        }
        _ => return Err(bad("a sort is [[field, 1 or -1], ...]")),
    }
    let s = Value::Object(m);
    query::parse_sort(&s)?;
    Ok(s)
}

/// A document as the answer gives it: its `_id`, and its JSON text without.
fn row_of(d: &Value) -> Result<Vec<Value>, Error> {
    let mut d = d.clone();
    let id = match &mut d {
        Value::Object(m) => m.remove("_id").unwrap_or(Value::Null),
        _ => return Err(Error::Corrupt("a document that is not an object".into())),
    };
    Ok(vec![id, Value::String(serde_json::to_string(&d).map_err(|e| bad(format!("{e}")))?)])
}

async fn one<E: Env>(t: &mut Txn<E>, coll: &str, c: &Call) -> Result<Out, Error> {
    match c {
        Call::Insert(docs) => {
            let mut rows = Vec::with_capacity(docs.len());
            for d in docs {
                rows.push(vec![t.insert_one(coll, d.clone()).await?]);
            }
            let n = rows.len() as i64;
            Ok(Out { columns: vec!["_id".into()], rows, changes: n })
        }
        Call::Find { filter, sort, skip, limit } => {
            let lim = limit.unwrap_or(MAX_FIND).min(MAX_FIND);
            let docs = t.find(coll, filter, &FindOpts { sort: sort.clone(), skip: *skip, limit: Some(lim + 1), projection: None }).await?;
            if docs.len() > lim && limit.is_none_or(|l| l > MAX_FIND) {
                return Err(Error::Limit(format!("a find answers at most {MAX_FIND} documents: give a limit, and page by skip")));
            }
            let rows = docs.iter().take(lim).map(row_of).collect::<Result<Vec<_>, _>>()?;
            Ok(Out { columns: vec!["_id".into(), "doc".into()], rows, changes: 0 })
        }
        Call::Count(f) => Ok(out(&["n"], vec![json!(t.count(coll, f).await?)], 0)),
        Call::Update { filter, with, many, upsert } => {
            let r = t.update(coll, filter, with, *many, *upsert).await?;
            let ch = (r.modified + r.upserted_id.is_some() as u64) as i64;
            Ok(out(&["matched", "modified", "upserted_id"], vec![json!(r.matched), json!(r.modified), r.upserted_id.unwrap_or(Value::Null)], ch))
        }
        Call::Replace { filter, with, upsert } => {
            let r = t.update(coll, filter, with, false, *upsert).await?;
            let ch = (r.modified + r.upserted_id.is_some() as u64) as i64;
            Ok(out(&["matched", "modified", "upserted_id"], vec![json!(r.matched), json!(r.modified), r.upserted_id.unwrap_or(Value::Null)], ch))
        }
        Call::Delete { filter, many } => {
            let n = t.delete(coll, filter, *many).await? as i64;
            Ok(out(&["deleted"], vec![json!(n)], n))
        }
        Call::Index { .. } | Call::DropIndex(_) | Call::Drop => Err(bad("an index or a drop is a batch of its own")),
    }
}

/// Run a batch of document calls on `space`: every answer, or the first
/// error (with the entry it was, from 1) and nothing of the batch kept.
pub async fn batch<E: Env>(db: &Db<E>, space: &Space, entries: &[Value]) -> Result<Vec<Out>, (usize, Error)> {
    if entries.is_empty() || entries.len() > MAX_ENTRIES {
        return Err((0, bad(format!("a batch is 1 to {MAX_ENTRIES} calls"))));
    }
    let mut calls = Vec::with_capacity(entries.len());
    for (i, e) in entries.iter().enumerate() {
        calls.push(parse(e).map_err(|x| (i + 1, x))?);
    }
    if calls.iter().any(|(_, c)| c.alone()) {
        if calls.len() > 1 {
            return Err((1, bad("an index or a drop is a batch of its own")));
        }
        let (coll, c) = &calls[0];
        let col = db.collection(space, coll).map_err(|e| (1, e))?;
        let o = match c {
            Call::Index { field, unique } => {
                col.create_index(field, *unique).await.map_err(|e| (1, e))?;
                // Named as MongoDB names it (and the SQLite calls do): age_1.
                out(&["name"], vec![json!(format!("{field}_1"))], 0)
            }
            Call::DropIndex(name) => {
                let field = name.strip_suffix("_1").unwrap_or(name);
                let found = col.indexes().await.map_err(|e| (1, e))?.into_iter().find(|i| i.field == field);
                let had = found.is_some();
                if let Some(i) = found {
                    col.drop_index(&i.name).await.map_err(|e| (1, e))?;
                }
                out(&["dropped"], vec![json!(had as i64)], 0)
            }
            _ => {
                let had = db.collections(space).await.map_err(|e| (1, e))?.iter().any(|c| c == coll);
                if had {
                    col.drop().await.map_err(|e| (1, e))?;
                }
                out(&["dropped"], vec![json!(had as i64)], 0)
            }
        };
        return Ok(vec![o]);
    }
    let calls = Rc::new(calls);
    // Which entry failed, kept across the transaction's runs.
    let failed = core::cell::Cell::new(0usize);
    let r = run(&db.inner, space, async |t| {
        let mut outs = Vec::with_capacity(calls.len());
        for (i, (coll, c)) in calls.iter().enumerate() {
            failed.set(i + 1);
            outs.push(one(t, coll, c).await?);
        }
        failed.set(0);
        Ok(outs)
    })
    .await;
    r.map_err(|e| (failed.get(), e))
}
