//! Rollups: totals of a table's records, kept as the records are written
//! (matt, 2026-12-25: "like a materialised view"; "the important roll up
//! aggregation types"; "rollups must reduce pressure on indexes";
//! `DOCSTORE.md`, "Rollups").
//!
//! A rollup is named, and says what it totals:
//!
//! ```text
//! {"from": "Orders", "by": ["Customer", {"month": "Date"}],
//!  "sum": ["Amount"], "average": ["Amount"], "filled": ["Paid"],
//!  "filter": {"Status": {"=": "paid"}}}
//! ```
//!
//! For each group of `from`'s records (those with the same values of the
//! `by` fields; a date may be taken by `day`, `week`, `month` or `year`;
//! no `by`: the whole table) it keeps how many there are (`count`), the
//! sum and the average of number fields, and how many have a field filled
//! in (not empty, and not false: a tick box that is ticked). `filter`:
//! only the records it holds of count. `min`, `max` and `distinct` (the
//! lowest and the highest value of a field, and how many different
//! values it has) are kept another way: below, "Values in order".
//!
//! **No index.** A group's total is at a key made of the rollup and the
//! group's values, in the order of `by`: one group is one key, and the
//! groups with given values of the first fields of `by` are one range of
//! keys, read in order. A read of totals never looks at a record, and a
//! rollup asks no index of its table.
//!
//! **A write adds, and reads nothing.** A record written adds what it
//! changes of its group's total as a key of its own beside the total (an
//! addition: the group's key, then a name no other write has), in the
//! record's own transaction, so a total is never ahead of the records or
//! behind them. It does not read the total, so any number of writes to
//! one group, on any nodes, go into one put of the log and none waits for
//! another. A read of totals adds up a group's total and its additions.
//! The node folds additions into their total in the background
//! ([`step`]): a transaction that reads the total and the additions it
//! found, by key (`Txn::scan_keys`), so that additions written meanwhile
//! are no conflict and are folded next time. A record that changes
//! nothing a rollup counts writes nothing for it.
//!
//! **Built while writes go on.** A rollup of a table that has records is
//! built by [`step`], [`BUILD_BATCH`] records a transaction in the order
//! of their ids, with how far it has come kept at a key (the cursor).
//! While it is being built a write reads the cursor, and adds to the
//! totals only for a record the build has passed; the build's last
//! transaction reads to the end of the table, so a record made meanwhile
//! is a conflict and is counted by one of the two. Any node goes on with
//! a build another began.
//!
//! **Values in order.** A lowest value cannot be added to: when the
//! record that had it goes, the next lowest is wanted. So for each field
//! of `min`, `max` or `distinct`, a group keeps a count of its records
//! for each value the field has there: a total and additions as a
//! group's own, at a key made of the group, the field and the value
//! ([`value_key`]), written and folded the same way, and gone when no
//! record has the value. The keys are in the values' order, so the
//! minimum is the first of them and the distinct count is how many there
//! are; for a maximum they are kept again with each byte turned over,
//! highest first. A read of a minimum or a maximum reads a key or two; of
//! a distinct count, a key for each value. What they cost is a key for
//! each different value a group has (text, numbers, true and false; a
//! date and time is text in UTC, so its order is time's), which for a
//! field that differs in every record is what an index of it costs:
//! they are for dates, amounts and fields of few values.
//!
//! The definition is kept under the rollup's name and, so that a write
//! finds it without another read, in its table's catalog. Each making of
//! a rollup has a number of its own (`made`), which its keys carry: a
//! rollup removed leaves a mark, its totals are deleted in the background,
//! and one made again under the name starts with none.
//!
//! Sums of whole numbers are exact while they fit in 64 bits; others are
//! floats, added in the order they were folded.

use alloc::collections::{BTreeMap, BTreeSet, VecDeque};
use core::cell::RefCell;

use serde_json::{json, Map, Value};

use crate::keys::{enc_value, prefix_end, Space};
use crate::log::{Db, Txn};
use crate::prelude::*;
use crate::query::Filter;
use crate::store::Env;
use crate::tables::{check_field, check_table, only_keys};
use crate::Error;

/// The rollups of one table, at most (each write looks at each).
pub const MAX_PER_TABLE: usize = 8;
/// The fields a rollup groups by, at most.
pub const MAX_BY: usize = 4;
/// The fields a rollup totals (sums, averages, filled counts, minimums,
/// maximums and distinct counts), at most.
pub const MAX_TOTALS: usize = 16;
/// Records a transaction of a build, and about how many bytes of them
/// (well within a call's limit on what it reads, whatever a record's size).
pub const BUILD_BATCH: usize = 500;
pub const BUILD_BYTES: usize = 8 << 20;
/// Groups a transaction of folding.
pub const FOLD_GROUPS: usize = 64;
/// A read that finds this many additions beside one total asks for them
/// to be folded.
pub const FOLD_AT: usize = 8;
/// Totals a read answers at once: by default, and at most.
pub const PAGE: usize = 100;
pub const MAX_PAGE: usize = 1000;
/// The groups a node remembers it has added to (past it, a read's count
/// of additions asks for the fold).
const MAX_DIRTY: usize = 20_000;
/// How long a build that failed is left alone.
const RETRY_MS: u64 = 60_000;

const KIND: u8 = b't';

fn bad(m: impl Into<String>) -> Error {
    Error::Invalid(m.into())
}

fn corrupt(what: &str) -> Error {
    Error::Corrupt(format!("rollup: {what}"))
}

// ----------------------------------------------------------- definition

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Bucket {
    Value,
    Day,
    Week,
    Month,
    Year,
}

impl Bucket {
    fn name(self) -> &'static str {
        match self {
            Bucket::Value => "",
            Bucket::Day => "day",
            Bucket::Week => "week",
            Bucket::Month => "month",
            Bucket::Year => "year",
        }
    }
}

/// A rollup's definition.
#[derive(Clone, Debug, PartialEq)]
pub struct Def {
    pub name: String,
    pub from: String,
    by: Vec<(String, Bucket)>,
    sum: Vec<String>,
    average: Vec<String>,
    filled: Vec<String>,
    min: Vec<String>,
    max: Vec<String>,
    distinct: Vec<String>,
    filter: Option<Value>,
    /// This making of the rollup (its keys carry it).
    pub made: u64,
    /// Not every record is counted yet.
    pub building: bool,
}

fn names(v: &Value, k: &str) -> Result<Vec<String>, Error> {
    let mut out = Vec::new();
    match v.get(k) {
        None | Some(Value::Null) => {}
        Some(Value::Array(a)) => {
            for f in a {
                let f = f.as_str().ok_or_else(|| bad(format!("{k} is a list of field names")))?;
                check_field(f)?;
                if !out.iter().any(|o| o == f) {
                    out.push(f.to_string());
                }
            }
        }
        Some(_) => return Err(bad(format!("{k} is a list of field names"))),
    }
    Ok(out)
}

impl Def {
    /// A definition as it is given: `{"from", "by", "sum", "average",
    /// "filled", "min", "max", "distinct", "count", "filter"}`.
    pub fn parse(name: &str, v: &Value) -> Result<Def, Error> {
        crate::keys::check_name("rollup", name)?;
        only_keys(v, "a rollup", &["from", "by", "sum", "average", "filled", "min", "max", "distinct", "count", "filter"])?;
        Def::read(name, v)
    }

    fn read(name: &str, v: &Value) -> Result<Def, Error> {
        let from = v.get("from").and_then(Value::as_str).ok_or_else(|| bad("a rollup says the table it totals: {\"from\": \"Orders\", ...}"))?;
        check_table(from)?;
        let mut by: Vec<(String, Bucket)> = Vec::new();
        match v.get("by") {
            None | Some(Value::Null) => {}
            Some(Value::Array(a)) => {
                for b in a {
                    let (field, bucket) = match b {
                        Value::String(f) => (f.as_str(), Bucket::Value),
                        Value::Object(o) if o.len() == 1 => {
                            let (k, f) = o.iter().next().ok_or_else(|| bad("by"))?;
                            let bucket = match k.as_str() {
                                "day" => Bucket::Day,
                                "week" => Bucket::Week,
                                "month" => Bucket::Month,
                                "year" => Bucket::Year,
                                _ => return Err(bad(format!("a date is taken by day, week, month or year, not by {k}"))),
                            };
                            (f.as_str().ok_or_else(|| bad(format!("{{\"{k}\": ...}} names a field")))?, bucket)
                        }
                        _ => return Err(bad("by is a list of fields, a date field as {\"month\": \"Date\"} (or day, week, year)")),
                    };
                    check_field(field)?;
                    if by.iter().any(|(f, _)| f == field) {
                        return Err(bad(format!("by names {field} twice")));
                    }
                    by.push((field.to_string(), bucket));
                }
            }
            Some(_) => return Err(bad("by is a list of fields")),
        }
        if by.len() > MAX_BY {
            return Err(Error::Limit(format!("a rollup groups by at most {MAX_BY} fields")));
        }
        let (sum, average, filled) = (names(v, "sum")?, names(v, "average")?, names(v, "filled")?);
        let (min, max, distinct) = (names(v, "min")?, names(v, "max")?, names(v, "distinct")?);
        if sum.len() + average.len() + filled.len() + min.len() + max.len() + distinct.len() > MAX_TOTALS {
            return Err(Error::Limit(format!("a rollup totals at most {MAX_TOTALS} fields")));
        }
        match v.get("count") {
            None | Some(Value::Null) | Some(Value::Bool(true)) => {}
            Some(_) => return Err(bad("count is true (a rollup always counts its records)")),
        }
        let filter = v.get("filter").filter(|f| !f.is_null()).cloned();
        if let Some(f) = &filter {
            // (As it was kept, for one that is: `define` reads what is
            // given now as a filter is read now.)
            crate::query::parse_filter(&crate::tables::to_query_kept(f, None)?)?;
        }
        Ok(Def {
            name: name.to_string(),
            from: from.to_string(),
            by,
            sum,
            average,
            filled,
            min,
            max,
            distinct,
            filter,
            made: v.get("made").and_then(Value::as_u64).unwrap_or(0),
            building: v.get("building").and_then(Value::as_bool).unwrap_or(false),
        })
    }

    /// One as it was stored ([`Def::stored`]).
    fn of_stored(name: &str, v: &Value) -> Result<Def, Error> {
        Def::read(name, v).map_err(|_| corrupt("its definition"))
    }

    /// As a list of rollups answers it.
    pub fn json(&self) -> Value {
        let mut o = Map::new();
        o.insert("name".into(), json!(self.name));
        o.insert("from".into(), json!(self.from));
        let by: Vec<Value> = self.by.iter().map(|(f, b)| if *b == Bucket::Value { json!(f) } else { json!({b.name(): f}) }).collect();
        if !by.is_empty() {
            o.insert("by".into(), Value::Array(by));
        }
        for (k, l) in [("sum", &self.sum), ("average", &self.average), ("filled", &self.filled), ("min", &self.min), ("max", &self.max), ("distinct", &self.distinct)] {
            if !l.is_empty() {
                o.insert(k.into(), json!(l));
            }
        }
        if let Some(f) = &self.filter {
            o.insert("filter".into(), f.clone());
        }
        if self.building {
            o.insert("building".into(), json!(true));
        }
        Value::Object(o)
    }

    fn stored(&self) -> Value {
        let mut v = self.json();
        v["made"] = json!(self.made);
        v.as_object_mut().map(|o| o.remove("name"));
        v
    }

    /// Does `other` total the same thing in the same way?
    fn same(&self, other: &Def) -> bool {
        (&self.from, &self.by, &self.sum, &self.average, &self.filled, &self.filter) == (&other.from, &other.by, &other.sum, &other.average, &other.filled, &other.filter)
            && (&self.min, &self.max, &self.distinct) == (&other.min, &other.max, &other.distinct)
    }

    fn filter(&self, fields: Option<&Map<String, Value>>) -> Result<Option<Filter>, Error> {
        match &self.filter {
            Some(f) => Ok(Some(crate::query::parse_filter(&crate::tables::to_query_kept(f, fields)?)?)),
            None => Ok(None),
        }
    }

    /// The fields whose numbers are added up.
    fn summed(&self) -> impl Iterator<Item = &String> {
        self.sum.iter().chain(self.average.iter().filter(|a| !self.sum.contains(a)))
    }

    /// The fields whose values are kept in order, lowest first: those of
    /// `min` and `distinct`, each once. (Those of `max` are kept again,
    /// highest first.)
    fn low(&self) -> Vec<&String> {
        self.min.iter().chain(self.distinct.iter().filter(|d| !self.min.contains(d))).collect()
    }

    /// What record `doc` adds, by the start of the keys each part is kept
    /// at: its group's measures, and a count of one for each of its
    /// values kept for a minimum, a maximum or a distinct count.
    fn parts(&self, s: &Space, doc: &Value, filter: Option<&Filter>) -> Parts {
        let mut out = Parts::new();
        let Some((by, m)) = self.counts(doc, filter) else { return out };
        let f = doc.get("f");
        let one: Measures = [("n".to_string(), json!(1))].into_iter().collect();
        let value = |name: &str| match group_value(f.and_then(|f| f.get(name)), Bucket::Value) {
            Value::Null => None,
            v => Some(v),
        };
        for (i, name) in self.low().iter().enumerate() {
            if let Some(v) = value(name) {
                out.insert(value_key(s, LOW, self.made, &by, i, &v), (vec![v], one.clone()));
            }
        }
        for (i, name) in self.max.iter().enumerate() {
            if let Some(v) = value(name) {
                out.insert(value_key(s, HIGH, self.made, &by, i, &v), (vec![v], one.clone()));
            }
        }
        out.insert(group_key(s, self.made, &by), (by, m));
        out
    }

    /// What record `doc` (a stored document) counts for: its group's
    /// values and its measures. None: it is not counted (`filter`).
    fn counts(&self, doc: &Value, filter: Option<&Filter>) -> Option<(Vec<Value>, Measures)> {
        if filter.is_some_and(|f| !crate::query::matches(f, doc)) {
            return None;
        }
        let f = doc.get("f");
        let field = |name: &str| f.and_then(|f| f.get(name)).filter(|v| !v.is_null());
        let by = self.by.iter().map(|(name, b)| group_value(field(name), *b)).collect();
        let mut m = Measures::new();
        m.insert("n".into(), json!(1));
        for name in self.summed() {
            if let Some(v) = field(name).filter(|v| v.is_number()) {
                m.insert(format!("s:{name}"), v.clone());
                m.insert(format!("k:{name}"), json!(1));
            }
        }
        for name in &self.filled {
            let empty = |v: &Value| matches!(v, Value::Bool(false)) || v.as_str().is_some_and(str::is_empty) || v.as_array().is_some_and(Vec::is_empty);
            if field(name).is_some_and(|v| !empty(v)) {
                m.insert(format!("c:{name}"), json!(1));
            }
        }
        m.retain(|_, v| !zero(v));
        Some((by, m))
    }
}

/// The value a record is grouped under for a field of `by`: its own if
/// it is text, a number or true or false (a list of one such: that one);
/// a date's day, week, month or year; else null (the group of the empty).
fn group_value(v: Option<&Value>, b: Bucket) -> Value {
    let v = match v {
        Some(Value::Array(a)) if a.len() == 1 => a.first(),
        v => v,
    };
    match (v, b) {
        (Some(v @ (Value::String(_) | Value::Number(_) | Value::Bool(_))), Bucket::Value) => v.clone(),
        (Some(Value::String(s)), b) if b != Bucket::Value => date_bucket(s, b).map_or(Value::Null, Value::String),
        _ => Value::Null,
    }
}

/// `2026-12-25` (or a date and time, taken in UTC) by day (`2026-12-25`),
/// ISO week (`2026-W52`), month (`2026-12`) or year (`2026`).
fn date_bucket(s: &str, b: Bucket) -> Option<String> {
    let days = match crate::fields::parse_date(s) {
        Some(d) => d,
        None => crate::fields::parse_date_time(s)?.div_euclid(86_400_000),
    };
    let iso = |days: i64| crate::fields::iso_ms(days * 86_400_000);
    let day = iso(days)?;
    Some(match b {
        Bucket::Day | Bucket::Value => day[..10].to_string(),
        Bucket::Month => day[..7].to_string(),
        Bucket::Year => day[..4].to_string(),
        Bucket::Week => {
            // The week of its Thursday (ISO 8601); 1970-01-01 was one.
            let thursday = days - (days + 3).rem_euclid(7) + 3;
            let year = iso(thursday)?[..4].to_string();
            let first = crate::fields::days_from_civil(year.parse().ok()?, 1, 1);
            format!("{year}-W{:02}", (thursday - first) / 7 + 1)
        }
    })
}

// -------------------------------------------------------------- measures

/// What a record, an addition or a total holds: `n` (records), `s:F` and
/// `k:F` (the sum of field F's numbers, and how many), `c:F` (how many
/// have F filled). All added; none kept at zero.
type Measures = BTreeMap<String, Value>;

/// What a record adds (or a write changes), by the start of the keys it
/// is kept at ([`group_key`], [`value_key`]): what the total there says
/// it is of, and the measures.
type Parts = BTreeMap<Vec<u8>, (Vec<Value>, Measures)>;

/// `a` with `b` taken away, part by part; the parts left with nothing
/// dropped.
fn less(mut a: Parts, b: Parts) -> Parts {
    for (k, (by, m)) in b {
        let e = a.entry(k).or_insert_with(|| (by, Measures::new()));
        add(&mut e.1, &m, true);
    }
    a.retain(|_, (_, m)| !m.is_empty());
    a
}

fn zero(v: &Value) -> bool {
    v.as_f64() == Some(0.0)
}

fn plus(a: &Value, b: &Value, minus: bool) -> Value {
    if let (Some(x), Some(y)) = (a.as_i64(), b.as_i64()) {
        if let Some(c) = if minus { x.checked_sub(y) } else { x.checked_add(y) } {
            return json!(c);
        }
    }
    let (x, y) = (a.as_f64().unwrap_or(0.0), b.as_f64().unwrap_or(0.0));
    serde_json::Number::from_f64(if minus { x - y } else { x + y }).map_or(json!(0), Value::Number)
}

/// `a` with `b` added (or taken away).
fn add(a: &mut Measures, b: &Measures, minus: bool) {
    for (k, v) in b {
        let c = plus(a.get(k).unwrap_or(&json!(0)), v, minus);
        if zero(&c) {
            a.remove(k);
        } else {
            a.insert(k.clone(), c);
        }
    }
}

fn row_bytes(by: &[Value], m: &Measures) -> Vec<u8> {
    serde_json::to_vec(&json!({"by": by, "m": m})).unwrap_or_default()
}

fn row_of(b: &[u8]) -> Result<(Vec<Value>, Measures), Error> {
    let v: Value = serde_json::from_slice(b).map_err(|_| corrupt("a total"))?;
    let by = v.get("by").and_then(Value::as_array).cloned().ok_or_else(|| corrupt("a total"))?;
    let m = v.get("m").and_then(Value::as_object).ok_or_else(|| corrupt("a total"))?;
    Ok((by, m.iter().filter(|(_, v)| v.is_number()).map(|(k, v)| (k.clone(), v.clone())).collect()))
}

// ------------------------------------------------------------------ keys

fn def_prefix(s: &Space) -> Vec<u8> {
    let mut k = s.kind_prefix(KIND);
    k.push(b'd');
    k
}

fn def_key(s: &Space, name: &str) -> Vec<u8> {
    let mut k = def_prefix(s);
    k.extend_from_slice(name.as_bytes());
    k.push(0);
    k
}

fn numbered(s: &Space, what: u8, made: u64) -> Vec<u8> {
    let mut k = s.kind_prefix(KIND);
    k.push(what);
    k.extend_from_slice(&made.to_be_bytes());
    k
}

/// The mark a rollup removed leaves until its totals are deleted.
fn gone_key(s: &Space, made: u64) -> Vec<u8> {
    numbered(s, b'x', made)
}

fn gone_prefix(s: &Space) -> Vec<u8> {
    let mut k = s.kind_prefix(KIND);
    k.push(b'x');
    k
}

/// How far a build has come: the id of the last record it counted.
fn cursor_key(s: &Space, made: u64) -> Vec<u8> {
    numbered(s, b'c', made)
}

fn rows_prefix(s: &Space, made: u64) -> Vec<u8> {
    numbered(s, b'r', made)
}

/// The values kept in order for minimums and distinct counts (lowest
/// first), and for maximums (highest first: each byte of the value's
/// encoding turned over).
const LOW: u8 = b'v';
const HIGH: u8 = b'w';

/// The start of the keys of field number `field`'s values in a group.
fn values_prefix(s: &Space, kind: u8, made: u64, by: &[Value], field: usize) -> Vec<u8> {
    let mut k = numbered(s, kind, made);
    for v in by {
        enc_value(&mut k, v);
    }
    k.push(field as u8);
    k
}

/// The start of the keys that count the records of a group with value
/// `v` of a field: kept as a group's total is (a total, and additions),
/// one for each value there is, in the values' order. The first whose
/// count is not zero is the group's minimum (or maximum).
fn value_key(s: &Space, kind: u8, made: u64, by: &[Value], field: usize, v: &Value) -> Vec<u8> {
    let mut k = values_prefix(s, kind, made, by, field);
    let at = k.len();
    enc_value(&mut k, v);
    if kind == HIGH {
        k[at..].iter_mut().for_each(|b| *b = !*b);
    }
    k
}

/// The start of a group's keys: its total is this and a zero byte, an
/// addition this, a one, a name of its own, and the name's length (never
/// zero). The values' encodings end themselves, so no group's keys begin
/// with another's.
fn group_key(s: &Space, made: u64, by: &[Value]) -> Vec<u8> {
    let mut k = rows_prefix(s, made);
    for v in by {
        enc_value(&mut k, v);
    }
    k
}

fn total_key(group: &[u8]) -> Vec<u8> {
    let mut k = group.to_vec();
    k.push(0);
    k
}

/// The group of a total's or an addition's key, and whether it is the
/// total.
fn group_of(key: &[u8]) -> Option<(&[u8], bool)> {
    match *key.last()? {
        0 => Some((&key[..key.len() - 1], true)),
        n => key.len().checked_sub(n as usize + 2).map(|l| (&key[..l], false)),
    }
}

/// Add `m` to the total at `group`, as a key of its own.
fn put_addition<E: Env>(t: &mut Txn<E>, group: &[u8], by: &[Value], m: &Measures) -> Result<(), Error> {
    let db = t.db().clone();
    // No other write's: this node's name, and an id it gives once.
    let mut own = crate::tables::new_id(&db)[3..].as_bytes().to_vec();
    own.extend_from_slice(db.opts.node.as_bytes());
    own.truncate(250);
    let mut k = group.to_vec();
    k.push(1);
    k.extend_from_slice(&own);
    k.push(own.len() as u8);
    t.put(k, row_bytes(by, m))
}

// ---------------------------------------------------------------- writes

/// A record of `table` (whose catalog is `cat`) was written in `t`
/// (`old`, `new`: the stored documents before and after): add what it
/// changes to the totals of the table's rollups. Called by `tables` for
/// every record it writes.
pub async fn record_written<E: Env>(t: &mut Txn<E>, table: &str, cat: &crate::docs::Catalog, old: Option<&Value>, new: Option<&Value>) -> Result<(), Error> {
    if cat.rollups.is_empty() {
        return Ok(());
    }
    let Some(space) = t.space().cloned() else { return Ok(()) };
    for (name, d) in &cat.rollups {
        let def = Def::of_stored(name, d)?;
        if def.building {
            // Counted by the build, unless the build has passed it.
            {
                let (s_, n_) = (space.clone(), name.to_string());
                t.after_commit(move |db| db.totals.build(&s_, &n_));
            }
            let id = new.or(old).and_then(|d| d["_id"].as_str()).unwrap_or_default();
            let passed = match t.get(&cursor_key(&space, def.made)).await? {
                Some(c) => id.as_bytes() <= c.as_slice(),
                None => false,
            };
            if !passed {
                continue;
            }
        }
        let filter = def.filter(cat.fields.as_ref())?;
        let parts = |d: Option<&Value>| d.map(|d| def.parts(&space, d, filter.as_ref())).unwrap_or_default();
        // What the write changes: nothing, for a part that is as it was.
        for (group, (by, m)) in less(parts(new), parts(old)) {
            put_addition(t, &group, &by, &m)?;
            {
                let (s_, m_) = (space.clone(), def.made);
                t.after_commit(move |db| db.totals.dirty(&s_, m_, group));
            }
        }
    }
    let _ = table;
    Ok(())
}

// ----------------------------------------------------------------- calls

async fn def_of<E: Env>(t: &mut Txn<E>, s: &Space, name: &str) -> Result<Option<Def>, Error> {
    match t.get(&def_key(s, name)).await? {
        Some(b) => Ok(Some(Def::of_stored(name, &serde_json::from_slice(&b).map_err(|_| corrupt("its definition"))?)?)),
        None => Ok(None),
    }
}

/// Write `def` under its name and in its table's catalog.
async fn save<E: Env>(t: &mut Txn<E>, s: &Space, def: &Def) -> Result<(), Error> {
    t.put(def_key(s, &def.name), serde_json::to_vec(&def.stored()).unwrap_or_default())?;
    let mut cat = t.catalog(&def.from).await?;
    cat.rollups.insert(def.name.clone(), def.stored());
    t.put_catalog(&def.from, &cat)
}

/// Take `def` away: no write adds to it from here, and its totals are
/// deleted in the background.
async fn take_away<E: Env>(t: &mut Txn<E>, s: &Space, def: &Def) -> Result<(), Error> {
    t.put(gone_key(s, def.made), Vec::new())?;
    t.del(def_key(s, &def.name))?;
    t.del(cursor_key(s, def.made))?;
    let mut cat = t.catalog(&def.from).await?;
    if cat.rollups.remove(&def.name).is_some() {
        t.put_catalog(&def.from, &cat)?;
    }
    {
        let (s_, m_) = (s.clone(), def.made);
        t.after_commit(move |db| db.totals.sweep(&s_, m_));
    }
    Ok(())
}

/// One transaction of `def`'s build: the next [`BUILD_BATCH`] records
/// counted. Was that the last of them?
async fn build_batch<E: Env>(t: &mut Txn<E>, s: &Space, def: &Def) -> Result<bool, Error> {
    let cat = t.catalog(&def.from).await?;
    let filter = def.filter(cat.fields.as_ref())?;
    let docs = s.doc_prefix(&def.from);
    let ck = cursor_key(s, def.made);
    let cursor = t.get(&ck).await?;
    let lo = match &cursor {
        Some(c) => {
            let id = core::str::from_utf8(c).map_err(|_| corrupt("a build's cursor"))?;
            let mut k = s.doc_key(&def.from, &json!(id));
            k.push(0);
            k
        }
        None => docs.clone(),
    };
    // The records in a few reads, each as long as the records so far
    // say fits well within a call's limit on what it reads (ten at first:
    // a table of very large records is counted fewer a transaction).
    let hi = prefix_end(&docs);
    let mut lo = lo;
    let mut groups = Parts::new();
    let (mut last, mut more) = (None, true);
    // (Fewer records a transaction where each adds a value or more too.)
    let batch = (BUILD_BATCH / (1 + def.low().len() + def.max.len())).max(10);
    let (mut count, mut bytes) = (0usize, 0usize);
    while more && count < batch && bytes < BUILD_BYTES {
        let fit = if count == 0 { 10 } else { (BUILD_BYTES - bytes) / (bytes / count).max(1) };
        let (found, rest) = t.scan(&lo, &hi, fit.max(10).min(batch - count), 4).await?;
        more = rest;
        for (k, b) in &found {
            let doc: Value = serde_json::from_slice(b).map_err(|_| Error::Corrupt(format!("a record of {}", def.from)))?;
            for (k, (by, m)) in def.parts(s, &doc, filter.as_ref()) {
                let g = groups.entry(k).or_insert_with(|| (by, Measures::new()));
                add(&mut g.1, &m, false);
            }
            last = doc["_id"].as_str().map(String::from);
            count += 1;
            bytes += b.len();
            lo = k.clone();
            lo.push(0);
        }
    }
    for (group, (by, m)) in groups.into_iter().filter(|(_, (_, m))| !m.is_empty()) {
        put_addition(t, &group, &by, &m)?;
        {
            let (s_, m_) = (s.clone(), def.made);
            t.after_commit(move |db| db.totals.dirty(&s_, m_, group));
        }
    }
    match (more, last) {
        (true, Some(id)) => {
            t.put(ck, id.into_bytes())?;
            Ok(false)
        }
        _ => {
            if cursor.is_some() {
                t.del(ck)?;
            }
            Ok(true)
        }
    }
}

/// Define rollup `name` (made, or made again if it totals something
/// else; the same definition again changes nothing). A table of up to
/// [`BUILD_BATCH`] records is counted here; a longer one in the
/// background, and the answer says `"building": true`.
pub async fn define<E: Env>(t: &mut Txn<E>, name: &str, body: &Value) -> Result<Value, Error> {
    let mut def = Def::parse(name, body)?;
    if let Some(f) = &def.filter {
        crate::tables::to_query(f)?;
    }
    let s = t.sp()?.clone();
    resume(t, &s).await?;
    if let Some(old) = def_of(t, &s, name).await? {
        if old.same(&def) {
            if old.building {
                {
                    let (s_, n_) = (s.clone(), name.to_string());
                    t.after_commit(move |db| db.totals.build(&s_, &n_));
                }
            }
            return Ok(old.json());
        }
        take_away(t, &s, &old).await?;
    }
    let cat = t.catalog(&def.from).await?;
    if cat.rollups.len() >= MAX_PER_TABLE && !cat.rollups.contains_key(name) {
        return Err(Error::Limit(format!("a table has at most {MAX_PER_TABLE} rollups ({} has {})", def.from, cat.rollups.keys().cloned().collect::<Vec<_>>().join(", "))));
    }
    def.made = t.db().tree.env.random().max(1);
    def.building = !build_batch(t, &s, &def).await?;
    save(t, &s, &def).await?;
    if def.building {
        {
            let (s_, n_) = (s.clone(), name.to_string());
            t.after_commit(move |db| db.totals.build(&s_, &n_));
        }
    }
    Ok(def.json())
}

pub async fn remove<E: Env>(t: &mut Txn<E>, name: &str) -> Result<Value, Error> {
    crate::keys::check_name("rollup", name)?;
    let s = t.sp()?.clone();
    let Some(def) = def_of(t, &s, name).await? else { return Err(Error::NotFound(format!("no rollup {name}"))) };
    take_away(t, &s, &def).await?;
    Ok(json!({"name": name, "deleted": true}))
}

/// Ask this node to go on with what another left: the totals of rollups
/// removed, still to delete.
async fn resume<E: Env>(t: &mut Txn<E>, s: &Space) -> Result<(), Error> {
    let p = gone_prefix(s);
    let (gone, _) = t.scan(&p, &prefix_end(&p), 100, 0).await?;
    for (k, _) in gone {
        if let Some(made) = k.get(p.len()..).and_then(|b| <[u8; 8]>::try_from(b).ok()) {
            {
                let (s_, m_) = (s.clone(), u64::from_be_bytes(made));
                t.after_commit(move |db| db.totals.sweep(&s_, m_));
            }
        }
    }
    Ok(())
}

/// The database's rollups, by name.
pub async fn list<E: Env>(t: &mut Txn<E>) -> Result<Value, Error> {
    let s = t.sp()?.clone();
    resume(t, &s).await?;
    let p = def_prefix(&s);
    let (found, _) = t.scan(&p, &prefix_end(&p), 1000, 0).await?;
    let mut out = Vec::new();
    for (k, b) in found {
        let name = k.get(p.len()..k.len() - 1).and_then(|n| core::str::from_utf8(n).ok()).ok_or_else(|| corrupt("a name"))?;
        let def = Def::of_stored(name, &serde_json::from_slice(&b).map_err(|_| corrupt("its definition"))?)?;
        if def.building {
            {
                let (s_, n_) = (s.clone(), name.to_string());
                t.after_commit(move |db| db.totals.build(&s_, &n_));
            }
        }
        out.push(def.json());
    }
    Ok(json!({"rollups": out}))
}

/// A total as a read answers it.
fn shown(def: &Def, by: &[Value], m: &Measures) -> Value {
    let num = |k: String| m.get(&k).cloned().unwrap_or(json!(0));
    let mut o = Map::new();
    let mut b = Map::new();
    for ((name, _), v) in def.by.iter().zip(by) {
        b.insert(name.clone(), v.clone());
    }
    if !def.by.is_empty() {
        o.insert("by".into(), Value::Object(b));
    }
    o.insert("count".into(), num("n".into()));
    let mut put = |k: &str, vals: Vec<(String, Value)>| {
        if !vals.is_empty() {
            o.insert(k.into(), Value::Object(vals.into_iter().collect()));
        }
    };
    put("sum", def.sum.iter().map(|f| (f.clone(), num(format!("s:{f}")))).collect());
    put(
        "average",
        def.average
            .iter()
            .filter_map(|f| {
                let (s, k) = (num(format!("s:{f}")).as_f64()?, num(format!("k:{f}")).as_f64()?);
                (k > 0.0).then(|| (f.clone(), json!(s / k)))
            })
            .collect(),
    );
    put("filled", def.filled.iter().map(|f| (f.clone(), num(format!("c:{f}")))).collect());
    Value::Object(o)
}

/// Of the values counted at keys beginning `p` (a field's, in one group:
/// [`value_key`]), in the keys' order: the first that some record has,
/// and, if `all`, how many there are. A value no record has any more
/// (its count is zero, or its additions come to nothing) is passed over,
/// and its keys are folded away in the background.
async fn live<E: Env>(t: &mut Txn<E>, s: &Space, made: u64, p: &[u8], all: bool) -> Result<(Option<Value>, u64), Error> {
    let hi = prefix_end(p);
    let mut from = p.to_vec();
    let (mut first, mut n) = (None, 0u64);
    let mut value: Option<(Vec<u8>, Vec<Value>, Measures, usize)> = None;
    // The value some record has, if one does.
    let end = |v: Option<(Vec<u8>, Vec<Value>, Measures, usize)>, t: &mut Txn<E>| {
        let (key, by, m, additions) = v?;
        let there = !m.get("n").is_none_or(zero);
        if additions >= FOLD_AT || (!there && additions > 0) {
            {
                let (s_, m_) = (s.clone(), made);
                t.after_commit(move |db| db.totals.dirty(&s_, m_, key));
            }
        }
        if there { by.into_iter().next() } else { None }
    };
    loop {
        let (found, more) = t.scan(&from, &hi, if all { 1000 } else { 16 }, 0).await?;
        for (k, b) in &found {
            let Some((g, total)) = group_of(k) else { return Err(corrupt("a value's key")) };
            let (by, m) = row_of(b)?;
            match &mut value {
                Some((key, _, sum, additions)) if key.as_slice() == g => {
                    add(sum, &m, false);
                    *additions += !total as usize;
                }
                _ => {
                    if let Some(v) = end(value.take(), t) {
                        n += 1;
                        first.get_or_insert(v);
                    }
                    value = Some((g.to_vec(), by, m, !total as usize));
                }
            }
        }
        match (more, found.last()) {
            (true, Some((k, _))) if all || first.is_none() => {
                from = k.clone();
                from.push(0);
            }
            _ => break,
        }
    }
    // (Where it stopped at the first: the value it was amid is not that.)
    if all || first.is_none() {
        if let Some(v) = end(value.take(), t) {
            n += 1;
            first.get_or_insert(v);
        }
    }
    Ok((first, n))
}

/// Put a group's minimums, maximums and distinct counts into its total
/// as a read answers it.
async fn values<E: Env>(t: &mut Txn<E>, s: &Space, def: &Def, by: &[Value], row: &mut Value) -> Result<(), Error> {
    for (i, name) in def.low().into_iter().enumerate() {
        let distinct = def.distinct.contains(name);
        let (first, n) = live(t, s, def.made, &values_prefix(s, LOW, def.made, by, i), distinct).await?;
        if def.min.contains(name) {
            row["min"][name.as_str()] = first.unwrap_or(Value::Null);
        }
        if distinct {
            row["distinct"][name.as_str()] = json!(n);
        }
    }
    for (i, name) in def.max.iter().enumerate() {
        let (first, _) = live(t, s, def.made, &values_prefix(s, HIGH, def.made, by, i), false).await?;
        row["max"][name.as_str()] = first.unwrap_or(Value::Null);
    }
    Ok(())
}

/// The names a filter on totals may use: the fields of `by`.
fn check_filter(def: &Def, f: &Value) -> Result<(), Error> {
    let Value::Object(m) = f else { return Err(bad("a filter is an object of fields")) };
    for (k, v) in m {
        match k.as_str() {
            "AND" | "OR" => {
                for f in v.as_array().ok_or_else(|| bad(format!("{k} takes a list of filters")))? {
                    check_filter(def, f)?;
                }
            }
            "NOT" => check_filter(def, v)?,
            name if def.by.iter().any(|(b, _)| b == name) => {}
            name => {
                let by: Vec<&str> = def.by.iter().map(|(b, _)| b.as_str()).collect();
                return Err(bad(format!("rollup {} is filtered by the fields it groups by ({}), not {name}", def.name, by.join(", "))));
            }
        }
    }
    Ok(())
}

/// What a sort of totals goes by.
fn sort_value(row: &Value, field: &str) -> Value {
    if let Some(v) = row.get("by").and_then(|b| b.get(field)) {
        return v.clone();
    }
    match field.split_once('.') {
        Some((k @ ("sum" | "average" | "filled" | "min" | "max" | "distinct"), f)) => row.get(k).and_then(|o| o.get(f)).cloned().unwrap_or(Value::Null),
        _ if field == "count" => row["count"].clone(),
        _ => Value::Null,
    }
}

/// The totals of rollup `name`: `{"filter", "sort", "maxRecords",
/// "offset"}`, all optional. `filter`, on the fields of `by` (a table's
/// filters); where it gives the first of them a value each, only those
/// groups' keys are read. Without `sort` (`[{"field": "sum.Amount",
/// "direction": "desc"}]`: a field of `by`, `count`, `sum.F`,
/// `average.F`, `filled.F`) they come in the order of `by`.
pub async fn select<E: Env>(t: &mut Txn<E>, name: &str, sel: &Value) -> Result<Value, Error> {
    crate::keys::check_name("rollup", name)?;
    only_keys(sel, "a read of totals", &["filter", "sort", "maxRecords", "offset"])?;
    let s = t.sp()?.clone();
    let Some(def) = def_of(t, &s, name).await? else { return Err(Error::NotFound(format!("no rollup {name}"))) };
    if def.building {
        {
            let (s_, n_) = (s.clone(), name.to_string());
            t.after_commit(move |db| db.totals.build(&s_, &n_));
        }
    }
    let whole = |k: &str, max: usize| -> Result<Option<usize>, Error> {
        match sel.get(k) {
            None | Some(Value::Null) => Ok(None),
            Some(v) => match v.as_u64() {
                Some(n) if n as usize <= max => Ok(Some(n as usize)),
                _ => Err(bad(format!("{k} is a whole number, at most {max}"))),
            },
        }
    };
    let page = whole("maxRecords", MAX_PAGE)?.unwrap_or(PAGE).max(1);
    let offset = whole("offset", usize::MAX >> 1)?.unwrap_or(0);
    let filter = sel.get("filter").filter(|f| !f.is_null());
    let mut lead: Vec<Value> = Vec::new();
    let query = match filter {
        Some(f) => {
            check_filter(&def, f)?;
            // The groups its first fields' values name: one range of keys.
            for (name, _) in &def.by {
                match f.get(name).and_then(Value::as_object).filter(|c| c.len() == 1).and_then(|c| c.get("=")) {
                    Some(v @ (Value::String(_) | Value::Number(_) | Value::Bool(_))) => lead.push(v.clone()),
                    _ => break,
                }
            }
            Some(crate::query::parse_filter(&crate::tables::to_query(f)?)?)
        }
        None => None,
    };
    let mut sort: Vec<(String, bool)> = Vec::new();
    match sel.get("sort") {
        None | Some(Value::Null) => {}
        Some(Value::Array(a)) => {
            for st in a {
                only_keys(st, "a sort", &["field", "direction"])?;
                let field = st.get("field").and_then(Value::as_str).ok_or_else(|| bad("a sort names its field"))?;
                let known = def.by.iter().any(|(b, _)| b == field)
                    || field == "count"
                    || [("sum.", &def.sum), ("average.", &def.average), ("filled.", &def.filled), ("min.", &def.min), ("max.", &def.max), ("distinct.", &def.distinct)]
                        .iter()
                        .any(|(p, l)| field.strip_prefix(p).is_some_and(|f| l.iter().any(|x| x == f)));
                if !known {
                    return Err(bad(format!("rollup {name} is sorted by a field it groups by, count, or a total it keeps (as sum.FIELD), not {field}")));
                }
                let desc = match st.get("direction").and_then(Value::as_str) {
                    None | Some("asc") => false,
                    Some("desc") => true,
                    Some(d) => return Err(bad(format!("a sort's direction is asc or desc, not {d}"))),
                };
                sort.push((field.to_string(), desc));
            }
        }
        Some(_) => return Err(bad("sort is a list of {field, direction}")),
    }

    let lo = group_key(&s, def.made, &lead);
    let hi = prefix_end(&lo);
    // (Each with its group's values, for the keys of its values.)
    let mut rows: Vec<(Vec<Value>, Value)> = Vec::new();
    let mut group: Option<(Vec<u8>, Vec<Value>, Measures, usize)> = None;
    let end = |g: Option<(Vec<u8>, Vec<Value>, Measures, usize)>, rows: &mut Vec<(Vec<Value>, Value)>, t: &mut Txn<E>| {
        let Some((key, by, m, additions)) = g else { return };
        if additions >= FOLD_AT {
            {
                let (s_, m_) = (s.clone(), def.made);
                t.after_commit(move |db| db.totals.dirty(&s_, m_, key));
            }
        }
        if m.get("n").is_none_or(zero) {
            return;
        }
        let mut b = Map::new();
        for ((name, _), v) in def.by.iter().zip(&by) {
            b.insert(name.clone(), v.clone());
        }
        if query.as_ref().is_none_or(|q| crate::query::matches(q, &json!({"f": b}))) {
            let row = shown(&def, &by, &m);
            rows.push((by, row));
        }
    };
    let mut from = lo;
    loop {
        let (found, more) = t.scan(&from, &hi, 1000, 4).await?;
        for (k, b) in &found {
            let Some((g, total)) = group_of(k) else { return Err(corrupt("a total's key")) };
            let (by, m) = row_of(b)?;
            match &mut group {
                Some((key, _, sum, additions)) if key.as_slice() == g => {
                    add(sum, &m, false);
                    *additions += !total as usize;
                }
                _ => {
                    end(group.take(), &mut rows, t);
                    group = Some((g.to_vec(), by, m, !total as usize));
                }
            }
        }
        match (more, found.last()) {
            (true, Some((k, _))) => {
                from = k.clone();
                from.push(0);
            }
            _ => break,
        }
    }
    end(group.take(), &mut rows, t);

    // Minimums, maximums and distinct counts are read from the values'
    // keys: of the totals answered; of every one, to sort by them.
    let by_values = sort.iter().any(|(f, _)| ["min.", "max.", "distinct."].iter().any(|p| f.starts_with(p)) && !def.by.iter().any(|(b, _)| b == f));
    if by_values {
        for (by, row) in rows.iter_mut() {
            values(t, &s, &def, by, row).await?;
        }
    }
    if !sort.is_empty() {
        rows.sort_by(|(_, a), (_, b)| {
            for (field, desc) in &sort {
                let (x, y) = (sort_value(a, field), sort_value(b, field));
                // The empty last, either way (as a table's sorts).
                let o = match (x.is_null(), y.is_null()) {
                    (true, true) => core::cmp::Ordering::Equal,
                    (true, false) => core::cmp::Ordering::Greater,
                    (false, true) => core::cmp::Ordering::Less,
                    _ if *desc => crate::keys::cmp_values(&y, &x),
                    _ => crate::keys::cmp_values(&x, &y),
                };
                if o != core::cmp::Ordering::Equal {
                    return o;
                }
            }
            core::cmp::Ordering::Equal
        });
    }
    let all = rows.len();
    let mut totals: Vec<Value> = Vec::new();
    for (by, mut row) in rows.into_iter().skip(offset).take(page) {
        if !by_values {
            values(t, &s, &def, &by, &mut row).await?;
        }
        totals.push(row);
    }
    let mut out = json!({"totals": totals});
    if offset + page < all {
        out["offset"] = json!(offset + page);
    }
    if def.building {
        out["building"] = json!(true);
    }
    Ok(out)
}

/// A call on rollups, as `tables::call` takes them: `{"rollups": true}`
/// (the list), or `{"rollup": NAME}` with `"define": {...}`, `"remove":
/// true` or `"select": {...}`.
pub async fn call<E: Env>(t: &mut Txn<E>, c: &Value) -> Result<Value, Error> {
    if c.get("rollups").is_some() {
        only_keys(c, "a call", &["rollups"])?;
        return list(t).await;
    }
    let name = c.get("rollup").and_then(Value::as_str).ok_or_else(|| bad("a call on a rollup names it"))?;
    let ops = ["define", "remove", "select"];
    let given: Vec<&str> = ops.iter().copied().filter(|k| c.get(*k).is_some()).collect();
    if given.len() != 1 {
        return Err(bad(format!("a call on a rollup does one of {}", ops.join(", "))));
    }
    only_keys(c, "a call", &["rollup", given[0]])?;
    match given[0] {
        "define" => define(t, name, &c["define"]).await,
        "remove" => remove(t, name).await,
        _ => {
            // What the totals cost to read, as a select of records says
            // (`tables::select_page`): no record, whatever the table.
            let (keys, bytes) = (t.used.read_keys, t.used.read_bytes);
            let mut out = select(t, name, &c["select"]).await?;
            out["cost"] = json!({"keys": t.used.read_keys - keys, "bytes": t.used.read_bytes - bytes});
            Ok(out)
        }
    }
}

// ------------------------------------------------------- the background

#[derive(Default)]
struct State {
    spaces: BTreeMap<Vec<u8>, Space>,
    /// Rollups being built: (space, name).
    build: VecDeque<(Vec<u8>, String)>,
    /// Builds that failed, and when to try again.
    failed: BTreeMap<(Vec<u8>, String), u64>,
    /// Rollups removed whose totals are still there: (space, made).
    sweep: VecDeque<(Vec<u8>, u64)>,
    /// Groups with additions to fold, by (space, made).
    dirty: BTreeMap<(Vec<u8>, u64), BTreeSet<Vec<u8>>>,
    dirty_n: usize,
}

/// What one node has to do for the rollups, in its memory: lost at a
/// restart, and asked for again by the writes and reads that find it
/// undone.
#[derive(Default)]
pub struct Work {
    s: RefCell<State>,
}

impl Work {
    fn space(s: &mut State, sp: &Space) -> Vec<u8> {
        s.spaces.entry(sp.prefix().to_vec()).or_insert_with(|| sp.clone());
        sp.prefix().to_vec()
    }

    /// Rollup `name` is being built: go on with it.
    pub fn build(&self, sp: &Space, name: &str) {
        let mut s = self.s.borrow_mut();
        let k = (Self::space(&mut s, sp), name.to_string());
        if !s.build.contains(&k) {
            s.build.push_back(k);
        }
    }

    fn sweep(&self, sp: &Space, made: u64) {
        let mut s = self.s.borrow_mut();
        let k = (Self::space(&mut s, sp), made);
        if !s.sweep.contains(&k) {
            s.sweep.push_back(k);
        }
    }

    fn dirty(&self, sp: &Space, made: u64, group: Vec<u8>) {
        let mut s = self.s.borrow_mut();
        if s.dirty_n >= MAX_DIRTY {
            return;
        }
        let k = (Self::space(&mut s, sp), made);
        if s.dirty.entry(k).or_default().insert(group) {
            s.dirty_n += 1;
        }
    }

    /// Is there anything for [`step`] to do?
    pub fn pending(&self) -> bool {
        let s = self.s.borrow();
        !s.build.is_empty() || !s.sweep.is_empty() || !s.dirty.is_empty()
    }
}

/// What [`step`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Did {
    /// Every record of the rollup's table is counted.
    Built { tenant: String, db: String, rollup: String, from: String },
    /// A build that failed, and is left for a while.
    NotBuilt { tenant: String, db: String, rollup: String, why: String },
    /// Some of a build, additions folded, or a removed rollup's totals
    /// deleted.
    Some,
}

enum Job {
    Build(Space, String),
    Sweep(Space, u64),
    Fold(Space, u64, Vec<Vec<u8>>),
}

/// Fold what was found of each group's additions into its total.
async fn fold<E: Env>(t: &mut Txn<E>, groups: &[Vec<u8>]) -> Result<Vec<Vec<u8>>, Error> {
    let mut again = Vec::new();
    for g in groups {
        // (The total is read whether or not it is there: one that comes
        // to be meanwhile is a conflict.)
        t.get(&total_key(g)).await?;
        let (found, more) = t.scan_keys(g, &prefix_end(g), 1000, 0).await?;
        let mut sum: Option<(Vec<Value>, Measures)> = None;
        let (mut had_total, mut additions) = (false, Vec::new());
        for (k, b) in &found {
            let Some((of, total)) = group_of(k) else { return Err(corrupt("a total's key")) };
            if of != g.as_slice() {
                continue;
            }
            let (by, m) = row_of(b)?;
            match &mut sum {
                Some((_, s)) => add(s, &m, false),
                None => sum = Some((by, m)),
            }
            if total {
                had_total = true;
            } else {
                additions.push(k.clone());
            }
        }
        let Some((by, m)) = sum else { continue };
        if additions.is_empty() {
            continue;
        }
        if m.is_empty() {
            if had_total {
                t.del(total_key(g))?;
            }
        } else {
            t.put(total_key(g), row_bytes(&by, &m))?;
        }
        for k in additions {
            t.del(k)?;
        }
        if more {
            again.push(g.clone());
        }
    }
    Ok(again)
}

/// Do one thing for the rollups: a transaction of a build, the totals of
/// a removed rollup deleted, or up to [`FOLD_GROUPS`] groups' additions
/// folded. None: nothing to do. Call it now and then, beside the calls.
pub async fn step<E: Env>(db: &Db<E>) -> Option<Did> {
    let now = db.inner.tree.env.unix_ms();
    let job = {
        let mut s = db.inner.totals.s.borrow_mut();
        let State { spaces, build, failed, sweep, dirty, dirty_n } = &mut *s;
        failed.retain(|_, until| now < *until);
        let ready = build.iter().position(|k| !failed.contains_key(k));
        if let Some(k) = ready.and_then(|i| build.remove(i)) {
            spaces.get(&k.0).cloned().map(|sp| Job::Build(sp, k.1))
        } else if let Some(k) = sweep.pop_front() {
            spaces.get(&k.0).cloned().map(|sp| Job::Sweep(sp, k.1))
        } else if let Some(mut e) = dirty.first_entry() {
            let k = e.key().clone();
            let mut groups = Vec::new();
            while groups.len() < FOLD_GROUPS {
                match e.get_mut().pop_first() {
                    Some(g) => groups.push(g),
                    None => break,
                }
            }
            if e.get().is_empty() {
                e.remove();
            }
            *dirty_n = dirty_n.saturating_sub(groups.len());
            spaces.get(&k.0).cloned().map(|sp| Job::Fold(sp, k.1, groups))
        } else {
            build.retain(|k| !failed.contains_key(k));
            return None;
        }
    };
    match job? {
        Job::Build(sp, name) => {
            let r = crate::docs::run(&db.inner, &sp, async |t| {
                let Some(mut def) = def_of(t, &sp, &name).await? else { return Ok(None) };
                if !def.building {
                    return Ok(None);
                }
                if build_batch(t, &sp, &def).await? {
                    def.building = false;
                    save(t, &sp, &def).await?;
                }
                Ok(Some(def))
            })
            .await;
            match r {
                Ok(Some(def)) if def.building => {
                    db.inner.totals.build(&sp, &name);
                    Some(Did::Some)
                }
                Ok(Some(def)) => Some(Did::Built { tenant: sp.tenant().into(), db: sp.db().into(), rollup: name, from: def.from }),
                Ok(None) => Some(Did::Some),
                Err(e) => {
                    // Left a while; a write or read of it asks again.
                    db.inner.totals.s.borrow_mut().failed.insert((sp.prefix().to_vec(), name.clone()), now + RETRY_MS);
                    Some(Did::NotBuilt { tenant: sp.tenant().into(), db: sp.db().into(), rollup: name, why: format!("{e:?}") })
                }
            }
        }
        Job::Sweep(sp, made) => {
            // Lost to an error: the next list or define of the database
            // finds the mark, and asks again.
            let mut gone = true;
            for kind in [b'r', LOW, HIGH] {
                let p = numbered(&sp, kind, made);
                gone &= crate::docs::delete_range(&db.inner, &sp, &p, &prefix_end(&p)).await.is_ok();
            }
            if gone {
                let _ = crate::docs::run(&db.inner, &sp, async |t| t.del(gone_key(&sp, made))).await;
            }
            Some(Did::Some)
        }
        Job::Fold(sp, made, groups) => {
            // Lost to an error: the group's next write, or a read that
            // counts its additions, asks again.
            if let Ok(again) = crate::docs::run(&db.inner, &sp, async |t| fold(t, &groups).await).await {
                for g in again {
                    db.inner.totals.dirty(&sp, made, g);
                }
            }
            Some(Did::Some)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_by_day_week_month_and_year() {
        let b = |s: &str, b| date_bucket(s, b);
        assert_eq!(b("2026-12-25", Bucket::Day).as_deref(), Some("2026-12-25"));
        assert_eq!(b("2026-12-25T23:30:00-02:00", Bucket::Day).as_deref(), Some("2026-12-26"));
        assert_eq!(b("2026-12-25T09:00:00.000Z", Bucket::Month).as_deref(), Some("2026-12"));
        assert_eq!(b("2026-12-25", Bucket::Year).as_deref(), Some("2026"));
        // ISO weeks: the week of the year's first Thursday is its first.
        for (day, week) in [("2026-12-25", "2026-W52"), ("2027-01-01", "2026-W53"), ("2027-01-04", "2027-W01"), ("2024-12-30", "2025-W01"), ("2021-01-03", "2020-W53"), ("1970-01-01", "1970-W01"), ("2026-01-01", "2026-W01")] {
            assert_eq!(b(day, Bucket::Week).as_deref(), Some(week), "{day}");
        }
        assert_eq!(b("soon", Bucket::Month), None);
        assert_eq!(group_value(Some(&json!("soon")), Bucket::Month), Value::Null);
        assert_eq!(group_value(Some(&json!(["c1"])), Bucket::Value), json!("c1"));
        assert_eq!(group_value(Some(&json!(["c1", "c2"])), Bucket::Value), Value::Null);
        assert_eq!(group_value(None, Bucket::Value), Value::Null);
    }

    #[test]
    fn definitions() {
        let d = Def::parse("ByMonth", &json!({"from": "Orders", "by": ["Customer", {"month": "Date"}], "sum": ["Amount", "Amount"], "average": ["Amount"], "filled": ["Paid"], "count": true, "filter": {"Status": {"=": "paid"}}})).unwrap();
        assert_eq!(d.json(), json!({"name": "ByMonth", "from": "Orders", "by": ["Customer", {"month": "Date"}], "sum": ["Amount"], "average": ["Amount"], "filled": ["Paid"], "filter": {"Status": {"=": "paid"}}}));
        assert_eq!(Def::of_stored("ByMonth", &d.stored()).unwrap(), d);
        assert_eq!(Def::parse("All", &json!({"from": "Orders"})).unwrap().json(), json!({"name": "All", "from": "Orders"}));
        for (body, what) in [
            (json!({}), "says the table it totals"),
            (json!({"from": "Orders", "group": ["A"]}), "group"),
            (json!({"from": "Orders", "by": [{"quarter": "Date"}]}), "by day, week, month or year"),
            (json!({"from": "Orders", "by": ["A", {"month": "A"}]}), "twice"),
            (json!({"from": "Orders", "by": ["A", "B", "C", "D", "E"]}), "at most 4"),
            (json!({"from": "Orders", "sum": "Amount"}), "list of field names"),
            (json!({"from": "Orders", "count": false}), "always counts"),
            (json!({"from": "Orders", "filter": {"A": {"~": 1}}}), "~"),
            (json!({"from": "_rollups"}), "not a table's name"),
        ] {
            match Def::parse("R", &body) {
                Err(Error::Invalid(m)) | Err(Error::Limit(m)) if m.contains(what) => {}
                r => panic!("{body}: {r:?}, not an error saying {what:?}"),
            }
        }
    }

    #[test]
    fn what_a_record_counts_for() {
        let d = Def::parse("R", &json!({"from": "T", "by": ["Customer", {"month": "Date"}], "sum": ["Amount"], "average": ["Amount", "Days"], "filled": ["Paid", "Note"]})).unwrap();
        let doc = json!({"_id": "rec1", "f": {"Customer": "c1", "Date": "2026-12-25", "Amount": 12, "Days": "three", "Paid": true, "Note": ""}});
        let (by, m) = d.counts(&doc, None).unwrap();
        assert_eq!(by, [json!("c1"), json!("2026-12")]);
        assert_eq!(json!(m), json!({"n": 1, "s:Amount": 12, "k:Amount": 1, "c:Paid": 1}));
        let f = d.filter(None).unwrap();
        assert!(f.is_none());
        let only = Def::parse("R", &json!({"from": "T", "filter": {"Amount": {">": 20}}})).unwrap();
        assert!(only.counts(&doc, only.filter(None).unwrap().as_ref()).is_none());
        // Added and taken away: whole numbers exactly, nothing kept at zero.
        let mut sum = Measures::new();
        add(&mut sum, &m, false);
        add(&mut sum, &m, false);
        assert_eq!(json!(sum), json!({"n": 2, "s:Amount": 24, "k:Amount": 2, "c:Paid": 2}));
        add(&mut sum, &m, true);
        add(&mut sum, &m, true);
        assert!(sum.is_empty());
        assert_eq!(plus(&json!(i64::MAX), &json!(1), false), json!(i64::MAX as f64 + 1.0));
        assert_eq!(plus(&json!(1.5), &json!(2), false), json!(3.5));
        assert_eq!(shown(&d, &by, &m), json!({"by": {"Customer": "c1", "Date": "2026-12"}, "count": 1, "sum": {"Amount": 12}, "average": {"Amount": 12.0}, "filled": {"Paid": 1, "Note": 0}}));
    }

    #[test]
    fn a_records_values_in_order() {
        let s = Space::new("acme", "base").unwrap();
        let d = Def::parse("R", &json!({"from": "T", "by": ["Customer"], "min": ["Date"], "max": ["Date", "Amount"], "distinct": ["Date", "Kind"]})).unwrap();
        assert_eq!(d.json()["distinct"], json!(["Date", "Kind"]));
        assert_eq!(d.low(), ["Date", "Kind"], "a field of min and distinct is kept once");
        assert!(d.same(&Def::of_stored("R", &d.stored()).unwrap()) && !d.same(&Def::parse("R", &json!({"from": "T", "by": ["Customer"], "min": ["Date"]})).unwrap()));
        let doc = |date: &str, amount: Value, kind: Value| json!({"_id": "rec1", "f": {"Customer": "c1", "Date": date, "Amount": amount, "Kind": kind}});
        let by = [json!("c1")];
        let a = d.parts(&s, &doc("2026-12-25", json!(7), json!("gift")), None);
        let keys: Vec<&Vec<u8>> = a.keys().collect();
        let want = [
            group_key(&s, 0, &by),
            value_key(&s, LOW, 0, &by, 0, &json!("2026-12-25")),
            value_key(&s, LOW, 0, &by, 1, &json!("gift")),
            value_key(&s, HIGH, 0, &by, 0, &json!("2026-12-25")),
            value_key(&s, HIGH, 0, &by, 1, &json!(7)),
        ];
        assert_eq!(keys, want.iter().collect::<Vec<_>>());
        assert_eq!(a[&want[4]], (vec![json!(7)], [("n".to_string(), json!(1))].into_iter().collect()));
        // A field that is empty, a list or an object has no value kept.
        assert_eq!(d.parts(&s, &doc("2026-12-25", Value::Null, json!(["a", "b"])), None).len(), 3);
        // What a write changes: only the values that differ, one taken
        // away and one added; nothing where the record is as it was.
        let b = d.parts(&s, &doc("2026-12-26", json!(7), json!("gift")), None);
        let change = less(b, a.clone());
        assert_eq!(change.len(), 4);
        assert_eq!(json!(change[&value_key(&s, LOW, 0, &by, 0, &json!("2026-12-25"))].1), json!({"n": -1}));
        assert_eq!(json!(change[&value_key(&s, HIGH, 0, &by, 0, &json!("2026-12-26"))].1), json!({"n": 1}));
        assert!(less(a.clone(), a.clone()).is_empty());
        // (A definition kept from before a condition had to name what it
        // compares by is read as it was then: `tables::to_query_kept`.)
        let kept_as_it_was = json!({"Amount": 8});
        assert!(d.parts(&s, &doc("2026-12-25", json!(7), json!("gift")), Def::parse("R", &json!({"from": "T", "filter": kept_as_it_was})).unwrap().filter(None).unwrap().as_ref()).is_empty());
        // Lowest first, and highest first: numbers before text, as a sort.
        let order = [json!(-3), json!(2), json!(2.5), json!(10), json!("2026-01-09"), json!("2026-01-10"), json!("b")];
        for w in order.windows(2) {
            assert!(value_key(&s, LOW, 0, &by, 0, &w[0]) < value_key(&s, LOW, 0, &by, 0, &w[1]), "{w:?}");
            assert!(value_key(&s, HIGH, 0, &by, 0, &w[0]) > value_key(&s, HIGH, 0, &by, 0, &w[1]), "{w:?}");
        }
        // Each value's keys are its own, and its field's and group's.
        let k = value_key(&s, HIGH, 0, &by, 0, &json!("ab"));
        assert_eq!(group_of(&total_key(&k)), Some((k.as_slice(), true)));
        assert!(k.starts_with(&values_prefix(&s, HIGH, 0, &by, 0)) && !k.starts_with(&values_prefix(&s, HIGH, 0, &by, 1)));
        assert!(!value_key(&s, HIGH, 0, &by, 0, &json!("abc")).starts_with(&k) && !value_key(&s, LOW, 0, &by, 0, &json!("abc")).starts_with(&value_key(&s, LOW, 0, &by, 0, &json!("ab"))));
    }

    #[test]
    fn a_groups_keys() {
        let s = Space::new("acme", "base").unwrap();
        let g = group_key(&s, 7, &[json!("c1"), json!("2026-12")]);
        assert_eq!(group_of(&total_key(&g)), Some((g.as_slice(), true)));
        let mut k = g.clone();
        k.extend_from_slice(&[1, b'a', b'b', b'c', 3]);
        assert_eq!(group_of(&k), Some((g.as_slice(), false)));
        // The first field's value is a prefix of its groups' keys, and of
        // no other value's.
        let lead = group_key(&s, 7, &[json!("c1")]);
        assert!(g.starts_with(&lead) && !group_key(&s, 7, &[json!("c10"), json!("2026-12")]).starts_with(&lead));
        assert!(total_key(&g) < k);
    }
}
