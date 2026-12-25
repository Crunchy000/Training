//! Rules on a table's fields (matt, 2026-12-25: "optional rules on plain
//! JSON values"; `DOCSTORE.md`, "Rules on fields").
//!
//! A table needs none: a field holds any JSON value. A field may be given
//! a rule, which holds of what is written from then on (records there
//! already are neither checked nor changed, and a write that leaves a
//! field as it was is not held to its rule):
//!
//! * `schema`, a small part of JSON Schema: `type` (`string`, `number`,
//!   `integer`, `boolean`, `array`, `object`), `enum`, `format` of a
//!   string (`date`, `date-time`, `email`, `uri`), `minimum` and `maximum`
//!   of a number, `minLength` and `maxLength` of a string, `items` of an
//!   array, and `title` and `description`, which say nothing of the
//!   value. A keyword that is not one of these is refused when the rule
//!   is set, not passed over.
//! * `required`: a record made has the field, and none is left without.
//! * `unique`: no two records have the same value (an index of the
//!   field's that refuses a second; built beside the calls by
//!   `indexes::step`, and refused, with the value two records share, if
//!   the records there already do not meet it).
//! * `index`: every field has an index unless its rule says `"index":
//!   false` (`indexes`): a filter on it reads the records that match
//!   and no others, and a page sorted by it reads that page. A text in
//!   a field with an index is at most [`INDEXED_BYTES`] (each item of a
//!   list on its own): a longer one is refused, and the field's index
//!   is the user's to take off. An object may be any size: an index
//!   holds only that it is one.
//! * `primary`: the field is the table's primary field (matt,
//!   2026-12-25: "a required primary index"): each record is made with a
//!   value for it, a text of 1 to [`KEY_BYTES`] bytes that no other
//!   record has, and that value is the record's id. The table's records
//!   are kept in its order, so a record is found by it, and a page in
//!   its order read, with no index. It is named before the table's first
//!   record and stays: a record keeps the value it was made with. A
//!   table with none has ids the store makes, in the order the records
//!   were made.
//! * `link`: the field's value is the id of a record of another table
//!   (or of this one), or a list of ids (`links`): `{"table":
//!   "Customers", "onDelete": "refuse"}`. A write that gives it an id
//!   is refused unless that record is there, and a delete of the linked
//!   record does what `onDelete` says of the records that link to it:
//!   `refuse` (the delete is refused; what it is if left out), `clear`
//!   (the id is taken out of their fields) or `cascade` (they are
//!   deleted too).
//! * `lookup`: the field keeps a field of the record that a link field
//!   of this table names (`lookups`): `{"link": "Customer", "field":
//!   "Name"}`. The store writes it: as the record's link is written,
//!   and beside the calls when the linked record's field changes. It
//!   is a field like any other to a filter, a sort, an index, a rollup.
//!
//! A `date-time` is kept in UTC, as `2026-12-25T02:30:00.000Z`, whatever
//! offset it was given with (none: taken as UTC), so that text order is
//! time order for filters and sorts; a filter's value on such a field is
//! read the same way.
//!
//! The rules live in the table's catalog (`docs::Catalog::fields`), with
//! the name of every field a record has had (the first [`MAX_SEEN`]), so a
//! table's fields can be listed without reading its records.

use serde_json::{json, Map, Value};

use crate::prelude::*;
use crate::tables::only_keys;
use crate::Error;

/// The field names a table's catalog remembers, at most.
pub const MAX_SEEN: usize = 500;
/// The bytes of a value of a field that has an index, at most (a text's
/// own bytes; each item of a list on its own; an object may be any
/// size, since an index holds none of it): an index's entry holds the
/// value, beside the record's.
pub const INDEXED_BYTES: usize = 1024;
/// The bytes of a primary field's value (a record's id), at most.
pub const KEY_BYTES: usize = 255;
/// A table's rules and field names as JSON, at most (the catalog is read
/// by every call on the table).
pub const MAX_RULES: usize = 64 << 10;
/// One field's schema as JSON, at most.
pub const MAX_SCHEMA: usize = 4096;
/// `items` within `items`, at most.
const MAX_DEPTH: usize = 3;

const TYPES: [&str; 6] = ["string", "number", "integer", "boolean", "array", "object"];
const FORMATS: [&str; 4] = ["date", "date-time", "email", "uri"];
/// What a delete of a linked record may do of the records linking to it.
const ON_DELETE: [&str; 3] = ["refuse", "clear", "cascade"];
const KEYWORDS: [&str; 10] = ["type", "enum", "format", "minimum", "maximum", "minLength", "maxLength", "items", "title", "description"];

fn bad(m: impl Into<String>) -> Error {
    Error::Invalid(m.into())
}

/// Is `s` a schema this store keeps: only the keywords it checks, each
/// with the type it is a rule of.
pub fn check_schema(s: &Value) -> Result<(), Error> {
    if serde_json::to_vec(s).map(|b| b.len()).unwrap_or(usize::MAX) > MAX_SCHEMA {
        return Err(bad(format!("a field's schema is at most {MAX_SCHEMA} bytes of JSON")));
    }
    check_schema_at(s, 0)
}

fn check_schema_at(s: &Value, depth: usize) -> Result<(), Error> {
    only_keys(s, "a field's schema", &KEYWORDS)?;
    let ty = match s.get("type") {
        None => None,
        Some(Value::String(t)) if TYPES.contains(&t.as_str()) => Some(t.as_str()),
        Some(t) => return Err(bad(format!("a schema's type is one of {}, not {t}", TYPES.join(", ")))),
    };
    let of = |k: &str, types: &[&str]| -> Result<(), Error> {
        match ty {
            Some(t) if types.contains(&t) => Ok(()),
            _ => Err(bad(format!("{k} goes with \"type\": \"{}\"", types.join("\" or \"")))),
        }
    };
    if let Some(e) = s.get("enum") {
        match e {
            Value::Array(a) if !a.is_empty() && a.len() <= 500 => {}
            _ => return Err(bad("enum is a list of 1 to 500 values")),
        }
    }
    if let Some(f) = s.get("format") {
        of("format", &["string"])?;
        if !f.as_str().is_some_and(|f| FORMATS.contains(&f)) {
            return Err(bad(format!("a schema's format is one of {}, not {f}", FORMATS.join(", "))));
        }
    }
    for k in ["minimum", "maximum"] {
        if let Some(n) = s.get(k) {
            of(k, &["number", "integer"])?;
            if !n.is_number() {
                return Err(bad(format!("{k} is a number")));
            }
        }
    }
    for k in ["minLength", "maxLength"] {
        if let Some(n) = s.get(k) {
            of(k, &["string"])?;
            if !n.is_u64() {
                return Err(bad(format!("{k} is a whole number, 0 or more")));
            }
        }
    }
    for (lo, hi) in [("minimum", "maximum"), ("minLength", "maxLength")] {
        if let (Some(a), Some(b)) = (s.get(lo).and_then(Value::as_f64), s.get(hi).and_then(Value::as_f64)) {
            if a > b {
                return Err(bad(format!("{lo} is more than {hi}: no value would do")));
            }
        }
    }
    if let Some(i) = s.get("items") {
        of("items", &["array"])?;
        if depth >= MAX_DEPTH {
            return Err(bad(format!("items within items go {MAX_DEPTH} deep at most")));
        }
        check_schema_at(i, depth + 1)?;
    }
    for k in ["title", "description"] {
        if let Some(t) = s.get(k) {
            if !t.as_str().is_some_and(|t| t.len() <= 1000) {
                return Err(bad(format!("{k} is text of at most 1,000 bytes")));
            }
        }
    }
    Ok(())
}

/// A value as an error shows it: its JSON, cut short.
fn shown(v: &Value) -> String {
    let s = v.to_string();
    if s.len() <= 60 {
        return s;
    }
    let mut n = 60;
    while !s.is_char_boundary(n) {
        n -= 1;
    }
    format!("{}...", &s[..n])
}

fn kind(v: &Value) -> &'static str {
    match v {
        Value::Null => "empty",
        Value::Bool(_) => "true or false",
        Value::Number(_) => "a number",
        Value::String(_) => "text",
        Value::Array(_) => "a list",
        Value::Object(_) => "an object",
    }
}

fn whole(v: &Value) -> bool {
    v.is_i64() || v.is_u64() || v.as_f64().is_some_and(|f| f.abs() < 9.0e15 && (f as i64) as f64 == f)
}

/// `v` as schema `s` (one `check_schema` took) keeps it: itself, or a
/// `date-time` in UTC. Else what is wrong with it, to follow the field's
/// name ("is 3, not text").
pub fn fit(s: &Value, v: &Value) -> Result<Value, String> {
    let mut v = v.clone();
    if let Some(t) = s.get("type").and_then(Value::as_str) {
        let (ok, a) = match t {
            "string" => (v.is_string(), "text"),
            "number" => (v.is_number(), "a number"),
            "integer" => (whole(&v), "a whole number"),
            "boolean" => (v.is_boolean(), "true or false"),
            "array" => (v.is_array(), "a list"),
            _ => (v.is_object(), "an object"),
        };
        if !ok {
            return Err(format!("is {} ({}), not {a}", shown(&v), kind(&v)));
        }
    }
    if let (Some(f), Value::String(x)) = (s.get("format").and_then(Value::as_str), &v) {
        match f {
            "date" => {
                if parse_date(x).is_none() {
                    return Err(format!("is {}, not a date (as 2026-12-25)", shown(&v)));
                }
            }
            "date-time" => match parse_date_time(x).and_then(iso_ms) {
                Some(utc) => v = Value::String(utc),
                None => return Err(format!("is {}, not a date and time (as 2026-12-25T14:30:00Z, or with an offset as +01:00)", shown(&v))),
            },
            "email" => {
                let ok = x.split_once('@').is_some_and(|(l, d)| !l.is_empty() && d.contains('.') && !d.starts_with('.') && !d.ends_with('.') && !d.contains('@'))
                    && !x.chars().any(|c| c.is_whitespace() || c.is_control());
                if !ok {
                    return Err(format!("is {}, not an email address", shown(&v)));
                }
            }
            _ => {
                let ok = x.split_once(':').is_some_and(|(sch, rest)| {
                    !rest.is_empty() && sch.starts_with(|c: char| c.is_ascii_alphabetic()) && sch.chars().all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c))
                }) && !x.chars().any(|c| c.is_whitespace() || c.is_control());
                if !ok {
                    return Err(format!("is {}, not a link (as https://example.com/page)", shown(&v)));
                }
            }
        }
    }
    if let Some(n) = v.as_f64() {
        if let Some(m) = s.get("minimum").and_then(Value::as_f64) {
            if n < m {
                return Err(format!("is {}, less than {}", shown(&v), s["minimum"]));
            }
        }
        if let Some(m) = s.get("maximum").and_then(Value::as_f64) {
            if n > m {
                return Err(format!("is {}, more than {}", shown(&v), s["maximum"]));
            }
        }
    }
    if let Value::String(x) = &v {
        let n = x.chars().count() as u64;
        if let Some(m) = s.get("minLength").and_then(Value::as_u64) {
            if n < m {
                return Err(format!("is {}, shorter than {m} characters", shown(&v)));
            }
        }
        if let Some(m) = s.get("maxLength").and_then(Value::as_u64) {
            if n > m {
                return Err(format!("is {n} characters, longer than {m}"));
            }
        }
    }
    if let (Some(items), Value::Array(a)) = (s.get("items"), &mut v) {
        for (i, x) in a.iter_mut().enumerate() {
            *x = fit(items, x).map_err(|m| format!("has an item (number {}) that {m}", i + 1))?;
        }
    }
    if let Some(Value::Array(e)) = s.get("enum") {
        if !e.contains(&v) {
            let some: Vec<String> = e.iter().take(8).map(shown).collect();
            return Err(format!("is {}, not one of {}{}", shown(&v), some.join(", "), if e.len() > 8 { ", ..." } else { "" }));
        }
    }
    Ok(v)
}

/// The rules of `fields` (a catalog's) held of a record's fields `new`,
/// which were `old` (None: the record is being made). A field the write
/// leaves as it was is not looked at. `new`'s values come back as they
/// are kept.
pub fn apply(fields: &Map<String, Value>, old: Option<&Map<String, Value>>, new: &mut Map<String, Value>) -> Result<(), Error> {
    for (name, r) in fields {
        let (schema, required) = (r.get("schema"), r.get("required") == Some(&Value::Bool(true)));
        let was = old.and_then(|o| o.get(name));
        // What an index's entry holds, of a value the write changes.
        if let (Some(v), true) = (new.get(name).filter(|v| Some(*v) != was), wants_index(r).is_some()) {
            if let Some(n) = too_long(v) {
                return Err(Error::Rule(format!(
                    "{name} is {n} bytes, and a field with an index holds {INDEXED_BYTES} at most (each item of a list on its own): shorten it, or take the field's index off (its rule, \"index\": false)"
                )));
            }
        }
        if schema.is_none() && !required {
            continue;
        }
        match new.get(name) {
            None => {
                if required && (old.is_none() || was.is_some()) {
                    return Err(Error::Rule(format!("{name} is required: give it a value")));
                }
            }
            Some(v) if Some(v) == was => {}
            Some(v) => {
                if let Some(s) = schema {
                    let kept = fit(s, v).map_err(|m| Error::Rule(format!("{name} {m}")))?;
                    new.insert(name.clone(), kept);
                }
            }
        }
    }
    Ok(())
}

/// The names of `new`'s fields that `fields` has not seen, added (up to
/// [`MAX_SEEN`] in all): was any? Each has an index, like any field,
/// until the table has [`crate::indexes::MAX_INDEXES`]: one seen after
/// that is noted with `"index": false`.
pub fn note(fields: &mut Map<String, Value>, new: &Map<String, Value>) -> bool {
    let mut changed = false;
    let mut indexed = fields.values().filter(|r| wants_index(r).is_some()).count();
    for k in new.keys() {
        if fields.len() >= MAX_SEEN {
            break;
        }
        if !fields.contains_key(k) {
            if indexed < crate::indexes::MAX_INDEXES {
                fields.insert(k.clone(), json!({}));
                indexed += 1;
            } else {
                fields.insert(k.clone(), json!({"index": false}));
            }
            changed = true;
        }
    }
    changed
}

/// The bytes of `v`, if they are more than an index's entry holds
/// ([`INDEXED_BYTES`]): a text's own, the longest item's of a list.
pub fn too_long(v: &Value) -> Option<usize> {
    let n = match v {
        Value::Array(a) => a.iter().map(entry_bytes).max().unwrap_or(0),
        v => entry_bytes(v),
    };
    (n > INDEXED_BYTES).then_some(n)
}

/// The bytes of a value as an index's entry holds it (a list's item, or
/// a value that is no list): a text's own, a list's within a list as
/// JSON, none of an object (`docs::index_keys`: an entry says only that
/// it is one).
pub fn entry_bytes(v: &Value) -> usize {
    match v {
        Value::String(s) => s.len(),
        Value::Array(_) => serde_json::to_vec(v).map(|b| b.len()).unwrap_or(usize::MAX),
        _ => 0,
    }
}

/// Does the rule of field `name` in `fields` ask for a `date-time`?
pub fn is_date_time(fields: &Map<String, Value>, name: &str) -> bool {
    fields.get(name).and_then(|r| r.get("schema")).and_then(|s| s.get("format")).and_then(Value::as_str) == Some("date-time")
}

/// A filter's value on a `date-time` field, as such a field keeps it
/// (text that is no date and time is left: it matches nothing kept).
pub fn utc(v: &Value) -> Value {
    match v {
        Value::String(x) => parse_date_time(x).and_then(iso_ms).map(Value::String).unwrap_or_else(|| v.clone()),
        Value::Array(a) => Value::Array(a.iter().map(utc).collect()),
        _ => v.clone(),
    }
}

/// The index a field has by its rule `r` (its entry in the catalog): a
/// unique one (true), a plain one (false), as every field has unless
/// its rule says `"index": false`, or none.
pub fn wants_index(r: &Value) -> Option<bool> {
    if is_primary(r) {
        // (The records themselves are in its order.)
        None
    } else if wants_unique(r) {
        Some(true)
    } else {
        (r.get("index") != Some(&Value::Bool(false))).then_some(false)
    }
}

/// Is rule `r` (a field's entry in the catalog) the primary field's?
pub fn is_primary(r: &Value) -> bool {
    r.get("primary") == Some(&Value::Bool(true))
}

/// The table's primary field, if `fields` (its catalog's) name one.
pub fn primary(fields: &Map<String, Value>) -> Option<&str> {
    fields.iter().find(|(_, r)| is_primary(r)).map(|(k, _)| k.as_str())
}

/// May `id` be a primary field's value: 1 to [`KEY_BYTES`] bytes, with
/// no control character, and not beginning with `_` (`_fields` and the
/// like are not records, over REST).
pub fn check_key(id: &str) -> Result<(), String> {
    if id.is_empty() || id.len() > KEY_BYTES {
        Err(format!("is {} bytes: 1 to {KEY_BYTES}", id.len()))
    } else if id.starts_with('_') {
        Err("begins with _".into())
    } else if id.chars().any(char::is_control) {
        Err("has a control character".into())
    } else {
        Ok(())
    }
}

/// The id of a record being made with the fields `f`, in a table whose
/// primary field is `p`: the field's value, as its rule keeps it (`f`'s
/// is made so).
pub fn key(fields: &Map<String, Value>, p: &str, f: &mut Map<String, Value>) -> Result<String, Error> {
    let Some(v) = f.get(p) else {
        return Err(Error::Rule(format!("{p} is the table's primary field: a record is made with a value for it")));
    };
    let v = match fields.get(p).and_then(|r| r.get("schema")) {
        Some(s) => fit(s, v).map_err(|m| Error::Rule(format!("{p} {m}")))?,
        None => v.clone(),
    };
    let Value::String(id) = &v else {
        return Err(Error::Rule(format!("{p} is the table's primary field, and its value is text: not {}", shown(&v))));
    };
    check_key(id).map_err(|m| Error::Rule(format!("{p} is the table's primary field, and {} {m}", shown(&v))))?;
    let id = id.clone();
    f.insert(p.into(), v);
    Ok(id)
}

/// The link rule `r` (a field's entry in the catalog) has: (the table
/// linked to, what a delete of a linked record does: `refuse`, `clear`
/// or `cascade`).
pub fn link(r: &Value) -> Option<(&str, &str)> {
    let l = r.get("link")?;
    Some((l.get("table")?.as_str()?, l.get("onDelete").and_then(Value::as_str).unwrap_or("refuse")))
}

/// A rule's `link` as given, checked, and as the catalog keeps it:
/// `{"table", "onDelete"}`.
pub fn check_link(l: &Value) -> Result<Value, Error> {
    only_keys(l, "a link", &["table", "onDelete"])?;
    let table = l.get("table").and_then(Value::as_str).ok_or_else(|| bad("a link names the table it links to: {\"table\": \"Customers\"}"))?;
    crate::tables::check_table(table)?;
    let on = match l.get("onDelete") {
        None | Some(Value::Null) => "refuse",
        Some(Value::String(o)) if ON_DELETE.contains(&o.as_str()) => o.as_str(),
        Some(o) => return Err(bad(format!("a link's onDelete is one of {}, not {o}", ON_DELETE.join(", ")))),
    };
    Ok(json!({"table": table, "onDelete": on}))
}

/// The lookup rule `r` (a field's entry in the catalog) has: (the link
/// field of its own table it goes through, the field of the linked
/// record it keeps).
pub fn lookup(r: &Value) -> Option<(&str, &str)> {
    let l = r.get("lookup")?;
    Some((l.get("link")?.as_str()?, l.get("field")?.as_str()?))
}

/// The formula rule `r` (a field's entry in the catalog) has: its text
/// (`formulas`).
pub fn formula(r: &Value) -> Option<&str> {
    r.get("formula")?.as_str()
}

/// The record's detail the rule `r` (a field's entry in the catalog)
/// has the store write: one of `details::KINDS`.
pub fn auto(r: &Value) -> Option<&str> {
    r.get("auto")?.as_str()
}

/// A rule's `lookup` as given, checked, and as the catalog keeps it:
/// `{"link", "field"}`.
pub fn check_lookup(l: &Value) -> Result<Value, Error> {
    only_keys(l, "a lookup", &["link", "field"])?;
    let name = |k: &str| -> Result<&str, Error> {
        let n = l.get(k).and_then(Value::as_str).ok_or_else(|| bad("a lookup names a link field of its table and a field of the linked record: {\"link\": \"Customer\", \"field\": \"Name\"}"))?;
        crate::tables::check_field(n)?;
        Ok(n)
    };
    Ok(json!({"link": name("link")?, "field": name("field")?}))
}

/// Does rule `r` (a field's entry in the catalog) ask for unique values?
pub fn wants_unique(r: &Value) -> bool {
    r.get("unique") == Some(&Value::Bool(true))
}

fn num(b: &[u8]) -> Option<i64> {
    if b.is_empty() || !b.iter().all(u8::is_ascii_digit) {
        return None;
    }
    b.iter().try_fold(0i64, |n, d| n.checked_mul(10)?.checked_add((d - b'0') as i64))
}

/// Days from 1970-01-01 to a date of the Gregorian calendar (Howard
/// Hinnant's days_from_civil).
pub(crate) fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// `YYYY-MM-DD`, a day there is (years 1 to 9999): the days from 1970.
pub fn parse_date(s: &str) -> Option<i64> {
    let b = s.as_bytes();
    if b.len() != 10 || b[4] != b'-' || b[7] != b'-' {
        return None;
    }
    let (y, m, d) = (num(&b[..4])?, num(&b[5..7])?, num(&b[8..])?);
    let leap = y % 4 == 0 && (y % 100 != 0 || y % 400 == 0);
    let days = match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => return None,
    };
    if y < 1 || d < 1 || d > days {
        return None;
    }
    Some(days_from_civil(y, m, d))
}

/// A date and time of RFC 3339 (`2026-12-25T14:30:00.5+01:00`; `T`, `t`
/// or a space between; seconds and their fraction may be left out; `Z`,
/// an offset, or none, which is taken as UTC): ms from 1970 in UTC.
pub fn parse_date_time(s: &str) -> Option<i64> {
    let b = s.as_bytes();
    if b.len() < 16 || !s.is_ascii() || !matches!(b[10], b'T' | b't' | b' ') || b[13] != b':' {
        return None;
    }
    let days = parse_date(&s[..10])?;
    let (h, mi) = (num(&b[11..13])?, num(&b[14..16])?);
    let mut p = 16;
    let (mut sec, mut ms) = (0, 0);
    if b.get(p) == Some(&b':') {
        sec = num(b.get(p + 1..p + 3)?)?;
        p += 3;
        if b.get(p) == Some(&b'.') {
            let n = b[p + 1..].iter().take_while(|c| c.is_ascii_digit()).count();
            if n == 0 {
                return None;
            }
            let frac = &b[p + 1..p + 1 + n];
            ms = (0..3).fold(0i64, |v, i| v * 10 + frac.get(i).map_or(0, |d| (d - b'0') as i64));
            p += 1 + n;
        }
    }
    let off = match &b[p..] {
        [] | [b'Z'] | [b'z'] => 0,
        [sign @ (b'+' | b'-'), rest @ ..] => {
            let (oh, om) = match rest.len() {
                5 if rest[2] == b':' => (num(&rest[..2])?, num(&rest[3..])?),
                4 => (num(&rest[..2])?, num(&rest[2..])?),
                _ => return None,
            };
            if oh > 23 || om > 59 {
                return None;
            }
            (oh * 60 + om) * if *sign == b'-' { -1 } else { 1 }
        }
        _ => return None,
    };
    if h > 23 || mi > 59 || sec > 59 {
        return None;
    }
    Some(days * 86_400_000 + h * 3_600_000 + mi * 60_000 + sec * 1000 + ms - off * 60_000)
}

/// The days from 1970 as (year, month from 1, day from 1): Howard
/// Hinnant's civil_from_days.
pub(crate) fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + if m <= 2 { 1 } else { 0 }, m, d)
}

/// ms from 1970 as `YYYY-MM-DDTHH:MM:SS.mmmZ`, for years 1 to 9999.
pub fn iso_ms(ms: i64) -> Option<String> {
    let (days, rem) = (ms.div_euclid(86_400_000), ms.rem_euclid(86_400_000));
    let (y, m, d) = civil_from_days(days);
    if !(1..=9999).contains(&y) {
        return None;
    }
    Some(format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}.{:03}Z", rem / 3_600_000, rem / 60_000 % 60, rem / 1000 % 60, rem % 1000))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_and_times() {
        assert_eq!(parse_date("1970-01-01"), Some(0));
        assert_eq!(parse_date("2000-02-29"), Some(11_016));
        for no in ["2026-02-29", "1900-02-29", "2026-13-01", "2026-00-10", "2026-04-31", "0000-01-01", "2026-1-01", "2026/01/01", "20260101", "2026-01-01 "] {
            assert_eq!(parse_date(no), None, "{no}");
        }
        let t = |s: &str| parse_date_time(s).and_then(iso_ms);
        assert_eq!(t("1970-01-01T00:00:00Z").as_deref(), Some("1970-01-01T00:00:00.000Z"));
        assert_eq!(t("2026-12-25T14:30:00+01:00").as_deref(), Some("2026-12-25T13:30:00.000Z"));
        assert_eq!(t("2026-12-25t14:30:00.5z").as_deref(), Some("2026-12-25T14:30:00.500Z"));
        assert_eq!(t("2026-12-25 14:30").as_deref(), Some("2026-12-25T14:30:00.000Z"));
        assert_eq!(t("2026-12-25T14:30:00.123456-0530").as_deref(), Some("2026-12-25T20:00:00.123Z"));
        assert_eq!(t("2027-01-01T00:30:00+01:00").as_deref(), Some("2026-12-31T23:30:00.000Z"));
        assert_eq!(t("1969-12-31T23:59:59.999Z").as_deref(), Some("1969-12-31T23:59:59.999Z"));
        assert_eq!(t("1904-02-29T12:00:00-08:00").as_deref(), Some("1904-02-29T20:00:00.000Z"));
        assert_eq!(t("9999-12-31T23:59:59Z").as_deref(), Some("9999-12-31T23:59:59.000Z"));
        for no in [
            "2026-12-25", "2026-12-25T14", "2026-12-25T14:30:00+1", "2026-12-25T24:00:00Z", "2026-12-25T14:60:00Z", "2026-12-25T14:30:60Z", "2026-12-25T14:30:00.Z",
            "2026-12-25T14:30:00 UTC", "2026-12-25T14:30:00+25:00", "2026-02-30T00:00:00Z", "9999-12-31T23:59:59-01:00", "0001-01-01T00:00:00+01:00", "2026-12-25T14:30:00Ω",
            "tomorrow at noon..",
        ] {
            assert_eq!(t(no), None, "{no}");
        }
        // Text order is time order.
        let mut ts: Vec<i64> = (0..400).map(|i| (i * 7_919_333_777i64) % 4_000_000_000_000 - 2_000_000_000_000).collect();
        ts.sort();
        let texts: Vec<String> = ts.iter().map(|t| iso_ms(*t).unwrap()).collect();
        assert!(texts.windows(2).all(|w| w[0] <= w[1]));
        for (t, s) in ts.iter().zip(&texts) {
            assert_eq!(parse_date_time(s), Some(*t));
            if *t >= 0 {
                assert_eq!(*s, crate::tables::iso_time(*t as u64));
            }
        }
    }

    #[test]
    fn schemas() {
        for ok in [
            json!({}),
            json!({"type": "string"}),
            json!({"type": "string", "format": "date-time", "title": "When", "description": "its time"}),
            json!({"enum": ["a", 1, null]}),
            json!({"type": "integer", "minimum": 0, "maximum": 5}),
            json!({"type": "string", "minLength": 1, "maxLength": 40}),
            json!({"type": "array", "items": {"type": "string", "enum": ["red", "blue"]}}),
        ] {
            check_schema(&ok).unwrap_or_else(|e| panic!("{ok}: {e:?}"));
        }
        for (no, says) in [
            (json!("string"), "a field's schema is an object"),
            (json!({"type": "date"}), "a schema's type is one of"),
            (json!({"type": ["string", "null"]}), "a schema's type is one of"),
            (json!({"format": "date"}), "format goes with \"type\": \"string\""),
            (json!({"type": "string", "format": "time"}), "a schema's format is one of"),
            (json!({"type": "string", "minimum": 1}), "minimum goes with \"type\": \"number\" or \"integer\""),
            (json!({"type": "number", "minimum": 5, "maximum": 1}), "minimum is more than maximum"),
            (json!({"type": "number", "maxLength": 1}), "maxLength goes with"),
            (json!({"type": "string", "minLength": -1}), "minLength is a whole number"),
            (json!({"enum": []}), "enum is a list"),
            (json!({"type": "string", "pattern": "^a"}), "pattern is not part of a field's schema"),
            (json!({"type": "object", "properties": {}}), "properties is not part of a field's schema"),
            (json!({"type": "string", "items": {}}), "items goes with \"type\": \"array\""),
            (json!({"type": "array", "items": {"type": "array", "items": {"type": "array", "items": {"type": "array", "items": {}}}}}), "deep"),
            (json!({"title": 3}), "title is text"),
        ] {
            let e = check_schema(&no).unwrap_err();
            assert!(matches!(&e, Error::Invalid(m) if m.contains(says)), "{no}: {e:?}");
        }
    }

    #[test]
    fn values() {
        let ok = |s: Value, v: Value| fit(&s, &v).unwrap_or_else(|e| panic!("{s} {v}: {e}"));
        let no = |s: Value, v: Value, says: &str| {
            let e = fit(&s, &v).unwrap_err();
            assert!(e.contains(says), "{s} {v}: {e}");
        };
        assert_eq!(ok(json!({"type": "string"}), json!("x")), json!("x"));
        no(json!({"type": "string"}), json!(3), "is 3 (a number), not text");
        assert_eq!(ok(json!({"type": "integer"}), json!(3.0)), json!(3.0));
        no(json!({"type": "integer"}), json!(3.5), "not a whole number");
        no(json!({"type": "number"}), json!("3"), "is \"3\" (text), not a number");
        no(json!({"type": "boolean"}), json!(1), "not true or false");
        no(json!({"type": "array"}), json!({}), "not a list");
        no(json!({"type": "object"}), json!([]), "not an object");
        assert_eq!(ok(json!({"type": "string", "format": "date"}), json!("2026-12-25")), json!("2026-12-25"));
        no(json!({"type": "string", "format": "date"}), json!("25/12/2026"), "not a date (as 2026-12-25)");
        assert_eq!(ok(json!({"type": "string", "format": "date-time"}), json!("2026-12-25T09:00:00-05:00")), json!("2026-12-25T14:00:00.000Z"));
        no(json!({"type": "string", "format": "date-time"}), json!("noon"), "not a date and time");
        ok(json!({"type": "string", "format": "email"}), json!("ada@example.com"));
        for e in ["ada", "ada@", "@example.com", "ada@example", "a b@example.com", "a@b@example.com", "ada@.com"] {
            no(json!({"type": "string", "format": "email"}), json!(e), "not an email address");
        }
        ok(json!({"type": "string", "format": "uri"}), json!("https://example.com/a?b=1"));
        ok(json!({"type": "string", "format": "uri"}), json!("mailto:ada@example.com"));
        for u in ["example.com", "//example.com", "https:", "1http://x", "https://a b"] {
            no(json!({"type": "string", "format": "uri"}), json!(u), "not a link");
        }
        no(json!({"type": "number", "minimum": 0}), json!(-1), "less than 0");
        no(json!({"type": "number", "maximum": 5}), json!(5.5), "more than 5");
        ok(json!({"type": "number", "minimum": 0, "maximum": 5}), json!(5));
        no(json!({"type": "string", "minLength": 2}), json!("é"), "shorter than 2");
        ok(json!({"type": "string", "maxLength": 2}), json!("éé"));
        no(json!({"type": "string", "maxLength": 2}), json!("ééé"), "longer than 2");
        ok(json!({"enum": ["open", "done", 3]}), json!(3));
        no(json!({"enum": ["open", "done"]}), json!("Done"), "is \"Done\", not one of \"open\", \"done\"");
        let tags = json!({"type": "array", "items": {"type": "string", "enum": ["red", "blue"]}});
        ok(tags.clone(), json!(["red", "blue", "red"]));
        no(tags, json!(["red", "green"]), "has an item (number 2) that is \"green\", not one of");
        let times = json!({"type": "array", "items": {"type": "string", "format": "date-time"}});
        assert_eq!(ok(times, json!(["2026-01-01T01:00:00+01:00"])), json!(["2026-01-01T00:00:00.000Z"]));
        no(json!({"type": "string", "maxLength": 3}), json!("x".repeat(200)), "200 characters");
    }

    #[test]
    fn rules_on_a_write() {
        let fields: Map<String, Value> = serde_json::from_value(json!({
            "Name": {"required": true, "schema": {"type": "string"}},
            "Due": {"schema": {"type": "string", "format": "date-time"}},
            "Seen": {},
        }))
        .unwrap();
        let m = |v: Value| -> Map<String, Value> { serde_json::from_value(v).unwrap() };
        // Made: required, and every field given held to its rule.
        let mut new = m(json!({"Name": "a", "Due": "2026-01-01T01:00:00+01:00", "Other": 1}));
        apply(&fields, None, &mut new).unwrap();
        assert_eq!(Value::Object(new.clone()), json!({"Name": "a", "Due": "2026-01-01T00:00:00.000Z", "Other": 1}));
        assert!(matches!(apply(&fields, None, &mut m(json!({"Due": "2026-01-01T00:00:00Z"}))), Err(Error::Rule(m)) if m == "Name is required: give it a value"));
        assert!(matches!(apply(&fields, None, &mut m(json!({"Name": 3}))), Err(Error::Rule(m)) if m.starts_with("Name is 3")));
        // Changed: a field left as it was is not looked at, though it
        // would not pass now; one emptied that is required is refused.
        let old = m(json!({"Name": 7, "Due": "last week"}));
        apply(&fields, Some(&old), &mut m(json!({"Name": 7, "Due": "last week", "Other": 2}))).unwrap();
        assert!(matches!(apply(&fields, Some(&old), &mut m(json!({"Name": 7, "Due": "next week"}))), Err(Error::Rule(_))));
        assert!(matches!(apply(&fields, Some(&old), &mut m(json!({"Due": "last week"}))), Err(Error::Rule(_))));
        // A record that never had the required field may still be changed.
        apply(&fields, Some(&m(json!({"Other": 1}))), &mut m(json!({"Other": 2}))).unwrap();
        // Names seen.
        let mut f = fields.clone();
        assert!(note(&mut f, &m(json!({"Name": 1, "New": 2}))) && f.contains_key("New") && !note(&mut f, &m(json!({"New": 3}))));
        assert!(is_date_time(&fields, "Due") && !is_date_time(&fields, "Name") && !is_date_time(&fields, "Nope"));
        assert_eq!(utc(&json!(["2026-01-01T01:00:00+01:00", 3, "x"])), json!(["2026-01-01T00:00:00.000Z", 3, "x"]));
    }
}
