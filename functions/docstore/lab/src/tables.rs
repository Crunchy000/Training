//! Tables of records, the shape of Airtable's API (`DOCSTORE.md`, "The
//! API"), on the document store.
//!
//! A record is `{"id": "rec...", "createdTime": "2026-12-20T16:15:21.000Z",
//! "fields": {...}}`; its fields are any JSON values, and a field set to
//! null (or never set) is empty and left out. A table comes to be on its
//! first record.
//!
//! * `create`: up to 10 records' fields; the records made.
//! * `update`: up to 10 `{id, fields, increment, when}`; only the fields
//!   given change (a null empties one). `replace`: the fields given are all
//!   the record has. `increment` (`{"Views": 1, "Score": -2}`) adds to
//!   number fields (an empty one is 0) in the same transaction, so no
//!   increment is lost to another's at the same time. `when` (a filter)
//!   must hold of the record as it is, or nothing is written
//!   (`Condition`).
//! * `upsert`: up to 10 records, each matched by `id` or else by the values
//!   of `merge_on` (1 to 3 fields): updated if one matches, made if none
//!   does, refused if more than one does. `increment` and `when` as for
//!   `update`, on the record matched; a record made has each increment
//!   added to 0, and no `when` to meet.
//! * `delete`: up to 10 ids.
//! * `find`: one record by id.
//! * `select`: a page of records matching a filter, sorted, with only
//!   some fields if asked; `offset` from the page before for the next.
//!
//! Filters are JSON: `{"Status": "Done", "Points": {">": 3}}`. A field's
//! value is equality (null: empty); an object of conditions takes `=`,
//! `!=`, `>`, `>=`, `<`, `<=`, `in`, `notIn`, `contains` (a string
//! holding it, ignoring case, or an array holding such a string) and
//! `empty` (true or false); and `AND`, `OR` (lists of filters) and `NOT`
//! (a filter) combine them. Several keys in one object must all hold.
//!
//! A missing record is `NotFound`. A record is kept as a document
//! `{"_id": id, "c": created ms, "f": fields}`; ids begin with the time
//! they were made, so records come in the order they were made unless
//! sorted.

use alloc::collections::BTreeSet;
use serde_json::{json, Map, Value};

use crate::docs::FindOpts;
use crate::log::Txn;
use crate::prelude::*;
use crate::store::Env;
use crate::Error;

/// The most records one write takes, and one page holds.
pub const MAX_WRITE: usize = 10;
pub const MAX_PAGE: usize = 100;
/// The longest a field's name may be.
pub const MAX_FIELD: usize = 255;

const B62: &[u8; 62] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";

fn bad(m: impl Into<String>) -> Error {
    Error::Invalid(m.into())
}

fn base62(mut n: u64, width: usize) -> String {
    let mut out = vec![b'0'; width];
    for i in (0..width).rev() {
        out[i] = B62[(n % 62) as usize];
        n /= 62;
    }
    String::from_utf8(out).unwrap_or_default()
}

/// A new record's id: `rec`, the time in ms (8 digits of base 62), and 6
/// more: random at first in each ms, then counting up from there, so the
/// ids one node makes sort as it made them (and others' by the ms).
pub fn new_id<E: Env>(db: &crate::log::Inner<E>) -> String {
    let env = &*db.tree.env;
    let (last_ms, last_n) = db.id_clock.get();
    let now = env.unix_ms().max(last_ms);
    let n = if now == last_ms { last_n + 1 + env.random() % 64 } else { env.random() % (1 << 34) };
    db.id_clock.set((now, n));
    format!("rec{}{}", base62(now, 8), base62(n, 6))
}

/// `rec` and 14 of base 62's digits.
pub fn check_id(id: &str) -> Result<(), Error> {
    if id.len() == 17 && id.starts_with("rec") && id.bytes().skip(3).all(|b| b.is_ascii_alphanumeric()) {
        Ok(())
    } else {
        Err(bad(format!("{id:?} is not a record's id (rec and 14 letters or digits)")))
    }
}

pub fn check_field(name: &str) -> Result<(), Error> {
    if name.is_empty() || name.len() > MAX_FIELD || name.contains('.') || name.starts_with('$') || name.contains('\0') {
        return Err(bad(format!("a field's name is 1 to {MAX_FIELD} bytes, with no '.' or NUL, and does not begin with '$': {name:?}")));
    }
    if matches!(name, "AND" | "OR" | "NOT") {
        return Err(bad(format!("{name} is not a field's name (it combines filters)")));
    }
    Ok(())
}

fn check_table(name: &str) -> Result<(), Error> {
    crate::keys::check_name("table", name)
}

/// ms since the epoch as `YYYY-MM-DDTHH:MM:SS.mmmZ`.
pub fn iso_time(ms: u64) -> String {
    let (days, rem) = ((ms / 86_400_000) as i64, ms % 86_400_000);
    // Howard Hinnant's civil_from_days.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + if m <= 2 { 1 } else { 0 };
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}.{:03}Z", rem / 3_600_000, rem / 60_000 % 60, rem / 1000 % 60, rem % 1000)
}

/// A record as it is answered, with only `fields` if given.
pub fn record_json(doc: &Value, only: Option<&BTreeSet<String>>) -> Value {
    let mut f = doc.get("f").and_then(|v| v.as_object()).cloned().unwrap_or_default();
    if let Some(keep) = only {
        f.retain(|k, _| keep.contains(k));
    }
    json!({"id": doc["_id"], "createdTime": iso_time(doc["c"].as_u64().unwrap_or(0)), "fields": f})
}

/// Fields as given, checked; nulls (empty fields) dropped.
fn clean(fields: &Value) -> Result<Map<String, Value>, Error> {
    let Value::Object(m) = fields else { return Err(bad("a record's fields are an object")) };
    let mut out = Map::new();
    for (k, v) in m {
        check_field(k)?;
        crate::keys::check_depth(v)?;
        if !v.is_null() {
            out.insert(k.clone(), v.clone());
        }
    }
    Ok(out)
}

/// A filter, as the store's query.
pub fn to_query(f: &Value) -> Result<Value, Error> {
    let Value::Object(m) = f else { return Err(bad("a filter is an object of fields")) };
    let mut all = Vec::new();
    for (k, v) in m {
        match k.as_str() {
            "AND" | "OR" => {
                let Value::Array(fs) = v else { return Err(bad(format!("{k} takes a list of filters"))) };
                if fs.is_empty() {
                    return Err(bad(format!("{k} takes at least one filter")));
                }
                let qs = fs.iter().map(to_query).collect::<Result<Vec<_>, _>>()?;
                all.push(json!({ if k == "AND" { "$and" } else { "$or" }: qs }));
            }
            "NOT" => all.push(json!({"$nor": [to_query(v)?]})),
            name => {
                check_field(name)?;
                let path = format!("f.{name}");
                let conds = match v {
                    Value::Object(c) => {
                        let mut q = Map::new();
                        for (op, x) in c {
                            let (mop, val) = match op.as_str() {
                                "=" => ("$eq", x.clone()),
                                "!=" => ("$ne", x.clone()),
                                ">" => ("$gt", x.clone()),
                                ">=" => ("$gte", x.clone()),
                                "<" => ("$lt", x.clone()),
                                "<=" => ("$lte", x.clone()),
                                "in" | "notIn" => {
                                    if !x.is_array() {
                                        return Err(bad(format!("{op} takes a list of values")));
                                    }
                                    (if op == "in" { "$in" } else { "$nin" }, x.clone())
                                }
                                "contains" => {
                                    if !x.is_string() {
                                        return Err(bad("contains takes a string"));
                                    }
                                    ("$contains", x.clone())
                                }
                                "empty" => match x {
                                    Value::Bool(true) => ("$eq", Value::Null),
                                    Value::Bool(false) => ("$ne", Value::Null),
                                    _ => return Err(bad("empty takes true or false")),
                                },
                                _ => return Err(bad(format!("{op:?} is not a condition (=, !=, >, >=, <, <=, in, notIn, contains, empty)"))),
                            };
                            if q.contains_key(mop) {
                                return Err(bad(format!("two conditions on {name} the same way: join them with AND")));
                            }
                            q.insert(mop.into(), val);
                        }
                        Value::Object(q)
                    }
                    x => json!({"$eq": x}),
                };
                all.push(json!({ path: conds }));
            }
        }
    }
    Ok(match all.len() {
        0 => json!({}),
        1 => all.pop().unwrap_or_default(),
        _ => json!({"$and": all}),
    })
}

/// `[{field, direction}]` as the store's sort (`_id` last, so the order
/// is total and pages do not overlap).
fn to_sort(s: &Value) -> Result<Value, Error> {
    let Value::Array(items) = s else { return Err(bad("sort is a list of {field, direction}")) };
    let mut out = Vec::new();
    for it in items {
        let field = it.get("field").and_then(|f| f.as_str()).ok_or_else(|| bad("each sort names a field"))?;
        check_field(field)?;
        let dir = match it.get("direction").and_then(|d| d.as_str()).unwrap_or("asc") {
            "asc" => 1,
            "desc" => -1,
            d => return Err(bad(format!("a sort's direction is asc or desc, not {d:?}"))),
        };
        out.push(json!([format!("f.{field}"), dir]));
    }
    out.push(json!(["_id", 1]));
    Ok(Value::Array(out))
}

/// What a `select` asks.
#[derive(Debug, Clone, Default)]
pub struct Select {
    pub filter: Option<Value>,
    pub sort: Option<Value>,
    pub fields: Option<Vec<String>>,
    pub max_records: Option<usize>,
    pub page_size: Option<usize>,
    pub offset: Option<String>,
    /// The query builder's (Lab PR 503, backported): the one condition
    /// read through an index (`.where`), a filter of one field with `=`,
    /// `in` or a range; and the order along it (1 lowest first, -1
    /// highest): where's field, or (an equality, or no where) the ids.
    pub where_: Option<Value>,
    pub order: Option<i32>,
}

impl Select {
    pub fn from_json(v: &Value) -> Result<Select, Error> {
        let n = |k: &str| -> Result<Option<usize>, Error> {
            match v.get(k) {
                None | Some(Value::Null) => Ok(None),
                Some(x) => x.as_u64().filter(|n| *n > 0).map(|n| Some(n as usize)).ok_or_else(|| bad(format!("{k} is a number, 1 or more"))),
            }
        };
        let fields = match v.get("fields") {
            None | Some(Value::Null) => None,
            Some(Value::Array(a)) => Some(a.iter().map(|f| f.as_str().map(String::from).ok_or_else(|| bad("fields is a list of names"))).collect::<Result<Vec<_>, _>>()?),
            _ => return Err(bad("fields is a list of names")),
        };
        Ok(Select {
            filter: v.get("filter").filter(|f| !f.is_null()).cloned(),
            sort: v.get("sort").filter(|f| !f.is_null()).cloned(),
            fields,
            max_records: n("maxRecords")?,
            page_size: n("pageSize")?,
            offset: v.get("offset").and_then(|o| o.as_str()).map(String::from),
            where_: v.get("where").filter(|f| !f.is_null()).cloned(),
            order: match v.get("order") {
                None | Some(Value::Null) => None,
                Some(Value::String(o)) if o == "asc" => Some(1),
                Some(Value::String(o)) if o == "desc" => Some(-1),
                Some(o) => return Err(bad(format!("order is \"asc\" or \"desc\", not {o}"))),
            },
        })
    }
}

/// A select's `where`, checked (Lab PR 503, backported): one field, and
/// conditions an index reads by: `=` (a bare value too), `in`, or a range
/// of at most one lower and one upper bound. The field's name, and
/// whether it is an equality.
fn check_where(w: &Value) -> Result<(String, bool), Error> {
    let elsewhere = "give the rest in filter";
    let Value::Object(m) = w else { return Err(bad("where is one field's condition: {\"Status\": \"Done\"} or {\"Points\": {\">\": 3}}")) };
    if m.len() != 1 {
        return Err(bad(format!("where is one field's condition, read through its index: {elsewhere}")));
    }
    let (name, conds) = m.iter().next().unwrap_or_else(|| unreachable!());
    if matches!(name.as_str(), "AND" | "OR" | "NOT") {
        return Err(bad(format!("where is one field's condition, not {name}: give {name} in filter")));
    }
    check_field(name)?;
    let eq = match conds {
        Value::Object(c) => {
            let ops: Vec<&str> = c.keys().map(|k| k.as_str()).collect();
            if ops.is_empty() {
                return Err(bad(format!("where gives {name} a condition")));
            }
            for op in &ops {
                if !matches!(*op, "=" | "in" | ">" | ">=" | "<" | "<=") {
                    return Err(bad(format!("{op:?} is not read through an index (where takes =, in, >, >=, <, <=): give it in filter")));
                }
            }
            let lower = ops.iter().filter(|o| matches!(**o, ">" | ">=")).count();
            let upper = ops.iter().filter(|o| matches!(**o, "<" | "<=")).count();
            if ops.iter().any(|o| matches!(*o, "=" | "in")) && ops.len() > 1 {
                return Err(bad(format!("where gives {name} one of =, in, or a range: {elsewhere}")));
            }
            if lower > 1 || upper > 1 {
                return Err(bad(format!("where's range on {name} has at most one lower bound (> or >=) and one upper (< or <=)")));
            }
            ops == ["="]
        }
        _ => true,
    };
    Ok((name.clone(), eq))
}

/// A page cursor: how many records came before, and (unsorted) the last
/// id, so the next page starts after it even if records came or went.
fn cursor_parse(s: &str) -> Result<(usize, Option<String>), Error> {
    let badc = || bad("not an offset this table gave");
    let rest = s.strip_prefix("itr").ok_or_else(badc)?;
    let (n, last) = rest.split_once('/').ok_or_else(badc)?;
    let n = usize::from_str_radix(n, 16).map_err(|_| badc())?;
    if last.is_empty() {
        Ok((n, None))
    } else {
        check_id(last).map_err(|_| badc())?;
        Ok((n, Some(last.to_string())))
    }
}

fn cursor(n: usize, last: Option<&str>) -> String {
    format!("itr{n:x}/{}", last.unwrap_or(""))
}

impl<E: Env> Txn<E> {
    async fn record_doc(&mut self, table: &str, id: &str) -> Result<Value, Error> {
        check_id(id)?;
        match self.get_versioned_doc(table, &Value::String(id.into())).await? {
            Some((d, _)) => Ok(d),
            None => Err(Error::NotFound(format!("no record {id} in table {table}"))),
        }
    }

    async fn put_record(&mut self, table: &str, old: Option<&Value>, new: &Value) -> Result<(), Error> {
        let mut cat = self.catalog(table).await?;
        let id = new["_id"].clone();
        self.write_doc(table, &mut cat, &id, old, Some(new)).await
    }

    /// Make records of the fields given; the records made.
    pub async fn create_records(&mut self, table: &str, fields: &[Value]) -> Result<Vec<Value>, Error> {
        check_table(table)?;
        writes(fields.len())?;
        let mut out = Vec::new();
        for f in fields {
            let f = clean(f)?;
            let id = new_id(self.db());
            let ms = self.db().tree.env.unix_ms();
            let doc = json!({"_id": id, "c": ms, "f": f});
            if self.get_versioned_doc(table, &doc["_id"]).await?.is_some() {
                return Err(Error::Conflict);
            }
            self.put_record(table, None, &doc).await?;
            out.push(record_json(&doc, None));
        }
        Ok(out)
    }

    /// Change records: `{id, fields, increment, when}` each. With
    /// `replace` the fields given are all it keeps; else only those given
    /// change.
    pub async fn update_records(&mut self, table: &str, recs: &[Value], replace: bool) -> Result<Vec<Value>, Error> {
        check_table(table)?;
        writes(recs.len())?;
        let mut out = Vec::new();
        for r in recs {
            let id = r.get("id").and_then(|i| i.as_str()).ok_or_else(|| bad("each record to update gives its id"))?;
            let old = self.record_doc(table, id).await?;
            met(table, &old, r)?;
            let new = self.changed(&old, r, replace)?;
            if new != old {
                self.put_record(table, Some(&old), &new).await?;
            }
            out.push(record_json(&new, None));
        }
        Ok(out)
    }

    /// `old` with record `r`'s `fields` and `increment` applied.
    fn changed(&self, old: &Value, r: &Value, replace: bool) -> Result<Value, Error> {
        let given = r.get("fields").cloned().unwrap_or(json!({}));
        let Value::Object(g) = &given else { return Err(bad("a record's fields are an object")) };
        let was = old.get("f").and_then(|v| v.as_object()).cloned().unwrap_or_default();
        let mut f = if replace { Map::new() } else { was.clone() };
        for (k, v) in g {
            check_field(k)?;
            crate::keys::check_depth(v)?;
            if v.is_null() {
                f.remove(k);
            } else {
                f.insert(k.clone(), v.clone());
            }
        }
        for (k, n) in increments(r)? {
            if g.contains_key(&k) {
                return Err(bad(format!("{k} is both set and incremented: give it in one or the other")));
            }
            let v = add(&k, was.get(&k), &n)?;
            f.insert(k, v);
        }
        Ok(json!({"_id": old["_id"], "c": old["c"], "f": f}))
    }

    /// Update each record matched by its id or by `merge_on`'s values, or
    /// make it if none matches: (the records, ids made, ids updated).
    pub async fn upsert_records(&mut self, table: &str, merge_on: &[String], recs: &[Value], replace: bool) -> Result<(Vec<Value>, Vec<Value>, Vec<Value>), Error> {
        check_table(table)?;
        writes(recs.len())?;
        if merge_on.is_empty() || merge_on.len() > 3 {
            return Err(bad("an upsert matches on 1 to 3 fields"));
        }
        for m in merge_on {
            check_field(m)?;
        }
        let (mut out, mut made, mut updated) = (Vec::new(), Vec::new(), Vec::new());
        for r in recs {
            let given = r.get("fields").cloned().unwrap_or(json!({}));
            let incs = increments(r)?;
            let old = if let Some(id) = r.get("id").and_then(|i| i.as_str()) {
                Some(self.record_doc(table, id).await?)
            } else {
                let mut q = Map::new();
                for m in merge_on {
                    match given.get(m) {
                        Some(v) if !v.is_null() => {
                            q.insert(format!("f.{m}"), json!({"$eq": v}));
                        }
                        _ => return Err(bad(format!("each record of an upsert gives a value for {m}, a field it matches on"))),
                    }
                }
                let hits = self.find(table, &Value::Object(q), &FindOpts { limit: Some(2), ..FindOpts::default() }).await?;
                if hits.len() > 1 {
                    return Err(bad(format!("more than one record of {table} matches an upsert on {}", merge_on.join(", "))));
                }
                hits.into_iter().next()
            };
            match old {
                Some(old) => {
                    met(table, &old, r)?;
                    let new = self.changed(&old, r, replace)?;
                    if new != old {
                        self.put_record(table, Some(&old), &new).await?;
                    }
                    updated.push(new["_id"].clone());
                    out.push(record_json(&new, None));
                }
                None => {
                    // A record made: each increment added to 0.
                    let mut given = given;
                    if let Value::Object(g) = &mut given {
                        for (k, n) in incs {
                            if g.contains_key(&k) {
                                return Err(bad(format!("{k} is both set and incremented: give it in one or the other")));
                            }
                            let v = add(&k, None, &n)?;
                            g.insert(k, v);
                        }
                    }
                    let rec = self.create_records(table, core::slice::from_ref(&given)).await?.remove(0);
                    made.push(rec["id"].clone());
                    out.push(rec);
                }
            }
        }
        Ok((out, made, updated))
    }

    /// Delete records by id.
    pub async fn delete_records(&mut self, table: &str, ids: &[String]) -> Result<Vec<Value>, Error> {
        check_table(table)?;
        writes(ids.len())?;
        let mut out = Vec::new();
        for id in ids {
            let old = self.record_doc(table, id).await?;
            let mut cat = self.catalog(table).await?;
            self.write_doc(table, &mut cat, &old["_id"], Some(&old), None).await?;
            out.push(json!({"id": id, "deleted": true}));
        }
        Ok(out)
    }

    pub async fn find_record(&mut self, table: &str, id: &str) -> Result<Value, Error> {
        check_table(table)?;
        Ok(record_json(&self.record_doc(table, id).await?, None))
    }

    /// A page of records, and the offset of the next if there is one.
    pub async fn select_records(&mut self, table: &str, s: &Select) -> Result<(Vec<Value>, Option<String>), Error> {
        check_table(table)?;
        let page = s.page_size.unwrap_or(MAX_PAGE);
        if page > MAX_PAGE {
            return Err(Error::Limit(format!("a page is at most {MAX_PAGE} records")));
        }
        let (before, last) = match &s.offset {
            Some(o) => cursor_parse(o)?,
            None => (0, None),
        };
        let want = match s.max_records {
            Some(m) if m <= before => return Ok((Vec::new(), None)),
            Some(m) => page.min(m - before),
            None => page,
        };
        let mut q = match &s.filter {
            Some(f) => to_query(f)?,
            None => json!({}),
        };
        // The query builder's (Lab PR 503, backported): where and filter
        // together, in the order of where's field or the ids. (This copy
        // of the store has no indexes to read by: on Lab only the where
        // is read through one, and the filter checked on what it gives.)
        let built = s.where_.is_some() || s.order.is_some();
        let mut built_sort = None;
        if built {
            if s.sort.is_some() {
                return Err(bad("a select with where or order takes no sort: it is in the order of the index it reads, lowest or highest first (order: \"asc\" or \"desc\")"));
            }
            let dir = s.order.unwrap_or(1);
            built_sort = Some(json!([["_id", dir]]));
            if let Some(w) = &s.where_ {
                let (name, eq) = check_where(w)?;
                q = json!({"$and": [to_query(w)?, q]});
                if !eq {
                    built_sort = Some(json!([[format!("f.{name}"), dir], ["_id", dir]]));
                }
            }
            if dir == 1 && built_sort == Some(json!([["_id", 1]])) {
                built_sort = None;
            }
        }
        let only: Option<BTreeSet<String>> = match &s.fields {
            Some(fs) => {
                for f in fs {
                    check_field(f)?;
                }
                Some(fs.iter().cloned().collect())
            }
            None => None,
        };
        // Unsorted, in id order: the next page from past the last id.
        // Sorted: past the records before (sorted again each page).
        let sorted = s.sort.is_some() || built_sort.is_some();
        let (sort, skip) = match (&s.sort, built_sort) {
            (_, Some(st)) => (Some(st), before),
            (Some(st), None) => (Some(to_sort(st)?), before),
            (None, None) => {
                if let Some(l) = &last {
                    q = json!({"$and": [q, {"_id": {"$gt": l}}]});
                }
                (None, 0)
            }
        };
        let docs = self.find(table, &q, &FindOpts { sort, skip, limit: Some(want + 1), projection: None }).await?;
        let more = docs.len() > want && s.max_records.is_none_or(|m| before + want < m);
        let docs = &docs[..docs.len().min(want)];
        let recs: Vec<Value> = docs.iter().map(|d| record_json(d, only.as_ref())).collect();
        let next = more.then(|| {
            let n = before + recs.len();
            if sorted {
                cursor(n, None)
            } else {
                cursor(n, docs.last().and_then(|d| d["_id"].as_str()))
            }
        });
        Ok((recs, next))
    }
}

/// A record's `increment`: (field, number) pairs, checked.
fn increments(r: &Value) -> Result<Vec<(String, Value)>, Error> {
    match r.get("increment") {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::Object(m)) => {
            let mut out = Vec::new();
            for (k, n) in m {
                check_field(k)?;
                if !n.is_number() {
                    return Err(bad(format!("increment {k} by a number, not {n}")));
                }
                out.push((k.clone(), n.clone()));
            }
            Ok(out)
        }
        Some(_) => Err(bad("increment is an object of fields and numbers: {\"Views\": 1}")),
    }
}

/// Field `k`'s value `was` (none: 0) plus `n`: a whole number while both
/// are and it fits, else a float.
fn add(k: &str, was: Option<&Value>, n: &Value) -> Result<Value, Error> {
    let was = match was {
        None | Some(Value::Null) => json!(0),
        Some(v) if v.is_number() => v.clone(),
        Some(v) => return Err(bad(format!("cannot increment {k}: it holds a non-number ({v})"))),
    };
    if let (Some(a), Some(b)) = (was.as_i64(), n.as_i64()) {
        if let Some(c) = a.checked_add(b) {
            return Ok(json!(c));
        }
    }
    let c = was.as_f64().unwrap_or(0.0) + n.as_f64().unwrap_or(0.0);
    serde_json::Number::from_f64(c).map(Value::Number).ok_or_else(|| bad(format!("{k} would be no number after the increment")))
}

/// Record `r`'s `when`, if it gives one, holds of `old`; else `Condition`.
fn met(table: &str, old: &Value, r: &Value) -> Result<(), Error> {
    let Some(w) = r.get("when").filter(|w| !w.is_null()) else { return Ok(()) };
    let f = crate::query::parse_filter(&to_query(w)?)?;
    if crate::query::matches(&f, old) {
        Ok(())
    } else {
        Err(Error::Condition(format!("record {} of {table} does not match the update's when ({w})", old["_id"].as_str().unwrap_or("?"))))
    }
}

fn writes(n: usize) -> Result<(), Error> {
    if n == 0 {
        return Err(bad("give at least one record"));
    }
    if n > MAX_WRITE {
        return Err(Error::Limit(format!("a call writes at most {MAX_WRITE} records: send the rest in another")));
    }
    Ok(())
}

/// One call, as JSON (the db task's `table` entries):
///
/// ```text
/// {"table": "Tasks", "create": [{"fields": {...}}, ...]}     {"records": [...]}
/// {"table": "Tasks", "update": [{"id": "rec...", "fields": {...}, "increment": {...}, "when": {...}}], "replace": false}
/// {"table": "Tasks", "upsert": [{"fields": {...}}], "mergeOn": ["Name"], "replace": false}
///                                                 {"records": [...], "createdRecords": [...], "updatedRecords": [...]}
/// {"table": "Tasks", "delete": ["rec...", ...]}              {"records": [{"id", "deleted": true}]}
/// {"table": "Tasks", "find": "rec..."}                       the record
/// {"table": "Tasks", "select": {"filter", "sort", "fields", "maxRecords", "pageSize", "offset"}}
///                                                 {"records": [...], "offset": "..."} (no offset: the last page)
/// ```
pub async fn call<E: Env>(t: &mut Txn<E>, c: &Value) -> Result<Value, Error> {
    let table = c.get("table").and_then(|v| v.as_str()).ok_or_else(|| bad("a call names its table"))?;
    let list = |k: &str| -> Result<&Vec<Value>, Error> { c.get(k).and_then(|v| v.as_array()).ok_or_else(|| bad(format!("{k} takes a list"))) };
    let replace = c.get("replace").and_then(|v| v.as_bool()).unwrap_or(false);
    let ops = ["create", "update", "upsert", "delete", "find", "select"];
    let given: Vec<&str> = ops.iter().copied().filter(|k| c.get(*k).is_some()).collect();
    if given.len() != 1 {
        return Err(bad(format!("a call does one of {}", ops.join(", "))));
    }
    match given[0] {
        "create" => {
            let fields: Vec<Value> = list("create")?.iter().map(|r| r.get("fields").cloned().unwrap_or(json!({}))).collect();
            Ok(json!({"records": t.create_records(table, &fields).await?}))
        }
        "update" => Ok(json!({"records": t.update_records(table, list("update")?, replace).await?})),
        "upsert" => {
            let on: Vec<String> = c
                .get("mergeOn")
                .and_then(|v| v.as_array())
                .ok_or_else(|| bad("an upsert gives mergeOn, the fields it matches on"))?
                .iter()
                .map(|f| f.as_str().map(String::from).ok_or_else(|| bad("mergeOn is a list of names")))
                .collect::<Result<_, _>>()?;
            let (recs, made, updated) = t.upsert_records(table, &on, list("upsert")?, replace).await?;
            Ok(json!({"records": recs, "createdRecords": made, "updatedRecords": updated}))
        }
        "delete" => {
            let ids: Vec<String> = list("delete")?.iter().map(|i| i.as_str().map(String::from).ok_or_else(|| bad("delete takes a list of ids"))).collect::<Result<_, _>>()?;
            Ok(json!({"records": t.delete_records(table, &ids).await?}))
        }
        "find" => {
            let id = c["find"].as_str().ok_or_else(|| bad("find takes a record's id"))?;
            t.find_record(table, id).await
        }
        _ => {
            let (recs, next) = t.select_records(table, &Select::from_json(&c["select"])?).await?;
            let mut o = json!({"records": recs});
            if let Some(n) = next {
                o["offset"] = json!(n);
            }
            Ok(o)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_and_ids() {
        assert_eq!(iso_time(0), "1970-01-01T00:00:00.000Z");
        assert_eq!(iso_time(1_797_747_138_123), "2026-12-20T06:12:18.123Z");
        assert_eq!(iso_time(951_782_400_000), "2000-02-29T00:00:00.000Z");
        assert!(base62(1, 8) < base62(62, 8) && base62(61, 8) < base62(62, 8));
        assert!(check_id("recABCDEFGH123456").is_ok());
        for bad in ["rec123", "xyzABCDEFGH123456", "recABCDEFGH12345!"] {
            assert!(check_id(bad).is_err());
        }
    }

    #[test]
    fn filters() {
        let q = to_query(&json!({"Status": "Done", "Points": {">": 3, "<=": 9}})).unwrap();
        assert_eq!(q, json!({"$and": [{"f.Points": {"$gt": 3, "$lte": 9}}, {"f.Status": {"$eq": "Done"}}]}));
        assert_eq!(to_query(&json!({"OR": [{"A": 1}, {"B": {"empty": true}}]})).unwrap(), json!({"$or": [{"f.A": {"$eq": 1}}, {"f.B": {"$eq": null}}]}));
        assert_eq!(to_query(&json!({"NOT": {"A": {"contains": "x"}}})).unwrap(), json!({"$nor": [{"f.A": {"$contains": "x"}}]}));
        for b in [json!({"a.b": 1}), json!({"$where": 1}), json!({"A": {"~": 1}}), json!({"OR": []}), json!({"A": {"in": 3}})] {
            assert!(to_query(&b).is_err(), "{b}");
        }
    }
}
