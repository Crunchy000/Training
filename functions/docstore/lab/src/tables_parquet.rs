//! A table's records as Apache Parquet, straight from the store, for
//! DuckDB in a browser to query (`DOCSTORE.md`, "A table as Parquet";
//! matt, 2026-12-25: "see if we can support it using the duckdb method").
//!
//! ```text
//! {"table": "Orders", "parquet": {"filter": {...}, "fields": ["Customer", "Amount"], "offset": "pq/rec..."}}
//!     {"type": "application/vnd.apache.parquet", "file": BASE64, "rows": N,
//!      "fields": [every field name the table's records have had], "offset": "pq/rec..."}
//! ```
//!
//! One answer is one file of at most [`PART_BYTES`] of records (as the
//! store keeps them), in the order they were made; `offset`, if there is
//! one, is where the next part begins, after the last id of this one, so
//! records made or deleted meanwhile neither repeat nor go missing from
//! the rest. Each part is read in its own transaction, so it is current to
//! the last commit when it is read; parts read moments apart are not one
//! instant of the table.
//!
//! `filter` is a select's, and is served as a select's is: an equality,
//! `in` or a range on a field with an index reads only the records that
//! match; any other filter reads the table and answers only what it
//! keeps (within a call's limits, as a select). `fields` is the columns
//! to keep (`_id` and `_createdTime` always come); records are kept whole,
//! so it makes the answer smaller, not the read.
//!
//! The columns are the snapshot export's (`parquet::columns_with`): typed
//! by the field's rule where it has one (a date and time a UTC timestamp,
//! a date a DATE, a number DOUBLE, a list of strings a list), else from
//! the part's values, so a field's column may be a whole number in one
//! part and a double or JSON text in another, which DuckDB's
//! `union_by_name` reads as one. `fields` in the answer is the catalog's
//! names, so a reader can give a field no record of a part has a column
//! of nulls.

use alloc::collections::BTreeSet;
use serde_json::{json, Map, Value};

use crate::docs::FindOpts;
use crate::log::Txn;
use crate::prelude::*;
use crate::store::Env;
use crate::tables::{check_field, check_table, only_keys, to_query_of};
use crate::Error;

/// The records (their bytes as kept) one part holds, about. With base64
/// and the JSON around it, a part's answer stays below the console's
/// 8 MiB relay.
pub const PART_BYTES: usize = 3 << 20;
/// The most records one part holds.
pub const PART_ROWS: usize = 50_000;
/// The records one read of the store asks for.
const BATCH: usize = 500;
/// A part's Parquet bytes, at most (a table whose records are small and
/// many fields wide can come out larger than its JSON).
pub const MAX_FILE: usize = 5 << 20;
/// Its content type.
pub const TYPE: &str = "application/vnd.apache.parquet";

fn bad(m: impl Into<String>) -> Error {
    Error::Invalid(m.into())
}

/// What a `parquet` call asks.
#[derive(Debug, Clone, Default)]
pub struct Opts {
    pub filter: Option<Value>,
    pub fields: Option<Vec<String>>,
    /// The last id of the part before.
    pub after: Option<String>,
    /// A part's records' bytes, about (0: [`PART_BYTES`]).
    pub part_bytes: usize,
}

impl Opts {
    pub fn from_json(v: &Value) -> Result<Opts, Error> {
        if v.is_null() || v.as_bool() == Some(true) {
            return Ok(Opts::default());
        }
        only_keys(v, "a parquet read", &["filter", "fields", "offset"])?;
        let fields = match v.get("fields") {
            None | Some(Value::Null) => None,
            Some(Value::Array(a)) => {
                let fs = a.iter().map(|f| f.as_str().map(String::from).ok_or_else(|| bad("fields is a list of names"))).collect::<Result<Vec<_>, _>>()?;
                for f in &fs {
                    check_field(f)?;
                }
                Some(fs)
            }
            _ => return Err(bad("fields is a list of names")),
        };
        let after = match v.get("offset") {
            None | Some(Value::Null) => None,
            Some(Value::String(o)) => {
                let id = o.strip_prefix("pq/").ok_or_else(|| bad("not an offset a parquet read gave"))?;
                // (An id the store made, or a primary field's value:
                // which, once the table's catalog is read.)
                if id.is_empty() {
                    return Err(bad("not an offset a parquet read gave"));
                }
                Some(id.to_string())
            }
            Some(_) => return Err(bad("offset is the offset the part before gave")),
        };
        Ok(Opts { filter: v.get("filter").filter(|f| !f.is_null()).cloned(), fields, after, part_bytes: PART_BYTES })
    }
}

/// A record document with only the fields `keep` (all: `None`).
fn kept(doc: Value, keep: Option<&BTreeSet<String>>) -> Value {
    let Some(keep) = keep else { return doc };
    let mut d = doc;
    if let Some(Value::Object(f)) = d.get_mut("f") {
        f.retain(|k, _| keep.contains(k));
    }
    d
}

/// One part's records and where the next begins (`None`: the last).
pub struct Part {
    pub docs: Vec<Value>,
    pub next: Option<String>,
}

impl<E: Env> Txn<E> {
    /// The records of one part: up to `o.part_bytes` of them, or
    /// [`PART_ROWS`], from after `o.after`, in id order.
    pub async fn parquet_part(&mut self, table: &str, o: &Opts) -> Result<(Part, Option<Map<String, Value>>), Error> {
        check_table(table)?;
        let cat = self.catalog(table).await?;
        if o.after.as_ref().is_some_and(|a| !crate::tables::id_of(cat.fields.as_ref(), a)) {
            return Err(bad("not an offset a parquet read gave"));
        }
        let q = match &o.filter {
            Some(f) => to_query_of(f, cat.fields.as_ref())?,
            None => json!({}),
        };
        let keep: Option<BTreeSet<String>> = o.fields.as_ref().map(|fs| fs.iter().cloned().collect());
        let mut last = o.after.clone();
        let mut docs = Vec::new();
        let mut held = 0usize;
        let cap = if o.part_bytes == 0 { PART_BYTES } else { o.part_bytes };
        loop {
            let qi = match &last {
                Some(l) => json!({"$and": [q, {"_id": {"$gt": l}}]}),
                None => q.clone(),
            };
            let got = self.find(table, &qi, &FindOpts { sort: Some(json!([["_id", 1]])), skip: 0, limit: Some(BATCH + 1), projection: None, after: None }).await?;
            let more = got.len() > BATCH;
            for d in got.into_iter().take(BATCH) {
                if held >= cap || docs.len() >= PART_ROWS {
                    // Full, with this record (at least) still to come.
                    return Ok((Part { docs, next: last.map(|l| format!("pq/{l}")) }, cat.fields));
                }
                held += serde_json::to_vec(&d).map(|b| b.len()).unwrap_or(0);
                last = d["_id"].as_str().map(String::from);
                docs.push(kept(d, keep.as_ref()));
            }
            if !more {
                return Ok((Part { docs, next: None }, cat.fields));
            }
            if held >= cap || docs.len() >= PART_ROWS {
                return Ok((Part { docs, next: last.map(|l| format!("pq/{l}")) }, cat.fields));
            }
        }
    }

    /// The `parquet` call's answer.
    pub async fn parquet_call(&mut self, table: &str, v: &Value) -> Result<Value, Error> {
        let o = Opts::from_json(v)?;
        let (part, fields) = self.parquet_part(table, &o).await?;
        let cols = crate::parquet::columns_with(&part.docs, fields.as_ref());
        let body = crate::parquet::file(&cols, part.docs.len()).ok_or_else(|| Error::Limit(format!("table {table}: a column is too large for a Parquet page")))?;
        if body.len() > MAX_FILE {
            return Err(Error::Limit(format!(
                "table {table}: this part is {} KiB of Parquet, over {} KiB; ask for fewer fields",
                body.len() >> 10,
                MAX_FILE >> 10
            )));
        }
        let names: Vec<Value> = match (&o.fields, fields) {
            (Some(fs), _) => fs.iter().cloned().map(Value::String).collect(),
            (None, Some(f)) => f.keys().cloned().map(Value::String).collect(),
            (None, None) => cols.iter().skip(2).map(|(n, _)| Value::String(n.clone())).collect(),
        };
        let mut out = json!({"type": TYPE, "file": crate::attachments::base64_encode(&body), "rows": part.docs.len(), "fields": names});
        if let Some(n) = part.next {
            out["offset"] = Value::String(n);
        }
        Ok(out)
    }
}
