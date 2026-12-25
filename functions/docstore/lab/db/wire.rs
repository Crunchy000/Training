//! What a run and the db task say to each other over a `db_open` link,
//! after the core's tag line: one request, one answer, each in the shape
//! of HTTP/1.1 (as an object call's), so a runtime's own code for its
//! outgoing requests reads the answer. The link ends with the answer.
//!
//! ```text
//! request  GET /v0/_/Tasks?pageSize=10 HTTP/1.1\r\n\r\n           (`rest`: tables of records, singletons)
//!          POST /v0/shop/Tasks HTTP/1.1\r\ncontent-length: N\r\n\r\n{"fields": {...}}
//! answer   HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ntransfer-encoding: chunked\r\n\r\n
//!          {"id": "rec...", "createdTime": "...", "fields": {...}}
//!          (400) {"error": "...", "kind": "refused", "code": "LEMMAS_INVALID", "hint": "..."}
//!          (404) {"error": "...", "kind": "refused", "code": "LEMMAS_NOT_FOUND", "hint": "..."}
//!          (503) {"error": "...", "kind": "retry", "code": "LEMMAS_RETRY", "hint": "..."}
//!          (504) {"error": "...", "kind": "unknown", "code": "LEMMAS_UNKNOWN", "hint": "..."}
//! ```
//!
//! `code` is stable, for a program to match on (`db::fail`); `statement`
//! the call of a batch it failed on, from 1, if it was one; `hint`, if
//! there is one, what to do about it. `kind` says what a failed call left
//! behind: `refused` (its own error; nothing of it kept), `retry`
//! (certainly not applied; try again), `unknown` (it may or may not have
//! been applied: the store did not answer in time).
//!
//! The database is one the function's registry line gives it, by the name
//! there (or the function's own name, for its own), `_` for its first.

use alloc::collections::BTreeMap;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use serde_json::Value as J;

use crate::fail::{hint, Fail};

/// The most calls in one batch (`/v0/BASE/batch`).
pub const MAX_CALLS: usize = 100;

#[derive(Clone, Debug, PartialEq)]
pub enum Answer {
    /// The call's JSON, as it is.
    Json(J),
    /// An attachment (`docstore::attachments::read_call`: `type`, and
    /// `file` in base64): to a run, its bytes as they are, of its type;
    /// in a signed call's answer, the JSON.
    File(J),
    Fail(Fail),
    Retry(String),
    Unknown(String),
}

/// The most bytes of a request's head.
pub const MAX_HEAD: usize = 4096;

/// An answer as the run reads it: its status, then the JSON in one chunk
/// (a runtime reads every service's answer as the egress task gives an
/// origin's: chunked).
pub fn http_answer(a: &Answer) -> Vec<u8> {
    if let Answer::File(j) = a {
        if let (Some(typ), Some(body)) = (j["type"].as_str(), j["file"].as_str().and_then(docstore::attachments::base64_decode)) {
            // (The type is printable ASCII: `attachments::check_type`.)
            let typ: String = typ.chars().filter(|c| (' '..='~').contains(c)).collect();
            // A part of a table as Parquet: where the next begins, and its
            // rows (an offset is printable ASCII: `tables_parquet::Opts`).
            let mut more = String::new();
            if let Some(o) = j["offset"].as_str().filter(|o| o.bytes().all(|c| (b'!'..=b'~').contains(&c))) {
                more.push_str(&alloc::format!("lemmas-offset: {o}\r\n"));
            }
            if let Some(n) = j["rows"].as_u64() {
                more.push_str(&alloc::format!("lemmas-rows: {n}\r\n"));
            }
            // And the fields the table's records have had: their JSON,
            // its bytes past printable ASCII (and %) as %XX, for
            // decodeURIComponent.
            if let Some(f) = j.get("fields").filter(|f| f.is_array()) {
                more.push_str("lemmas-fields: ");
                for b in serde_json::to_vec(f).unwrap_or_default() {
                    if (b' '..=b'~').contains(&b) && b != b'%' {
                        more.push(b as char);
                    } else {
                        more.push_str(&alloc::format!("%{b:02X}"));
                    }
                }
                more.push_str("\r\n");
            }
            let mut v = alloc::format!("HTTP/1.1 200 OK\r\ncontent-type: {typ}\r\n{more}transfer-encoding: chunked\r\n\r\n{:x}\r\n", body.len()).into_bytes();
            if body.is_empty() {
                v.truncate(v.len() - 3);
            } else {
                v.extend_from_slice(&body);
                v.extend_from_slice(b"\r\n");
            }
            v.extend_from_slice(b"0\r\n\r\n");
            return v;
        }
    }
    let body = encode_answer(a);
    let mut v = alloc::format!("HTTP/1.1 {}\r\ncontent-type: application/json\r\ntransfer-encoding: chunked\r\n\r\n{:x}\r\n", status(a), body.len()).into_bytes();
    v.extend_from_slice(&body);
    v.extend_from_slice(b"\r\n0\r\n\r\n");
    v
}

/// An answer's HTTP status.
pub fn status(a: &Answer) -> &'static str {
    match a {
        Answer::Json(_) | Answer::File(_) => "200 OK",
        Answer::Fail(f) if f.code == "LEMMAS_NOT_FOUND" => "404 Not Found",
        Answer::Fail(f) if f.code == "LEMMAS_NO_DATABASE" || f.code == "LEMMAS_FORBIDDEN" => "403 Forbidden",
        Answer::Fail(f) if f.code == "LEMMAS_QUOTA" || f.code == "LEMMAS_RULE" => "422 Unprocessable Entity",
        Answer::Fail(f) if f.code == "LEMMAS_REPLAY" || f.code == "LEMMAS_CONDITION" => "409 Conflict",
        Answer::Fail(_) => "400 Bad Request",
        Answer::Retry(_) => "503 Service Unavailable",
        Answer::Unknown(_) => "504 Gateway Timeout",
    }
}

pub fn encode_answer(a: &Answer) -> Vec<u8> {
    let mut m = BTreeMap::new();
    match a {
        Answer::Json(j) | Answer::File(j) => return serde_json::to_vec(j).unwrap_or_default(),
        Answer::Fail(f) => {
            m.insert("error", J::String(f.msg.clone()));
            m.insert("kind", J::String("refused".into()));
            m.insert("code", J::String(f.code.into()));
            if let Some(n) = f.stmt {
                m.insert("statement", J::Number(n.into()));
            }
            if let Some(h) = f.hint() {
                m.insert("hint", J::String(h.into()));
            }
        }
        Answer::Retry(e) | Answer::Unknown(e) => {
            let (kind, code) = if matches!(a, Answer::Retry(_)) { ("retry", "LEMMAS_RETRY") } else { ("unknown", "LEMMAS_UNKNOWN") };
            m.insert("error", J::String(e.clone()));
            m.insert("kind", J::String(kind.into()));
            m.insert("code", J::String(code.into()));
            if let Some(h) = hint(code, e) {
                m.insert("hint", J::String(h.into()));
            }
        }
    }
    serde_json::to_vec(&m).unwrap_or_default()
}

// ------------------------------------------------------------ the tag --

/// The core's tag: `LAB-DB/1 TENANT NAME KEY,...\n`, the keys of the
/// databases the function's line gives it, its first first.
#[derive(Debug, PartialEq)]
pub struct Tag {
    pub tenant: String,
    pub name: String,
    pub keys: Vec<String>,
    /// The tag's length, its newline included.
    pub len: usize,
}

pub fn tag(b: &[u8]) -> Option<Result<Tag, ()>> {
    let end = match b.iter().position(|&c| c == b'\n') {
        Some(i) => i,
        None if b.len() > 1024 => return Some(Err(())),
        None => return None,
    };
    let line = core::str::from_utf8(&b[..end]).ok();
    let mut w = line.map(|l| l.split(' '));
    let r = (|| {
        let w = w.as_mut()?;
        if w.next()? != "LAB-DB/1" {
            return None;
        }
        let tenant = w.next()?.to_string();
        let name = w.next()?.to_string();
        let keys: Vec<String> = w.next()?.split(',').map(String::from).collect();
        if tenant.is_empty() || name.is_empty() || keys.iter().any(|k| k.is_empty()) {
            return None;
        }
        w.next().is_none().then_some(Tag { tenant, name, keys, len: end + 1 })
    })();
    Some(r.ok_or(()))
}

/// The key of the database a call is for: the one its request names (its
/// base: a name in the function's `db=`, or the function's own name for
/// its own database), which must be one the tag gives it; its first if it
/// names none.
pub fn pick(t: &Tag, want: Option<&str>) -> Result<String, Fail> {
    let Some(want) = want else { return Ok(t.keys[0].clone()) };
    let named = alloc::format!("{}.{want}", t.tenant);
    if let Some(k) = t.keys.iter().find(|k| **k == named || (**k == t.name && want == t.name)) {
        return Ok(k.clone());
    }
    let names: Vec<&str> = t.keys.iter().map(|k| k.split_once('.').map_or(k.as_str(), |(_, n)| n)).collect();
    Err(Fail::new("LEMMAS_NO_DATABASE", alloc::format!("this function has no database {want} (its line gives it {})", names.join(", "))))
}
