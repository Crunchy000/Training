//! Tables of records over REST, in the shape of Airtable's Web API
//! (`core/DOCSTORE.md`, "The API"; matt, 2026-12-20: it replaces the SQL
//! databases). A function's runtime sends these on its db link; the db task
//! runs them on the native store (`docstore::tables`), in the space of the
//! tenant's database.
//!
//! ```text
//! GET    /v0/BASE/TABLE?pageSize=&offset=&maxRecords=&fields[]=&sort[0][field]=&sort[0][direction]=&filter=JSON
//! POST   /v0/BASE/TABLE/listRecords          {"pageSize", "offset", "maxRecords", "fields", "sort", "filter"}
//! GET    /v0/BASE/TABLE/RECORD
//! POST   /v0/BASE/TABLE                      {"records": [{"fields"}]} or {"fields"} (one: the record)
//! PATCH  /v0/BASE/TABLE                      {"records": [{"id", "fields"}]}, or with
//!                                            "performUpsert": {"fieldsToMergeOn": [...]} and no ids
//! PUT    /v0/BASE/TABLE                      as PATCH, the fields given all a record keeps
//! PATCH  /v0/BASE/TABLE/RECORD               {"fields"}; PUT as well
//! DELETE /v0/BASE/TABLE?records[]=ID&...     {"records": [{"id", "deleted": true}]}
//! DELETE /v0/BASE/TABLE/RECORD               {"id", "deleted": true}
//! POST   /v0/BASE/batch                      {"calls": [docstore::tables::call, ...]}: one transaction,
//!                                            {"results": [...]}
//! ```
//!
//! Singletons (`docstore::objects`; like Cloudflare's Durable Objects): one
//! state per kind and name, its calls run one at a time, in order, on the
//! store.
//!
//! ```text
//! POST   /singleton/BASE/KIND/NAME                 {"op": "add" | "next" | "take" | "acquire" | "release" | "merge"
//!                                             | "apply" | "setAlarm" | "get", ..., "answer": "durable" | "memory"}
//! GET    /singleton/BASE/KIND/NAME                 {"op": "get"}
//! ```
//!
//! `BASE` is the database: `_` for the function's own (its line's first),
//! else a name its line gives it (`db=NAME`). Errors are the db task's
//! (`{"error", "kind", "code", "hint"}`): 404 for a missing record.

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;
use serde_json::{json, Map, Value as J};

use crate::fail::Fail;

/// A request's head: its method, its target, where its body starts and
/// how long the body is. `None`: not all of the head yet.
pub fn head(b: &[u8]) -> Option<Result<(String, String, usize, usize), String>> {
    let Some(end) = b.windows(4).position(|w| w == b"\r\n\r\n") else {
        return if b.len() > crate::wire::MAX_HEAD { Some(Err("the request's head is too long".into())) } else { None };
    };
    if end > crate::wire::MAX_HEAD {
        return Some(Err("the request's head is too long".into()));
    }
    let Ok(h) = core::str::from_utf8(&b[..end]) else { return Some(Err("the request's head is not text".into())) };
    let mut lines = h.split("\r\n");
    let first = lines.next().unwrap_or("");
    let mut parts = first.split(' ');
    let (Some(method), Some(target), Some("HTTP/1.1"), None) = (parts.next(), parts.next(), parts.next(), parts.next()) else {
        return Some(Err("a request is METHOD TARGET HTTP/1.1".into()));
    };
    let mut len = None;
    for l in lines {
        let Some((k, v)) = l.split_once(':') else { return Some(Err("a field without a colon".into())) };
        if k.eq_ignore_ascii_case("content-length") {
            match v.trim().parse::<usize>() {
                Ok(n) if len.is_none() => len = Some(n),
                _ => return Some(Err("a bad content-length".into())),
            }
        } else if k.eq_ignore_ascii_case("transfer-encoding") {
            return Some(Err("give a content-length, not a transfer-encoding".into()));
        }
    }
    let len = match (len, method) {
        (Some(n), _) => n,
        (None, "GET" | "DELETE") => 0,
        (None, _) => return Some(Err("no content-length".into())),
    };
    Some(Ok((method.to_string(), target.to_string(), end + 4, len)))
}

/// `%XX` and `+` decoded.
fn unescape(s: &str) -> Result<String, Fail> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'+' => out.push(b' '),
            b'%' => {
                let hx = b.get(i + 1..i + 3).and_then(|h| core::str::from_utf8(h).ok()).and_then(|h| u8::from_str_radix(h, 16).ok());
                out.push(hx.ok_or_else(|| bad("a bad %-escape in the target"))?);
                i += 2;
            }
            c => out.push(c),
        }
        i += 1;
    }
    String::from_utf8(out).map_err(|_| bad("the target is not UTF-8"))
}

fn bad(m: impl Into<String>) -> Fail {
    Fail::new("LEMMAS_BAD_REQUEST", m.into())
}

/// What answers a call: as the store does, or its one record.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Shape {
    /// The call's answer as it is.
    Whole,
    /// `records[0]` of it.
    One,
    /// The answers of a batch, as `{"results": [...]}`.
    Batch,
}

/// A REST request as the database it names (`None`: the function's own)
/// and the store's calls, run as one transaction.
#[derive(Debug, Clone, PartialEq)]
pub struct Call {
    pub base: Option<String>,
    pub calls: Vec<J>,
    pub shape: Shape,
}

/// Whether a target is this API's.
pub fn is_rest(target: &str) -> bool {
    target.starts_with("/v0/") || is_singleton(target)
}

/// The database a target names: its base (`None`: `_`, the function's
/// own).
pub fn base(target: &str) -> Result<Option<String>, Fail> {
    let path = target.split_once('?').map_or(target, |(p, _)| p);
    let rest = path.strip_prefix("/v0/").or_else(|| path.strip_prefix("/singleton/")).ok_or_else(|| bad("a target is /v0/BASE/... or /singleton/BASE/..."))?;
    match unescape(rest.split('/').next().unwrap_or(""))?.as_str() {
        "" => Err(bad("a target names its database: /v0/BASE/... (BASE _ for the function's own)")),
        "_" => Ok(None),
        b => Ok(Some(b.to_string())),
    }
}

/// Whether a target is a singleton's.
pub fn is_singleton(target: &str) -> bool {
    target.starts_with("/singleton/")
}

/// A call on a singleton: its database (`None`: the function's
/// own), kind and name, the call (`docstore::objects::kinds::from_json`),
/// and whether it is answered once stored (else once run).
#[derive(Debug, Clone, PartialEq)]
pub struct SingletonCall {
    pub base: Option<String>,
    pub kind: String,
    pub name: String,
    pub call: J,
    pub durable: bool,
}

pub fn parse_singleton(method: &str, target: &str, body: &[u8]) -> Result<SingletonCall, Fail> {
    let path = target.split_once('?').map(|(p, _)| p).unwrap_or(target);
    let segs: Vec<String> = path.trim_start_matches("/singleton/").split('/').map(unescape).collect::<Result<_, _>>()?;
    let [b, kind, name] = segs.as_slice() else {
        return Err(bad("a singleton's target is /singleton/BASE/KIND/NAME (BASE _ for the function's own database)"));
    };
    if b.is_empty() || kind.is_empty() || name.is_empty() {
        return Err(bad("a singleton's target is /singleton/BASE/KIND/NAME"));
    }
    let mut call = match method {
        "GET" => json!({"op": "get"}),
        "POST" if body.is_empty() => return Err(bad("a call on a singleton is {\"op\", ...}")),
        "POST" => serde_json::from_slice(body).map_err(|e| bad(format!("the body is not JSON: {e}")))?,
        _ => return Err(bad(format!("{method} is not a call on a singleton (POST, or GET for its state)"))),
    };
    let durable = match call.as_object_mut().and_then(|o| o.remove("answer")) {
        None => true,
        Some(J::String(a)) if a == "durable" => true,
        Some(J::String(a)) if a == "memory" => false,
        Some(_) => return Err(bad("answer is \"durable\" (once stored, the default) or \"memory\" (once run)")),
    };
    Ok(SingletonCall { base: if b == "_" { None } else { Some(b.clone()) }, kind: kind.clone(), name: name.clone(), call, durable })
}

pub fn parse(method: &str, target: &str, body: &[u8]) -> Result<Call, Fail> {
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let segs: Vec<String> = path.trim_start_matches("/v0/").split('/').map(unescape).collect::<Result<_, _>>()?;
    let q = query_pairs(query)?;
    let body_json = || -> Result<J, Fail> {
        if body.is_empty() {
            return Ok(json!({}));
        }
        serde_json::from_slice(body).map_err(|e| bad(format!("the body is not JSON: {e}")))
    };
    let base = match segs.first().map(|s| s.as_str()) {
        Some("_") => None,
        Some(b) if !b.is_empty() => Some(b.to_string()),
        _ => return Err(bad("a target is /v0/BASE/TABLE (BASE _ for the function's own database)")),
    };
    let table = || -> Result<String, Fail> {
        match segs.get(1) {
            Some(t) if !t.is_empty() => Ok(t.clone()),
            _ => Err(bad("a target is /v0/BASE/TABLE")),
        }
    };
    let one = |calls: Vec<J>, shape| Ok(Call { base: base.clone(), calls, shape });
    match (method, segs.len(), segs.get(2).map(|s| s.as_str())) {
        ("POST", 2, _) if segs[1] == "batch" => {
            let b = body_json()?;
            let calls = b.get("calls").and_then(|c| c.as_array()).ok_or_else(|| bad("a batch is {\"calls\": [...]}"))?;
            if calls.is_empty() || calls.len() > crate::wire::MAX_CALLS {
                return Err(Fail::new("LEMMAS_TOO_BIG", format!("a batch holds 1 to {} calls", crate::wire::MAX_CALLS)));
            }
            one(calls.clone(), Shape::Batch)
        }
        ("GET", 2, _) => one(vec![json!({"table": table()?, "select": select_from_query(&q)?})], Shape::Whole),
        ("POST", 3, Some("listRecords")) => one(vec![json!({"table": table()?, "select": body_json()?})], Shape::Whole),
        ("GET", 3, Some(id)) => one(vec![json!({"table": table()?, "find": id})], Shape::Whole),
        ("POST", 2, _) => {
            let b = body_json()?;
            match (b.get("records"), b.get("fields")) {
                (Some(r), None) => one(vec![json!({"table": table()?, "create": r})], Shape::Whole),
                (None, Some(f)) => one(vec![json!({"table": table()?, "create": [{"fields": f}]})], Shape::One),
                _ => Err(bad("a create is {\"records\": [{\"fields\": {...}}]} or {\"fields\": {...}}")),
            }
        }
        ("PATCH" | "PUT", 2, _) => {
            let b = body_json()?;
            let recs = b.get("records").ok_or_else(|| bad("an update is {\"records\": [{\"id\", \"fields\"}]}"))?;
            let replace = method == "PUT";
            match b.get("performUpsert") {
                Some(u) => {
                    let on = u.get("fieldsToMergeOn").ok_or_else(|| bad("performUpsert gives fieldsToMergeOn"))?;
                    one(vec![json!({"table": table()?, "upsert": recs, "mergeOn": on, "replace": replace})], Shape::Whole)
                }
                None => one(vec![json!({"table": table()?, "update": recs, "replace": replace})], Shape::Whole),
            }
        }
        ("PATCH" | "PUT", 3, Some(id)) => {
            let b = body_json()?;
            if b.get("fields").is_none() && b.get("increment").is_none() {
                return Err(bad("an update is {\"fields\": {...}}, {\"increment\": {...}} or both"));
            }
            let mut r = json!({"id": id, "fields": b.get("fields").cloned().unwrap_or(json!({}))});
            for k in ["increment", "when"] {
                if let Some(v) = b.get(k) {
                    r[k] = v.clone();
                }
            }
            one(vec![json!({"table": table()?, "update": [r], "replace": method == "PUT"})], Shape::One)
        }
        ("DELETE", 2, _) => {
            let ids: Vec<J> = q.iter().filter(|(k, _)| k == "records[]" || k == "records").map(|(_, v)| J::String(v.clone())).collect();
            one(vec![json!({"table": table()?, "delete": ids})], Shape::Whole)
        }
        ("DELETE", 3, Some(id)) => one(vec![json!({"table": table()?, "delete": [id]})], Shape::One),
        _ => Err(Fail::new("LEMMAS_BAD_REQUEST", format!("{method} {path} is not a call this API takes (/v0/BASE/TABLE[/RECORD])"))),
    }
}

fn query_pairs(q: &str) -> Result<Vec<(String, String)>, Fail> {
    q.split('&').filter(|p| !p.is_empty()).map(|p| {
        let (k, v) = p.split_once('=').unwrap_or((p, ""));
        Ok((unescape(k)?, unescape(v)?))
    }).collect()
}

/// A list's query parameters as a select: `pageSize`, `offset`,
/// `maxRecords`, `fields[]`, `sort[N][field]`, `sort[N][direction]`, and
/// `filter` (the filter's JSON).
fn select_from_query(q: &[(String, String)]) -> Result<J, Fail> {
    let mut s = Map::new();
    let mut fields = Vec::new();
    let mut sorts: alloc::collections::BTreeMap<usize, Map<String, J>> = alloc::collections::BTreeMap::new();
    for (k, v) in q {
        let num = || v.parse::<u64>().map(|n| json!(n)).map_err(|_| bad(format!("{k} is a number")));
        match k.as_str() {
            "pageSize" | "maxRecords" => {
                s.insert(k.clone(), num()?);
            }
            "offset" => {
                s.insert("offset".into(), J::String(v.clone()));
            }
            "fields[]" | "fields" => fields.push(J::String(v.clone())),
            "filter" => {
                s.insert("filter".into(), serde_json::from_str(v).map_err(|e| bad(format!("filter is a filter's JSON: {e}")))?);
            }
            k if k.starts_with("sort[") => {
                let rest = &k[5..];
                let (n, what) = rest.split_once("][").ok_or_else(|| bad("sort is sort[N][field] and sort[N][direction]"))?;
                let n: usize = n.parse().map_err(|_| bad("sort[N]: N is a number"))?;
                let what = what.trim_end_matches(']');
                if what != "field" && what != "direction" {
                    return Err(bad("sort is sort[N][field] and sort[N][direction]"));
                }
                sorts.entry(n).or_default().insert(what.into(), J::String(v.clone()));
            }
            _ => return Err(bad(format!("{k} is not a parameter of a list (pageSize, offset, maxRecords, fields[], sort[N][field], sort[N][direction], filter)"))),
        }
    }
    if !fields.is_empty() {
        s.insert("fields".into(), J::Array(fields));
    }
    if !sorts.is_empty() {
        s.insert("sort".into(), J::Array(sorts.into_values().map(J::Object).collect()));
    }
    Ok(J::Object(s))
}

/// The answer's JSON, from the calls' answers.
pub fn shape(shape: Shape, mut outs: Vec<J>) -> J {
    match shape {
        Shape::Batch => json!({"results": outs}),
        Shape::Whole => outs.pop().unwrap_or(J::Null),
        Shape::One => outs.pop().and_then(|mut o| o.get_mut("records").and_then(|r| r.as_array_mut()).and_then(|r| if r.is_empty() { None } else { Some(r.remove(0)) })).unwrap_or(J::Null),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(m: &str, t: &str, b: &str) -> Call {
        parse(m, t, b.as_bytes()).unwrap()
    }

    #[test]
    fn singletons() {
        let c = parse_singleton("POST", "/singleton/_/counter/hits", br#"{"op": "add", "n": 2, "answer": "memory"}"#).unwrap();
        assert_eq!(c, SingletonCall { base: None, kind: "counter".into(), name: "hits".into(), call: json!({"op": "add", "n": 2}), durable: false });
        let g = parse_singleton("GET", "/singleton/shop/room/a%20b", b"").unwrap();
        assert_eq!((g.base.as_deref(), g.name.as_str(), g.call, g.durable), (Some("shop"), "a b", json!({"op": "get"}), true));
        for (m, t, b) in [("POST", "/singleton/_/counter", "{}"), ("PUT", "/singleton/_/c/n", "{}"), ("POST", "/singleton/_/c/n", ""), ("POST", "/singleton/_/c/n", r#"{"op": "add", "answer": 1}"#)] {
            assert!(parse_singleton(m, t, b.as_bytes()).is_err(), "{m} {t} {b}");
        }
        assert_eq!(base("/singleton/shop/c/n").unwrap().as_deref(), Some("shop"));
        assert_eq!(base("/v0/_/T?x=1").unwrap(), None);
        assert_eq!(base("/v0/a%20b/T").unwrap().as_deref(), Some("a b"));
        assert!(base("/v0//T").is_err() && base("/x/_/T").is_err());
        assert!(is_rest("/singleton/_/c/n") && is_singleton("/singleton/_/c/n") && !is_singleton("/v0/_/T"));
    }

    #[test]
    fn heads() {
        let h = b"GET /v0/_/Tasks?pageSize=2 HTTP/1.1\r\nhost: db\r\n\r\n";
        assert_eq!(head(h), Some(Ok(("GET".into(), "/v0/_/Tasks?pageSize=2".into(), h.len(), 0))));
        assert!(matches!(head(b"POST /v0/_/T HTTP/1.1\r\n\r\n"), Some(Err(_))));
        assert_eq!(head(b"POST / HTTP/1.1\r\ncontent-length: 2\r\n\r\n{}"), Some(Ok(("POST".into(), "/".into(), 38, 2))));
        assert_eq!(head(b"GET /v0"), None);
    }

    #[test]
    fn routes() {
        let c = p("GET", "/v0/_/My%20Tasks?pageSize=5&fields%5B%5D=Name&fields[]=Points&sort[0][field]=Points&sort[0][direction]=desc&filter=%7B%22Done%22%3Atrue%7D&offset=itr5/", "");
        assert_eq!(c.base, None);
        assert_eq!(
            c.calls[0],
            json!({"table": "My Tasks", "select": {"pageSize": 5, "fields": ["Name", "Points"], "sort": [{"field": "Points", "direction": "desc"}], "filter": {"Done": true}, "offset": "itr5/"}})
        );
        assert_eq!(p("POST", "/v0/shop/T/listRecords", r#"{"pageSize": 3}"#).calls[0], json!({"table": "T", "select": {"pageSize": 3}}));
        assert_eq!(p("POST", "/v0/shop/T/listRecords", "").base.as_deref(), Some("shop"));
        assert_eq!(p("GET", "/v0/_/T/recABC", "").calls[0], json!({"table": "T", "find": "recABC"}));
        let one = p("POST", "/v0/_/T", r#"{"fields": {"A": 1}}"#);
        assert_eq!((one.calls[0].clone(), one.shape), (json!({"table": "T", "create": [{"fields": {"A": 1}}]}), Shape::One));
        assert_eq!(p("POST", "/v0/_/T", r#"{"records": [{"fields": {"A": 1}}]}"#).shape, Shape::Whole);
        assert_eq!(p("PATCH", "/v0/_/T", r#"{"records": [{"id": "r", "fields": {}}]}"#).calls[0]["replace"], false);
        assert_eq!(p("PUT", "/v0/_/T", r#"{"records": [{"id": "r", "fields": {}}]}"#).calls[0]["replace"], true);
        let up = p("PATCH", "/v0/_/T", r#"{"records": [{"fields": {"N": 1}}], "performUpsert": {"fieldsToMergeOn": ["N"]}}"#);
        assert_eq!(up.calls[0]["mergeOn"], json!(["N"]));
        assert_eq!(p("PATCH", "/v0/_/T/recX", r#"{"fields": {"A": null}}"#).calls[0], json!({"table": "T", "update": [{"id": "recX", "fields": {"A": null}}], "replace": false}));
        assert_eq!(p("DELETE", "/v0/_/T?records[]=a&records%5B%5D=b", "").calls[0], json!({"table": "T", "delete": ["a", "b"]}));
        assert_eq!(p("DELETE", "/v0/_/T/a", "").shape, Shape::One);
        let b = p("POST", "/v0/_/batch", r#"{"calls": [{"table": "T", "find": "x"}, {"table": "U", "select": {}}]}"#);
        assert_eq!((b.calls.len(), b.shape), (2, Shape::Batch));
        for (m, t, body) in [("GET", "/v0/", ""), ("GET", "/v0/_", ""), ("POST", "/v0/_/T", "{}"), ("GET", "/v0/_/T?bogus=1", ""), ("GET", "/v0/_/T?filter=nope", ""), ("PATCH", "/v0/_/T", "{}"), ("POST", "/v0/_/batch", r#"{"calls": []}"#), ("HEAD", "/v0/_/T", ""), ("GET", "/v0/_/T/a/b", ""), ("GET", "/v0/_/T?x=%zz", "")] {
            assert!(parse(m, t, body.as_bytes()).is_err(), "{m} {t} {body}");
        }
    }

    #[test]
    fn shapes() {
        let out = json!({"records": [{"id": "r1"}]});
        assert_eq!(shape(Shape::One, vec![out.clone()]), json!({"id": "r1"}));
        assert_eq!(shape(Shape::Whole, vec![out.clone()]), out);
        assert_eq!(shape(Shape::Batch, vec![out.clone(), json!(1)]), json!({"results": [out, 1]}));
    }
}
