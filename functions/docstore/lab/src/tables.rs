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
//! * `delete`: up to 10 ids. What links to a record (`links`) refuses
//!   its delete, has the link cleared, or is deleted too.
//! * `find`: one record by id.
//! * `select`: a page of records matching a filter, sorted, with only
//!   some fields if asked; `offset` from the page before for the next.
//!   `expand` (of a `find` too): link fields, whose linked records come
//!   alongside each record (`"linked"`).
//! * `describe`: the table's fields (every name a record has had) and
//!   the rule of each that has one. `setField`: a field's rule
//!   (`{name, schema, required, unique, index}`; `fields`): a write that
//!   does not meet one is refused (`Rule`), all of it. `index`: the
//!   field has an index (`indexes`), for filters on it and for pages
//!   sorted by it.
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

/// `v` is an object (of a `what`) whose every key is one of `takes`: a
/// key nobody reads is refused, not passed over (a select with Airtable's
/// `filterByFormula`, taken as one with no filter, answered every record).
pub fn only_keys(v: &Value, what: &str, takes: &[&str]) -> Result<(), Error> {
    let Value::Object(m) = v else { return Err(bad(format!("{what} is an object ({})", takes.join(", ")))) };
    for k in m.keys() {
        if !takes.contains(&k.as_str()) {
            return Err(bad(match k.as_str() {
                "filterByFormula" => "filterByFormula is not taken: give filter, the conditions as JSON, as in {\"filter\": {\"Status\": \"Done\", \"Points\": {\">\": 3}}}".into(),
                "view" => "tables have no views: give filter and sort".into(),
                _ => format!("{k} is not part of {what} ({})", takes.join(", ")),
            }));
        }
    }
    Ok(())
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

/// May `id` be the id of a record of a table whose catalog has
/// `fields`: one the store makes, or, where the table has a primary
/// field, a value of it.
pub(crate) fn id_of(fields: Option<&Map<String, Value>>, id: &str) -> bool {
    check_id(id).is_ok() || (fields.and_then(crate::fields::primary).is_some() && crate::fields::check_key(id).is_ok())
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

pub(crate) fn check_table(name: &str) -> Result<(), Error> {
    if name == "_rollups" {
        // Where a database's rollups are, over REST (`rollups`).
        return Err(bad("_rollups is not a table's name"));
    }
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
    to_query_of(f, None)
}

/// A filter, as the store's query on a table whose catalog has `fields`:
/// a value compared with a `date-time` field is read as the field keeps
/// it, in UTC (`fields`).
///
/// No part of a filter is read two ways. A field's conditions are an
/// object that names each one (`{"Token": {"=": "abc"}}`: a plain value
/// there is refused, not read as `=`), and what a condition compares with
/// is text, a number, true or false (`operand`): never an object, which
/// in that place would be conditions, nor a list, nor null. So a filter
/// made with a request's value in it, `{"Token": {"=": value}}`, finds
/// the records whose Token is that value or is refused, whatever the
/// request sent; and one made as `{"Token": value}` does not work for
/// any value, so it is not written. (db/src/injection.rs: every value of
/// a universe of them, through this.)
pub fn to_query_of(f: &Value, fields: Option<&Map<String, Value>>) -> Result<Value, Error> {
    read_filter(f, fields, false)
}

/// A filter that a definition kept (a rollup's, an automation's), read
/// as it was when it was given: before a condition had to name what it
/// compares by, a plain value was `=`, and null and lists were compared.
/// For what is already stored only: what is given now is `to_query_of`'s.
pub fn to_query_kept(f: &Value, fields: Option<&Map<String, Value>>) -> Result<Value, Error> {
    read_filter(f, fields, true)
}

/// What a condition compares with: text, a number, true or false.
fn operand(name: &str, op: &str, x: &Value) -> Result<(), Error> {
    match x {
        Value::String(_) | Value::Number(_) | Value::Bool(_) => Ok(()),
        Value::Null => Err(bad(format!("{name} {op} null: null is no value to compare with ({{{name:?}: {{\"empty\": true}}}} finds the records with no {name})"))),
        Value::Array(_) => Err(bad(format!("{name} {op} a list: {op} compares with text, a number, true or false (in and notIn take a list of them)"))),
        Value::Object(_) => Err(bad(format!("{name} {op} an object: {op} compares with text, a number, true or false"))),
    }
}

/// The refusal of a field's plain value where its conditions go.
pub(crate) fn unnamed(name: &str, x: &Value) -> Error {
    let shown = match x {
        Value::String(_) | Value::Number(_) | Value::Bool(_) => x.to_string(),
        _ => "...".into(),
    };
    bad(format!("a condition names what it compares by: write {{{name:?}: {{\"=\": {shown}}}}} (a plain value is not read as =)"))
}

fn read_filter(f: &Value, fields: Option<&Map<String, Value>>, kept: bool) -> Result<Value, Error> {
    let Value::Object(m) = f else { return Err(bad("a filter is an object of fields")) };
    let mut all = Vec::new();
    for (k, v) in m {
        match k.as_str() {
            "AND" | "OR" => {
                let Value::Array(fs) = v else { return Err(bad(format!("{k} takes a list of filters"))) };
                if fs.is_empty() {
                    return Err(bad(format!("{k} takes at least one filter")));
                }
                let qs = fs.iter().map(|f| read_filter(f, fields, kept)).collect::<Result<Vec<_>, _>>()?;
                all.push(json!({ if k == "AND" { "$and" } else { "$or" }: qs }));
            }
            "NOT" => all.push(json!({"$nor": [read_filter(v, fields, kept)?]})),
            name => {
                check_field(name)?;
                // (A table's primary field is its records' ids.)
                let path = if fields.and_then(crate::fields::primary) == Some(name) { "_id".to_string() } else { format!("f.{name}") };
                let utc = fields.is_some_and(|f| crate::fields::is_date_time(f, name));
                let as_kept = |x: &Value| if utc { crate::fields::utc(x) } else { x.clone() };
                let conds = match v {
                    Value::Object(c) => {
                        // (None named: beneath, an object with no
                        // operator would be a value to be equal to.)
                        if c.is_empty() && !kept {
                            return Err(bad(format!("{name} is given no condition: write {{{name:?}: {{\"=\": ...}}}}, or leave {name} out")));
                        }
                        let mut q = Map::new();
                        for (op, x) in c {
                            if !kept {
                                match (op.as_str(), x) {
                                    ("=" | "!=" | ">" | ">=" | "<" | "<=", x) => operand(name, op, x)?,
                                    ("in" | "notIn", Value::Array(xs)) => {
                                        for x in xs {
                                            operand(name, op, x)?;
                                        }
                                    }
                                    _ => {}
                                }
                            }
                            let (mop, val) = match op.as_str() {
                                "=" => ("$eq", as_kept(x)),
                                "!=" => ("$ne", as_kept(x)),
                                ">" => ("$gt", as_kept(x)),
                                ">=" => ("$gte", as_kept(x)),
                                "<" => ("$lt", as_kept(x)),
                                "<=" => ("$lte", as_kept(x)),
                                "in" | "notIn" => {
                                    if !x.is_array() {
                                        return Err(bad(format!("{op} takes a list of values")));
                                    }
                                    (if op == "in" { "$in" } else { "$nin" }, as_kept(x))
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
                    x if kept => json!({"$eq": as_kept(x)}),
                    x => return Err(unnamed(name, x)),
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
/// is total and pages do not overlap; in the direction of the first
/// field, so highest first is lowest first read backwards, records
/// with one value and all, which an index's entries can be). `primary`:
/// the table's primary field, which is `_id`.
fn to_sort(s: &Value, primary: Option<&str>) -> Result<Value, Error> {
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
        if primary == Some(field) {
            // (No two records share it: what follows orders nothing.)
            out.push(json!(["_id", dir]));
            return Ok(Value::Array(out));
        }
        out.push(json!([format!("f.{field}"), dir]));
    }
    let first = out.first().and_then(|s| s[1].as_i64()).unwrap_or(1);
    out.push(json!(["_id", first]));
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
    /// Link fields whose linked records come alongside each record
    /// (`links`).
    pub expand: Option<Vec<String>>,
    /// The one condition read through an index (the query builder's
    /// `.where`): a filter of one field, with `=`, `in` or a range
    /// (`>` or `>=`, `<` or `<=`, or one of each). With it, or with
    /// `order`, `filter` is checked on each record that index gives
    /// and chooses no index of its own (`select_page`).
    pub where_: Option<Value>,
    /// Along the index read, lowest first (`Some(1)`) or highest first
    /// (`Some(-1)`): `where`'s field (its records' ids, where that is
    /// an equality), or with no `where` the records' ids.
    pub order: Option<i32>,
}

impl Select {
    pub fn from_json(v: &Value) -> Result<Select, Error> {
        if v.is_null() {
            return Ok(Select::default());
        }
        only_keys(v, "a select", &["filter", "sort", "fields", "maxRecords", "pageSize", "offset", "expand", "where", "order"])?;
        let n = |k: &str| -> Result<Option<usize>, Error> {
            match v.get(k) {
                None | Some(Value::Null) => Ok(None),
                Some(x) => x.as_u64().filter(|n| *n > 0).map(|n| Some(n as usize)).ok_or_else(|| bad(format!("{k} is a number, 1 or more"))),
            }
        };
        let names = |k: &str| -> Result<Option<Vec<String>>, Error> {
            match v.get(k) {
                None | Some(Value::Null) => Ok(None),
                Some(Value::Array(a)) => Ok(Some(a.iter().map(|f| f.as_str().map(String::from).ok_or_else(|| bad(format!("{k} is a list of names")))).collect::<Result<Vec<_>, _>>()?)),
                _ => Err(bad(format!("{k} is a list of names"))),
            }
        };
        let fields = names("fields")?;
        Ok(Select {
            filter: v.get("filter").filter(|f| !f.is_null()).cloned(),
            sort: v.get("sort").filter(|f| !f.is_null()).cloned(),
            fields,
            max_records: n("maxRecords")?,
            page_size: n("pageSize")?,
            offset: match v.get("offset") {
                None | Some(Value::Null) => None,
                Some(Value::String(o)) => Some(o.clone()),
                Some(_) => return Err(bad("offset is the offset a page before gave")),
            },
            expand: names("expand")?,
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

/// A select's `where`, checked: one field (not AND, OR or NOT), and
/// conditions an index reads by: `=`, `in`, or a
/// range of at most one lower and one upper bound. The field's name,
/// and whether it is an equality.
fn check_where(w: &Value, fields: Option<&Map<String, Value>>) -> Result<(String, bool), Error> {
    let elsewhere = "give the rest in filter";
    let Value::Object(m) = w else { return Err(bad("where is one field's condition: {\"Status\": {\"=\": \"Done\"}} or {\"Points\": {\">\": 3}}")) };
    if m.len() != 1 {
        return Err(bad(format!("where is one field's condition, read through its index: {elsewhere}")));
    }
    let (name, conds) = m.iter().next().unwrap_or_else(|| unreachable!());
    if matches!(name.as_str(), "AND" | "OR" | "NOT") {
        return Err(bad(format!("where is one field's condition, not {name}: give {name} in filter")));
    }
    check_field(name)?;
    let rule = fields.and_then(|f| f.get(name));
    if rule.is_some_and(|r| !crate::fields::is_primary(r) && crate::fields::wants_index(r).is_none()) {
        return Err(bad(format!("{name} has no index (its rule says index: false): give its condition in filter, or put its index back")));
    }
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
        x => return Err(unnamed(name, x)),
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
        // (An id the store made, or a primary field's value: which,
        // once the table's catalog is read, `id_of`.)
        Ok((n, Some(last.to_string())))
    }
}

fn cursor(n: usize, last: Option<&str>) -> String {
    format!("itr{n:x}/{}", last.unwrap_or(""))
}

impl<E: Env> Txn<E> {
    /// Is `id` one a record of `table` may have: an id the store makes,
    /// or, in a table with a primary field, a value of it.
    pub(crate) async fn check_record_id(&mut self, table: &str, id: &str) -> Result<(), Error> {
        let Err(e) = check_id(id) else { return Ok(()) };
        let cat = self.catalog(table).await?;
        match cat.fields.as_ref().and_then(crate::fields::primary) {
            Some(p) => crate::fields::check_key(id).map_err(|m| bad(format!("{id:?} is not a record's id ({p} of a record of {table}): it {m}"))),
            None => Err(e),
        }
    }

    pub(crate) async fn record_doc(&mut self, table: &str, id: &str) -> Result<Value, Error> {
        self.check_record_id(table, id).await?;
        match self.get_versioned_doc(table, &Value::String(id.into())).await? {
            Some((d, _)) => Ok(d),
            None => Err(Error::NotFound(format!("no record {id} in table {table}"))),
        }
    }

    /// Write record `new` (which was `old`): held to its fields' rules
    /// first, and `new` comes back as it is kept (`fields`).
    pub(crate) async fn put_record(&mut self, table: &str, old: Option<&Value>, new: &mut Value) -> Result<(), Error> {
        self.put_record_as(table, old, new, false).await
    }

    /// `put_record`. `looked_up`: the record's lookup and formula fields
    /// are as the store has just worked them out (`lookups`), not to be
    /// worked out again.
    pub(crate) async fn put_record_as(&mut self, table: &str, old: Option<&Value>, new: &mut Value, looked_up: bool) -> Result<(), Error> {
        crate::attachments::record_written(self, table, old, Some(&mut *new)).await?;
        let mut cat = self.catalog(table).await?;
        let mut noted = false;
        if cat.fields.is_none() {
            // A table from before fields were noted: those of its first
            // records, once.
            cat.fields = Some(self.fields_of_records(table).await?);
            noted = true;
        }
        let id = new["_id"].clone();
        // A link names a record that is there (`links`).
        let links = cat.fields.as_ref().map(crate::links::of).unwrap_or_default();
        if let (false, Some(f)) = (links.is_empty(), new.get_mut("f").and_then(Value::as_object_mut)) {
            self.check_links(table, &links, old.and_then(|o| o.get("f")).and_then(Value::as_object), &id, f).await?;
        }
        // A lookup field is what the records it links to hold
        // (`lookups`).
        if let (false, Some(fields), Some(f)) = (looked_up || links.is_empty(), cat.fields.as_ref(), new.get_mut("f").and_then(Value::as_object_mut)) {
            if fields.values().any(|r| crate::fields::lookup(r).is_some()) {
                self.set_lookups(table, fields, old.and_then(|o| o.get("f")).and_then(Value::as_object), f).await?;
            }
        }
        // The record's details, and the fields that show them
        // (`details`).
        if let (false, Some(fields)) = (looked_up, cat.fields.as_ref()) {
            self.set_details(table, fields, old, new, false).await?;
        }
        // A formula field is worked out of the record's other fields
        // (`formulas`), its lookups and details among them.
        if let (false, Some(fields), Some(f)) = (looked_up, cat.fields.as_ref(), new.get_mut("f").and_then(Value::as_object_mut)) {
            crate::formulas::set(table, fields, old.and_then(|o| o.get("f")).and_then(Value::as_object), f, true)?;
        }
        if let (Some(fields), Some(f)) = (cat.fields.as_mut(), new.get_mut("f").and_then(Value::as_object_mut)) {
            // (Noted first: a field seen now has an index, and what an
            // index holds is a rule of its values.)
            noted |= crate::fields::note(fields, f);
            crate::fields::apply(fields, old.and_then(|o| o.get("f")).and_then(Value::as_object), f)?;
            // A record's id is its primary field's value, from when it
            // is made (`create_records`) for as long as it is there.
            if let Some(p) = crate::fields::primary(fields) {
                if f.get(p) != Some(&id) {
                    return Err(Error::Rule(format!("{p} is the table's primary field: a record keeps the value it was made with ({id}); delete the record and make another")));
                }
            }
        }
        if noted {
            self.born_indexed(table, &mut cat).await?;
            self.put_catalog(table, &cat)?;
        }
        self.index_work(table, &cat)?;
        self.write_doc(table, &mut cat, &id, old, Some(new)).await.map_err(|e| match e {
            // "f.Email = "a@b.c" in index f_Email", as its user knows it.
            Error::Duplicate(m) => Error::Duplicate(m.strip_prefix("f.").unwrap_or(&m).split(" in index ").next().unwrap_or(&m).to_string()),
            e => e,
        })?;
        crate::rollups::record_written(self, table, &cat, old, Some(new)).await?;
        if let (Some(o), false) = (old, cat.linked.is_empty()) {
            // The records that keep a field of this one (`lookups`).
            self.note_lookups(table, &cat, o, new)?;
        }
        crate::automations::record_written(self, table, old, Some(new)).await
    }

    /// The indexes of a table with no record yet are there from its
    /// first: each field's is named in `cat`, ready, with nothing to
    /// build. (A field first seen in a table that has records waits for
    /// the node's index task, which gives those records their entries.)
    async fn born_indexed(&mut self, table: &str, cat: &mut crate::docs::Catalog) -> Result<(), Error> {
        let Some(fields) = cat.fields.as_ref() else { return Ok(()) };
        let of = |i: &crate::docs::IndexSpec| i.field.strip_prefix("f.").map(String::from);
        let missing: Vec<(String, bool)> = fields
            .iter()
            .filter_map(|(name, r)| Some((name.clone(), crate::fields::wants_index(r)?)))
            .filter(|(name, _)| !cat.indexes.iter().any(|i| of(i).as_deref() == Some(name.as_str())))
            .collect();
        if missing.is_empty() {
            return Ok(());
        }
        // No record, and no entry a drop left behind.
        let sp = self.sp()?.clone();
        for p in [sp.doc_prefix(table), sp.indexes_prefix(table)] {
            if !self.scan(&p, &crate::keys::prefix_end(&p), 1, 1).await?.0.is_empty() {
                return Ok(());
            }
        }
        for (name, unique) in missing {
            let made = self.db().tree.env.random().max(1);
            cat.indexes.push(crate::docs::IndexSpec { name: format!("f_{name}"), field: format!("f.{name}"), unique, ready: true, multikey: false, made });
        }
        Ok(())
    }

    /// Are `cat`'s indexes not what its fields' rules declare? The
    /// node's index task is told (`indexes`).
    fn index_work(&mut self, table: &str, cat: &crate::docs::Catalog) -> Result<(), Error> {
        if cat.index_work() {
            let sp = self.sp()?.clone();
            let table = table.to_string();
            self.after_commit(move |db| db.indexes.look(&sp, &table));
        }
        Ok(())
    }

    /// The names of the fields of the table's first 1,000 records.
    async fn fields_of_records(&mut self, table: &str) -> Result<Map<String, Value>, Error> {
        let pfx = self.sp()?.doc_prefix(table);
        let (docs, _) = self.scan(&pfx, &crate::keys::prefix_end(&pfx), 1000, 1).await?;
        let mut fields = Map::new();
        for (_, b) in &docs {
            let d: Value = serde_json::from_slice(b).map_err(|e| Error::Corrupt(format!("record: {e}")))?;
            if let Some(f) = d.get("f").and_then(Value::as_object) {
                crate::fields::note(&mut fields, f);
            }
        }
        Ok(fields)
    }

    /// The table's fields and their rules (`fields`): every name a record
    /// has had, each with its `schema`, `required`, `unique` and `index`
    /// if it has them; `building` while its index is not ready, and
    /// `uniqueRefused` or `indexRefused` with why one could not be kept.
    pub async fn describe(&mut self, table: &str) -> Result<Value, Error> {
        check_table(table)?;
        let cat = self.catalog(table).await?;
        self.index_work(table, &cat)?;
        let fields = match &cat.fields {
            Some(f) => f.clone(),
            None => self.fields_of_records(table).await?,
        };
        self.lookup_work(&cat)?;
        let mut listed = described(&cat, &fields);
        // A lookup or a formula whose records are still being brought up
        // to date.
        let lookups = crate::lookups::of(&fields);
        if !lookups.is_empty() || fields.values().any(|r| crate::fields::formula(r).is_some() || crate::fields::auto(r).is_some()) {
            let mut targets: Vec<String> = lookups.iter().filter_map(|(_, link, _)| Some(crate::fields::link(fields.get(link)?)?.0.to_string())).collect();
            targets.sort();
            targets.dedup();
            if self.lookups_waiting(table, &targets).await? {
                for e in listed.iter_mut().filter(|e| e.get("lookup").is_some() || e.get("formula").is_some() || e.get("auto").is_some()) {
                    e["refreshing"] = json!(true);
                }
            }
        }
        let mut d = json!({"fields": listed});
        if !cat.linked.is_empty() {
            // The link fields whose records link to this table's.
            // (And which of this table's fields their lookups keep.)
            d["linkedFrom"] = cat
                .linked
                .iter()
                .map(|l| match l.lookups.is_empty() {
                    true => json!({"table": l.table, "field": l.field}),
                    false => json!({"table": l.table, "field": l.field, "lookups": l.lookups}),
                })
                .collect();
        }
        Ok(d)
    }

    /// Set a field's rule: `{"name", "schema", "required", "unique",
    /// "index", "primary", "link", "lookup", "formula"}`, of which only the name is needed (a rule
    /// left out is taken off; `index` left out is true, as for a field
    /// with no rule). The field as `describe` gives it.
    pub async fn set_field(&mut self, table: &str, rule: &Value) -> Result<Value, Error> {
        check_table(table)?;
        only_keys(rule, "a field's rule", &["name", "schema", "required", "unique", "index", "primary", "link", "lookup", "formula", "auto"])?;
        let name = rule.get("name").and_then(Value::as_str).ok_or_else(|| bad("a field's rule names the field"))?;
        check_field(name)?;
        let flag = |k: &str| match rule.get(k) {
            None | Some(Value::Null) => Ok(false),
            Some(Value::Bool(b)) => Ok(*b),
            Some(_) => Err(bad(format!("{k} is true or false"))),
        };
        let mut r = Map::new();
        if let Some(s) = rule.get("schema").filter(|s| !s.is_null()) {
            crate::fields::check_schema(s)?;
            r.insert("schema".into(), s.clone());
        }
        if flag("required")? {
            r.insert("required".into(), json!(true));
        }
        if flag("unique")? {
            r.insert("unique".into(), json!(true));
        }
        // (Every field has an index: only that one has none is kept.)
        if matches!(rule.get("index"), Some(Value::Bool(false))) {
            r.insert("index".into(), json!(false));
        } else {
            flag("index")?;
        }
        let primary = flag("primary")?;
        if primary {
            // (Its values are the records' ids: no two alike, and the
            // records in their order.)
            r.remove("unique");
            r.remove("index");
            r.insert("primary".into(), json!(true));
        }
        // A link: ids of another table's records (`links`).
        if let Some(l) = rule.get("link").filter(|l| !l.is_null()) {
            let l = crate::fields::check_link(l)?;
            if r.contains_key("schema") {
                return Err(bad("a link's value is a record's id, or a list of ids: it takes no schema"));
            }
            if primary {
                return Err(bad("a table's primary field is no link: its values are its own records' ids"));
            }
            if r.contains_key("index") {
                return Err(bad("a link keeps its index: a delete of a linked record finds what links to it by it"));
            }
            r.insert("link".into(), l);
        }
        // A lookup: a field of the record a link names, kept here
        // (`lookups`).
        if let Some(l) = rule.get("lookup").filter(|l| !l.is_null()) {
            let l = crate::fields::check_lookup(l)?;
            if let Some(k) = ["schema", "required", "unique", "primary", "link"].iter().find(|k| r.contains_key(**k)) {
                return Err(bad(format!("a lookup is written by the store, from the record its link names: it takes no {k}")));
            }
            r.insert("lookup".into(), l);
        }
        // A formula: worked out of the record's other fields
        // (`formulas`).
        if let Some(t) = rule.get("formula").filter(|t| !t.is_null()) {
            let Some(t) = t.as_str().filter(|t| !t.trim().is_empty()) else { return Err(bad("a formula is its text: \"Price * Qty\"")) };
            if let Some(k) = ["schema", "required", "unique", "primary", "link", "lookup"].iter().find(|k| r.contains_key(**k)) {
                return Err(bad(format!("a formula is written by the store, worked out of the record's other fields: it takes no {k}")));
            }
            r.insert("formula".into(), json!(t));
        }
        // A detail of the record: when it was made or changed, by whom,
        // or its number (`details`).
        if let Some(a) = rule.get("auto").filter(|a| !a.is_null()) {
            let a = crate::details::check(a)?;
            if let Some(k) = ["schema", "required", "unique", "primary", "link", "lookup", "formula"].iter().find(|k| r.contains_key(**k)) {
                return Err(bad(format!("a record's {a} is written by the store: it takes no {k}")));
            }
            r.insert("auto".into(), json!(a));
        }
        let mut cat = self.catalog(table).await?;
        let mut fields = match cat.fields.take() {
            Some(f) => f,
            None => self.fields_of_records(table).await?,
        };
        // A table's primary field is named before its first record, and
        // stays: its records' ids are its values.
        let was = crate::fields::primary(&fields).map(String::from);
        if primary != (was.as_deref() == Some(name)) {
            let pfx = self.sp()?.doc_prefix(table);
            if !self.scan(&pfx, &crate::keys::prefix_end(&pfx), 1, 1).await?.0.is_empty() {
                return Err(bad(match &was {
                    Some(w) if !primary => format!("{w} is {table}'s primary field, and stays so while the table has records: give its rule \"primary\": true"),
                    Some(w) => format!("{w} is {table}'s primary field, and a table's is named before its first record"),
                    None => format!("a table's primary field is named before its first record, and {table} has records: their ids are the store's"),
                }));
            }
            if let (true, Some(w)) = (primary, &was) {
                return Err(bad(format!("{w} is {table}'s primary field: take its rule's \"primary\" off first")));
            }
        }
        if !fields.contains_key(name) && fields.len() >= crate::fields::MAX_SEEN {
            return Err(Error::Limit(format!("a table keeps rules for the first {} fields its records had", crate::fields::MAX_SEEN)));
        }
        let indexed = |f: &Map<String, Value>| f.values().filter(|r| crate::fields::wants_index(r).is_some()).count();
        let before = indexed(&fields);
        let link_of = |f: &Map<String, Value>| f.get(name).and_then(crate::fields::link).map(|(t, _)| t.to_string());
        let lookup_of = |f: &Map<String, Value>| f.get(name).and_then(crate::fields::lookup).map(|(l, s)| (l.to_string(), s.to_string()));
        let formula_of = |f: &Map<String, Value>| f.get(name).and_then(crate::fields::formula).map(String::from);
        let auto_of = |f: &Map<String, Value>| f.get(name).and_then(crate::fields::auto).map(String::from);
        let (linked_to, looked_up, formula_was, auto_was) = (link_of(&fields), lookup_of(&fields), formula_of(&fields), auto_of(&fields));
        // A record's number is a field of its own: one the table's
        // records may have values of already is not made one (two
        // records could then have the same).
        if rule.get("auto").and_then(Value::as_str) == Some("number") && auto_was.as_deref() != Some("number") && fields.contains_key(name) {
            let counted = self.get(&crate::details::count_key(self.sp()?, table, name)).await?.is_some();
            if !counted {
                return Err(bad(format!("{name} is a field of {table} already: a record's number is a field of its own, so name a new one")));
            }
        }
        fields.insert(name.into(), Value::Object(r));
        let (links_to, looks_up, formula, auto) = (link_of(&fields), lookup_of(&fields), formula_of(&fields), auto_of(&fields));
        // A formula is one, of the table's fields (`formulas`).
        crate::formulas::check(table, name, &fields)?;
        // What another table looks up is written, not worked out of a
        // lookup: a lookup keeps a field one link away.
        if formula.is_some() || looks_up.is_some() {
            for l in &cat.linked {
                if let Some(s) = l.lookups.iter().find(|s| crate::fields::formula(&fields[s.as_str()]).is_some() && crate::formulas::from_lookup(&fields, s)) {
                    return Err(bad(format!("{s} is looked up by {}, and its formula would be worked out of a lookup of {table}: a lookup keeps a field that is one link away", l.table)));
                }
            }
        }
        if linked_to.is_some() && linked_to != links_to {
            if let Some((l, _, _)) = crate::lookups::of(&fields).into_iter().find(|(_, link, _)| link == name) {
                return Err(bad(format!("{l} is a lookup through {name}: take its rule's \"lookup\" off before this link is taken off or made to another table")));
            }
        }
        if indexed(&fields) > before.max(crate::indexes::MAX_INDEXES) {
            return Err(Error::Limit(format!("a table has at most {} indexes: give this field's rule \"index\": false, or another field's first", crate::indexes::MAX_INDEXES)));
        }
        if serde_json::to_vec(&fields).map(|b| b.len()).unwrap_or(usize::MAX) > crate::fields::MAX_RULES {
            return Err(Error::Limit(format!("a table's rules are at most {} KiB of JSON", crate::fields::MAX_RULES >> 10)));
        }
        let all = described(&cat, &fields);
        cat.fields = Some(fields);
        // The table linked to notes that this field links to it.
        self.relink(table, name, linked_to.as_deref(), links_to.as_deref(), &mut cat).await?;
        // ... and which of its fields this table's lookups keep.
        let fields = cat.fields.take().unwrap_or_default();
        let told = self.relookup(table, name, looked_up, looks_up, &fields, &mut cat).await;
        cat.fields = Some(fields);
        let mut filling = told?;
        // A formula that is new or changed is filled, of the records
        // there are, by the node's task (`lookups`).
        let records = match &formula {
            Some(_) => self.find(table, &json!({}), &crate::docs::FindOpts { sort: Some(json!([["_id", 1]])), limit: Some(crate::formulas::SAMPLE), ..Default::default() }).await?,
            None => Vec::new(),
        };
        if !(filling || records.is_empty() || formula == formula_was) {
            self.note_fill(table)?;
            filling = true;
        }
        // ... and so is a detail's field (`details`).
        if !filling && auto.is_some() && auto != auto_was {
            let pfx = self.sp()?.doc_prefix(table);
            if !self.scan(&pfx, &crate::keys::prefix_end(&pfx), 1, 1).await?.0.is_empty() {
                self.note_fill(table)?;
                filling = true;
            }
        }
        self.put_catalog(table, &cat)?;
        self.index_work(table, &cat)?;
        let mut rule = all.into_iter().find(|f| f["name"] == name).unwrap_or_default();
        if filling {
            rule["refreshing"] = json!(true);
        }
        // What the formula is of the table's first records: how many
        // could not be worked out, and why the first could not.
        if let (Some(fields), false) = (cat.fields.as_ref().filter(|_| formula.is_some()), records.is_empty()) {
            let empty = Map::new();
            let errors: Vec<String> = records.iter().filter_map(|d| crate::formulas::sample(fields, name, d.get("f").and_then(Value::as_object).unwrap_or(&empty)).err()).collect();
            rule["sample"] = match errors.first() {
                Some(e) => json!({"records": records.len(), "errors": errors.len(), "error": e}),
                None => json!({"records": records.len(), "errors": 0}),
            };
        }
        Ok(rule)
    }

    /// Make records of the fields given; the records made.
    pub async fn create_records(&mut self, table: &str, fields: &[Value]) -> Result<Vec<Value>, Error> {
        check_table(table)?;
        writes(fields.len())?;
        // The fields of all of them are noted before the first is
        // written: a table's first records name its fields' indexes,
        // ready, whichever of them has which field.
        if fields.len() > 1 {
            let mut cat = self.catalog(table).await?;
            let mut noted = false;
            if cat.fields.is_none() {
                cat.fields = Some(self.fields_of_records(table).await?);
                noted = true;
            }
            if let Some(known) = cat.fields.as_mut() {
                for f in fields {
                    noted |= crate::fields::note(known, &clean(f)?);
                }
            }
            if noted {
                self.born_indexed(table, &mut cat).await?;
                self.put_catalog(table, &cat)?;
            }
        }
        // A table with a primary field: a record's id is its value.
        let keyed = self.catalog(table).await?.fields.filter(|f| crate::fields::primary(f).is_some());
        let mut out = Vec::new();
        for f in fields {
            let mut f = clean(f)?;
            let id = match keyed.as_ref().and_then(|k| Some((k, crate::fields::primary(k)?))) {
                Some((k, p)) => crate::fields::key(k, p, &mut f)?,
                None => new_id(self.db()),
            };
            let ms = self.db().tree.env.unix_ms();
            let mut doc = json!({"_id": id, "c": ms, "f": f});
            if self.get_versioned_doc(table, &doc["_id"]).await?.is_some() {
                return Err(match keyed.as_ref().and_then(crate::fields::primary) {
                    Some(p) => Error::Duplicate(format!("{p} = {}", doc["_id"])),
                    None => Error::Conflict,
                });
            }
            self.put_record(table, None, &mut doc).await?;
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
        let fields = self.catalog(table).await?.fields;
        for r in recs {
            only_keys(r, "a record to update", RECORD_KEYS)?;
            let id = r.get("id").and_then(|i| i.as_str()).ok_or_else(|| bad("each record to update gives its id"))?;
            let old = self.record_doc(table, id).await?;
            met(table, fields.as_ref(), &old, r)?;
            let mut new = self.changed(&old, r, replace, fields.as_ref().and_then(crate::fields::primary))?;
            if new != old {
                self.put_record(table, Some(&old), &mut new).await?;
            }
            out.push(record_json(&new, None));
        }
        Ok(out)
    }

    /// `old` with record `r`'s `fields` and `increment` applied.
    /// `primary`: the table's primary field, which a replace that does
    /// not give it keeps (it is which record this is).
    fn changed(&self, old: &Value, r: &Value, replace: bool, primary: Option<&str>) -> Result<Value, Error> {
        let given = r.get("fields").cloned().unwrap_or(json!({}));
        let Value::Object(g) = &given else { return Err(bad("a record's fields are an object")) };
        let was = old.get("f").and_then(|v| v.as_object()).cloned().unwrap_or_default();
        let mut f = if replace { Map::new() } else { was.clone() };
        if let (true, Some((p, v))) = (replace, primary.and_then(|p| Some((p, was.get(p)?)))) {
            f.insert(p.into(), v.clone());
        }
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
        let fields = self.catalog(table).await?.fields;
        for r in recs {
            only_keys(r, "a record of an upsert", RECORD_KEYS)?;
            let given = r.get("fields").cloned().unwrap_or(json!({}));
            let incs = increments(r)?;
            let old = if let Some(id) = r.get("id").and_then(|i| i.as_str()) {
                Some(self.record_doc(table, id).await?)
            } else {
                let mut q = Map::new();
                for m in merge_on {
                    match given.get(m) {
                        // (As what a condition compares with: `operand`.)
                        Some(v) if v.is_object() || v.is_array() => return Err(bad(format!("an upsert matches on text, a number, true or false: {m} is {}", if v.is_array() { "a list" } else { "an object" }))),
                        Some(v) if !v.is_null() => {
                            let v = if fields.as_ref().is_some_and(|f| crate::fields::is_date_time(f, m)) { crate::fields::utc(v) } else { v.clone() };
                            // (By its id, if on the table's primary field.)
                            let path = if fields.as_ref().and_then(crate::fields::primary) == Some(m.as_str()) { "_id".to_string() } else { format!("f.{m}") };
                            q.insert(path, json!({"$eq": v}));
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
                    met(table, fields.as_ref(), &old, r)?;
                    let mut new = self.changed(&old, r, replace, fields.as_ref().and_then(crate::fields::primary))?;
                    if new != old {
                        self.put_record(table, Some(&old), &mut new).await?;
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

    /// Delete records by id. What links to one (`links`) is dealt with
    /// first, as its link's rule says: the delete refused, the link
    /// cleared (`"unlinked": [{"table", "id", "field"}]` beside the
    /// record's `"deleted": true`), or the linking record deleted too
    /// (`"alsoDeleted": [{"table", "id"}]`).
    pub async fn delete_records(&mut self, table: &str, ids: &[String]) -> Result<Vec<Value>, Error> {
        check_table(table)?;
        writes(ids.len())?;
        let mut out = Vec::new();
        // (A record that links to another of the same call refuses
        // nothing: it is going too.)
        let mut doomed: BTreeSet<(String, String)> = ids.iter().map(|i| (table.to_string(), i.clone())).collect();
        let mut left = crate::links::MAX_UNLINK;
        for id in ids {
            let old = self.record_doc(table, id).await?;
            // (Its own fields are left as they are: it is among the
            // doomed, which nothing clears.)
            let (also, unlinked) = self.unlink(table, id, &mut doomed, &mut left).await?;
            self.delete_record(table, &old).await?;
            let mut done = json!({"id": id, "deleted": true});
            if !also.is_empty() {
                done["alsoDeleted"] = Value::Array(also);
            }
            if !unlinked.is_empty() {
                done["unlinked"] = Value::Array(unlinked);
            }
            out.push(done);
        }
        Ok(out)
    }

    /// Delete the record that is document `old`: its index entries, its
    /// attachments, its part of the rollups, its automations' events.
    pub(crate) async fn delete_record(&mut self, table: &str, old: &Value) -> Result<(), Error> {
        crate::attachments::record_written(self, table, Some(old), None).await?;
        let mut cat = self.catalog(table).await?;
        self.write_doc(table, &mut cat, &old["_id"], Some(old), None).await?;
        crate::rollups::record_written(self, table, &cat, Some(old), None).await?;
        crate::automations::record_written(self, table, Some(old), None).await
    }

    pub async fn find_record(&mut self, table: &str, id: &str) -> Result<Value, Error> {
        self.find_expanded(table, id, &[]).await
    }

    /// `find_record`, with the records it links to by the link fields
    /// `expand` alongside (`"linked"`, `links`).
    pub async fn find_expanded(&mut self, table: &str, id: &str, expand: &[String]) -> Result<Value, Error> {
        check_table(table)?;
        let doc = self.record_doc(table, id).await?;
        let mut rec = record_json(&doc, None);
        if !expand.is_empty() {
            let cat = self.catalog(table).await?;
            let links = Self::expanded(table, cat.fields.as_ref(), expand)?;
            rec["linked"] = self.linked(&links, &doc, &mut Default::default()).await?;
        }
        Ok(rec)
    }

    /// A page of records, and the offset of the next if there is one.
    pub async fn select_records(&mut self, table: &str, s: &Select) -> Result<(Vec<Value>, Option<String>), Error> {
        let (recs, next, _) = self.select_page(table, s).await?;
        Ok((recs, next))
    }

    /// `select_records`, and what the page cost to read: `{"keys",
    /// "bytes"}` the call read of the store (what a call's limits count:
    /// records, index entries, the table's catalog), `"records"` and
    /// `"indexEntries"` of them, and `"index"`, the field whose index
    /// it read by (none: the table was read in the order of its ids).
    pub async fn select_page(&mut self, table: &str, s: &Select) -> Result<(Vec<Value>, Option<String>, Value), Error> {
        let (keys, bytes) = (self.used.read_keys, self.used.read_bytes);
        check_table(table)?;
        let page = s.page_size.unwrap_or(MAX_PAGE);
        if page > MAX_PAGE {
            return Err(Error::Limit(format!("a page is at most {MAX_PAGE} records")));
        }
        let (before, last) = match &s.offset {
            Some(o) => cursor_parse(o)?,
            None => (0, None),
        };
        let cat = self.catalog(table).await?;
        let links = Self::expanded(table, cat.fields.as_ref(), s.expand.as_deref().unwrap_or_default())?;
        let want = match s.max_records {
            Some(m) if m <= before => return Ok((Vec::new(), None, json!({"keys": 0, "bytes": 0, "records": 0, "indexEntries": 0}))),
            Some(m) => page.min(m - before),
            None => page,
        };
        if last.as_ref().is_some_and(|l| !id_of(cat.fields.as_ref(), l)) {
            return Err(bad("not an offset this table gave"));
        }
        self.index_work(table, &cat)?;
        self.lookup_work(&cat)?;
        let mut q = match &s.filter {
            Some(f) => to_query_of(f, cat.fields.as_ref())?,
            None => json!({}),
        };
        // The query builder's (`where`, `order`): one condition read
        // through its field's index, and the filter checked on each
        // record that gives. The filter goes in an `$or` of one, which
        // no plan looks into (`query::top_conds`), so it cannot choose
        // another index, whose records would come in another order.
        let built = s.where_.is_some() || s.order.is_some();
        let mut by_where = None;
        if built {
            if s.sort.is_some() {
                return Err(bad("a select with where or order takes no sort: it is in the order of the index it reads, lowest or highest first (order: \"asc\" or \"desc\")"));
            }
            if s.filter.is_some() {
                q = json!({"$or": [q]});
            }
            if let Some(w) = &s.where_ {
                let (name, eq) = check_where(w, cat.fields.as_ref())?;
                let wq = to_query_of(w, cat.fields.as_ref())?;
                q = if s.filter.is_some() { json!({"$and": [wq, q]}) } else { wq };
                by_where = Some((name, eq));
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
        // Sorted: past the last record's entry, where an index of the
        // field sorted by gives the records in order; else past the
        // records before (sorted again each page).
        // (By the table's primary field, lowest first, is the order of
        // the ids: as unsorted.)
        let primary = cat.fields.as_ref().and_then(crate::fields::primary);
        let sort = match (&s.sort, built) {
            // Along where's field (one value's entries, an equality's,
            // are in the order of the records' ids), or the ids.
            (_, true) => {
                let dir = s.order.unwrap_or(1);
                let st = match &by_where {
                    Some((name, false)) => to_sort(&json!([{"field": name, "direction": if dir < 0 { "desc" } else { "asc" }}]), primary)?,
                    _ => json!([["_id", dir]]),
                };
                Some(st).filter(|t| *t != json!([["_id", 1]]))
            }
            (Some(st), false) => Some(to_sort(st, primary)?).filter(|t| *t != json!([["_id", 1]])),
            (None, false) => None,
        };
        let (sort, skip, after) = match sort {
            Some(st) => (Some(st), before, last.clone().map(Value::String)),
            None => {
                if let Some(l) = &last {
                    q = json!({"$and": [q, {"_id": {"$gt": l}}]});
                }
                // In id order whatever the plan (an index gives its
                // entries by value): the next page starts after an id.
                (Some(json!([["_id", 1]])), 0, None)
            }
        };
        let (docs, ex) = self.find_explain(table, &q, &FindOpts { sort, after, skip, limit: Some(want + 1), projection: None }).await?;
        let more = docs.len() > want && s.max_records.is_none_or(|m| before + want < m);
        let docs = &docs[..docs.len().min(want)];
        let mut recs: Vec<Value> = docs.iter().map(|d| record_json(d, only.as_ref())).collect();
        if !links.is_empty() {
            // The records each links to, alongside (`links`).
            let mut seen = Default::default();
            for (rec, d) in recs.iter_mut().zip(docs) {
                rec["linked"] = self.linked(&links, d, &mut seen).await?;
            }
        }
        let next = more.then(|| cursor(before + recs.len(), docs.last().and_then(|d| d["_id"].as_str())));
        let mut cost = json!({"keys": self.used.read_keys - keys, "bytes": self.used.read_bytes - bytes, "records": ex.docs_examined, "indexEntries": ex.index_keys});
        if let Some(i) = &ex.index {
            cost["index"] = json!(i.strip_prefix("f.").unwrap_or(i));
        }
        Ok((recs, next, cost))
    }
}

/// A catalog's fields as `describe` answers them.
fn described(cat: &crate::docs::Catalog, fields: &Map<String, Value>) -> Vec<Value> {
    let mut out = Vec::new();
    for (name, r) in fields {
        let mut e = r.as_object().cloned().unwrap_or_default();
        e.insert("name".into(), json!(name));
        if let Some(unique) = crate::fields::wants_index(r) {
            if !cat.indexes.iter().any(|i| i.unique == unique && i.ready && i.field.strip_prefix("f.") == Some(name.as_str())) {
                e.insert("building".into(), json!(true));
            }
        }
        out.push(Value::Object(e));
    }
    out
}

/// What a record to update or upsert may give. `createdTime`, `linked`:
/// a record as a select gave it may be given back; the time it was made
/// stays, and the records it links to are not written.
const RECORD_KEYS: &[&str] = &["id", "fields", "increment", "when", "createdTime", "linked"];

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
fn met(table: &str, fields: Option<&Map<String, Value>>, old: &Value, r: &Value) -> Result<(), Error> {
    let Some(w) = r.get("when").filter(|w| !w.is_null()) else { return Ok(()) };
    let f = crate::query::parse_filter(&to_query_of(w, fields)?)?;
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
/// {"table": "Tasks", "delete": ["rec...", ...]}              {"records": [{"id", "deleted": true, "unlinked", "alsoDeleted"}]}
/// {"table": "Tasks", "find": "rec...", "expand": [...]}      the record (with "linked", if expand)
/// {"table": "Tasks", "select": {"filter", "sort", "fields", "maxRecords", "pageSize", "offset", "expand"}}
///                                                 {"records": [...], "offset": "...", "cost": {...}} (no offset:
///                                                 the last page; cost: what the page read, `select_page`)
/// {"table": "Tasks", "describe": true}                       {"fields": [{"name", "schema", "required", "unique", "index"}, ...],
///                                                 "linkedFrom": [{"table", "field", "lookups"}]}
/// {"table": "Tasks", "setField": {"name", "schema", "required", "unique", "index", "primary", "link", "lookup", "formula"}}    the field
/// {"table": "Tasks", "parquet": {"filter", "fields", "offset"}}
///                                                 {"type", "file" (base64 Parquet), "rows", "fields", "offset"} (`tables_parquet`)
/// ```
///
/// Every field has an index unless its rule says `"index": false`
/// (`fields`, `indexes`).
pub async fn call<E: Env>(t: &mut Txn<E>, c: &Value) -> Result<Value, Error> {
    // An attachment, by its id (`attachments`).
    if let Some(a) = c.get("attachment") {
        only_keys(c, "a read of an attachment", &["attachment"])?;
        let id = a.as_str().ok_or_else(|| bad("attachment takes an attachment's id"))?;
        return crate::attachments::read_call(t, id).await;
    }
    if c.get("rollup").is_some() || c.get("rollups").is_some() {
        return crate::rollups::call(t, c).await;
    }
    let table = c.get("table").and_then(|v| v.as_str()).ok_or_else(|| bad("a call names its table"))?;
    let list = |k: &str| -> Result<&Vec<Value>, Error> { c.get(k).and_then(|v| v.as_array()).ok_or_else(|| bad(format!("{k} takes a list"))) };
    let replace = c.get("replace").and_then(|v| v.as_bool()).unwrap_or(false);
    let ops = ["create", "update", "upsert", "delete", "find", "select", "describe", "setField", "upload", "parquet"];
    let given: Vec<&str> = ops.iter().copied().filter(|k| c.get(*k).is_some()).collect();
    if given.len() != 1 {
        return Err(bad(format!("a call does one of {}", ops.join(", "))));
    }
    match given[0] {
        "update" => only_keys(c, "an update", &["table", "update", "replace"])?,
        "upsert" => only_keys(c, "an upsert", &["table", "upsert", "mergeOn", "replace"])?,
        "find" => only_keys(c, "a find", &["table", "find", "expand"])?,
        op => only_keys(c, "a call", &["table", op])?,
    }
    match given[0] {
        "create" => {
            let mut fields = Vec::new();
            for r in list("create")? {
                only_keys(r, "a record to create", &["fields"])?;
                fields.push(r.get("fields").cloned().unwrap_or(json!({})));
            }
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
        "upload" => crate::attachments::upload_call(t, table, &c["upload"]).await,
        "describe" => t.describe(table).await,
        "setField" => t.set_field(table, &c["setField"]).await,
        "parquet" => t.parquet_call(table, &c["parquet"]).await,
        "find" => {
            let id = c["find"].as_str().ok_or_else(|| bad("find takes a record's id"))?;
            let expand: Vec<String> = match c.get("expand") {
                None | Some(Value::Null) => Vec::new(),
                Some(Value::Array(a)) => a.iter().map(|f| f.as_str().map(String::from).ok_or_else(|| bad("expand is a list of names"))).collect::<Result<_, _>>()?,
                Some(_) => return Err(bad("expand is a list of names")),
            };
            t.find_expanded(table, id, &expand).await
        }
        _ => {
            let (recs, next, cost) = t.select_page(table, &Select::from_json(&c["select"])?).await?;
            let mut o = json!({"records": recs, "cost": cost});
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
        let q = to_query(&json!({"Status": {"=": "Done"}, "Points": {">": 3, "<=": 9}})).unwrap();
        assert_eq!(q, json!({"$and": [{"f.Points": {"$gt": 3, "$lte": 9}}, {"f.Status": {"$eq": "Done"}}]}));
        assert_eq!(to_query(&json!({"OR": [{"A": {"=": 1}}, {"B": {"empty": true}}]})).unwrap(), json!({"$or": [{"f.A": {"$eq": 1}}, {"f.B": {"$eq": null}}]}));
        assert_eq!(to_query(&json!({"NOT": {"A": {"contains": "x"}}})).unwrap(), json!({"$nor": [{"f.A": {"$contains": "x"}}]}));
        for b in [json!({"a.b": {"=": 1}}), json!({"$where": {"=": 1}}), json!({"A": {"~": 1}}), json!({"OR": []}), json!({"A": {"in": 3}})] {
            assert!(to_query(&b).is_err(), "{b}");
        }
        // No part of it is read two ways: a plain value is not `=`, and
        // what a condition compares with is text, a number, true or
        // false (never an object, which there would be conditions, nor a
        // list, nor null).
        for b in [
            json!({"A": 1}),
            json!({"A": "x"}),
            json!({"A": true}),
            json!({"A": null}),
            json!({"A": [1]}),
            json!({"NOT": {"A": 1}}),
            json!({"OR": [{"A": {"=": 1}}, {"B": true}]}),
            json!({"A": {}}),
            json!({"NOT": {"A": {}}}),
            json!({"A": {"=": null}}),
            json!({"A": {"=": {"!=": ""}}}),
            json!({"A": {"=": {}}}),
            json!({"A": {"=": [1]}}),
            json!({"A": {"!=": {"$ne": 1}}}),
            json!({"A": {">": {"$gt": 1}}}),
            json!({"A": {"<=": null}}),
            json!({"A": {"in": [1, [2]]}}),
            json!({"A": {"in": [{"=": 1}]}}),
            json!({"A": {"notIn": [null]}}),
        ] {
            assert!(matches!(to_query(&b), Err(Error::Invalid(_))), "{b}");
        }
        for (ok, q) in [
            (json!({"A": {"=": "x", "!=": 2, ">": false}}), json!({"f.A": {"$eq": "x", "$ne": 2, "$gt": false}})),
            (json!({"A": {"in": [1, "x", true], "notIn": []}}), json!({"f.A": {"$in": [1, "x", true], "$nin": []}})),
        ] {
            assert_eq!(to_query(&ok).unwrap(), q);
        }
        // A filter that a definition kept is read as it was then.
        assert_eq!(to_query_kept(&json!({"A": 1, "B": {"=": null}, "NOT": {"C": [1]}}), None).unwrap(), json!({"$and": [{"f.A": {"$eq": 1}}, {"f.B": {"$eq": null}}, {"$nor": [{"f.C": {"$eq": [1]}}]}]}));
    }
}
