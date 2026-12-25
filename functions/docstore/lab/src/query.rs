//! MongoDB-style filters, updates, sorts and projections over JSON
//! documents. The subset: equality on any (dotted) path, $eq $ne $gt $gte
//! $lt $lte $in $nin $exists $size $all $elemMatch $not $and $or $nor;
//! updates $set $unset $inc $mul $min $max $push (with $each) $addToSet
//! $pull $rename $setOnInsert, or a whole replacement. Arrays match as
//! MongoDB's do: `{tags: "x"}` matches a document whose `tags` holds "x".

use crate::keys::{cmp_values, type_rank};
use crate::Error;
use serde_json::{Map, Value};
use core::cmp::Ordering;
use crate::prelude::*;

#[derive(Debug, Clone)]
pub enum Cond {
    Eq(Value),
    Ne(Value),
    Gt(Value),
    Gte(Value),
    Lt(Value),
    Lte(Value),
    In(Vec<Value>),
    Nin(Vec<Value>),
    Exists(bool),
    Size(usize),
    All(Vec<Value>),
    ElemMatch(Box<Filter>),
    Not(Vec<Cond>),
    /// A string (or a string in an array) holding this, ignoring case.
    Contains(String),
}

#[derive(Debug, Clone)]
pub enum Filter {
    And(Vec<Filter>),
    Or(Vec<Filter>),
    Nor(Vec<Filter>),
    Field(String, Vec<Cond>),
}

fn bad(s: impl Into<String>) -> Error {
    Error::Invalid(s.into())
}

pub fn parse_filter(v: &Value) -> Result<Filter, Error> {
    let m = v.as_object().ok_or_else(|| bad("a filter is an object"))?;
    let mut parts = Vec::new();
    for (k, v) in m {
        match k.as_str() {
            "$and" | "$or" | "$nor" => {
                let a = v.as_array().ok_or_else(|| bad(format!("{k} takes an array")))?;
                let subs = a.iter().map(parse_filter).collect::<Result<Vec<_>, _>>()?;
                parts.push(match k.as_str() {
                    "$and" => Filter::And(subs),
                    "$or" => Filter::Or(subs),
                    _ => Filter::Nor(subs),
                });
            }
            k if k.starts_with('$') => return Err(bad(format!("unknown operator {k}"))),
            _ => parts.push(Filter::Field(k.clone(), parse_conds(v)?)),
        }
    }
    Ok(Filter::And(parts))
}

/// A filter that is given from outside in this layer's own form (a
/// singleton's `when`), checked before it is parsed: no part of it is
/// read two ways. A path's conditions are an object that names each one
/// (`{"owner": {"$eq": "ada"}}`: a plain value there is refused, not read
/// as `$eq`), and what a condition compares with is text, a number, true
/// or false: never an object, which in that place would be conditions,
/// nor a list, nor null (`{"$exists": false}` asks for what is not
/// there). So a `when` made with a request's value in it,
/// `{"owner": {"$eq": value}}`, holds if the owner is that value or is
/// refused, whatever the request sent.
pub fn check_named(v: &Value) -> Result<(), Error> {
    let m = v.as_object().ok_or_else(|| bad("a filter is an object"))?;
    for (k, v) in m {
        match k.as_str() {
            "$and" | "$or" | "$nor" => {
                for f in v.as_array().ok_or_else(|| bad(format!("{k} takes an array")))? {
                    check_named(f)?;
                }
            }
            k if k.starts_with('$') => return Err(bad(format!("unknown operator {k}"))),
            _ if is_op_object(v) => check_named_conds(k, v)?,
            _ => {
                let shown = if matches!(v, Value::String(_) | Value::Number(_) | Value::Bool(_)) { v.to_string() } else { "...".into() };
                return Err(bad(format!("a condition names what it compares by: write {{{k:?}: {{\"$eq\": {shown}}}}} (a plain value is not read as $eq)")));
            }
        }
    }
    Ok(())
}

fn check_named_conds(path: &str, v: &Value) -> Result<(), Error> {
    let plain = |op: &str, x: &Value| match x {
        Value::String(_) | Value::Number(_) | Value::Bool(_) => Ok(()),
        Value::Null => Err(bad(format!("{path} {op} null: null is no value to compare with ({{{path:?}: {{\"$exists\": false}}}} holds where there is no {path})"))),
        _ => Err(bad(format!("{path} {op} {}: {op} compares with text, a number, true or false", if x.is_array() { "a list" } else { "an object" }))),
    };
    for (op, a) in v.as_object().into_iter().flatten() {
        match op.as_str() {
            "$eq" | "$ne" | "$gt" | "$gte" | "$lt" | "$lte" => plain(op, a)?,
            "$in" | "$nin" | "$all" => {
                for x in a.as_array().ok_or_else(|| bad(format!("{op} takes an array")))? {
                    plain(op, x)?;
                }
            }
            "$not" if is_op_object(a) => check_named_conds(path, a)?,
            "$not" => return Err(bad("$not takes conditions: {\"$not\": {\"$eq\": 1}}")),
            "$elemMatch" if is_op_object(a) => check_named_conds(path, a)?,
            "$elemMatch" => check_named(a)?,
            _ => {}
        }
    }
    Ok(())
}

fn is_op_object(v: &Value) -> bool {
    v.as_object().is_some_and(|m| !m.is_empty() && m.keys().all(|k| k.starts_with('$')))
}

fn parse_conds(v: &Value) -> Result<Vec<Cond>, Error> {
    if !is_op_object(v) {
        return Ok(vec![Cond::Eq(v.clone())]);
    }
    let mut out = Vec::new();
    for (op, a) in v.as_object().unwrap() {
        let arr = || a.as_array().cloned().ok_or_else(|| bad(format!("{op} takes an array")));
        out.push(match op.as_str() {
            "$eq" => Cond::Eq(a.clone()),
            "$ne" => Cond::Ne(a.clone()),
            "$gt" => Cond::Gt(a.clone()),
            "$gte" => Cond::Gte(a.clone()),
            "$lt" => Cond::Lt(a.clone()),
            "$lte" => Cond::Lte(a.clone()),
            "$in" => Cond::In(arr()?),
            "$nin" => Cond::Nin(arr()?),
            "$all" => Cond::All(arr()?),
            "$exists" => Cond::Exists(a.as_bool().unwrap_or(true)),
            "$size" => Cond::Size(a.as_u64().ok_or_else(|| bad("$size takes a number"))? as usize),
            "$elemMatch" => Cond::ElemMatch(Box::new(if is_op_object(a) {
                Filter::Field(String::new(), parse_conds(a)?)
            } else {
                parse_filter(a)?
            })),
            "$not" => Cond::Not(parse_conds(a)?),
            "$contains" => Cond::Contains(a.as_str().ok_or_else(|| bad("$contains takes a string"))?.to_lowercase()),
            _ => return Err(bad(format!("unknown operator {op}"))),
        });
    }
    Ok(out)
}

/// The values at a dotted path, MongoDB style: through arrays of objects,
/// and numeric parts index arrays. Empty when missing.
pub fn resolve<'a>(doc: &'a Value, path: &str) -> Vec<&'a Value> {
    if path.is_empty() {
        return vec![doc];
    }
    let mut cur = vec![doc];
    for part in path.split('.') {
        let mut next = Vec::new();
        for v in cur {
            match v {
                Value::Object(m) => {
                    if let Some(x) = m.get(part) {
                        next.push(x);
                    }
                }
                Value::Array(a) => {
                    if let Ok(i) = part.parse::<usize>() {
                        if let Some(x) = a.get(i) {
                            next.push(x);
                        }
                    } else {
                        for e in a {
                            if let Value::Object(m) = e {
                                if let Some(x) = m.get(part) {
                                    next.push(x);
                                }
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        cur = next;
    }
    cur
}

/// The candidates a condition is tested on: each value, and each element
/// of each array value.
fn candidates<'a>(vals: &[&'a Value]) -> Vec<&'a Value> {
    let mut out = Vec::new();
    for v in vals {
        out.push(*v);
        if let Value::Array(a) = v {
            out.extend(a.iter());
        }
    }
    out
}

fn eq(a: &Value, b: &Value) -> bool {
    cmp_values(a, b) == Ordering::Equal
}

fn cmp_same_type(a: &Value, b: &Value, ok: impl Fn(Ordering) -> bool) -> bool {
    type_rank(a) == type_rank(b) && ok(cmp_values(a, b))
}

fn cond_matches(vals: &[&Value], c: &Cond) -> bool {
    let cands = candidates(vals);
    let null_or_missing = vals.is_empty() || vals.iter().all(|v| v.is_null());
    match c {
        Cond::Eq(x) => {
            if x.is_null() {
                null_or_missing || cands.iter().any(|v| v.is_null())
            } else {
                cands.iter().any(|v| eq(v, x))
            }
        }
        Cond::Ne(x) => !cond_matches(vals, &Cond::Eq(x.clone())),
        Cond::Gt(x) => cands.iter().any(|v| cmp_same_type(v, x, |o| o == Ordering::Greater)),
        Cond::Gte(x) => cands.iter().any(|v| cmp_same_type(v, x, |o| o != Ordering::Less)),
        Cond::Lt(x) => cands.iter().any(|v| cmp_same_type(v, x, |o| o == Ordering::Less)),
        Cond::Lte(x) => cands.iter().any(|v| cmp_same_type(v, x, |o| o != Ordering::Greater)),
        Cond::In(xs) => xs.iter().any(|x| cond_matches(vals, &Cond::Eq(x.clone()))),
        Cond::Nin(xs) => !xs.iter().any(|x| cond_matches(vals, &Cond::Eq(x.clone()))),
        Cond::Exists(b) => vals.is_empty() != *b,
        Cond::Size(n) => vals.iter().any(|v| v.as_array().is_some_and(|a| a.len() == *n)),
        Cond::All(xs) => !xs.is_empty() && xs.iter().all(|x| cond_matches(vals, &Cond::Eq(x.clone()))),
        Cond::ElemMatch(f) => vals.iter().any(|v| v.as_array().is_some_and(|a| a.iter().any(|e| matches(f, e)))),
        Cond::Not(cs) => !cs.iter().all(|c| cond_matches(vals, c)),
        Cond::Contains(s) => cands.iter().any(|v| v.as_str().is_some_and(|x| x.to_lowercase().contains(s.as_str()))),
    }
}

pub fn matches(f: &Filter, doc: &Value) -> bool {
    match f {
        Filter::And(fs) => fs.iter().all(|f| matches(f, doc)),
        Filter::Or(fs) => fs.iter().any(|f| matches(f, doc)),
        Filter::Nor(fs) => !fs.iter().any(|f| matches(f, doc)),
        Filter::Field(path, cs) => {
            let vals = resolve(doc, path);
            cs.iter().all(|c| cond_matches(&vals, c))
        }
    }
}

/// The top-level conditions of a filter by path (what the planner may use).
pub fn top_conds(f: &Filter) -> Vec<(&str, &Cond)> {
    let mut out = Vec::new();
    if let Filter::And(fs) = f {
        for f in fs {
            match f {
                Filter::Field(p, cs) => out.extend(cs.iter().map(|c| (p.as_str(), c))),
                Filter::And(_) => out.extend(top_conds(f)),
                _ => {}
            }
        }
    }
    out
}

// ---- updates ----

fn path_parent<'a>(doc: &'a mut Value, path: &str, create: bool) -> Result<Option<(&'a mut Value, String)>, Error> {
    let parts: Vec<&str> = path.split('.').collect();
    let mut cur = doc;
    for p in &parts[..parts.len() - 1] {
        cur = match cur {
            Value::Object(m) => {
                if !m.contains_key(*p) {
                    if !create {
                        return Ok(None);
                    }
                    m.insert(p.to_string(), Value::Object(Map::new()));
                }
                m.get_mut(*p).unwrap()
            }
            Value::Array(a) => match p.parse::<usize>() {
                Ok(i) if i < a.len() => &mut a[i],
                _ => return Err(bad(format!("cannot traverse {path}"))),
            },
            _ => return Err(bad(format!("cannot create a field under a non-object at {path}"))),
        };
    }
    Ok(Some((cur, parts.last().unwrap().to_string())))
}

fn get_mut<'a>(doc: &'a mut Value, path: &str) -> Option<&'a mut Value> {
    let mut cur = doc;
    for p in path.split('.') {
        cur = match cur {
            Value::Object(m) => m.get_mut(p)?,
            Value::Array(a) => a.get_mut(p.parse::<usize>().ok()?)?,
            _ => return None,
        };
    }
    Some(cur)
}

fn set_path(doc: &mut Value, path: &str, v: Value) -> Result<(), Error> {
    let (parent, last) = path_parent(doc, path, true)?.unwrap();
    match parent {
        Value::Object(m) => {
            m.insert(last, v);
        }
        Value::Array(a) => {
            let i: usize = last.parse().map_err(|_| bad(format!("bad array index in {path}")))?;
            while a.len() <= i {
                a.push(Value::Null);
            }
            a[i] = v;
        }
        _ => return Err(bad(format!("cannot set {path}"))),
    }
    Ok(())
}

fn unset_path(doc: &mut Value, path: &str) -> Result<Option<Value>, Error> {
    let Some((parent, last)) = path_parent(doc, path, false)? else { return Ok(None) };
    Ok(match parent {
        Value::Object(m) => m.remove(&last),
        Value::Array(a) => last.parse::<usize>().ok().filter(|i| *i < a.len()).map(|i| core::mem::replace(&mut a[i], Value::Null)),
        _ => None,
    })
}

fn num_op(cur: Option<&Value>, by: &Value, mul: bool) -> Result<Value, Error> {
    let by_n = by.as_f64().ok_or_else(|| bad("$inc/$mul take a number"))?;
    let cur = match cur {
        None => {
            return Ok(if mul { serde_json::json!(0) } else { by.clone() });
        }
        Some(c) => c,
    };
    if !cur.is_number() {
        return Err(bad("cannot $inc/$mul a non-number"));
    }
    if let (Some(a), Some(b)) = (cur.as_i64(), by.as_i64()) {
        let r = if mul { a.checked_mul(b) } else { a.checked_add(b) };
        if let Some(r) = r {
            return Ok(Value::from(r));
        }
    }
    let a = cur.as_f64().unwrap();
    Ok(serde_json::json!(if mul { a * by_n } else { a + by_n }))
}

pub fn is_operator_update(u: &Value) -> bool {
    u.as_object().is_some_and(|m| m.keys().next().is_some_and(|k| k.starts_with('$')))
}

/// Apply an update document. `inserting` enables $setOnInsert.
pub fn apply_update(doc: &Value, u: &Value, inserting: bool) -> Result<Value, Error> {
    let um = u.as_object().ok_or_else(|| bad("an update is an object"))?;
    if !is_operator_update(u) {
        // A replacement keeps the _id.
        let mut d = u.clone();
        if let (Some(id), Value::Object(m)) = (doc.get("_id"), &mut d) {
            if m.get("_id").is_some_and(|x| !eq(x, id)) {
                return Err(bad("a replacement may not change _id"));
            }
            m.remove("_id");
            let mut n = Map::new();
            n.insert("_id".into(), id.clone());
            n.extend(core::mem::take(m));
            d = Value::Object(n);
        }
        return Ok(d);
    }
    let mut d = doc.clone();
    for (op, fields) in um {
        let fm = fields.as_object().ok_or_else(|| bad(format!("{op} takes an object")))?;
        for (path, arg) in fm {
            if path == "_id" || path.starts_with("_id.") {
                if op != "$setOnInsert" && !(op == "$set" && d.get("_id").is_some_and(|x| eq(x, arg))) {
                    return Err(bad("_id cannot be updated"));
                }
            }
            match op.as_str() {
                "$set" => set_path(&mut d, path, arg.clone())?,
                "$setOnInsert" => {
                    if inserting {
                        set_path(&mut d, path, arg.clone())?
                    }
                }
                "$unset" => {
                    unset_path(&mut d, path)?;
                }
                "$inc" | "$mul" => {
                    let cur = get_mut(&mut d, path).map(|v| v.clone());
                    let n = num_op(cur.as_ref(), arg, op == "$mul")?;
                    set_path(&mut d, path, n)?;
                }
                "$min" | "$max" => {
                    let cur = get_mut(&mut d, path).map(|v| v.clone());
                    let take = match &cur {
                        None => true,
                        Some(c) => {
                            let o = cmp_values(arg, c);
                            if op == "$min" {
                                o == Ordering::Less
                            } else {
                                o == Ordering::Greater
                            }
                        }
                    };
                    if take {
                        set_path(&mut d, path, arg.clone())?;
                    }
                }
                "$push" | "$addToSet" => {
                    let items: Vec<Value> = match arg.as_object().and_then(|m| m.get("$each")) {
                        Some(Value::Array(a)) => a.clone(),
                        Some(_) => return Err(bad("$each takes an array")),
                        None => vec![arg.clone()],
                    };
                    let cur = get_mut(&mut d, path).map(|v| v.clone()).unwrap_or(Value::Array(vec![]));
                    let Value::Array(mut a) = cur else { return Err(bad(format!("{op} on a non-array at {path}"))) };
                    for it in items {
                        if op == "$push" || !a.iter().any(|x| eq(x, &it)) {
                            a.push(it);
                        }
                    }
                    set_path(&mut d, path, Value::Array(a))?;
                }
                "$pull" => {
                    if let Some(Value::Array(a)) = get_mut(&mut d, path) {
                        if is_op_object(arg) {
                            let conds = parse_conds(arg)?;
                            a.retain(|x| !conds.iter().all(|c| cond_matches(&[x], c)));
                        } else if arg.is_object() {
                            let f = parse_filter(arg)?;
                            a.retain(|x| !matches(&f, x));
                        } else {
                            a.retain(|x| !eq(x, arg));
                        }
                    }
                }
                "$rename" => {
                    let to = arg.as_str().ok_or_else(|| bad("$rename takes a string"))?;
                    if let Some(v) = unset_path(&mut d, path)? {
                        set_path(&mut d, to, v)?;
                    }
                }
                _ => return Err(bad(format!("unknown update operator {op}"))),
            }
        }
    }
    Ok(d)
}

/// The document an upsert starts from: the filter's top-level equalities.
pub fn upsert_seed(f: &Filter) -> Result<Value, Error> {
    let mut d = Value::Object(Map::new());
    for (path, c) in top_conds(f) {
        if let Cond::Eq(v) = c {
            set_path(&mut d, path, v.clone())?;
        }
    }
    Ok(d)
}

// ---- sort and projection ----

pub type SortSpec = Vec<(String, i32)>;

/// `{path: 1 or -1, ...}`, or (to keep the order of several, which an
/// object does not) `[[path, 1 or -1], ...]`.
pub fn parse_sort(v: &Value) -> Result<SortSpec, Error> {
    if let Value::Array(items) = v {
        return items
            .iter()
            .map(|it| match it.as_array().map(|a| a.as_slice()) {
                Some([Value::String(k), d]) if d.as_i64() == Some(1) || d.as_i64() == Some(-1) => Ok((k.clone(), d.as_i64().unwrap_or(1) as i32)),
                _ => Err(bad("a sort is a list of [path, 1 or -1]")),
            })
            .collect();
    }
    let m = v.as_object().ok_or_else(|| bad("a sort is an object"))?;
    m.iter()
        .map(|(k, d)| match d.as_i64() {
            Some(1) => Ok((k.clone(), 1)),
            Some(-1) => Ok((k.clone(), -1)),
            _ => Err(bad("sort directions are 1 or -1")),
        })
        .collect()
}

/// A document's key for one sort field: missing sorts as null, a list
/// as a list (after every text, item by item), not by its items, and
/// an object as an object, whatever is in it.
fn sort_key(doc: &Value, path: &str, dir: i32) -> Value {
    let vals = resolve(doc, path);
    let best = if dir > 0 { vals.into_iter().min_by(|a, b| cmp_values(a, b)) } else { vals.into_iter().max_by(|a, b| cmp_values(a, b)) };
    match best {
        // (Objects are not ordered among themselves: `docs::index_keys`.)
        Some(Value::Object(_)) => Value::Object(Default::default()),
        v => v.cloned().unwrap_or(Value::Null),
    }
}

pub fn cmp_docs(a: &Value, b: &Value, s: &SortSpec) -> Ordering {
    for (p, d) in s {
        let o = cmp_values(&sort_key(a, p, *d), &sort_key(b, p, *d));
        let o = if *d < 0 { o.reverse() } else { o };
        if o != Ordering::Equal {
            return o;
        }
    }
    Ordering::Equal
}

pub fn project(doc: &Value, proj: &Value) -> Result<Value, Error> {
    let pm = proj.as_object().ok_or_else(|| bad("a projection is an object"))?;
    if pm.is_empty() {
        return Ok(doc.clone());
    }
    let include = pm.iter().any(|(k, v)| k != "_id" && v.as_i64().map_or(v.as_bool() == Some(true), |n| n != 0));
    let keep_id = pm.get("_id").is_none_or(|v| v.as_i64().map_or(v.as_bool() != Some(false), |n| n != 0));
    if include {
        let mut out = Value::Object(Map::new());
        if keep_id {
            if let Some(id) = doc.get("_id") {
                set_path(&mut out, "_id", id.clone())?;
            }
        }
        for (k, v) in pm {
            if k == "_id" || v.as_i64() == Some(0) || v.as_bool() == Some(false) {
                continue;
            }
            if let Some(x) = get_mut(&mut doc.clone(), k).map(|x| x.clone()) {
                set_path(&mut out, k, x)?;
            }
        }
        Ok(out)
    } else {
        let mut out = doc.clone();
        for k in pm.keys() {
            if k != "_id" || !keep_id {
                unset_path(&mut out, k)?;
            }
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn m(f: Value, d: Value) -> bool {
        matches(&parse_filter(&f).unwrap(), &d)
    }

    #[test]
    fn filters() {
        let d = json!({"_id": 1, "a": 5, "s": "x", "tags": ["red", "blue"], "o": {"n": 3, "arr": [{"k": 1}, {"k": 2}]}, "z": null});
        assert!(m(json!({"a": 5}), d.clone()));
        assert!(!m(json!({"a": 6}), d.clone()));
        assert!(m(json!({"a": {"$gt": 4, "$lte": 5}}), d.clone()));
        assert!(!m(json!({"a": {"$gt": "a"}}), d.clone()), "no cross-type range");
        assert!(m(json!({"tags": "red"}), d.clone()));
        assert!(m(json!({"tags": ["red", "blue"]}), d.clone()));
        assert!(m(json!({"tags": {"$all": ["blue", "red"]}}), d.clone()));
        assert!(m(json!({"tags": {"$size": 2}}), d.clone()));
        assert!(m(json!({"tags": {"$contains": "RE"}}), d.clone()));
        assert!(!m(json!({"tags": {"$contains": "green"}}), d.clone()));
        assert!(m(json!({"o.n": 3}), d.clone()));
        assert!(m(json!({"o.arr.k": 2}), d.clone()));
        assert!(m(json!({"o.arr.1.k": 2}), d.clone()));
        assert!(m(json!({"o.arr": {"$elemMatch": {"k": {"$gte": 2}}}}), d.clone()));
        assert!(m(json!({"missing": null}), d.clone()));
        assert!(m(json!({"z": null}), d.clone()));
        assert!(m(json!({"z": {"$exists": true}}), d.clone()));
        assert!(!m(json!({"missing": {"$exists": true}}), d.clone()));
        assert!(m(json!({"$or": [{"a": 1}, {"s": "x"}]}), d.clone()));
        assert!(!m(json!({"$nor": [{"a": 1}, {"s": "x"}]}), d.clone()));
        assert!(m(json!({"a": {"$in": [1, 5]}, "s": {"$nin": ["y"]}}), d.clone()));
        assert!(m(json!({"a": {"$ne": 4}}), d.clone()));
        assert!(m(json!({"a": {"$not": {"$gt": 10}}}), d.clone()));
        assert!(m(json!({"a": 5.0}), d.clone()), "ints and floats compare as numbers");
        assert!(parse_filter(&json!({"$where": "1"})).is_err());
    }

    #[test]
    fn updates() {
        let d = json!({"_id": 1, "a": 5, "tags": ["x"], "o": {"n": 1}});
        let u = apply_update(&d, &json!({"$set": {"o.m": 2, "b": "y"}, "$inc": {"a": 2, "c": 1}, "$push": {"tags": {"$each": ["y", "x"]}}}), false).unwrap();
        assert_eq!(u, json!({"_id": 1, "a": 7, "tags": ["x", "y", "x"], "o": {"n": 1, "m": 2}, "b": "y", "c": 1}));
        let u = apply_update(&u, &json!({"$pull": {"tags": "x"}, "$unset": {"o.n": ""}, "$addToSet": {"tags": "y"}, "$rename": {"b": "bb"}}), false).unwrap();
        assert_eq!(u, json!({"_id": 1, "a": 7, "tags": ["y"], "o": {"m": 2}, "c": 1, "bb": "y"}));
        let u = apply_update(&u, &json!({"$min": {"a": 3}, "$max": {"c": 9}, "$mul": {"a": 2}}), false).unwrap();
        assert_eq!(u["a"], json!(6));
        assert_eq!(u["c"], json!(9));
        assert!(apply_update(&d, &json!({"$set": {"_id": 2}}), false).is_err());
        let r = apply_update(&d, &json!({"q": 1}), false).unwrap();
        assert_eq!(r, json!({"_id": 1, "q": 1}));
    }

    #[test]
    fn sorting_and_projection() {
        let mut docs = vec![json!({"_id": 1, "a": 3}), json!({"_id": 2}), json!({"_id": 3, "a": [1, 9]}), json!({"_id": 4, "a": "s"})];
        docs.sort_by(|a, b| cmp_docs(a, b, &vec![("a".into(), 1)]));
        let ids: Vec<i64> = docs.iter().map(|d| d["_id"].as_i64().unwrap()).collect();
        // (None, a number, text, a list: the types' order.)
        assert_eq!(ids, vec![2, 1, 4, 3]);
        docs.sort_by(|a, b| cmp_docs(a, b, &vec![("a".into(), -1)]));
        let ids: Vec<i64> = docs.iter().map(|d| d["_id"].as_i64().unwrap()).collect();
        assert_eq!(ids, vec![3, 4, 1, 2]);
        let d = json!({"_id": 1, "a": 1, "b": {"c": 2, "d": 3}});
        assert_eq!(project(&d, &json!({"b.c": 1})).unwrap(), json!({"_id": 1, "b": {"c": 2}}));
        assert_eq!(project(&d, &json!({"a": 0, "_id": 0})).unwrap(), json!({"b": {"c": 2, "d": 3}}));
    }
}
