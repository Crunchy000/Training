//! Collections of JSON documents (`SQLSHARD.md`, "Documents"): a
//! schemaless API in the shape of MongoDB's, on the same databases as SQL.
//!
//! A collection is one table of the database, made on its first write:
//!
//! ```text
//! CREATE TABLE "users" (_id NOT NULL PRIMARY KEY CHECK (typeof(_id) IN ('text', 'integer')),
//!                       doc TEXT NOT NULL CHECK (json_type(doc) = 'object'))
//! ```
//!
//! `doc` is the document's JSON text (as SQLite's `json()` writes it, its
//! keys in the order they came), without its `_id`, which is the column.
//! An `_id` is a string or an integer, given or made (24 hex digits).
//! The table is an ordinary one: SQL reads it too (`doc ->> '$.name'`),
//! and a named database may hold collections and tables side by side.
//!
//! A document call is one entry of a batch (`wire`), beside `sql` ones:
//!
//! ```text
//! {"docs": "users", "insert": "[{\"name\": \"ada\", \"age\": 36}]"}       the documents' JSON text, an array
//! {"docs": "users", "find": {"age": {"$gt": 30}}, "sort": [["age", -1]], "skip": 0, "limit": 10}
//! {"docs": "users", "count": {...}}
//! {"docs": "users", "update": {...}, "with": {"$set": {"x": 1}}, "many": false, "upsert": false}
//! {"docs": "users", "replace": {...}, "with": "{\"name\": \"ada\"}", "upsert": false}
//! {"docs": "users", "delete": {...}, "many": false}
//! {"docs": "users", "index": [["age", 1]], "unique": false}
//! {"docs": "users", "drop_index": "age_1"}
//! {"docs": "users", "drop": true}
//! ```
//!
//! Each is turned here into SQL (its values always as parameters, its
//! field names as JSON paths quoted in SQL string literals) and run with
//! the batch's own statements: under the same authorizer, budget of
//! steps, share of memory and answer, in the same transaction. So a
//! document call can do nothing a tenant's own SQL could not, and the
//! code here is not between one tenant and another (`hostile.rs` attacks
//! it all the same: it runs in the task every tenant shares, so it may
//! not panic, recurse without end or take memory without bound).
//!
//! Filters: `{field: value}` (equal, of the same JSON type), `$eq`, `$ne`,
//! `$gt`, `$gte`, `$lt`, `$lte` (numbers with numbers, strings with
//! strings), `$in`, `$nin`, `$exists`, `$type`, `$size`, `$all`,
//! `$elemMatch`, `$not`, `$and`, `$or`, `$nor`; fields by dotted paths
//! (`address.city`, `items.0.sku`). One difference from MongoDB: a field
//! that holds an array is not matched by `{field: element}`; that is
//! `{field: {$all: [element]}}` (or `$elemMatch`). It keeps an equality an
//! index can answer. Updates: `$set`, `$unset`, `$inc`, `$mul`, `$min`,
//! `$max`, `$push` (and `$each`), `$addToSet` (and `$each`), `$pull`.
//! An index is on `json_extract(doc, PATH)`, which the filters' own
//! expressions use, so `{age: 30}` or `{age: {$gt: 30}}` is a search of it,
//! and a sort on its fields reads it in order.

use alloc::boxed::Box;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use serde_json::{Map, Number, Value as J};

use crate::fail::Fail;
use crate::sql::{Out, Value};

/// Where a document call's SQL runs: one statement, its parameters, and
/// its rows. The batch's own database, under its guard (`sql::Db`); or,
/// on a development machine, `lab --local`'s file (`tools/lab`, which
/// takes this file as its own).
pub trait Exec {
    fn exec(&mut self, sql: String, params: Vec<Value>) -> Result<Out, Fail>;
}

/// The deepest a filter may nest (each `$and`, `$or`, `$nor`, `$not`,
/// `$elemMatch` a level): the task's stack is every tenant's.
pub const MAX_DEPTH: usize = 12;
/// The most tests in one filter, or changes in one update.
pub const MAX_TERMS: usize = 1000;
/// `$elemMatch` within `$elemMatch`, at most.
pub const MAX_ELEM: usize = 3;
/// The most a collection's name may be.
pub const MAX_NAME: usize = 64;
/// SQLite's limit on a statement's SQL (`sql.rs`): a filter whose SQL
/// would pass it is refused here, with a reason.
const MAX_SQL: usize = 100_000;

/// One document call: its collection, and what to do.
#[derive(Clone, Debug, PartialEq)]
pub struct Op {
    pub coll: String,
    pub what: What,
}

#[derive(Clone, Debug, PartialEq)]
pub enum What {
    /// The JSON text of an array of documents.
    Insert { docs: String },
    Find { filter: F, sort: Vec<(Target, bool)>, skip: i64, limit: i64 },
    Count { filter: F },
    Update { filter: F, changes: Vec<Change>, many: bool, upsert: bool },
    /// `doc`: the JSON text of the document that replaces the one found.
    Replace { filter: F, doc: String, upsert: bool },
    Delete { filter: F, many: bool },
    /// Fields, each ascending (`true`) or descending.
    Index { keys: Vec<(Target, bool)>, unique: bool },
    DropIndex { name: String },
    Drop,
}

/// A piece of a field's path: a key, or an array's index (`items.0`).
#[derive(Clone, Debug, PartialEq)]
pub enum Seg {
    Key(String),
    Index(u32),
}

/// What a test is on: the document's `_id` (the column), a field by its
/// path, or, inside `$elemMatch` and `$pull`, the array's element itself.
#[derive(Clone, Debug, PartialEq)]
pub enum Target {
    Id,
    Path(Vec<Seg>),
    Itself,
}

/// A filter.
#[derive(Clone, Debug, PartialEq)]
pub enum F {
    And(Vec<F>),
    Or(Vec<F>),
    Not(Box<F>),
    Test(Target, Test),
    /// Some element of the array at the target passes `inner`: a test of
    /// the element itself (`{$elemMatch: {$gt: 3}}`), or, `doc`, of its
    /// fields, the element being a document (`{$elemMatch: {sku: "a"}}`).
    Elem { at: Target, inner: Box<F>, doc: bool },
}

#[derive(Clone, Debug, PartialEq)]
pub enum Test {
    /// Equal, and of the same JSON type (a number is any number).
    Eq(J),
    /// `<`, `<=`, `>` or `>=` a number or a string, of the same type.
    Cmp(&'static str, J),
    Exists(bool),
    /// Of one of these JSON types (`json_type`'s names).
    Type(Vec<&'static str>),
    Size(u64),
    /// Equal to one of these (`$in`).
    In(Vec<J>),
    /// An array holding each of these.
    All(Vec<J>),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Change {
    Set(Vec<Seg>, J),
    Unset(Vec<Seg>),
    Inc(Vec<Seg>, Number),
    Mul(Vec<Seg>, Number),
    Min(Vec<Seg>, J),
    Max(Vec<Seg>, J),
    Push(Vec<Seg>, Vec<J>),
    AddToSet(Vec<Seg>, Vec<J>),
    /// The elements that pass the filter (on `Target::Itself`, or the
    /// element's fields if `doc`) taken out.
    Pull(Vec<Seg>, F, bool),
}

fn bad(msg: impl Into<String>) -> Fail {
    Fail::new("LAB_DOC_QUERY", msg)
}

// ----------------------------------------------------------------- parse

/// A batch's entry that is a document call (it has `"docs"`).
pub fn parse(s: &J) -> Result<Op, Fail> {
    let o = s.as_object().ok_or_else(|| bad("a document call is an object"))?;
    let coll = o.get("docs").and_then(J::as_str).ok_or_else(|| bad("\"docs\" is the collection's name, a string"))?;
    check_name(coll)?;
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
        None | Some(J::Null) => Ok(false),
        Some(J::Bool(b)) => Ok(*b),
        Some(_) => Err(bad(format!("\"{k}\" is true or false"))),
    };
    let v = &o[verb];
    let what = match verb {
        "insert" => What::Insert { docs: json_text(v, '[', "insert takes the JSON text of an array of documents")?.to_string() },
        "find" => What::Find {
            filter: filter(v)?,
            sort: match o.get("sort") {
                None | Some(J::Null) => Vec::new(),
                Some(s) => keys(s, "sort")?,
            },
            skip: count_of(o.get("skip"), "skip")?.unwrap_or(0),
            // 0, as MongoDB's, is no limit.
            limit: count_of(o.get("limit"), "limit")?.filter(|n| *n > 0).unwrap_or(-1),
        },
        "count" => What::Count { filter: filter(v)? },
        "update" => What::Update { filter: filter(v)?, changes: update(o.get("with").ok_or_else(|| bad("an update call takes \"with\": the update, {\"$set\": {...}}"))?)?, many: flag("many")?, upsert: flag("upsert")? },
        "replace" => What::Replace {
            filter: filter(v)?,
            doc: json_text(o.get("with").unwrap_or(&J::Null), '{', "a replace call takes \"with\": the JSON text of the new document")?.to_string(),
            upsert: flag("upsert")?,
        },
        "delete" => What::Delete { filter: filter(v)?, many: flag("many")? },
        "index" => {
            let keys = keys(v, "index")?;
            if keys.is_empty() {
                return Err(bad("an index is on one field or more"));
            }
            What::Index { keys, unique: flag("unique")? }
        }
        "drop_index" => {
            let n = v.as_str().filter(|n| !n.is_empty() && n.len() <= 1024 && !n.contains('"') && !n.chars().any(char::is_control)).ok_or_else(|| bad("drop_index takes the index's name, as index gave it"))?;
            What::DropIndex { name: n.to_string() }
        }
        _ => {
            if v != &J::Bool(true) {
                return Err(bad("drop takes true"));
            }
            What::Drop
        }
    };
    Ok(Op { coll: coll.to_string(), what })
}

/// A collection's name: a letter or `_`, then letters, digits and `_`, at
/// most 64, not `sqlite_...` (SQLite's own). As a table's, it is the same
/// name whatever the case of its letters.
pub fn check_name(n: &str) -> Result<(), Fail> {
    let b = n.as_bytes();
    let ok = !b.is_empty()
        && b.len() <= MAX_NAME
        && (b[0].is_ascii_alphabetic() || b[0] == b'_')
        && b.iter().all(|c| c.is_ascii_alphanumeric() || *c == b'_')
        && !n.to_ascii_lowercase().starts_with("sqlite_");
    if ok {
        Ok(())
    } else {
        Err(bad(format!("a collection's name is a letter or _, then letters, digits and _ (at most {MAX_NAME}), and not sqlite_...")))
    }
}

/// `v`, a string that is JSON text beginning with `first` (`[` or `{`):
/// SQLite reads it, as it came, so a document's keys keep their order.
fn json_text<'a>(v: &'a J, first: char, what: &str) -> Result<&'a str, Fail> {
    match v.as_str() {
        Some(t) if t.trim_start().starts_with(first) => Ok(t),
        _ => Err(bad(what.to_string())),
    }
}

fn count_of(v: Option<&J>, what: &str) -> Result<Option<i64>, Fail> {
    match v {
        None | Some(J::Null) => Ok(None),
        Some(J::Number(n)) => match n.as_i64() {
            Some(i) if i >= 0 => Ok(Some(i)),
            _ => Err(bad(format!("\"{what}\" is a whole number, 0 or more"))),
        },
        Some(_) => Err(bad(format!("\"{what}\" is a whole number, 0 or more"))),
    }
}

/// A sort, or an index's fields: `[["age", -1], ["name", 1]]` (an array,
/// for its order: an object's keys have none in JSON as the task reads it).
fn keys(v: &J, what: &str) -> Result<Vec<(Target, bool)>, Fail> {
    let say = || bad(format!("{what} is a list of [field, 1 or -1]: [[\"age\", -1], [\"name\", 1]]"));
    let a = v.as_array().ok_or_else(say)?;
    if a.len() > 32 {
        return Err(bad(format!("{what} is on at most 32 fields")));
    }
    let mut out = Vec::new();
    for k in a {
        let [f, d] = k.as_array().map(Vec::as_slice).ok_or_else(say)? else { return Err(say()) };
        let f = f.as_str().ok_or_else(say)?;
        let up = match d.as_i64() {
            Some(1) => true,
            Some(-1) => false,
            _ => return Err(say()),
        };
        out.push((target(f, false)?, up));
    }
    Ok(out)
}

/// A field's name, as a filter or an update says it: `_id`, or a dotted
/// path. Inside an array's element (`elem`), `_id` is a field like another.
fn target(f: &str, elem: bool) -> Result<Target, Fail> {
    if f == "_id" && !elem {
        return Ok(Target::Id);
    }
    let p = path(f)?;
    if !elem && p[0] == Seg::Key("_id".into()) {
        return Err(bad(format!("{f}: an _id is a string or an integer, with no fields")));
    }
    Ok(Target::Path(p))
}

fn path(f: &str) -> Result<Vec<Seg>, Fail> {
    if f.is_empty() || f.len() > 512 {
        return Err(bad("a field's name is 1 to 512 bytes"));
    }
    let mut out = Vec::new();
    for (i, s) in f.split('.').enumerate() {
        if s.is_empty() || s.starts_with('$') || s.contains(['"', '\\']) || s.chars().any(char::is_control) {
            return Err(bad(format!("{f}: a field's name has no empty part, no part that starts with $, no \" or \\ and no control characters")));
        }
        // A number after the first part is an array's index.
        let index = i > 0 && s.len() <= 9 && s.bytes().all(|c| c.is_ascii_digit()) && (s == "0" || !s.starts_with('0'));
        out.push(if index { Seg::Index(s.parse().unwrap_or(0)) } else { Seg::Key(s.to_string()) });
        if out.len() > 32 {
            return Err(bad(format!("{f}: a path of at most 32 parts")));
        }
    }
    Ok(out)
}

fn dotted(p: &[Seg]) -> String {
    p.iter().map(|s| match s {
        Seg::Key(k) => k.clone(),
        Seg::Index(i) => i.to_string(),
    }).collect::<Vec<_>>().join(".")
}

/// Counts the tests of a filter as it is read.
struct Budget {
    terms: usize,
}

impl Budget {
    fn take(&mut self) -> Result<(), Fail> {
        self.terms += 1;
        if self.terms > MAX_TERMS {
            return Err(bad(format!("a filter or an update of at most {MAX_TERMS} tests")));
        }
        Ok(())
    }
}

pub fn filter(v: &J) -> Result<F, Fail> {
    doc_filter(v, &mut Budget { terms: 0 }, 0, 0, false)
}

/// A filter nested `depth` deep, refused past `MAX_DEPTH`: what reads it
/// and what makes it into SQL recurse, on the task's stack.
fn deep(depth: usize) -> Result<(), Fail> {
    if depth > MAX_DEPTH {
        return Err(bad(format!("a filter nested at most {MAX_DEPTH} deep")));
    }
    Ok(())
}

/// A filter on a document: `{field: value-or-operators, $and: [...], ...}`.
fn doc_filter(v: &J, b: &mut Budget, depth: usize, elem: usize, in_elem: bool) -> Result<F, Fail> {
    deep(depth)?;
    let o = v.as_object().ok_or_else(|| bad("a filter is an object: {} for every document, {\"age\": 36}, {\"age\": {\"$gt\": 30}}"))?;
    let mut all = Vec::new();
    for (k, x) in o {
        match k.as_str() {
            "$and" | "$or" | "$nor" => {
                let a = x.as_array().filter(|a| !a.is_empty()).ok_or_else(|| bad(format!("{k} takes a non-empty list of filters")))?;
                let mut fs = Vec::new();
                for f in a {
                    b.take()?;
                    fs.push(doc_filter(f, b, depth + 1, elem, in_elem)?);
                }
                all.push(match k.as_str() {
                    "$and" => F::And(fs),
                    "$or" => F::Or(fs),
                    _ => F::Not(Box::new(F::Or(fs))),
                });
            }
            k if k.starts_with('$') => return Err(bad(format!("{k} is not an operator a filter takes at its top (those are $and, $or and $nor)"))),
            k => {
                let t = target(k, in_elem)?;
                all.push(field_filter(t, k, x, b, depth, elem)?);
            }
        }
    }
    Ok(F::And(all))
}

/// The value a field is given in a filter: a value to be equal to, or an
/// object of operators.
fn field_filter(t: Target, name: &str, x: &J, b: &mut Budget, depth: usize, elem: usize) -> Result<F, Fail> {
    match x {
        J::Object(m) if !m.is_empty() && m.keys().all(|k| k.starts_with('$')) => ops(t, m, b, depth + 1, elem),
        J::Object(m) if m.keys().any(|k| k.starts_with('$')) => Err(bad(format!("{name}: operators ($...) and fields are not mixed in one object"))),
        x => {
            b.take()?;
            Ok(F::Test(t, Test::Eq(eq_value(x, name)?)))
        }
    }
}

/// A value an equality compares with: not an embedded document, whose
/// keys' order would decide it.
fn eq_value(x: &J, name: &str) -> Result<J, Fail> {
    if has_object(x) {
        return Err(bad(format!("{name}: equal to an embedded document is not taken: test its fields by their paths ({name}.FIELD), or with $elemMatch in an array")));
    }
    Ok(x.clone())
}

fn has_object(x: &J) -> bool {
    match x {
        J::Object(_) => true,
        J::Array(a) => a.iter().any(has_object),
        _ => false,
    }
}

/// The operators in `{$gt: 3, $lt: 9}`, on `t`: all of them hold.
fn ops(t: Target, m: &Map<String, J>, b: &mut Budget, depth: usize, elem: usize) -> Result<F, Fail> {
    deep(depth)?;
    let mut all = Vec::new();
    for (k, x) in m {
        b.take()?;
        let test = |test| F::Test(t.clone(), test);
        all.push(match k.as_str() {
            "$eq" => test(Test::Eq(eq_value(x, k)?)),
            "$ne" => F::Not(Box::new(test(Test::Eq(eq_value(x, k)?)))),
            "$gt" | "$gte" | "$lt" | "$lte" => {
                if !matches!(x, J::Number(_) | J::String(_)) {
                    return Err(bad(format!("{k} compares with a number or a string")));
                }
                let op = match k.as_str() {
                    "$gt" => ">",
                    "$gte" => ">=",
                    "$lt" => "<",
                    _ => "<=",
                };
                test(Test::Cmp(op, x.clone()))
            }
            "$in" | "$nin" => {
                let a = x.as_array().ok_or_else(|| bad(format!("{k} takes a list of values")))?;
                let mut vs = Vec::new();
                for v in a {
                    b.take()?;
                    vs.push(eq_value(v, k)?);
                }
                let f = test(Test::In(vs));
                if k == "$in" { f } else { F::Not(Box::new(f)) }
            }
            "$exists" => test(Test::Exists(match x {
                J::Bool(v) => *v,
                J::Number(n) if n.as_i64() == Some(0) || n.as_i64() == Some(1) => n.as_i64() == Some(1),
                _ => return Err(bad("$exists takes true or false")),
            })),
            "$type" => {
                let names: Vec<&J> = match x {
                    J::Array(a) if !a.is_empty() => a.iter().collect(),
                    J::String(_) => alloc::vec![x],
                    _ => return Err(bad("$type takes a type's name, or a list of them")),
                };
                let mut ts = Vec::new();
                for n in names {
                    ts.extend_from_slice(match n.as_str() {
                        Some("string") => &["text"][..],
                        Some("number") => &["integer", "real"],
                        Some("int") | Some("long") => &["integer"],
                        Some("double") => &["real"],
                        Some("bool") => &["true", "false"],
                        Some("array") => &["array"],
                        Some("object") => &["object"],
                        Some("null") => &["null"],
                        _ => return Err(bad("$type takes string, number, int, long, double, bool, array, object or null")),
                    });
                }
                test(Test::Type(ts))
            }
            "$size" => test(Test::Size(x.as_u64().ok_or_else(|| bad("$size takes a whole number, 0 or more"))?)),
            "$all" => {
                let a = x.as_array().filter(|a| !a.is_empty()).ok_or_else(|| bad("$all takes a non-empty list of values"))?;
                let mut vs = Vec::new();
                for v in a {
                    b.take()?;
                    vs.push(eq_value(v, k)?);
                }
                test(Test::All(vs))
            }
            "$elemMatch" => {
                if elem >= MAX_ELEM {
                    return Err(bad(format!("$elemMatch within $elemMatch at most {MAX_ELEM} deep")));
                }
                let o = x.as_object().filter(|o| !o.is_empty()).ok_or_else(|| bad("$elemMatch takes a filter: {\"$gt\": 3}, or {\"sku\": \"a\"} for an array of documents"))?;
                let (inner, doc) = elem_filter(o, b, depth + 1, elem + 1)?;
                F::Elem { at: t.clone(), inner: Box::new(inner), doc }
            }
            "$not" => {
                let o = x.as_object().filter(|o| !o.is_empty() && o.keys().all(|k| k.starts_with('$'))).ok_or_else(|| bad("$not takes operators: {\"$not\": {\"$gt\": 3}}"))?;
                F::Not(Box::new(ops(t.clone(), o, b, depth + 1, elem)?))
            }
            "$regex" | "$options" | "$where" | "$expr" | "$text" | "$mod" | "$jsonSchema" | "$near" | "$geoWithin" | "$bitsAllSet" => {
                return Err(bad(format!("{k} is not taken (yet): the operators are $eq, $ne, $gt, $gte, $lt, $lte, $in, $nin, $exists, $type, $size, $all, $elemMatch and $not; or use SQL on the collection's table")))
            }
            k => return Err(bad(format!("{k} is not an operator a filter takes"))),
        });
    }
    Ok(F::And(all))
}

/// Operators that test a value itself, which make `$elemMatch` (or
/// `$pull`) a test of the element rather than of its fields.
const VALUE_OPS: &[&str] = &["$eq", "$ne", "$gt", "$gte", "$lt", "$lte", "$in", "$nin", "$exists", "$type", "$size", "$all", "$elemMatch", "$not"];

/// An element's filter: on the element itself if it says one of the
/// value operators, else on its fields (`doc`: true).
fn elem_filter(o: &Map<String, J>, b: &mut Budget, depth: usize, elem: usize) -> Result<(F, bool), Fail> {
    if o.keys().any(|k| VALUE_OPS.contains(&k.as_str())) {
        Ok((ops(Target::Itself, o, b, depth, elem)?, false))
    } else {
        Ok((doc_filter(&J::Object(o.clone()), b, depth, elem, true)?, true))
    }
}

/// An update: `{"$set": {...}, "$inc": {...}, ...}`.
pub fn update(v: &J) -> Result<Vec<Change>, Fail> {
    let o = v.as_object().filter(|o| !o.is_empty()).ok_or_else(|| bad("an update is an object of operators: {\"$set\": {\"name\": \"ada\"}, \"$inc\": {\"n\": 1}}"))?;
    let mut b = Budget { terms: 0 };
    let mut out = Vec::new();
    for (op, fields) in o {
        if !op.starts_with('$') {
            return Err(bad(format!("{op}: an update is made of operators ($set, $inc, ...); to replace a whole document, use replace")));
        }
        let fields = fields.as_object().filter(|f| !f.is_empty()).ok_or_else(|| bad(format!("{op} takes an object of fields: {{\"{op}\": {{\"field\": ...}}}}")))?;
        for (f, x) in fields {
            b.take()?;
            let p = path(f)?;
            if p[0] == Seg::Key("_id".into()) {
                return Err(bad(format!("{op} {f}: a document's _id does not change")));
            }
            let number = |x: &J| match x {
                J::Number(n) => Ok(n.clone()),
                _ => Err(bad(format!("{op} {f}: takes a number"))),
            };
            // `{$each: [...]}`, or one value.
            let each = |x: &J| -> Result<Vec<J>, Fail> {
                match x {
                    J::Object(m) if m.contains_key("$each") => {
                        if m.len() != 1 {
                            return Err(bad(format!("{op} {f}: $each alone ($slice, $sort and $position are not taken yet)")));
                        }
                        Ok(m["$each"].as_array().ok_or_else(|| bad(format!("{op} {f}: $each takes a list")))?.clone())
                    }
                    x => Ok(alloc::vec![x.clone()]),
                }
            };
            out.push(match op.as_str() {
                "$set" => Change::Set(p, x.clone()),
                "$unset" => Change::Unset(p),
                "$inc" => Change::Inc(p, number(x)?),
                "$mul" => Change::Mul(p, number(x)?),
                "$min" | "$max" => {
                    if !matches!(x, J::Number(_) | J::String(_)) {
                        return Err(bad(format!("{op} {f}: takes a number or a string")));
                    }
                    if op == "$min" { Change::Min(p, x.clone()) } else { Change::Max(p, x.clone()) }
                }
                "$push" => Change::Push(p, each(x)?),
                "$addToSet" => {
                    let mut vs: Vec<J> = Vec::new();
                    for v in each(x)? {
                        let v = eq_value(&v, f)?;
                        if !vs.contains(&v) {
                            vs.push(v);
                        }
                    }
                    Change::AddToSet(p, vs)
                }
                "$pull" => match x {
                    J::Object(m) if !m.is_empty() => {
                        let (inner, doc) = elem_filter(m, &mut b, 1, 1)?;
                        Change::Pull(p, inner, doc)
                    }
                    x => Change::Pull(p, F::Test(Target::Itself, Test::Eq(eq_value(x, f)?)), false),
                },
                "$rename" | "$currentDate" | "$setOnInsert" | "$pop" | "$pullAll" | "$bit" => {
                    return Err(bad(format!("{op} is not taken (yet): the update operators are $set, $unset, $inc, $mul, $min, $max, $push, $addToSet and $pull")))
                }
                _ => return Err(bad(format!("{op} is not an update operator"))),
            });
        }
    }
    // MongoDB's rule: no two changes to one field, or to a field and one
    // inside it.
    let paths: Vec<&Vec<Seg>> = out.iter().map(change_path).collect();
    for (i, a) in paths.iter().enumerate() {
        for c in &paths[i + 1..] {
            let n = a.len().min(c.len());
            if a[..n] == c[..n] {
                return Err(bad(format!("{} and {}: two changes to one field (or to a field and one inside it)", dotted(a), dotted(c))));
            }
        }
    }
    Ok(out)
}

fn change_path(c: &Change) -> &Vec<Seg> {
    match c {
        Change::Set(p, _) | Change::Unset(p) | Change::Inc(p, _) | Change::Mul(p, _) | Change::Min(p, _) | Change::Max(p, _) | Change::Push(p, _) | Change::AddToSet(p, _) | Change::Pull(p, _, _) => p,
    }
}

// ---------------------------------------------------------------- render

/// SQL being made: its parameters, numbered as they are added, and the
/// names of the `json_each` it has used.
#[derive(Default)]
pub struct B {
    pub params: Vec<Value>,
    each: usize,
}

impl B {
    fn p(&mut self, v: Value) -> String {
        self.params.push(v);
        format!("?{}", self.params.len())
    }

    fn num(&mut self, n: &Number) -> String {
        match n.as_i64() {
            Some(i) => self.p(Value::Int(i)),
            None => self.p(Value::Real(n.as_f64().unwrap_or(0.0))),
        }
    }

    fn text(&mut self, s: &str) -> String {
        self.p(Value::Text(s.to_string()))
    }

    /// A JSON value, as JSON (not as a string holding its text).
    fn json(&mut self, v: &J) -> String {
        let t = self.text(&v.to_string());
        format!("json({t})")
    }

    fn scalar(&mut self, v: &J) -> String {
        match v {
            J::Number(n) => self.num(n),
            J::String(s) => self.text(s),
            J::Bool(b) => (*b as i32).to_string(),
            _ => String::from("NULL"),
        }
    }

    fn alias(&mut self) -> String {
        self.each += 1;
        format!("e{}", self.each)
    }
}

/// A SQL string literal.
fn lit(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

/// A path as SQLite's JSON functions take it, as a SQL literal: `'$.age'`,
/// `'$.address.city'`, `'$.items[0].sku'`, `'$."a b"'`. A key that is a
/// plain name is not quoted, so SQL written by hand (`json_extract(doc,
/// '$.age')`) is the same expression, and an index serves it too.
pub fn jpath(p: &[Seg]) -> String {
    let mut s = String::from("$");
    for g in p {
        match g {
            Seg::Key(k) if k.bytes().next().is_some_and(|c| c.is_ascii_alphabetic() || c == b'_') && k.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_') => {
                s.push('.');
                s.push_str(k);
            }
            Seg::Key(k) => {
                s.push_str(".\"");
                s.push_str(k);
                s.push('"');
            }
            Seg::Index(i) => s.push_str(&format!("[{i}]")),
        }
    }
    lit(&s)
}

/// What a test is made from, for one target: its SQL value, its JSON type
/// (`json_type`'s names, which for `_id` are `typeof`'s, the same for text
/// and integers), its JSON (for an array compared whole), and what
/// `json_each` takes to walk it.
struct Field {
    val: String,
    ty: String,
    js: String,
    each: String,
}

/// The document (`None`), or an array's element by its `json_each` name.
fn field(base: Option<&str>, t: &Target) -> Field {
    match (base, t) {
        (None, Target::Id) => Field { val: "_id".into(), ty: "typeof(_id)".into(), js: "NULL".into(), each: "'[]'".into() },
        (Some(e), Target::Itself) => Field { val: format!("{e}.value"), ty: format!("{e}.type"), js: format!("{e}.value"), each: format!("{e}.value") },
        (_, Target::Path(p)) => {
            let jp = jpath(p);
            let d = base.map_or(String::from("doc"), |e| format!("{e}.value"));
            Field { val: format!("json_extract({d}, {jp})"), ty: format!("json_type({d}, {jp})"), js: format!("({d} -> {jp})"), each: format!("{d}, {jp}") }
        }
        // (Inside an element, `_id` is read as a field like another; the
        // element itself outside one is nothing.)
        _ => Field { val: "NULL".into(), ty: "NULL".into(), js: "NULL".into(), each: "'[]'".into() },
    }
}

/// `f`'s condition, true, false or NULL: NULL where a field is missing,
/// which a `WHERE` takes as false, as a filter does, and which `NOT`
/// turns into false first (`NOT coalesce(x, 0)`), so `$ne` and `$nin`
/// match a document without the field, as MongoDB's do.
pub fn cond(f: &F, base: Option<&str>, b: &mut B) -> String {
    match f {
        F::And(v) if v.is_empty() => String::from("1"),
        F::And(v) if v.len() == 1 => cond(&v[0], base, b),
        F::And(v) => format!("({})", v.iter().map(|f| cond(f, base, b)).collect::<Vec<_>>().join(" AND ")),
        F::Or(v) if v.is_empty() => String::from("0"),
        F::Or(v) if v.len() == 1 => cond(&v[0], base, b),
        F::Or(v) => format!("({})", v.iter().map(|f| cond(f, base, b)).collect::<Vec<_>>().join(" OR ")),
        F::Not(x) => format!("NOT coalesce({}, 0)", cond(x, base, b)),
        F::Test(t, test) => leaf(&field(base, t), test, b),
        F::Elem { at, inner, doc } => {
            let fl = field(base, at);
            let e = b.alias();
            let mut c = cond(inner, Some(&e), b);
            if *doc {
                c = format!("CASE WHEN {e}.type = 'object' THEN {c} ELSE 0 END");
            }
            format!("CASE WHEN {} = 'array' THEN EXISTS (SELECT 1 FROM json_each({}) AS {e} WHERE {c}) ELSE 0 END", fl.ty, fl.each)
        }
    }
}

fn eq(fl: &Field, v: &J, b: &mut B) -> String {
    match v {
        J::Null => format!("{} IS NULL", fl.val),
        J::Bool(t) => format!("({} = {} AND {} = '{t}')", fl.val, *t as i32, fl.ty),
        J::Number(_) => format!("({} = {} AND {} IN ('integer', 'real'))", fl.val, b.scalar(v), fl.ty),
        J::String(_) => format!("({} = {} AND {} = 'text')", fl.val, b.scalar(v), fl.ty),
        J::Array(_) | J::Object(_) => format!("({} = 'array' AND {} = {})", fl.ty, fl.js, b.json(v)),
    }
}

fn leaf(fl: &Field, t: &Test, b: &mut B) -> String {
    match t {
        Test::Eq(v) => eq(fl, v, b),
        Test::Cmp(op, v) => {
            let ty = if v.is_number() { "IN ('integer', 'real')" } else { "= 'text'" };
            format!("({} {ty} AND {} {op} {})", fl.ty, fl.val, b.scalar(v))
        }
        Test::In(vs) => {
            // The strings in one IN, the numbers in another (an index
            // serves each), the rest one by one.
            let mut parts = Vec::new();
            for (pick, ty) in [(J::is_string as fn(&J) -> bool, "= 'text'"), (J::is_number, "IN ('integer', 'real')")] {
                let these: Vec<String> = vs.iter().filter(|v| pick(v)).map(|v| b.scalar(v)).collect();
                if !these.is_empty() {
                    parts.push(format!("({} {ty} AND {} IN ({}))", fl.ty, fl.val, these.join(", ")));
                }
            }
            for v in vs.iter().filter(|v| !v.is_string() && !v.is_number()) {
                parts.push(eq(fl, v, b));
            }
            match parts.len() {
                0 => String::from("0"),
                1 => parts.remove(0),
                _ => format!("({})", parts.join(" OR ")),
            }
        }
        Test::Exists(true) => format!("{} IS NOT NULL", fl.ty),
        Test::Exists(false) => format!("{} IS NULL", fl.ty),
        Test::Type(ts) => format!("{} IN ({})", fl.ty, ts.iter().map(|t| format!("'{t}'")).collect::<Vec<_>>().join(", ")),
        Test::Size(n) => format!("CASE WHEN {} = 'array' THEN json_array_length({}) = {} ELSE 0 END", fl.ty, fl.each, b.p(Value::Int(*n.min(&(i64::MAX as u64)) as i64))),
        Test::All(vs) => {
            let mut parts = Vec::new();
            for v in vs {
                let e = b.alias();
                let c = eq(&field(Some(&e), &Target::Itself), v, b);
                parts.push(format!("EXISTS (SELECT 1 FROM json_each({}) AS {e} WHERE {c})", fl.each));
            }
            format!("CASE WHEN {} = 'array' THEN ({}) ELSE 0 END", fl.ty, parts.join(" AND "))
        }
    }
}

fn order(keys: &[(Target, bool)]) -> String {
    let mut v: Vec<String> = keys.iter().map(|(t, up)| format!("{} {}", field(None, t).val, if *up { "ASC" } else { "DESC" })).collect();
    v.push(String::from("rowid"));
    v.join(", ")
}

/// An element of a `json_each`, as JSON (its `value` is 1 or 0 for true
/// and false).
fn elem_json(e: &str) -> String {
    format!("CASE {e}.type WHEN 'true' THEN json('true') WHEN 'false' THEN json('false') ELSE {e}.value END")
}

/// An update, as the expression of the new document made from `doc` (the
/// document as it was: each change reads that, none another's, as no two
/// are on one field), and the conditions under which it cannot be made,
/// each with its reason.
pub fn changes(cs: &[Change], b: &mut B) -> (String, Vec<(String, String)>) {
    let mut d = String::from("doc");
    let mut bad = Vec::new();
    for c in cs {
        let p = change_path(c);
        let jp = jpath(p);
        let fl = field(None, &Target::Path(p.clone()));
        let name = dotted(p);
        // Each field on the way must be a document (or an array, before
        // an index), or not there: SQLite's json_set would leave the
        // document as it was.
        if !matches!(c, Change::Unset(_) | Change::Pull(..)) {
            for i in 1..p.len() {
                let want = if matches!(p[i], Seg::Index(_)) { "array" } else { "object" };
                bad.push((format!("json_type(doc, {}) <> '{want}'", jpath(&p[..i])), format!("{name}: {} is not {} (it is there, of another type)", dotted(&p[..i]), if want == "array" { "an array" } else { "a document" })));
            }
        }
        match c {
            Change::Set(_, v) => d = format!("json_set({d}, {jp}, {})", b.json(v)),
            Change::Unset(_) => d = format!("json_remove({d}, {jp})"),
            Change::Inc(_, n) | Change::Mul(_, n) => {
                let (op, by) = if matches!(c, Change::Inc(..)) { ("$inc", "+") } else { ("$mul", "*") };
                d = format!("json_set({d}, {jp}, coalesce({}, 0) {by} {})", fl.val, b.num(n));
                bad.push((format!("{} NOT IN ('integer', 'real', 'null')", fl.ty), format!("{op} {name}: the field is not a number")));
            }
            Change::Min(_, v) | Change::Max(_, v) => {
                let (op, cmp) = if matches!(c, Change::Min(..)) { ("$min", ">") } else { ("$max", "<") };
                let (ty, what) = if v.is_number() { ("('integer', 'real', 'null')", "a number") } else { ("('text', 'null')", "a string") };
                d = format!("json_set({d}, {jp}, CASE WHEN coalesce({}, 'null') = 'null' OR {} {cmp} {} THEN {} ELSE {} END)", fl.ty, fl.val, b.scalar(v), b.json(v), fl.js);
                bad.push((format!("{} NOT IN {ty}", fl.ty), format!("{op} {name}: the field is not {what}, as the value is")));
            }
            Change::Push(_, vs) => {
                let mut ins = format!("json_insert(coalesce({}, '[]')", fl.js);
                for v in vs {
                    ins.push_str(&format!(", '$[#]', {}", b.json(v)));
                }
                ins.push(')');
                d = format!("json_set({d}, {jp}, {ins})");
                bad.push((format!("{} <> 'array'", fl.ty), format!("$push {name}: the field is not an array")));
            }
            Change::AddToSet(_, vs) => {
                // Each value not in the array as it was: appended ('$[#]');
                // one that is: put where there is one already ('$[0]'), which
                // json_insert leaves as it is.
                let mut arr = format!("coalesce({}, '[]')", fl.js);
                for v in vs {
                    let e = b.alias();
                    let c = eq(&field(Some(&e), &Target::Itself), v, b);
                    arr = format!("json_insert({arr}, CASE WHEN EXISTS (SELECT 1 FROM json_each({}) AS {e} WHERE {c}) THEN '$[0]' ELSE '$[#]' END, {})", fl.each, b.json(v));
                }
                d = format!("json_set({d}, {jp}, {arr})");
                bad.push((format!("{} <> 'array'", fl.ty), format!("$addToSet {name}: the field is not an array")));
            }
            Change::Pull(_, f, doc) => {
                let e = b.alias();
                let mut c = cond(f, Some(&e), b);
                if *doc {
                    c = format!("CASE WHEN {e}.type = 'object' THEN {c} ELSE 0 END");
                }
                // json_replace: a field not there stays not there.
                // (json(): a subquery's value is text to json_replace, not JSON.)
                d = format!("json_replace({d}, {jp}, json((SELECT json_group_array({} ORDER BY {e}.id) FROM json_each({}) AS {e} WHERE NOT coalesce({c}, 0))))", elem_json(&e), fl.each);
                bad.push((format!("{} <> 'array'", fl.ty), format!("$pull {name}: the field is not an array")));
            }
        }
    }
    (d, bad)
}

// ------------------------------------------------------------------- run

/// The table of a collection, after its name: its columns and their
/// checks. A table whose SQL ends otherwise is not a collection.
pub const COLUMNS: &str = "(_id NOT NULL PRIMARY KEY CONSTRAINT \"an _id is a string or an integer\" CHECK (typeof(_id) IN ('text', 'integer')), doc TEXT NOT NULL CONSTRAINT \"a document is a JSON object\" CHECK (json_type(doc) = 'object'))";

/// A new `_id`: 24 hex digits, from SQLite's generator (`vfs.rs`: 256
/// bits of seed from the core).
const NEW_ID: &str = "lower(hex(randomblob(12)))";

/// The `_id` of the document `x` (JSON text of an object), or `none` if it
/// has none. One of another type is `x'00'`, which the table's check
/// refuses with its reason.
fn id_of(x: &str, none: &str) -> String {
    format!("CASE WHEN json_type({x}, '$._id') IS NULL THEN {none} WHEN json_type({x}, '$._id') IN ('text', 'integer') THEN json_extract({x}, '$._id') ELSE x'00' END")
}

fn quoted(n: &str) -> String {
    format!("\"{}\"", n.replace('"', "\"\""))
}

#[derive(PartialEq)]
enum Is {
    Missing,
    Collection,
}

fn sql(db: &mut impl Exec, sql: String, b: B) -> Result<Out, Fail> {
    if sql.len() > MAX_SQL {
        return Err(bad(format!("the call is too large: its SQL would be {} KB, and a statement may be {} KB", sql.len() / 1000, MAX_SQL / 1000)));
    }
    db.exec(sql, b.params)
}

fn one_int(o: &Out) -> i64 {
    match o.rows.first().and_then(|r| r.first()) {
        Some(Value::Int(n)) => *n,
        _ => 0,
    }
}

fn is(db: &mut impl Exec, coll: &str) -> Result<Is, Fail> {
    let mut b = B::default();
    let n = b.text(coll);
    let o = sql(db, format!("SELECT type, sql FROM sqlite_schema WHERE name = {n} COLLATE NOCASE"), b)?;
    match o.rows.first().map(Vec::as_slice) {
        None => Ok(Is::Missing),
        Some([Value::Text(t), Value::Text(s)]) if t == "table" && s.ends_with(COLUMNS) => Ok(Is::Collection),
        Some([Value::Text(t), ..]) => Err(Fail::new("LAB_NOT_A_COLLECTION", format!("{coll} is a {t} of the database that is not a collection (a collection's table has the columns _id and doc, as the first write of a document makes it)"))),
        Some(_) => Err(Fail::new("LAB_NOT_A_COLLECTION", format!("{coll} is not a collection"))),
    }
}

fn make(db: &mut impl Exec, coll: &str) -> Result<(), Fail> {
    sql(db, format!("CREATE TABLE IF NOT EXISTS {} {COLUMNS}", quoted(coll)), B::default()).map(|_| ())
}

fn out(columns: &[&str], row: Vec<Value>, changes: i64) -> Out {
    Out { columns: columns.iter().map(|c| c.to_string()).collect(), rows: alloc::vec![row], changes, ..Out::default() }
}

/// The rows a call on `filter` acts on: every one that matches, or the
/// first (by when it was written) if not `many`.
fn rows_of(t: &str, filter: &F, many: bool, b: &mut B) -> String {
    let w = cond(filter, None, b);
    if many {
        w
    } else {
        format!("rowid = (SELECT rowid FROM {t} WHERE {w} ORDER BY rowid LIMIT 1)")
    }
}

/// The document a filter's equalities describe, for an upsert that found
/// none: `{"name": "ada", "address": {"city": "x"}}` from
/// `{"name": "ada", "address.city": "x", "age": {"$gt": 3}}`; and its `_id`.
fn seed(f: &F, doc: &mut Map<String, J>, id: &mut Option<J>) {
    match f {
        F::And(v) => v.iter().for_each(|f| seed(f, doc, id)),
        F::Test(Target::Id, Test::Eq(v)) if v.is_string() || v.is_i64() => *id = Some(v.clone()),
        F::Test(Target::Path(p), Test::Eq(v)) if p.iter().all(|s| matches!(s, Seg::Key(_))) => {
            let mut at = &mut *doc;
            for (i, s) in p.iter().enumerate() {
                let Seg::Key(k) = s else { return };
                if i + 1 == p.len() {
                    at.entry(k.clone()).or_insert_with(|| v.clone());
                    return;
                }
                match at.entry(k.clone()).or_insert_with(|| J::Object(Map::new())) {
                    J::Object(m) => at = m,
                    _ => return,
                }
            }
        }
        _ => {}
    }
}

/// Run `op` on `db`, inside the batch's transaction, under its guard.
pub fn run(db: &mut impl Exec, op: &Op) -> Result<Out, Fail> {
    let c = op.coll.as_str();
    let t = quoted(c);
    let state = is(db, c)?;
    match &op.what {
        What::Insert { docs } => {
            if state == Is::Missing {
                make(db, c)?;
            }
            let mut b = B::default();
            let d = b.text(docs);
            // A document that is not an object goes in as its JSON, which
            // the table's check refuses with its reason.
            let id = format!("CASE WHEN e.type <> 'object' THEN {NEW_ID} ELSE {} END", id_of("e.value", NEW_ID));
            let mut o = sql(db, format!("INSERT INTO {t} (_id, doc) SELECT {id}, CASE e.type WHEN 'object' THEN json_remove(e.value, '$._id') ELSE json_quote(e.value) END FROM json_each({d}) AS e ORDER BY e.id RETURNING _id"), b)?;
            o.changes = o.rows.len() as i64;
            Ok(o)
        }
        What::Find { filter, sort, skip, limit } => {
            if state == Is::Missing {
                return Ok(Out { columns: alloc::vec!["_id".into(), "doc".into()], ..Out::default() });
            }
            let mut b = B::default();
            let w = cond(filter, None, &mut b);
            let (l, s) = (b.p(Value::Int(*limit)), b.p(Value::Int(*skip)));
            sql(db, format!("SELECT _id, doc FROM {t} WHERE {w} ORDER BY {} LIMIT {l} OFFSET {s}", order(sort)), b)
        }
        What::Count { filter } => {
            if state == Is::Missing {
                return Ok(out(&["n"], alloc::vec![Value::Int(0)], 0));
            }
            let mut b = B::default();
            let w = cond(filter, None, &mut b);
            sql(db, format!("SELECT count(*) AS n FROM {t} WHERE {w}"), b)
        }
        What::Update { filter, changes: cs, many, upsert } => update_run(db, c, state, filter, Some(cs), None, *many, *upsert),
        What::Replace { filter, doc, upsert } => update_run(db, c, state, filter, None, Some(doc), false, *upsert),
        What::Delete { filter, many } => {
            if state == Is::Missing {
                return Ok(out(&["deleted"], alloc::vec![Value::Int(0)], 0));
            }
            let mut b = B::default();
            let w = rows_of(&t, filter, *many, &mut b);
            let n = sql(db, format!("DELETE FROM {t} WHERE {w}"), b)?.changes;
            Ok(out(&["deleted"], alloc::vec![Value::Int(n)], n))
        }
        What::Index { keys, unique } => {
            if state == Is::Missing {
                make(db, c)?;
            }
            let name = index_name(keys);
            let cols: Vec<String> = keys.iter().map(|(k, up)| format!("{} {}", field(None, k).val, if *up { "ASC" } else { "DESC" })).collect();
            sql(db, format!("CREATE {}INDEX IF NOT EXISTS {} ON {t} ({})", if *unique { "UNIQUE " } else { "" }, quoted(&format!("{c}.{name}")), cols.join(", ")), B::default())?;
            Ok(out(&["name"], alloc::vec![Value::Text(name)], 0))
        }
        What::DropIndex { name } => {
            if state == Is::Missing {
                return Ok(out(&["dropped"], alloc::vec![Value::Int(0)], 0));
            }
            let full = format!("{c}.{name}");
            let mut b = B::default();
            let n = b.text(&full);
            let t2 = b.text(c);
            let there = one_int(&sql(db, format!("SELECT count(*) FROM sqlite_schema WHERE type = 'index' AND name = {n} COLLATE NOCASE AND tbl_name = {t2} COLLATE NOCASE"), b)?);
            if there > 0 {
                sql(db, format!("DROP INDEX {}", quoted(&full)), B::default())?;
            }
            Ok(out(&["dropped"], alloc::vec![Value::Int(there.min(1))], 0))
        }
        What::Drop => {
            if state == Is::Missing {
                return Ok(out(&["dropped"], alloc::vec![Value::Int(0)], 0));
            }
            sql(db, format!("DROP TABLE {t}"), B::default())?;
            Ok(out(&["dropped"], alloc::vec![Value::Int(1)], 0))
        }
    }
}

/// An index's name, as MongoDB makes one: `age_1`, `age_-1_name_1`.
pub fn index_name(keys: &[(Target, bool)]) -> String {
    keys.iter()
        .map(|(k, up)| {
            let f = match k {
                Target::Path(p) => dotted(p),
                _ => String::from("_id"),
            };
            format!("{f}_{}", if *up { 1 } else { -1 })
        })
        .collect::<Vec<_>>()
        .join("_")
}

/// An update (`cs`) or a replace (`doc`): `{matched, modified, upserted_id}`.
#[allow(clippy::too_many_arguments)]
fn update_run(db: &mut impl Exec, c: &str, state: Is, filter: &F, cs: Option<&Vec<Change>>, doc: Option<&String>, many: bool, upsert: bool) -> Result<Out, Fail> {
    let t = quoted(c);
    let answer = |m: i64, n: i64, id: Value| out(&["matched", "modified", "upserted_id"], alloc::vec![Value::Int(m), Value::Int(n), id.clone()], n + (id != Value::Null) as i64);
    // The new document, from `doc` (the column, or an upsert's seed); and,
    // apart (each takes its own parameters), what would stop it.
    let new = |b: &mut B| -> String {
        match (cs, doc) {
            (Some(cs), _) => changes(cs, b).0,
            (None, Some(r)) => format!("json_remove(json({}), '$._id')", b.text(r)),
            (None, None) => String::from("doc"),
        }
    };
    let stops = |b: &mut B| -> Vec<(String, String)> {
        match (cs, doc) {
            // (Their conditions take no parameters: a throwaway B.)
            (Some(cs), _) => changes(cs, &mut B::default()).1,
            (None, Some(r)) => {
                let r = b.text(r);
                // (For an upsert's new document, whose _id is the
                // replacement's own, `_id` is NULL and this never holds.)
                alloc::vec![(format!("(_id IS NOT NULL AND json_type({r}, '$._id') IS NOT NULL AND json_extract({r}, '$._id') IS NOT _id)"), String::from("the replacement's _id is not the document's: a document's _id does not change"))]
            }
            (None, None) => Vec::new(),
        }
    };
    let matched = if state == Is::Missing {
        0
    } else {
        let mut b = B::default();
        let w = rows_of(&t, filter, many, &mut b);
        one_int(&sql(db, format!("SELECT count(*) FROM {t} WHERE {w}"), b)?)
    };
    if matched > 0 {
        // First the reasons it cannot be made, for any of the rows: an
        // update is all or nothing, as MongoDB's for one document.
        let mut b = B::default();
        let w = rows_of(&t, filter, many, &mut b);
        let checks = stops(&mut b);
        if !checks.is_empty() {
            let which: Vec<String> = checks.iter().enumerate().map(|(i, (x, _))| format!("WHEN {x} THEN {i}")).collect();
            let any: Vec<&str> = checks.iter().map(|(x, _)| x.as_str()).collect();
            let o = sql(db, format!("SELECT _id, CASE {} END FROM {t} WHERE ({w}) AND ({}) LIMIT 1", which.join(" "), any.join(" OR ")), b)?;
            if let Some([id, Value::Int(i)]) = o.rows.first().map(Vec::as_slice) {
                let why = &checks[(*i as usize).min(checks.len() - 1)].1;
                return Err(Fail::new("LAB_DOC_TYPE", format!("{why} (in the document whose _id is {})", show(id))));
            }
        }
        let mut b = B::default();
        let w = rows_of(&t, filter, many, &mut b);
        let n1 = new(&mut b);
        let n2 = new(&mut b);
        let n = sql(db, format!("UPDATE {t} SET doc = {n1} WHERE ({w}) AND {n2} IS NOT doc"), b)?.changes;
        return Ok(answer(matched, n, Value::Null));
    }
    if !upsert {
        return Ok(answer(0, 0, Value::Null));
    }
    if state == Is::Missing {
        make(db, c)?;
    }
    // Upsert: a new document, from what the filter's equalities say, with
    // the update made on it (or the replacement, with the filter's _id if
    // it has none).
    let mut s = Map::new();
    let mut fid = None;
    seed(filter, &mut s, &mut fid);
    let seed_text = J::Object(s).to_string();
    let mut b = B::default();
    let sd = b.text(&seed_text);
    let checks = stops(&mut b);
    if !checks.is_empty() {
        let which: Vec<String> = checks.iter().enumerate().map(|(i, (x, _))| format!("WHEN {x} THEN {i}")).collect();
        let o = sql(db, format!("SELECT CASE {} END FROM (SELECT json({sd}) AS doc, NULL AS _id)", which.join(" ")), b)?;
        if let Some([Value::Int(i)]) = o.rows.first().map(Vec::as_slice) {
            return Err(Fail::new("LAB_DOC_TYPE", format!("{} (in the document the upsert would make)", checks[(*i as usize).min(checks.len() - 1)].1)));
        }
    }
    let mut b = B::default();
    let sd = b.text(&seed_text);
    let fallback = match &fid {
        Some(v) => b.scalar(v),
        None => String::from(NEW_ID),
    };
    let n = new(&mut b);
    let id = match doc {
        Some(r) => {
            let r = b.text(r);
            id_of(&format!("json({r})"), &fallback)
        }
        None => fallback,
    };
    let o = sql(db, format!("INSERT INTO {t} (_id, doc) SELECT {id}, {n} FROM (SELECT json({sd}) AS doc, NULL AS _id) RETURNING _id"), b)?;
    let id = o.rows.into_iter().next().and_then(|r| r.into_iter().next()).unwrap_or(Value::Null);
    Ok(answer(0, 0, id))
}

fn show(v: &Value) -> String {
    match v {
        Value::Text(s) => J::String(s.clone()).to_string(),
        Value::Int(i) => i.to_string(),
        _ => String::from("?"),
    }
}
