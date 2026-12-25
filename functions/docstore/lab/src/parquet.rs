//! Tables of records written as Apache Parquet files, for DuckDB and the
//! like to read (`DOCSTORE.md`, "Parquet"). Only what that takes: one row
//! group a file, one data page a column, every column optional and flat,
//! the footer in Thrift's compact protocol. A column's values are a
//! dictionary and indices into it where that is smaller (a status, a
//! name, a tag: what repeats), PLAIN where not; its pages are LZ4
//! (LZ4_RAW, `lz4`) where that is smaller. No reader: `tests/parquet.rs`
//! and CI read the files back with pyarrow and DuckDB.
//!
//! A record `{"_id", "c", "f": {...}}` is a row: `_id`, `_createdTime` (a
//! timestamp, UTC, ms), then a column for each field any record of the
//! file has, by name. A column's type is what its values have in common:
//!
//! | every value is | the column |
//! |---|---|
//! | true or false | BOOLEAN |
//! | a whole number that fits 64 bits | INT64 |
//! | a number | DOUBLE |
//! | text | BYTE_ARRAY, a string |
//! | anything else (a list, an object, a mix) | BYTE_ARRAY, JSON: each value's JSON text |
//!
//! A record without the field has null there.
//!
//! A field with a rule (`fields`) is what its rule says, in every file,
//! so that a reader has dates as dates and need not cast:
//!
//! | the rule's schema | the column |
//! |---|---|
//! | `"format": "date-time"` | INT64, a timestamp, UTC, ms |
//! | `"format": "date"` | INT32, a date |
//! | `"type": "number"` | DOUBLE, whole numbers too |
//! | `"type": "array"` with `"items": {"type": "string"}` | a list of strings |
//!
//! (an empty text of a date is null). A file in which some value does not
//! fit its rule (one written before the rule was set) has that column as
//! its values are, as above: nothing is left out of a file.

use alloc::collections::BTreeMap;

use serde_json::Value;

use crate::prelude::*;

/// A column's values, a row each (`None`: null).
#[derive(Debug, Clone, PartialEq)]
pub enum Col {
    Bool(Vec<Option<bool>>),
    Int(Vec<Option<i64>>),
    Double(Vec<Option<f64>>),
    Text(Vec<Option<String>>),
    /// JSON text.
    Json(Vec<Option<String>>),
    /// Ms since 1970, UTC.
    Time(Vec<Option<i64>>),
    /// Days since 1970.
    Date(Vec<Option<i32>>),
    /// Lists of text.
    TextList(Vec<Option<Vec<String>>>),
}

impl Col {
    /// Its type as a word, for the manifest.
    pub fn kind(&self) -> &'static str {
        match self {
            Col::Bool(_) => "boolean",
            Col::Int(_) => "int64",
            Col::Double(_) => "double",
            Col::Text(_) => "string",
            Col::Json(_) => "json",
            Col::Time(_) => "timestamp",
            Col::Date(_) => "date",
            Col::TextList(_) => "list",
        }
    }
}

/// The column of these values (a row each; `None` or null: no value).
pub fn infer(vals: &[Option<&Value>]) -> Col {
    let some = || vals.iter().map(|v| v.filter(|v| !v.is_null()));
    let int = |v: &Value| v.as_i64().filter(|_| v.is_i64() || v.is_u64());
    if some().flatten().all(Value::is_boolean) {
        Col::Bool(some().map(|v| v.and_then(Value::as_bool)).collect())
    } else if some().flatten().all(|v| int(v).is_some()) {
        Col::Int(some().map(|v| v.and_then(int)).collect())
    } else if some().flatten().all(Value::is_number) {
        Col::Double(some().map(|v| v.and_then(Value::as_f64)).collect())
    } else if some().flatten().all(Value::is_string) {
        Col::Text(some().map(|v| v.and_then(Value::as_str).map(String::from)).collect())
    } else {
        Col::Json(some().map(|v| v.map(Value::to_string)).collect())
    }
}

/// The column of these values by the schema of their field's rule, if
/// it says one and every value fits it.
pub fn hinted(vals: &[Option<&Value>], schema: &Value) -> Option<Col> {
    fn all<'a, T>(vals: impl Iterator<Item = Option<&'a Value>>, f: impl Fn(&Value) -> Option<Option<T>>) -> Option<Vec<Option<T>>> {
        vals.map(|v| match v {
            None => Some(None),
            Some(v) => f(v),
        })
        .collect()
    }
    let some = || vals.iter().map(|v| v.filter(|v| !v.is_null()));
    let word = |k: &str| schema.get(k).and_then(Value::as_str);
    // (An empty text where a date goes: no date.)
    let dated = |v: &Value, f: &dyn Fn(&str) -> Option<i64>| match v.as_str() {
        Some("") => Some(None),
        s => s.and_then(f).map(Some),
    };
    match (word("type"), word("format")) {
        (_, Some("date-time")) => all(some(), |v| dated(v, &crate::fields::parse_date_time)).map(Col::Time),
        (_, Some("date")) => all(some(), |v| dated(v, &crate::fields::parse_date).map(|d| d.map(|d| d as i32))).map(Col::Date),
        (Some("number"), _) => all(some(), |v| v.as_f64().filter(|_| v.is_number()).map(Some)).map(Col::Double),
        (Some("array"), _) if schema.get("items").and_then(|i| i.get("type")).and_then(Value::as_str) == Some("string") => {
            all(some(), |v| v.as_array()?.iter().map(|x| x.as_str().map(String::from)).collect::<Option<Vec<String>>>().map(Some)).map(Col::TextList)
        }
        _ => None,
    }
}

/// The columns of record documents (`{"_id", "c", "f"}`; a document of
/// another shape: its members but `_id` as fields), by name: `_id`,
/// `_createdTime`, then the fields in order. A field named as one of
/// those two gets `_` after its name until it is no other's.
pub fn columns(docs: &[Value]) -> Vec<(String, Col)> {
    columns_with(docs, None)
}

/// ... with the rules of the table's fields (a catalog's `fields`: each
/// name with `{"schema", ...}`), which say the column of a field that
/// has one ([`hinted`]).
pub fn columns_with(docs: &[Value], rules: Option<&serde_json::Map<String, Value>>) -> Vec<(String, Col)> {
    fn fields(d: &Value) -> Option<&serde_json::Map<String, Value>> {
        match (d.get("f"), d.get("c")) {
            (Some(Value::Object(f)), Some(c)) if c.is_u64() => Some(f),
            _ => None,
        }
    }
    fn field<'a>(d: &'a Value, name: &str) -> Option<&'a Value> {
        match fields(d) {
            Some(f) => f.get(name),
            None => d.get(name).filter(|_| name != "_id"),
        }
    }
    let mut names: alloc::collections::BTreeSet<String> = alloc::collections::BTreeSet::new();
    for d in docs {
        match fields(d) {
            Some(f) => names.extend(f.iter().filter(|(_, v)| !v.is_null()).map(|(k, _)| k.clone())),
            None => names.extend(d.as_object().into_iter().flatten().filter(|(k, v)| *k != "_id" && !v.is_null()).map(|(k, _)| k.clone())),
        }
    }
    let ids: Vec<Option<String>> = docs
        .iter()
        .map(|d| match d.get("_id") {
            Some(Value::String(s)) => Some(s.clone()),
            Some(v) if !v.is_null() => Some(v.to_string()),
            _ => None,
        })
        .collect();
    let times: Vec<Option<i64>> = docs.iter().map(|d| fields(d).and(d.get("c")).and_then(Value::as_i64)).collect();
    let mut out = vec![("_id".to_string(), Col::Text(ids)), ("_createdTime".to_string(), Col::Time(times))];
    for n in &names {
        let vals: Vec<Option<&Value>> = docs.iter().map(|d| field(d, n)).collect();
        let mut name = n.clone();
        while name == "_id" || name == "_createdTime" || (name != *n && names.contains(&name)) {
            name.push('_');
        }
        let schema = rules.and_then(|r| r.get(n)).and_then(|r| r.get("schema"));
        out.push((name, schema.and_then(|s| hinted(&vals, s)).unwrap_or_else(|| infer(&vals))));
    }
    out
}

// ------------------------------------------------- Thrift, compact

const T_TRUE: u8 = 1;
const T_FALSE: u8 = 2;
const T_I32: u8 = 5;
const T_I64: u8 = 6;
const T_BINARY: u8 = 8;
const T_LIST: u8 = 9;
const T_STRUCT: u8 = 12;

struct Thrift {
    out: Vec<u8>,
    /// The last field written of each struct that is open.
    last: Vec<i16>,
}

impl Thrift {
    fn new() -> Thrift {
        Thrift { out: Vec::new(), last: vec![0] }
    }
    fn varint(&mut self, mut v: u64) {
        while v >= 0x80 {
            self.out.push((v as u8) | 0x80);
            v >>= 7;
        }
        self.out.push(v as u8);
    }
    fn zigzag(&mut self, v: i64) {
        self.varint(((v << 1) ^ (v >> 63)) as u64);
    }
    fn field(&mut self, id: i16, ty: u8) {
        let last = self.last.last().copied().unwrap_or(0);
        let d = id - last;
        if (1..=15).contains(&d) {
            self.out.push(((d as u8) << 4) | ty);
        } else {
            self.out.push(ty);
            self.zigzag(id as i64);
        }
        if let Some(l) = self.last.last_mut() {
            *l = id;
        }
    }
    fn i32(&mut self, id: i16, v: i32) {
        self.field(id, T_I32);
        self.zigzag(v as i64);
    }
    fn i64(&mut self, id: i16, v: i64) {
        self.field(id, T_I64);
        self.zigzag(v);
    }
    fn bool(&mut self, id: i16, v: bool) {
        self.field(id, if v { T_TRUE } else { T_FALSE });
    }
    fn string(&mut self, id: i16, s: &str) {
        self.field(id, T_BINARY);
        self.varint(s.len() as u64);
        self.out.extend_from_slice(s.as_bytes());
    }
    /// A list of `n` elements of type `ty` follows.
    fn list(&mut self, id: i16, ty: u8, n: usize) {
        self.field(id, T_LIST);
        if n < 15 {
            self.out.push(((n as u8) << 4) | ty);
        } else {
            self.out.push(0xF0 | ty);
            self.varint(n as u64);
        }
    }
    /// A struct as field `id` begins.
    fn begin(&mut self, id: i16) {
        self.field(id, T_STRUCT);
        self.last.push(0);
    }
    /// A struct as a list's element begins.
    fn elem(&mut self) {
        self.last.push(0);
    }
    fn end(&mut self) {
        self.out.push(0);
        self.last.pop();
    }
}

// ------------------------------------------------------------ Parquet

const BOOLEAN: i32 = 0;
const INT32: i32 = 1;
const INT64: i32 = 2;
const DOUBLE: i32 = 5;
const BYTE_ARRAY: i32 = 6;
const REQUIRED: i32 = 0;
const OPTIONAL: i32 = 1;
const REPEATED: i32 = 2;
const PLAIN: i32 = 0;
const RLE: i32 = 3;
const UTF8: i32 = 0;
const LIST: i32 = 3;
const DATE: i32 = 6;
const TIMESTAMP_MILLIS: i32 = 9;
const JSON: i32 = 19;

const RLE_DICTIONARY: i32 = 8;
const UNCOMPRESSED: i32 = 0;
const LZ4_RAW: i32 = 7;
const DATA_PAGE: i32 = 0;
const DICTIONARY_PAGE: i32 = 2;

/// Levels (of definition: 1 a value, 0 null; a list's are below) as
/// runs: the RLE of the RLE/bit-packed hybrid, each level a byte (levels
/// here are 0 to 2: one or two bits wide), after its length.
fn levels(of: impl Iterator<Item = u8>) -> Vec<u8> {
    let mut runs = Thrift::new();
    let mut cur: Option<(u8, u64)> = None;
    for d in of {
        match &mut cur {
            Some((v, n)) if *v == d => *n += 1,
            _ => {
                if let Some((v, n)) = cur.take() {
                    runs.varint(n << 1);
                    runs.out.push(v);
                }
                cur = Some((d, 1));
            }
        }
    }
    if let Some((v, n)) = cur {
        runs.varint(n << 1);
        runs.out.push(v);
    }
    let mut out = (runs.out.len() as u32).to_le_bytes().to_vec();
    out.extend_from_slice(&runs.out);
    out
}

/// A column's levels: a list's of repetition, then its definition levels.
fn levels_part(c: &Col) -> Vec<u8> {
    fn defined<T>(v: &[Option<T>]) -> Vec<u8> {
        levels(v.iter().map(|x| x.is_some() as u8))
    }
    match c {
        Col::TextList(v) => {
            // A level for each item, and one for a row with none.
            // Repetition: 0 begins a row, 1 goes on with it. Definition:
            // 0 no list, 1 a list of nothing, 2 an item.
            let items = |row: &Option<Vec<String>>| row.as_ref().map_or(0, Vec::len).max(1);
            let mut out = levels(v.iter().flat_map(|row| (0..items(row)).map(|i| (i > 0) as u8)));
            out.extend(levels(v.iter().flat_map(|row| {
                let d = match row {
                    None => 0,
                    Some(l) if l.is_empty() => 1,
                    Some(_) => 2,
                };
                (0..items(row)).map(move |_| d)
            })));
            out
        }
        Col::Bool(v) => defined(v),
        Col::Int(v) | Col::Time(v) => defined(v),
        Col::Double(v) => defined(v),
        Col::Date(v) => defined(v),
        Col::Text(v) | Col::Json(v) => defined(v),
    }
}

/// A column's values there are (not its nulls), PLAIN, one after another;
/// `ends`: where each ends.
struct Plain {
    out: Vec<u8>,
    ends: Vec<usize>,
}

/// The values of a column other than of booleans, PLAIN (booleans: `bits`).
fn plain(c: &Col) -> Option<Plain> {
    fn of<'a, T: 'a>(v: impl Iterator<Item = &'a T>, mut put: impl FnMut(&mut Vec<u8>, &T)) -> Plain {
        let mut p = Plain { out: Vec::new(), ends: Vec::new() };
        for x in v {
            put(&mut p.out, x);
            p.ends.push(p.out.len());
        }
        p
    }
    let text = |o: &mut Vec<u8>, x: &String| {
        o.extend_from_slice(&(x.len() as u32).to_le_bytes());
        o.extend_from_slice(x.as_bytes());
    };
    Some(match c {
        Col::Bool(_) => return None,
        Col::Int(v) | Col::Time(v) => of(v.iter().flatten(), |o, x| o.extend_from_slice(&x.to_le_bytes())),
        Col::Double(v) => of(v.iter().flatten(), |o, x| o.extend_from_slice(&x.to_le_bytes())),
        Col::Date(v) => of(v.iter().flatten(), |o, x| o.extend_from_slice(&x.to_le_bytes())),
        Col::Text(v) | Col::Json(v) => of(v.iter().flatten(), text),
        Col::TextList(v) => of(v.iter().flatten().flatten(), text),
    })
}

/// Booleans, PLAIN: bits, the first value lowest.
fn bits(v: &[Option<bool>]) -> Vec<u8> {
    let bits: Vec<bool> = v.iter().flatten().copied().collect();
    bits.chunks(8).map(|ch| ch.iter().enumerate().fold(0u8, |b, (i, x)| b | ((*x as u8) << i))).collect()
}

/// The values as a dictionary (each value once, PLAIN, in the order first
/// seen; how many) and indices into it (their bit width, then the
/// RLE/bit-packed hybrid), if that is smaller than the values PLAIN. A
/// column of mostly different values (a time, an id) is not tried far.
fn dictionary(p: &Plain) -> Option<(Vec<u8>, usize, Vec<u8>)> {
    let mut at: BTreeMap<&[u8], u32> = BTreeMap::new();
    let mut dict = Vec::new();
    let mut idx = Vec::with_capacity(p.ends.len());
    let mut start = 0;
    for (k, &end) in p.ends.iter().enumerate() {
        let v = &p.out[start..end];
        start = end;
        let n = at.len() as u32;
        let i = *at.entry(v).or_insert_with(|| {
            dict.extend_from_slice(v);
            n
        });
        idx.push(i);
        if k >= 255 && at.len() * 4 > (k + 1) * 3 {
            return None;
        }
    }
    if at.is_empty() {
        return None;
    }
    let width = (usize::BITS - (at.len() - 1).leading_zeros()).max(1) as u8;
    let mut ix = vec![width];
    hybrid(&idx, width, &mut ix);
    (dict.len() + ix.len() < p.out.len()).then_some((dict, at.len(), ix))
}

/// Values of `width` bits as the RLE/bit-packed hybrid: a run of 8 or more
/// of one value as a repeat, the rest bit-packed in groups of 8 (the last
/// padded with zeros).
fn hybrid(v: &[u32], width: u8, out: &mut Vec<u8>) {
    let mut lit: Vec<u32> = Vec::new();
    let flush = |lit: &mut Vec<u32>, out: &mut Vec<u8>| {
        if lit.is_empty() {
            return;
        }
        while lit.len() % 8 != 0 {
            lit.push(0);
        }
        let mut t = Thrift::new();
        t.varint(((lit.len() / 8) as u64) << 1 | 1);
        out.extend_from_slice(&t.out);
        let (mut acc, mut n) = (0u64, 0u32);
        for &x in lit.iter() {
            acc |= (x as u64) << n;
            n += width as u32;
            while n >= 8 {
                out.push(acc as u8);
                acc >>= 8;
                n -= 8;
            }
        }
        lit.clear();
    };
    let mut i = 0;
    while i < v.len() {
        let mut r = 1;
        while i + r < v.len() && v[i + r] == v[i] {
            r += 1;
        }
        // Literals end on a group of 8: those the run fills it with first.
        let fill = ((8 - lit.len() % 8) % 8).min(r);
        if r - fill >= 8 {
            lit.extend(core::iter::repeat(v[i]).take(fill));
            flush(&mut lit, out);
            let mut t = Thrift::new();
            t.varint(((r - fill) as u64) << 1);
            out.extend_from_slice(&t.out);
            out.extend_from_slice(&v[i].to_le_bytes()[..(width as usize).div_ceil(8)]);
        } else {
            lit.extend(core::iter::repeat(v[i]).take(r));
        }
        i += r;
    }
    flush(&mut lit, out);
}

fn physical(c: &Col) -> i32 {
    match c {
        Col::Bool(_) => BOOLEAN,
        Col::Date(_) => INT32,
        Col::Int(_) | Col::Time(_) => INT64,
        Col::Double(_) => DOUBLE,
        Col::Text(_) | Col::Json(_) | Col::TextList(_) => BYTE_ARRAY,
    }
}

fn rows_of(c: &Col) -> usize {
    match c {
        Col::Bool(v) => v.len(),
        Col::Int(v) | Col::Time(v) => v.len(),
        Col::Double(v) => v.len(),
        Col::Date(v) => v.len(),
        Col::Text(v) | Col::Json(v) => v.len(),
        Col::TextList(v) => v.len(),
    }
}

/// The levels a column's page has: a row each, but a list's, which has
/// one for each item and one for a row with none.
fn levels_of(c: &Col) -> usize {
    match c {
        Col::TextList(v) => v.iter().map(|row| row.as_ref().map_or(0, Vec::len).max(1)).sum(),
        c => rows_of(c),
    }
}

/// A column chunk as written: where it, its dictionary and its data page
/// begin, its size before and after compression, its codec.
struct Chunk {
    at: u64,
    dict_at: Option<u64>,
    data_at: u64,
    raw: u64,
    stored: u64,
    codec: i32,
}

/// A column's chunk: its dictionary page, if a dictionary is smaller, and
/// its data page; each LZ4, if that makes the column smaller.
fn chunk(out: &mut Vec<u8>, c: &Col) -> Option<Chunk> {
    let levels = levels_part(c);
    let (dict, data) = match plain(c) {
        None => (None, [levels, bits(match c {
            Col::Bool(v) => v,
            _ => return None,
        })]
        .concat()),
        Some(p) => match dictionary(&p) {
            Some((d, n, ix)) => (Some((d, n)), [levels, ix].concat()),
            None => (None, [levels, p.out].concat()),
        },
    };
    let pages: Vec<(i32, &[u8], usize)> = dict.iter().map(|(d, n)| (DICTIONARY_PAGE, &d[..], *n)).chain([(DATA_PAGE, &data[..], levels_of(c))]).collect();
    let packed: Vec<Vec<u8>> = pages.iter().map(|(_, b, _)| crate::lz4::compress(b)).collect();
    let lz4 = packed.iter().map(Vec::len).sum::<usize>() < pages.iter().map(|(_, b, _)| b.len()).sum::<usize>();
    let at = out.len() as u64;
    let (mut dict_at, mut data_at, mut raw) = (None, at, 0u64);
    for ((kind, body, n), z) in pages.iter().zip(&packed) {
        let stored: &[u8] = if lz4 { z } else { body };
        let mut h = Thrift::new();
        h.i32(1, *kind);
        h.i32(2, i32::try_from(body.len()).ok()?);
        h.i32(3, i32::try_from(stored.len()).ok()?);
        let n = i32::try_from(*n).ok()?;
        if *kind == DICTIONARY_PAGE {
            dict_at = Some(out.len() as u64);
            h.begin(7);
            h.i32(1, n);
            h.i32(2, PLAIN);
            h.end();
        } else {
            data_at = out.len() as u64;
            h.begin(5);
            h.i32(1, n);
            h.i32(2, if dict.is_some() { RLE_DICTIONARY } else { PLAIN });
            h.i32(3, RLE);
            h.i32(4, RLE);
            h.end();
        }
        h.out.push(0);
        raw += (h.out.len() + body.len()) as u64;
        out.extend_from_slice(&h.out);
        out.extend_from_slice(stored);
    }
    Some(Chunk { at, dict_at, data_at, raw, stored: out.len() as u64 - at, codec: if lz4 { LZ4_RAW } else { UNCOMPRESSED } })
}

/// A Parquet file of these columns, each of `rows` values. `None`: a
/// column of another length, or one too large for a page (2 GiB).
pub fn file(cols: &[(String, Col)], rows: usize) -> Option<Vec<u8>> {
    if cols.iter().any(|(_, c)| rows_of(c) != rows) {
        return None;
    }
    let mut out = b"PAR1".to_vec();
    let mut chunks: Vec<Chunk> = Vec::new();
    for (_, c) in cols {
        chunks.push(chunk(&mut out, c)?);
    }
    let total: u64 = chunks.iter().map(|k| k.raw).sum();
    let mut f = Thrift::new();
    f.i32(1, 1);
    // (A list is three of the schema's elements: itself, its items, an item.)
    f.list(2, T_STRUCT, 1 + cols.iter().map(|(_, c)| if matches!(c, Col::TextList(_)) { 3 } else { 1 }).sum::<usize>());
    f.elem();
    f.string(4, "schema");
    f.i32(5, cols.len() as i32);
    f.end();
    for (name, c) in cols {
        if matches!(c, Col::TextList(_)) {
            // optional group NAME (LIST) { repeated group list { required binary element (STRING) } }
            f.elem();
            f.i32(3, OPTIONAL);
            f.string(4, name);
            f.i32(5, 1);
            f.i32(6, LIST);
            f.begin(10);
            f.begin(3); // LIST
            f.end();
            f.end();
            f.end();
            f.elem();
            f.i32(3, REPEATED);
            f.string(4, "list");
            f.i32(5, 1);
            f.end();
            f.elem();
            f.i32(1, BYTE_ARRAY);
            f.i32(3, REQUIRED);
            f.string(4, "element");
            f.i32(6, UTF8);
            f.begin(10);
            f.begin(1); // STRING
            f.end();
            f.end();
            f.end();
            continue;
        }
        f.elem();
        f.i32(1, physical(c));
        f.i32(3, OPTIONAL);
        f.string(4, name);
        match c {
            Col::Text(_) => {
                f.i32(6, UTF8);
                f.begin(10);
                f.begin(1); // STRING
                f.end();
                f.end();
            }
            Col::Json(_) => {
                f.i32(6, JSON);
                f.begin(10);
                f.begin(12); // JSON
                f.end();
                f.end();
            }
            Col::Time(_) => {
                f.i32(6, TIMESTAMP_MILLIS);
                f.begin(10);
                f.begin(8); // TIMESTAMP
                f.bool(1, true); // adjusted to UTC
                f.begin(2);
                f.begin(1); // MILLIS
                f.end();
                f.end();
                f.end();
                f.end();
            }
            Col::Date(_) => {
                f.i32(6, DATE);
                f.begin(10);
                f.begin(6); // DATE
                f.end();
                f.end();
            }
            _ => {}
        }
        f.end();
    }
    f.i64(3, rows as i64);
    f.list(4, T_STRUCT, 1);
    f.elem();
    f.list(1, T_STRUCT, cols.len());
    for ((name, c), k) in cols.iter().zip(&chunks) {
        f.elem();
        f.i64(2, k.at as i64);
        f.begin(3);
        f.i32(1, physical(c));
        let enc: &[i32] = if k.dict_at.is_some() { &[PLAIN, RLE, RLE_DICTIONARY] } else { &[PLAIN, RLE] };
        f.list(2, T_I32, enc.len());
        for e in enc {
            f.zigzag(*e as i64);
        }
        let path: &[&str] = if matches!(c, Col::TextList(_)) { &[name, "list", "element"] } else { &[name] };
        f.list(3, T_BINARY, path.len());
        for p in path {
            f.varint(p.len() as u64);
            f.out.extend_from_slice(p.as_bytes());
        }
        f.i32(4, k.codec);
        f.i64(5, levels_of(c) as i64);
        f.i64(6, k.raw as i64);
        f.i64(7, k.stored as i64);
        f.i64(9, k.data_at as i64);
        if let Some(d) = k.dict_at {
            f.i64(11, d as i64);
        }
        f.end();
        f.end();
    }
    f.i64(2, total as i64);
    f.i64(3, rows as i64);
    f.end();
    f.string(6, "lemmas docstore");
    f.out.push(0);
    out.extend_from_slice(&f.out);
    out.extend_from_slice(&(f.out.len() as u32).to_le_bytes());
    out.extend_from_slice(b"PAR1");
    Some(out)
}
