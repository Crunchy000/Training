//! Automations over REST (`core/DOCSTORE.md`, "Automations";
//! `docstore::automations`), and what the db task sends a function for
//! each event and makes of its answer.
//!
//! ```text
//! GET    /automations/BASE                 {"automations": [...]}
//! GET    /automations/BASE/NAME            the automation, its latest runs and how many events wait
//! PUT    /automations/BASE/NAME            {"table": "Tasks", "on": "created", "function": "notify"}: made or replaced
//! PATCH  /automations/BASE/NAME            {"enabled": false}: only the parts given change
//! DELETE /automations/BASE/NAME            {"deleted": true}
//! POST   /automations/BASE/NAME/test       {"recordId": ...} (optional): {"event": ID}, sent now
//! GET    /events/BASE/ID                   an event not yet done (a function checks one it was sent)
//! ```
//!
//! An automation calls a function of the database's tenant whose line
//! gives it the database (`db`, its own, or `db=NAME`): checked when it is
//! made and again before each event is sent. The event goes to the
//! function as a request through the gateway, as a visitor's would, with
//! two fields a function can check by reading the event back from its own
//! database (`GET /events/...` on its db link, which only that database's
//! functions reach):
//!
//! ```text
//! POST PATH HTTP/1.1
//! Host: FUNCTION
//! Content-Type: application/json
//! Lemmas-Event: evt...
//! Lemmas-Database: NAME                      (as the function's line names it; its own: its name)
//! {"id", "automation", "trigger", "table", "recordId", "record", "previous", "changed", "time", "attempt", ...}
//! ```
//!
//! A 2xx answer is done; a 408, 429 or 5xx, or no answer, is tried again
//! later; any other is the function's refusal, not tried again.

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use docstore::automations::{Automations, Job, Outcome};
use serde_json::{json, Value as J};

use crate::fail::Fail;
use crate::wire::Answer;

fn bad(m: impl Into<String>) -> Fail {
    Fail::new("LEMMAS_BAD_REQUEST", m.into())
}

/// Whether a target is an automation's or an event's.
pub fn is_auto(target: &str) -> bool {
    target.starts_with("/automations/") || target.starts_with("/events/")
}

#[derive(Debug, Clone, PartialEq)]
pub enum Op {
    List,
    Get(String),
    /// Make or replace (`PUT`), with the body.
    Put(String, J),
    /// Change some parts (`PATCH`).
    Patch(String, J),
    Delete(String),
    /// Fire it now, with a record of its table if one is named.
    Test(String, Option<String>),
    Event(String),
}

impl Op {
    /// The function a call names, to be checked against the registry.
    pub fn function(&self) -> Option<&str> {
        match self {
            Op::Put(_, b) | Op::Patch(_, b) => b.get("function").or_else(|| b.get("action").and_then(|a| a.get("function"))).and_then(J::as_str),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Call {
    pub base: Option<String>,
    pub op: Op,
}

/// `%XX` decoded (names here are letters, digits, `-` and `_`).
fn seg(s: &str) -> Result<String, Fail> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let h = b.get(i + 1..i + 3).and_then(|h| core::str::from_utf8(h).ok()).and_then(|h| u8::from_str_radix(h, 16).ok()).ok_or_else(|| bad("a bad %-escape in the target"))?;
            out.push(h);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).map_err(|_| bad("the target is not UTF-8"))
}

pub fn parse(method: &str, target: &str, body: &[u8]) -> Result<Call, Fail> {
    let path = target.split_once('?').map_or(target, |(p, _)| p);
    let (events, rest) = match (path.strip_prefix("/automations/"), path.strip_prefix("/events/")) {
        (Some(r), _) => (false, r),
        (_, Some(r)) => (true, r),
        _ => return Err(bad("an automation's target is /automations/BASE[/NAME]")),
    };
    let segs: Vec<String> = rest.split('/').map(seg).collect::<Result<_, _>>()?;
    let base = match segs.first().map(String::as_str) {
        Some("_") => None,
        Some(b) if !b.is_empty() => Some(b.to_string()),
        _ => return Err(bad("name the database: /automations/BASE/... (BASE _ for the function's own)")),
    };
    let json = || -> Result<J, Fail> {
        if body.is_empty() {
            return Ok(json!({}));
        }
        serde_json::from_slice(body).map_err(|e| bad(format!("the body is not JSON: {e}")))
    };
    let name = |i: usize| -> Result<String, Fail> {
        match segs.get(i) {
            Some(n) if !n.is_empty() => Ok(n.clone()),
            _ => Err(bad("name the automation: /automations/BASE/NAME")),
        }
    };
    let op = match (events, method, segs.len()) {
        (true, "GET", 2) => Op::Event(name(1)?),
        (true, _, _) => return Err(bad("an event is GET /events/BASE/ID")),
        (false, "GET", 1) => Op::List,
        (false, "GET", 2) => Op::Get(name(1)?),
        (false, "PUT", 2) => Op::Put(name(1)?, json()?),
        (false, "PATCH", 2) => Op::Patch(name(1)?, json()?),
        (false, "DELETE", 2) => Op::Delete(name(1)?),
        (false, "POST", 3) if segs[2] == "test" => {
            let b = json()?;
            let rec = match b.get("recordId") {
                None | Some(J::Null) => None,
                Some(J::String(r)) => Some(r.clone()),
                Some(_) => return Err(bad("recordId is a record's id")),
            };
            Op::Test(name(1)?, rec)
        }
        _ => return Err(bad(format!("{method} {path} is not an automation's call (GET, PUT, PATCH or DELETE /automations/BASE/NAME, POST .../NAME/test)"))),
    };
    Ok(Call { base, op })
}

/// The database base of a target (`None`: `_`).
pub fn base(target: &str) -> Result<Option<String>, Fail> {
    let path = target.split_once('?').map_or(target, |(p, _)| p);
    let rest = path.strip_prefix("/automations/").or_else(|| path.strip_prefix("/events/")).ok_or_else(|| bad("not an automation's target"))?;
    match seg(rest.split('/').next().unwrap_or(""))?.as_str() {
        "" => Err(bad("name the database: /automations/BASE/... (BASE _ for the function's own)")),
        "_" => Ok(None),
        b => Ok(Some(b.to_string())),
    }
}

// ------------------------------------------------- functions and lines

/// What the registry says of function `name`: its tenant and the keys of
/// the databases its line gives it (its own first, if `db`). None: no
/// such line, or it is removed or suspended.
pub fn line_of(text: &str, name: &str) -> Option<(u32, Vec<String>)> {
    for l in text.lines().map(str::trim) {
        if l.is_empty() || l.starts_with('#') {
            continue;
        }
        let mut w = l.split_whitespace();
        if w.next() != Some(name) {
            continue;
        }
        let words: Vec<&str> = w.collect();
        if words.contains(&"removed") || words.contains(&"suspended") {
            return None;
        }
        let t = words.iter().find_map(|x| x.strip_prefix("tenant=")).and_then(|v| v.parse::<u32>().ok())?;
        let mut keys = Vec::new();
        if words.contains(&"db") {
            keys.push(name.to_string());
        }
        for d in words.iter().filter_map(|x| x.strip_prefix("db=")).flat_map(|v| v.split(',')).filter(|d| crate::admin::is_db_name(d)) {
            keys.push(format!("{t}.{d}"));
        }
        return Some((t, keys));
    }
    None
}

/// May an automation of tenant `t`'s database `key` call `function`
/// (registry `text`)? The database's name as the function knows it (for
/// `Lemmas-Database`), or why not.
pub fn may_call(text: &str, t: &str, key: &str, function: &str) -> Result<String, Fail> {
    let refuse = |m: String| Fail::new("LEMMAS_FORBIDDEN", m);
    match line_of(text, function) {
        Some((ft, keys)) if ft.to_string() == t => {
            if !keys.iter().any(|k| k == key) {
                return Err(refuse(format!("function {function} has no line giving it this database: add db={} to its line", key.split_once('.').map_or(key, |(_, n)| n))));
            }
            Ok(key.split_once('.').map_or(key, |(_, n)| n).to_string())
        }
        _ => Err(refuse(format!("no function {function} of this tenant (or it is suspended)"))),
    }
}

// -------------------------------------------------------- the calls

/// Run an automation's call on tenant `t`'s database `space` (the
/// function it names checked already).
pub async fn run<E: docstore::store::Env>(au: &Automations<E>, space: &docstore::keys::Space, op: &Op) -> Answer {
    let r = match op {
        Op::List => au.list(space).await.map(|l| json!({"automations": l})),
        Op::Get(n) => au.get(space, n).await,
        Op::Put(n, b) => au.define(space, n, b).await,
        Op::Patch(n, b) => au.update(space, n, b).await,
        Op::Delete(n) => au.remove(space, n).await.map(|()| json!({"name": n, "deleted": true})),
        Op::Test(n, rec) => au.test(space, n, rec.as_deref()).await.map(|id| json!({"event": id})),
        Op::Event(id) => match au.event(space, id).await {
            Ok(Some(e)) => Ok(e),
            Ok(None) => Err(docstore::Error::NotFound(format!("no event {id} waiting (done, or never one of this database's)"))),
            Err(e) => Err(e),
        },
    };
    match r {
        Ok(j) => Answer::Json(j),
        Err(e) => crate::native::answer(0, e),
    }
}

// ---------------------------------------------------------- delivery

/// The request that takes `job` to its function, `db` the database's name
/// as the function's line gives it.
pub fn request(job: &Job, db: &str) -> Vec<u8> {
    let docstore::automations::Action::Function { name, path } = &job.action;
    let body = serde_json::to_vec(&job.event).unwrap_or_default();
    let mut v = format!(
        "POST {path} HTTP/1.1\r\nHost: {name}\r\nContent-Type: application/json\r\nLemmas-Event: {}\r\nLemmas-Database: {db}\r\nLemmas-Automation: {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        job.id,
        job.automation,
        body.len()
    )
    .into_bytes();
    v.extend_from_slice(&body);
    v
}

/// What a function's answer (its first bytes, at least the status line)
/// makes of the try; None: not a status line yet.
pub fn outcome(head: &[u8]) -> Option<Outcome> {
    let end = head.windows(2).position(|w| w == b"\r\n")?;
    let line = core::str::from_utf8(&head[..end]).unwrap_or("");
    let mut p = line.splitn(3, ' ');
    let (Some(v), Some(code)) = (p.next(), p.next()) else { return Some(Outcome::Retry("an answer that is not HTTP".into())) };
    let Ok(code) = code.parse::<u16>() else { return Some(Outcome::Retry("an answer that is not HTTP".into())) };
    if !v.starts_with("HTTP/1.") {
        return Some(Outcome::Retry("an answer that is not HTTP".into()));
    }
    Some(match code {
        200..=299 => Outcome::Done(code),
        408 | 429 | 500..=599 => Outcome::Retry(line[v.len() + 1..].to_string()),
        _ => Outcome::Failed(line[v.len() + 1..].to_string()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths() {
        assert_eq!(parse("GET", "/automations/_", b"").unwrap(), Call { base: None, op: Op::List });
        assert_eq!(parse("GET", "/automations/shop/notify", b"").unwrap().op, Op::Get("notify".into()));
        let p = parse("PUT", "/automations/_/notify", br#"{"table": "T", "on": "created", "function": "f"}"#).unwrap();
        assert_eq!(p.op.function(), Some("f"));
        assert_eq!(parse("PATCH", "/automations/_/n", br#"{"action": {"function": "g"}}"#).unwrap().op.function(), Some("g"));
        assert_eq!(parse("POST", "/automations/_/n/test", br#"{"recordId": "recX"}"#).unwrap().op, Op::Test("n".into(), Some("recX".into())));
        assert_eq!(parse("POST", "/automations/_/n/test", b"").unwrap().op, Op::Test("n".into(), None));
        assert_eq!(parse("GET", "/events/shop/evt1", b"").unwrap(), Call { base: Some("shop".into()), op: Op::Event("evt1".into()) });
        for (m, t) in [("GET", "/automations/"), ("POST", "/automations/_/n"), ("GET", "/automations/_/n/x"), ("PUT", "/events/_/e"), ("GET", "/events/_")] {
            assert!(parse(m, t, b"").is_err(), "{m} {t}");
        }
        assert_eq!(base("/automations/shop/n/test").unwrap().as_deref(), Some("shop"));
        assert_eq!(base("/events/_/evt").unwrap(), None);
        assert!(is_auto("/events/_/x") && is_auto("/automations/_") && !is_auto("/v0/_/T"));
    }

    #[test]
    fn who_may_be_called() {
        let reg = "notify tenant=20 db code=x\nshop tenant=20 db=shop,crm\nother tenant=21 db=shop\nnap tenant=20 db=shop suspended\n";
        assert_eq!(may_call(reg, "20", "notify", "notify").unwrap(), "notify");
        assert_eq!(may_call(reg, "20", "20.crm", "shop").unwrap(), "crm");
        assert!(may_call(reg, "20", "20.shop", "notify").is_err(), "not its database");
        assert!(may_call(reg, "20", "20.shop", "other").is_err(), "another tenant's");
        assert!(may_call(reg, "20", "20.shop", "nap").is_err(), "suspended");
        assert!(may_call(reg, "20", "20.shop", "nobody").is_err());
    }

    #[test]
    fn answers() {
        assert_eq!(outcome(b"HTTP/1.1 204 No Content\r\n"), Some(Outcome::Done(204)));
        assert_eq!(outcome(b"HTTP/1.1 503 Service Unavailable\r\n"), Some(Outcome::Retry("503 Service Unavailable".into())));
        assert_eq!(outcome(b"HTTP/1.1 429 Too Many Requests\r\n"), Some(Outcome::Retry("429 Too Many Requests".into())));
        assert_eq!(outcome(b"HTTP/1.1 404 Not Found\r\n"), Some(Outcome::Failed("404 Not Found".into())));
        assert_eq!(outcome(b"HTTP/1.1 200"), None);
        assert!(matches!(outcome(b"garbage\r\n"), Some(Outcome::Retry(_))));
    }
}
