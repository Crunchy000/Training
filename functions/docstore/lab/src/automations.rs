//! Automations (`DOCSTORE.md`, "Automations"): a function of the tenant's
//! run when a record of a table is created, changed or deleted, or comes
//! to match a filter; at a schedule (every N minutes, or a cron line); or
//! when a singleton's alarm comes.
//!
//! The simple case is one call with nothing set up first:
//!
//! ```json
//! {"table": "Tasks", "on": "created", "function": "notify"}
//! ```
//!
//! **An event is queued in the commit that makes it.** A record's write
//! (`tables`, `Txn::put_record` and `delete_records`) reads the table's
//! triggers (one key, written only when an automation changes, so it adds
//! no conflict between writers) and, for each that fires, writes the event
//! in the same transaction. So an event is never sent for a write that did
//! not commit, and never lost for one that did. The node that committed it
//! holds it first (a lease of `LEASE_MS`) and delivers it at once
//! (`Born`); if it dies, any node's sweep finds the event once the lease
//! is over and sends it. Delivery is at least once: a function sees each
//! event's `id`, the same on every try.
//!
//! **The sweep** (each node, every few seconds, [`Automations::sweep`]):
//! for each database with automations (listed in a registry space of the
//! db task's), the schedules that are due (each fired by one transaction
//! that moves its next time on, so one node fires it), the singletons
//! whose alarm has come (cleared and fired in one transaction, in turn
//! with the singleton's calls, which conflict with it), and the events
//! whose time has come (a first try whose node died, or a try again after
//! a failure), each claimed by a transaction before it is sent.
//!
//! **After a try** ([`Automations::finish`]): done, the event is deleted;
//! failed with a reason to try again, it waits (`BACKOFF_MS`) and goes
//! again, up to `MAX_ATTEMPTS` tries in all or `EXPIRE_MS`; a function's
//! own refusal (a 4xx) is not tried again. Each try is in the automation's
//! run log (the last `RUNS_KEPT`).
//!
//! Keys, within the database's space: `h` NAME NUL the automation; `w`
//! TABLE NUL the table's record triggers (derived, rebuilt when one
//! changes); `e` ID the event and its state; `q` TIME(8) ID the events by
//! when they are next due; `l` NAME NUL TIME(8) ID the run log; `s` NAME
//! NUL a schedule's next time. In the registry space: `h` TENANT NUL DB
//! NUL for each database that has (or had) automations.
//!
//! No I/O here: the db task delivers a [`Job`] (to the function, through
//! the gateway) and says how it went.

use alloc::collections::{BTreeMap, VecDeque};
use core::cell::RefCell;
use core::future::Future;
use core::pin::Pin;
use core::task::{Context, Poll, Waker};

use serde_json::{json, Map, Value};

use crate::docs::run;
use crate::keys::{prefix_end, Space};
use crate::log::{Db, Txn};
use crate::prelude::*;
use crate::store::Env;
use crate::tables::{iso_time, record_json};
use crate::Error;

/// Automations a database may have.
pub const MAX_AUTOMATIONS: usize = 50;
/// How long a node holds an event it is sending before another may.
pub const LEASE_MS: u64 = 60_000;
/// Tries of one event, in all.
pub const MAX_ATTEMPTS: u32 = 8;
/// The wait after each failed try (the last again for any after).
pub const BACKOFF_MS: [u64; 7] = [10_000, 60_000, 300_000, 900_000, 3_600_000, 3 * 3_600_000, 6 * 3_600_000];
/// An event not done in this long is given up.
pub const EXPIRE_MS: u64 = 3 * 86_400_000;
/// Run log entries kept for each automation.
pub const RUNS_KEPT: usize = 50;
/// An event larger than this carries the record's id, not the record.
pub const BIG_EVENT: usize = 64 << 10;
/// Past this many bytes of writes in a transaction, its events carry ids.
pub const TXN_EVENT_BYTES: usize = 1 << 20;
/// Events a node holds in memory to send at once (more wait for a sweep).
pub const BORN_MAX: usize = 10_000;
/// A registration with no automation left is dropped after this long.
const REG_STALE_MS: u64 = 86_400_000;

fn bad(m: impl Into<String>) -> Error {
    Error::Invalid(m.into())
}

fn corrupt(what: &str) -> Error {
    Error::Corrupt(format!("an automation's {what}"))
}

// ----------------------------------------------------------- definitions

/// What a record trigger waits for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum On {
    Created,
    Updated,
    Deleted,
    /// Created or changed so that it matches the filter, not having before.
    Matches,
}

impl On {
    fn parse(s: &str) -> Result<On, Error> {
        Ok(match s {
            "created" => On::Created,
            "updated" => On::Updated,
            "deleted" => On::Deleted,
            "matches" => On::Matches,
            _ => return Err(bad(format!("\"on\" is created, updated, deleted or matches, not {s:?}"))),
        })
    }
    pub fn name(self) -> &'static str {
        match self {
            On::Created => "created",
            On::Updated => "updated",
            On::Deleted => "deleted",
            On::Matches => "matches",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Trigger {
    /// A record of `table`; `filter` (the tables' filters) must hold of it;
    /// `fields`, for `updated`: only when one of them changed.
    Record { table: String, on: On, filter: Option<Value>, fields: Vec<String> },
    /// Every so many ms, on the multiples of it since 1970 (UTC).
    Every(u64),
    Cron(Cron),
    /// A singleton's alarm, of this kind (None: any kind).
    Alarm(Option<String>),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    /// A function of the tenant's, whose line gives it the database: a POST
    /// to `path`.
    Function { name: String, path: String },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Automation {
    pub name: String,
    pub trigger: Trigger,
    pub action: Action,
    pub enabled: bool,
    pub description: Option<String>,
}

/// An automation's name: 1 to 64 of letters, digits, `-` and `_`.
pub fn check_name(n: &str) -> Result<(), Error> {
    if n.is_empty() || n.len() > 64 || !n.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_') {
        return Err(bad(format!("an automation's name is 1 to 64 of letters, digits, - and _: {n:?}")));
    }
    Ok(())
}

/// A function's name, as the registry takes it: 1 to 64 of a-z, 0-9, -.
fn check_function(n: &str) -> Result<(), Error> {
    if n.is_empty() || n.len() > 64 || !n.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-') {
        return Err(bad(format!("a function's name is 1 to 64 of a-z, 0-9 and -: {n:?}")));
    }
    Ok(())
}

/// "15m", "2h", "1d" (at least a minute).
pub fn parse_every(s: &str) -> Result<u64, Error> {
    let e = || bad(format!("every is a number and m, h or d (at least 1m): {s:?}"));
    let (n, unit) = s.split_at(s.len().checked_sub(1).ok_or_else(e)?);
    let n: u64 = n.parse().map_err(|_| e())?;
    let ms = match unit {
        "m" => 60_000,
        "h" => 3_600_000,
        "d" => 86_400_000,
        _ => return Err(e()),
    };
    match n.checked_mul(ms) {
        Some(p) if n > 0 && p <= 366 * 86_400_000 => Ok(p),
        _ => Err(e()),
    }
}

impl Automation {
    /// From what a tenant gives: the trigger and the action, either nested
    /// (`{"trigger": {...}, "action": {...}}`) or flat (`{"table": "Tasks",
    /// "on": "created", "function": "notify"}`).
    pub fn parse(name: &str, v: &Value) -> Result<Automation, Error> {
        Self::parse_inner(name, v).map_err(|e| match e {
            Error::Invalid(m) if !m.contains("automation") => Error::Invalid(format!("an automation: {m}")),
            e => e,
        })
    }

    fn parse_inner(name: &str, v: &Value) -> Result<Automation, Error> {
        check_name(name)?;
        let Value::Object(m) = v else { return Err(bad("an automation is an object: {\"table\", \"on\", \"function\"}")) };
        let known = ["trigger", "action", "enabled", "description", "table", "on", "filter", "fields", "every", "cron", "alarm", "function", "path", "webhook", "name", "createdTime", "modifiedTime", "next"];
        if let Some(k) = m.keys().find(|k| !known.contains(&k.as_str())) {
            return Err(bad(format!("{k:?} is not part of an automation (table, on, filter, fields, every, cron, alarm, function, path, enabled, description)")));
        }
        let trig = match m.get("trigger") {
            Some(t) => t.clone(),
            None => {
                let mut t = Map::new();
                for k in ["table", "on", "filter", "fields", "every", "cron", "alarm"] {
                    if let Some(x) = m.get(k) {
                        t.insert(k.into(), x.clone());
                    }
                }
                Value::Object(t)
            }
        };
        let act = match m.get("action") {
            Some(a) => a.clone(),
            None => {
                let mut a = Map::new();
                for k in ["function", "path", "webhook"] {
                    if let Some(x) = m.get(k) {
                        a.insert(k.into(), x.clone());
                    }
                }
                Value::Object(a)
            }
        };
        let enabled = match m.get("enabled") {
            None | Some(Value::Null) => true,
            Some(Value::Bool(b)) => *b,
            Some(_) => return Err(bad("enabled is true or false")),
        };
        let description = match m.get("description") {
            None | Some(Value::Null) => None,
            Some(Value::String(s)) if s.len() <= 1000 => Some(s.clone()),
            Some(_) => return Err(bad("a description is a string of at most 1000 bytes")),
        };
        Ok(Automation { name: name.into(), trigger: parse_trigger(&trig)?, action: parse_action(&act)?, enabled, description })
    }

    /// As it is stored and answered (flat).
    pub fn json(&self) -> Value {
        let mut m = Map::new();
        m.insert("name".into(), json!(self.name));
        match &self.trigger {
            Trigger::Record { table, on, filter, fields } => {
                m.insert("table".into(), json!(table));
                m.insert("on".into(), json!(on.name()));
                if let Some(f) = filter {
                    m.insert("filter".into(), f.clone());
                }
                if !fields.is_empty() {
                    m.insert("fields".into(), json!(fields));
                }
            }
            Trigger::Every(ms) => {
                m.insert("every".into(), json!(every_text(*ms)));
            }
            Trigger::Cron(c) => {
                m.insert("cron".into(), json!(c.text));
            }
            Trigger::Alarm(k) => {
                m.insert("alarm".into(), json!(k.as_deref().unwrap_or("*")));
            }
        }
        match &self.action {
            Action::Function { name, path } => {
                m.insert("function".into(), json!(name));
                m.insert("path".into(), json!(path));
            }
        }
        m.insert("enabled".into(), json!(self.enabled));
        if let Some(d) = &self.description {
            m.insert("description".into(), json!(d));
        }
        Value::Object(m)
    }

    /// The next time a schedule fires after `now` (None: not a schedule).
    pub fn next_after(&self, now: u64) -> Option<u64> {
        match &self.trigger {
            Trigger::Every(p) => Some((now / p + 1) * p),
            Trigger::Cron(c) => c.next_after(now),
            _ => None,
        }
    }

    pub fn function(&self) -> &str {
        match &self.action {
            Action::Function { name, .. } => name,
        }
    }
}

fn every_text(ms: u64) -> String {
    if ms % 86_400_000 == 0 {
        format!("{}d", ms / 86_400_000)
    } else if ms % 3_600_000 == 0 {
        format!("{}h", ms / 3_600_000)
    } else {
        format!("{}m", ms / 60_000)
    }
}

fn parse_trigger(t: &Value) -> Result<Trigger, Error> {
    let Value::Object(m) = t else { return Err(bad("a trigger is an object")) };
    let has = |k: &str| m.get(k).is_some_and(|v| !v.is_null());
    let kinds = ["table", "every", "cron", "alarm"].iter().filter(|k| has(k)).count();
    if kinds != 1 {
        return Err(bad("an automation waits for one of: a table's records (\"table\" and \"on\"), \"every\" (15m, 1h, 1d), \"cron\" (UTC) or \"alarm\" (a singleton's kind, or *)"));
    }
    if has("table") {
        let table = m["table"].as_str().ok_or_else(|| bad("table is a table's name"))?;
        crate::keys::check_name("table", table)?;
        let on = On::parse(m.get("on").and_then(|o| o.as_str()).ok_or_else(|| bad("say what of the table's records: \"on\": created, updated, deleted or matches"))?)?;
        let filter = m.get("filter").filter(|f| !f.is_null()).cloned();
        if let Some(f) = &filter {
            // Checked as a select's filter is (as it was kept, for one
            // that is: `define` reads what is given now as one is now).
            crate::query::parse_filter(&crate::tables::to_query_kept(f, None)?)?;
        }
        if on == On::Matches && filter.is_none() {
            return Err(bad("\"on\": \"matches\" gives the filter to match: {\"filter\": {\"Status\": {\"=\": \"Done\"}}}"));
        }
        let fields = match m.get("fields") {
            None | Some(Value::Null) => Vec::new(),
            Some(Value::Array(a)) if on == On::Updated && !a.is_empty() && a.len() <= 50 => {
                let mut out = Vec::new();
                for f in a {
                    let f = f.as_str().ok_or_else(|| bad("fields is a list of field names"))?;
                    crate::tables::check_field(f)?;
                    out.push(f.to_string());
                }
                out
            }
            Some(_) => return Err(bad("fields (for \"on\": \"updated\") is a list of 1 to 50 field names: only a change to one of them fires")),
        };
        for k in ["every", "cron", "alarm"] {
            if m.contains_key(k) {
                return Err(bad(format!("a table's trigger has no {k}")));
            }
        }
        return Ok(Trigger::Record { table: table.into(), on, filter, fields });
    }
    for k in ["on", "filter", "fields"] {
        if has(k) {
            return Err(bad(format!("{k} is for a table's trigger")));
        }
    }
    if has("every") {
        return Ok(Trigger::Every(parse_every(m["every"].as_str().ok_or_else(|| bad("every is like 15m, 2h or 1d"))?)?));
    }
    if has("cron") {
        return Ok(Trigger::Cron(Cron::parse(m["cron"].as_str().ok_or_else(|| bad("cron is a cron line, like \"0 9 * * 1-5\""))?)?));
    }
    match m["alarm"].as_str() {
        Some("*") => Ok(Trigger::Alarm(None)),
        Some(k) => {
            crate::keys::check_name("singleton kind", k)?;
            Ok(Trigger::Alarm(Some(k.into())))
        }
        None => Err(bad("alarm is a singleton's kind, or * for any")),
    }
}

fn parse_action(a: &Value) -> Result<Action, Error> {
    let Value::Object(m) = a else { return Err(bad("an action is an object")) };
    if m.get("webhook").is_some_and(|w| !w.is_null()) {
        return Err(bad("webhooks out are not built yet: name a function, which may fetch() the address"));
    }
    let name = m.get("function").and_then(|f| f.as_str()).ok_or_else(|| bad("say which function runs: \"function\": NAME (one of the tenant's, whose line gives it this database)"))?;
    check_function(name)?;
    let path = match m.get("path") {
        None | Some(Value::Null) => "/".to_string(),
        Some(Value::String(p)) if p.starts_with('/') && p.len() <= 256 && p.bytes().all(|b| b.is_ascii_graphic()) => p.clone(),
        Some(_) => return Err(bad("path is where the function is sent the event: / and up to 255 printable bytes, no spaces")),
    };
    Ok(Action::Function { name: name.into(), path })
}

// ------------------------------------------------------------------ cron

/// A cron line, five fields, UTC: minute (0-59), hour (0-23), day of the
/// month (1-31), month (1-12 or jan-dec), day of the week (0-7, 0 and 7
/// Sunday, or sun-sat). Each field `*`, a value, `a-b`, any with `/step`,
/// or a list of those. As cron does, a day matches if either day field
/// does when both are given.
#[derive(Clone, Debug, PartialEq)]
pub struct Cron {
    pub text: String,
    minute: u64,
    hour: u32,
    dom: u32,
    month: u16,
    dow: u8,
    dom_any: bool,
    dow_any: bool,
}

const MONTHS: [&str; 12] = ["jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec"];
const DAYS: [&str; 7] = ["sun", "mon", "tue", "wed", "thu", "fri", "sat"];

fn cron_field(s: &str, lo: u32, hi: u32, names: &[&str], base: u32) -> Result<(u64, bool), Error> {
    let e = || bad(format!("{s:?} is not a cron field ({lo}-{hi})"));
    let val = |t: &str| -> Result<u32, Error> {
        if let Some(i) = names.iter().position(|n| t.eq_ignore_ascii_case(n)) {
            return Ok(i as u32 + base);
        }
        let n: u32 = t.parse().map_err(|_| e())?;
        if n < lo || n > hi {
            return Err(e());
        }
        Ok(n)
    };
    let mut bits = 0u64;
    for item in s.split(',') {
        let (range, step) = match item.split_once('/') {
            Some((r, st)) => (r, st.parse::<u32>().ok().filter(|n| *n > 0).ok_or_else(e)?),
            None => (item, 1),
        };
        let (a, b) = if range == "*" {
            (lo, hi)
        } else if let Some((a, b)) = range.split_once('-') {
            (val(a)?, val(b)?)
        } else {
            let a = val(range)?;
            (a, if step > 1 { hi } else { a })
        };
        if a > b {
            return Err(e());
        }
        let mut n = a;
        while n <= b {
            bits |= 1 << n;
            n += step;
        }
    }
    Ok((bits, s == "*"))
}

impl Cron {
    pub fn parse(s: &str) -> Result<Cron, Error> {
        let f: Vec<&str> = s.split_whitespace().collect();
        if f.len() != 5 {
            return Err(bad(format!("a cron line has five fields (minute hour day month weekday, UTC): {s:?}")));
        }
        let (minute, _) = cron_field(f[0], 0, 59, &[], 0)?;
        let (hour, _) = cron_field(f[1], 0, 23, &[], 0)?;
        let (dom, dom_any) = cron_field(f[2], 1, 31, &[], 0)?;
        let (month, _) = cron_field(f[3], 1, 12, &MONTHS, 1)?;
        let (mut dow, dow_any) = cron_field(f[4], 0, 7, &DAYS, 0)?;
        if dow & (1 << 7) != 0 {
            dow = (dow | 1) & 0x7f;
        }
        Ok(Cron { text: f.join(" "), minute, hour: hour as u32, dom: dom as u32, month: month as u16, dow: dow as u8, dom_any, dow_any })
    }

    fn day_ok(&self, days: i64) -> bool {
        let (_, m, d) = civil(days);
        if self.month & (1 << m) == 0 {
            return false;
        }
        let wd = (days + 4).rem_euclid(7) as u32;
        let dom = self.dom & (1 << d) != 0;
        let dow = self.dow & (1 << wd) != 0;
        match (self.dom_any, self.dow_any) {
            (true, true) => true,
            (false, true) => dom,
            (true, false) => dow,
            (false, false) => dom || dow,
        }
    }

    /// The first minute after `now` (unix ms) that matches.
    pub fn next_after(&self, now: u64) -> Option<u64> {
        let start = (now / 60_000 + 1) * 60_000;
        let mut day = (start / 86_400_000) as i64;
        let mut from = start % 86_400_000 / 60_000;
        // Four years and a day covers any day that can match (29 February).
        for _ in 0..(4 * 366 + 1) {
            if self.day_ok(day) {
                for mins in from..1440 {
                    let (h, m) = (mins / 60, mins % 60);
                    if self.hour & (1 << h) != 0 && self.minute & (1 << m) != 0 {
                        return Some(day as u64 * 86_400_000 + mins * 60_000);
                    }
                }
            }
            day += 1;
            from = 0;
        }
        None
    }
}

/// Days since 1970 as (year, month 1-12, day 1-31).
fn civil(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + if m <= 2 { 1 } else { 0 }, m as u32, d as u32)
}

// ------------------------------------------------------------------ keys

fn named(space: &Space, kind: u8, name: &str) -> Vec<u8> {
    let mut k = space.kind_prefix(kind);
    k.extend_from_slice(name.as_bytes());
    k.push(0);
    k
}

fn def_key(s: &Space, name: &str) -> Vec<u8> {
    named(s, b'h', name)
}

fn watch_key(s: &Space, table: &str) -> Vec<u8> {
    named(s, b'w', table)
}

fn sched_key(s: &Space, name: &str) -> Vec<u8> {
    named(s, b's', name)
}

fn event_key(s: &Space, id: &str) -> Vec<u8> {
    let mut k = s.kind_prefix(b'e');
    k.extend_from_slice(id.as_bytes());
    k
}

fn queue_key(s: &Space, due: u64, id: &str) -> Vec<u8> {
    let mut k = s.kind_prefix(b'q');
    k.extend_from_slice(&due.to_be_bytes());
    k.extend_from_slice(id.as_bytes());
    k
}

fn run_key(s: &Space, name: &str, ms: u64, id: &str) -> Vec<u8> {
    let mut k = named(s, b'l', name);
    k.extend_from_slice(&ms.to_be_bytes());
    k.extend_from_slice(id.as_bytes());
    k
}

fn reg_key(reg: &Space, s: &Space) -> Vec<u8> {
    let mut k = reg.kind_prefix(b'h');
    k.extend_from_slice(s.tenant().as_bytes());
    k.push(0);
    k.extend_from_slice(s.db().as_bytes());
    k.push(0);
    k
}

/// The space and event id of an event's key (`e` ID in a space).
fn of_event_key(k: &[u8]) -> Option<(Space, String)> {
    let mut parts = k.splitn(3, |b| *b == 0);
    let t = core::str::from_utf8(parts.next()?).ok()?;
    let d = core::str::from_utf8(parts.next()?).ok()?;
    let rest = parts.next()?;
    let id = core::str::from_utf8(rest.strip_prefix(b"e")?).ok()?;
    Some((Space::new(t, d).ok()?, id.to_string()))
}

fn to_bytes(v: &Value) -> Vec<u8> {
    serde_json::to_vec(v).unwrap_or_default()
}

fn from_bytes(b: &[u8], what: &str) -> Result<Value, Error> {
    serde_json::from_slice(b).map_err(|_| corrupt(what))
}

// ------------------------------------------------- events born in commits

/// The events this node's commits made, to send at once (their keys);
/// `Txn::commit` adds them once the commit is stored.
#[derive(Default)]
pub struct Born {
    keys: RefCell<VecDeque<Vec<u8>>>,
    waker: RefCell<Option<Waker>>,
}

impl Born {
    pub(crate) fn add(&self, ks: Vec<Vec<u8>>) {
        let mut q = self.keys.borrow_mut();
        q.extend(ks);
        // Held past the cap: the sweep finds them once their lease is over.
        while q.len() > BORN_MAX {
            q.pop_front();
        }
        drop(q);
        if let Some(w) = self.waker.borrow_mut().take() {
            w.wake();
        }
    }

    pub fn len(&self) -> usize {
        self.keys.borrow().len()
    }

    pub fn is_empty(&self) -> bool {
        self.keys.borrow().is_empty()
    }

    fn take(&self, max: usize) -> Vec<Vec<u8>> {
        let mut q = self.keys.borrow_mut();
        let n = q.len().min(max);
        q.drain(..n).collect()
    }

    /// Ready once there is one.
    pub fn wait(&self) -> BornWait<'_> {
        BornWait(self)
    }
}

pub struct BornWait<'a>(&'a Born);

impl Future for BornWait<'_> {
    type Output = ();
    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        if !self.0.is_empty() {
            return Poll::Ready(());
        }
        *self.0.waker.borrow_mut() = Some(cx.waker().clone());
        Poll::Pending
    }
}

// ------------------------------------------------------ the write path

/// What a stored record (`{"_id", "c", "f"}`) holds in its fields.
fn fields_of(doc: &Value) -> Map<String, Value> {
    doc.get("f").and_then(|f| f.as_object()).cloned().unwrap_or_default()
}

/// The fields that differ between two records.
fn changed(old: &Value, new: &Value) -> Vec<String> {
    let (a, b) = (fields_of(old), fields_of(new));
    let mut out: Vec<String> = a.iter().filter(|(k, v)| b.get(*k) != Some(*v)).map(|(k, _)| k.clone()).collect();
    out.extend(b.keys().filter(|k| !a.contains_key(*k)).cloned());
    out.sort();
    out
}

/// Queue an event of automation `auto` in `t`: held by this node (to send
/// once committed) if `held`, else due now. Its id.
fn enqueue<E: Env>(t: &mut Txn<E>, s: &Space, auto: &str, mut ev: Map<String, Value>, held: bool, born: bool) -> Result<String, Error> {
    let db = t.db().clone();
    let now = db.tree.env.unix_ms();
    let id = format!("evt{}", &crate::tables::new_id(&db)[3..]);
    let mut head = Map::new();
    head.insert("id".into(), json!(id));
    head.insert("automation".into(), json!(auto));
    head.append(&mut ev);
    head.insert("time".into(), json!(iso_time(now)));
    let (due, attempts) = if held { (now + LEASE_MS, 1) } else { (now, 0) };
    let ek = event_key(s, &id);
    t.put(ek.clone(), to_bytes(&json!({"event": head, "automation": auto, "due": due, "attempts": attempts, "born": now})))?;
    t.put(queue_key(s, due, &id), Vec::new())?;
    if born {
        t.note_born(ek);
    }
    Ok(id)
}

/// A record trigger as the write path keeps it (`w` TABLE).
struct Watch {
    name: String,
    on: On,
    filter: Option<crate::query::Filter>,
    fields: Vec<String>,
}

fn watch_json(a: &Automation) -> Option<Value> {
    let Trigger::Record { on, filter, fields, .. } = &a.trigger else { return None };
    Some(json!({"name": a.name, "on": on.name(), "filter": filter, "fields": fields}))
}

fn parse_watch(v: &Value) -> Result<Watch, Error> {
    let name = v["name"].as_str().ok_or_else(|| corrupt("trigger"))?.to_string();
    let on = On::parse(v["on"].as_str().unwrap_or("")).map_err(|_| corrupt("trigger"))?;
    let filter = match v.get("filter").filter(|f| !f.is_null()) {
        Some(f) => Some(crate::query::parse_filter(&crate::tables::to_query_kept(f, None)?)?),
        None => None,
    };
    let fields = v["fields"].as_array().map(|a| a.iter().filter_map(|f| f.as_str().map(String::from)).collect()).unwrap_or_default();
    Ok(Watch { name, on, filter, fields })
}

/// A record of `table` was written in `t` (`old`, `new`: the stored
/// documents before and after; `None` none): queue the event of each of
/// the table's triggers that fires. Called by `tables` for every record
/// it writes.
pub async fn record_written<E: Env>(t: &mut Txn<E>, table: &str, old: Option<&Value>, new: Option<&Value>) -> Result<(), Error> {
    let Some(space) = t.space().cloned() else { return Ok(()) };
    let Some(b) = t.get(&watch_key(&space, table)).await? else { return Ok(()) };
    let list = from_bytes(&b, "table's triggers")?;
    let Some(list) = list.as_array() else { return Err(corrupt("table's triggers")) };
    for w in list {
        let w = parse_watch(w)?;
        let holds = |d: Option<&Value>| d.is_some_and(|d| w.filter.as_ref().is_none_or(|f| crate::query::matches(f, d)));
        let ch = match (old, new) {
            (Some(o), Some(n)) => changed(o, n),
            _ => Vec::new(),
        };
        let fires = match w.on {
            On::Created => old.is_none() && holds(new),
            On::Updated => old.is_some() && !ch.is_empty() && (w.fields.is_empty() || ch.iter().any(|c| w.fields.contains(c))) && holds(new),
            On::Deleted => new.is_none() && holds(old),
            On::Matches => holds(new) && !holds(old),
        };
        if !fires {
            continue;
        }
        let mut ev = Map::new();
        ev.insert("trigger".into(), json!(w.on.name()));
        ev.insert("table".into(), json!(table));
        let rec = new.or(old).map(|d| record_json(d, None)).unwrap_or(Value::Null);
        let id = rec["id"].clone();
        ev.insert("recordId".into(), id.clone());
        ev.insert("record".into(), rec);
        if let (Some(o), Some(_)) = (old, new) {
            ev.insert("previous".into(), record_json(o, None));
            ev.insert("changed".into(), json!(ch));
        }
        let size = serde_json::to_vec(&ev).map_or(usize::MAX, |b| b.len());
        if size > BIG_EVENT || t.write_bytes() > TXN_EVENT_BYTES {
            ev.remove("record");
            ev.remove("previous");
            ev.insert("truncated".into(), json!(true));
        }
        enqueue(t, &space, &w.name, ev, true, true)?;
    }
    Ok(())
}

// ------------------------------------------------------------- delivery

/// An event to send, claimed by this node.
#[derive(Clone, Debug, PartialEq)]
pub struct Job {
    pub space: Space,
    pub id: String,
    pub automation: String,
    pub action: Action,
    /// What the function is sent: the event, with `attempt`.
    pub event: Value,
    pub attempt: u32,
}

impl Job {
    /// The function it goes to.
    pub fn action_name(&self) -> &str {
        match &self.action {
            Action::Function { name, .. } => name,
        }
    }
}

/// How a try went.
#[derive(Clone, Debug, PartialEq)]
pub enum Outcome {
    /// The function answered with this (2xx) status.
    Done(u16),
    /// It may go better later: try again, after a wait.
    Retry(String),
    /// It will not: give up now.
    Failed(String),
}

#[derive(Default, Debug, Clone, Copy)]
pub struct AutoStats {
    /// Events claimed by a sweep (first tries whose node died, tries again).
    pub claimed: u64,
    pub schedules: u64,
    pub alarms: u64,
    pub done: u64,
    pub retried: u64,
    pub failed: u64,
    /// Events dropped: their automation gone or turned off, or too old.
    pub dropped: u64,
}

/// The automations of every database on one node: its sweep and its
/// deliveries' bookkeeping.
pub struct Automations<E: Env> {
    db: Db<E>,
    /// Where the databases that have automations are listed.
    registry: Space,
    /// When each space's run logs were last trimmed here.
    pruned: RefCell<BTreeMap<Vec<u8>, u64>>,
    pub stats: RefCell<AutoStats>,
}

fn job_of(s: &Space, id: &str, st: &Value, a: &Automation) -> Job {
    let attempt = st["attempts"].as_u64().unwrap_or(1) as u32;
    let mut event = st["event"].clone();
    event["attempt"] = json!(attempt);
    Job { space: s.clone(), id: id.into(), automation: a.name.clone(), action: a.action.clone(), event, attempt }
}

fn backoff(attempts: u32) -> u64 {
    BACKOFF_MS[(attempts.max(1) as usize - 1).min(BACKOFF_MS.len() - 1)]
}

impl<E: Env> Automations<E> {
    /// `registry`: a space of the db task's own, no tenant's.
    pub fn new(db: Db<E>, registry: Space) -> Automations<E> {
        Automations { db, registry, pruned: RefCell::new(BTreeMap::new()), stats: RefCell::new(AutoStats::default()) }
    }

    fn now(&self) -> u64 {
        self.db.inner.tree.env.unix_ms()
    }

    async fn register(&self, s: &Space) -> Result<(), Error> {
        let (k, v) = (reg_key(&self.registry, s), to_bytes(&json!({"t": self.now()})));
        run(&self.db.inner, &self.registry, async |t| t.put(k.clone(), v.clone())).await
    }

    /// Every automation of `s`, by name.
    async fn defs_in(t: &mut Txn<E>, s: &Space) -> Result<Vec<(Automation, Value)>, Error> {
        let lo = s.kind_prefix(b'h');
        let (hits, _) = t.scan(&lo, &prefix_end(&lo), MAX_AUTOMATIONS + 1, 1).await?;
        let mut out = Vec::new();
        for (k, v) in hits {
            let name = core::str::from_utf8(&k[lo.len()..k.len().saturating_sub(1)]).map_err(|_| corrupt("name"))?;
            let j = from_bytes(&v, "definition")?;
            out.push((Automation::parse(name, &j).map_err(|_| corrupt("definition"))?, j));
        }
        Ok(out)
    }

    /// The table's triggers again, from `all`, the database's automations.
    fn rebuild_watch(t: &mut Txn<E>, s: &Space, table: &str, all: &[Automation]) -> Result<(), Error> {
        let ws: Vec<Value> = all.iter().filter(|a| a.enabled && matches!(&a.trigger, Trigger::Record { table: tb, .. } if tb == table)).filter_map(watch_json).collect();
        if ws.is_empty() {
            t.del(watch_key(s, table))
        } else {
            t.put(watch_key(s, table), to_bytes(&Value::Array(ws)))
        }
    }

    /// Make or replace automation `name` of `s` (`Automation::parse`'s
    /// JSON); as it is stored. The function is the caller's to check.
    pub async fn define(&self, s: &Space, name: &str, body: &Value) -> Result<Value, Error> {
        self.define_as(s, name, body, true).await
    }

    /// `define`; `given`: its trigger is given now (its filter is read as
    /// one is now), not the one it has kept (`update` of its other parts).
    async fn define_as(&self, s: &Space, name: &str, body: &Value, given: bool) -> Result<Value, Error> {
        let a = Automation::parse(name, body)?;
        if let (true, Trigger::Record { filter: Some(f), .. }) = (given, &a.trigger) {
            crate::tables::to_query(f).map_err(|e| match e {
                Error::Invalid(m) => Error::Invalid(format!("an automation: {m}")),
                e => e,
            })?;
        }
        // Listed before it is there, and again after (a sweep that found
        // the database without one meanwhile does not drop it).
        self.register(s).await?;
        let now = self.now();
        let out = run(&self.db.inner, s, async |t| {
            let mut all = Self::defs_in(t, s).await?;
            let old = all.iter().position(|(o, _)| o.name == a.name).map(|i| all.remove(i));
            if old.is_none() && all.len() >= MAX_AUTOMATIONS {
                return Err(Error::Limit(format!("a database has at most {MAX_AUTOMATIONS} automations")));
            }
            let mut j = a.json();
            let created = old.as_ref().and_then(|(_, oj)| oj.get("createdTime").cloned()).unwrap_or_else(|| json!(iso_time(now)));
            j["createdTime"] = created;
            j["modifiedTime"] = json!(iso_time(now));
            t.put(def_key(s, &a.name), to_bytes(&j))?;
            let mut defs: Vec<Automation> = all.into_iter().map(|(x, _)| x).collect();
            defs.push(a.clone());
            let mut tables: Vec<String> = Vec::new();
            for x in [old.as_ref().map(|(o, _)| o), Some(&a)].into_iter().flatten() {
                if let Trigger::Record { table, .. } = &x.trigger {
                    if !tables.contains(table) {
                        tables.push(table.clone());
                    }
                }
            }
            for tb in &tables {
                Self::rebuild_watch(t, s, tb, &defs)?;
            }
            match a.next_after(now) {
                Some(next) if a.enabled => {
                    t.put(sched_key(s, &a.name), to_bytes(&json!({"next": next})))?;
                    j["next"] = json!(iso_time(next));
                }
                _ => t.del(sched_key(s, &a.name))?,
            }
            Ok(j)
        })
        .await?;
        self.register(s).await?;
        Ok(out)
    }

    /// Change some of an automation's parts (`enabled`, say): the rest as
    /// they are.
    pub async fn update(&self, s: &Space, name: &str, patch: &Value) -> Result<Value, Error> {
        check_name(name)?;
        let Value::Object(p) = patch else { return Err(bad("a change is an object of the parts to change")) };
        let k = def_key(s, name);
        let cur = run(&self.db.inner, s, async |t| t.get(&k).await).await?.ok_or_else(|| Error::NotFound(format!("no automation {name}")))?;
        let mut j = from_bytes(&cur, "definition")?;
        // A new trigger or action replaces the old one whole.
        let trig = ["table", "on", "filter", "fields", "every", "cron", "alarm"];
        let act = ["function", "path", "webhook"];
        let given = p.keys().any(|k| trig.contains(&k.as_str()) || k == "trigger");
        if p.keys().any(|k| trig.contains(&k.as_str())) {
            for k in trig {
                j.as_object_mut().map(|m| m.remove(k));
            }
        }
        if p.keys().any(|k| act.contains(&k.as_str())) {
            for k in act {
                j.as_object_mut().map(|m| m.remove(k));
            }
        }
        for (k, v) in p {
            j[k.as_str()] = v.clone();
        }
        self.define_as(s, name, &j, given).await
    }

    /// Delete automation `name`, its schedule and its run log. Its events
    /// not yet sent are dropped as they come due.
    pub async fn remove(&self, s: &Space, name: &str) -> Result<(), Error> {
        check_name(name)?;
        run(&self.db.inner, s, async |t| {
            let mut all = Self::defs_in(t, s).await?;
            let Some(i) = all.iter().position(|(a, _)| a.name == name) else { return Err(Error::NotFound(format!("no automation {name}"))) };
            let (gone, _) = all.remove(i);
            t.del(def_key(s, name))?;
            t.del(sched_key(s, name))?;
            if let Trigger::Record { table, .. } = &gone.trigger {
                let defs: Vec<Automation> = all.into_iter().map(|(a, _)| a).collect();
                Self::rebuild_watch(t, s, table, &defs)?;
            }
            let lo = named(s, b'l', name);
            let (logs, _) = t.scan(&lo, &prefix_end(&lo), 500, 2).await?;
            for (k, _) in logs {
                t.del(k)?;
            }
            Ok(())
        })
        .await
    }

    /// The automations of `s`, each with its schedule's next time.
    pub async fn list(&self, s: &Space) -> Result<Vec<Value>, Error> {
        run(&self.db.inner, s, async |t| {
            let mut out = Vec::new();
            for (a, mut j) in Self::defs_in(t, s).await? {
                if a.next_after(0).is_some() {
                    if let Some(b) = t.get(&sched_key(s, &a.name)).await? {
                        if let Some(n) = from_bytes(&b, "schedule")?["next"].as_u64() {
                            j["next"] = json!(iso_time(n));
                        }
                    }
                }
                out.push(j);
            }
            Ok(out)
        })
        .await
    }

    /// One automation, with its latest runs (newest first) and how many of
    /// its events wait (up to 100 looked at).
    pub async fn get(&self, s: &Space, name: &str) -> Result<Value, Error> {
        check_name(name)?;
        let mut j = self.list(s).await?.into_iter().find(|j| j["name"] == name).ok_or_else(|| Error::NotFound(format!("no automation {name}")))?;
        let (runs, waiting) = run(&self.db.inner, s, async |t| {
            let lo = named(s, b'l', name);
            let (logs, _) = t.scan(&lo, &prefix_end(&lo), 500, 2).await?;
            let mut runs: Vec<Value> = logs.iter().rev().take(20).filter_map(|(_, v)| serde_json::from_slice(v).ok()).collect();
            runs.truncate(20);
            let q = s.kind_prefix(b'q');
            let (due, _) = t.scan(&q, &prefix_end(&q), 100, 1).await?;
            let mut waiting = 0u64;
            for (k, _) in due {
                let id = core::str::from_utf8(&k[q.len() + 8..]).unwrap_or("");
                if let Some(b) = t.get(&event_key(s, id)).await? {
                    if from_bytes(&b, "event")?["automation"] == name {
                        waiting += 1;
                    }
                }
            }
            Ok((runs, waiting))
        })
        .await?;
        j["runs"] = Value::Array(runs);
        j["waiting"] = json!(waiting);
        Ok(j)
    }

    /// An event not yet done (so a function can check one it was sent is
    /// real: it reads it from its own database). None: no such event, or
    /// done.
    pub async fn event(&self, s: &Space, id: &str) -> Result<Option<Value>, Error> {
        if id.len() != 17 || !id.starts_with("evt") || !id.bytes().all(|b| b.is_ascii_alphanumeric()) {
            return Ok(None);
        }
        let k = event_key(s, id);
        let b = run(&self.db.inner, s, async |t| t.get(&k).await).await?;
        match b {
            Some(b) => {
                let st = from_bytes(&b, "event")?;
                let mut ev = st["event"].clone();
                ev["attempt"] = st["attempts"].clone();
                Ok(Some(ev))
            }
            None => Ok(None),
        }
    }

    /// Fire automation `name` now, as a test (`"trigger": "test"`; with a
    /// record of its table, if `record` names one): the event's id. It is
    /// sent even if the automation is off.
    pub async fn test(&self, s: &Space, name: &str, record: Option<&str>) -> Result<String, Error> {
        check_name(name)?;
        let k = def_key(s, name);
        run(&self.db.inner, s, async |t| {
            let b = t.get(&k).await?.ok_or_else(|| Error::NotFound(format!("no automation {name}")))?;
            let a = Automation::parse(name, &from_bytes(&b, "definition")?).map_err(|_| corrupt("definition"))?;
            let mut ev = Map::new();
            ev.insert("trigger".into(), json!("test"));
            if let (Trigger::Record { table, .. }, Some(id)) = (&a.trigger, record) {
                let rec = crate::tables::call(t, &json!({"table": table, "find": id})).await?;
                ev.insert("table".into(), json!(table));
                ev.insert("recordId".into(), json!(id));
                ev.insert("record".into(), rec);
            }
            enqueue(t, s, name, ev, true, true)
        })
        .await
    }

    /// The events this node's commits made, as jobs to send now (at most
    /// `max`).
    pub async fn born(&self, max: usize) -> Vec<Job> {
        let mut out = Vec::new();
        for k in self.db.inner.born.take(max) {
            let Some((s, id)) = of_event_key(&k) else { continue };
            let r = run(&self.db.inner, &s, async |t| {
                let Some(b) = t.get(&k).await? else { return Ok(None) };
                let st = from_bytes(&b, "event")?;
                let name = st["automation"].as_str().unwrap_or("").to_string();
                let Some(d) = t.get(&def_key(&s, &name)).await? else { return Ok(None) };
                let a = Automation::parse(&name, &from_bytes(&d, "definition")?).map_err(|_| corrupt("definition"))?;
                Ok(Some(job_of(&s, &id, &st, &a)))
            })
            .await;
            // Not read now (gone, or the store failing): a sweep finds it
            // once its lease is over.
            if let Ok(Some(j)) = r {
                out.push(j);
            }
        }
        out
    }

    /// The databases listed as having automations.
    async fn spaces(&self) -> Result<Vec<(Space, u64)>, Error> {
        let lo = self.registry.kind_prefix(b'h');
        let (hits, _) = run(&self.db.inner, &self.registry, async |t| t.scan(&lo, &prefix_end(&lo), 100_000, 4).await).await?;
        let mut out = Vec::new();
        for (k, v) in hits {
            let rest = &k[lo.len()..];
            let mut p = rest.split(|b| *b == 0);
            let (Some(tn), Some(d)) = (p.next(), p.next()) else { continue };
            let (Ok(tn), Ok(d)) = (core::str::from_utf8(tn), core::str::from_utf8(d)) else { continue };
            let Ok(s) = Space::new(tn, d) else { continue };
            let at = serde_json::from_slice::<Value>(&v).ok().and_then(|j| j["t"].as_u64()).unwrap_or(0);
            out.push((s, at));
        }
        Ok(out)
    }

    /// Look through every database with automations: fire what is due
    /// (schedules, alarms) and claim the events whose time has come, at
    /// most `per_space` in each; the jobs to send.
    pub async fn sweep(&self, per_space: usize) -> Result<Vec<Job>, Error> {
        let mut jobs = Vec::new();
        for (s, reg_at) in self.spaces().await? {
            match self.sweep_space(&s, reg_at, per_space, &mut jobs).await {
                // One database's trouble does not stop the others'.
                Ok(()) | Err(Error::Busy(_)) | Err(Error::Conflict) => {}
                Err(e) => return Err(e),
            }
        }
        Ok(jobs)
    }

    async fn sweep_space(&self, s: &Space, reg_at: u64, per_space: usize, jobs: &mut Vec<Job>) -> Result<(), Error> {
        let now = self.now();
        let defs: Vec<Automation> = run(&self.db.inner, s, async |t| Self::defs_in(t, s).await).await?.into_iter().map(|(a, _)| a).collect();
        if defs.is_empty() {
            // None left: drop the listing, once it is old (`define` lists
            // a database again after writing its automation).
            if reg_at + REG_STALE_MS < now {
                let k = reg_key(&self.registry, s);
                run(&self.db.inner, &self.registry, async |t| {
                    let still = t.get(&k).await?.and_then(|v| serde_json::from_slice::<Value>(&v).ok()).and_then(|j| j["t"].as_u64());
                    if still.is_some_and(|at| at + REG_STALE_MS < now) {
                        t.del(k.clone())?;
                    }
                    Ok(())
                })
                .await?;
            }
            return Ok(());
        }
        let n0 = jobs.len();
        // Schedules.
        for a in defs.iter().filter(|a| a.enabled && a.next_after(0).is_some()) {
            let k = sched_key(s, &a.name);
            let fired = run(&self.db.inner, s, async |t| {
                let next = match t.get(&k).await? {
                    Some(b) => from_bytes(&b, "schedule")?["next"].as_u64().unwrap_or(0),
                    None => 0,
                };
                if next > now {
                    return Ok(None);
                }
                // (Never set: from now on. Missed ones are fired once.)
                if next > 0 {
                    let mut ev = Map::new();
                    ev.insert("trigger".into(), json!("schedule"));
                    ev.insert("scheduledTime".into(), json!(iso_time(next)));
                    let id = enqueue(t, s, &a.name, ev, true, false)?;
                    let st = from_bytes(&t.get(&event_key(s, &id)).await?.ok_or_else(|| corrupt("event"))?, "event")?;
                    t.put(k.clone(), to_bytes(&json!({"next": a.next_after(now).unwrap_or(u64::MAX)})))?;
                    return Ok(Some(job_of(s, &id, &st, a)));
                }
                t.put(k.clone(), to_bytes(&json!({"next": a.next_after(now).unwrap_or(u64::MAX)})))?;
                Ok(None)
            })
            .await?;
            if let Some(j) = fired {
                self.stats.borrow_mut().schedules += 1;
                jobs.push(j);
            }
        }
        // Singletons' alarms.
        let alarm_defs: Vec<&Automation> = defs.iter().filter(|a| a.enabled && matches!(a.trigger, Trigger::Alarm(_))).collect();
        if !alarm_defs.is_empty() {
            let lo = s.kind_prefix(b'a');
            let mut hi = lo.clone();
            hi.extend_from_slice(&now.saturating_add(1).to_be_bytes());
            let (due, _) = run(&self.db.inner, s, async |t| t.scan(&lo, &hi, per_space, 1).await).await?;
            for (ak, _) in due {
                let rest = &ak[lo.len()..];
                if rest.len() < 10 {
                    continue;
                }
                let at = u64::from_be_bytes(rest[..8].try_into().unwrap_or([0; 8]));
                let mut p = rest[8..].split(|b| *b == 0);
                let kind = String::from_utf8_lossy(p.next().unwrap_or_default()).into_owned();
                let name = String::from_utf8_lossy(p.next().unwrap_or_default()).into_owned();
                let mine: Vec<&&Automation> = alarm_defs.iter().filter(|a| matches!(&a.trigger, Trigger::Alarm(k) if k.as_ref().is_none_or(|k| *k == kind))).collect();
                if mine.is_empty() {
                    // No automation for this kind: the alarm waits for one.
                    continue;
                }
                let fired = run(&self.db.inner, s, async |t| {
                    let ok = crate::objects::object_key(s, &kind, &name);
                    let Some(b) = t.get(&ok).await? else {
                        t.del(ak.clone())?;
                        return Ok(Vec::new());
                    };
                    let (state, alarm) = crate::objects::decode(&b)?;
                    if alarm != Some(at) {
                        // An alarm key the object no longer holds.
                        t.del(ak.clone())?;
                        return Ok(Vec::new());
                    }
                    if state.is_null() {
                        t.del(ok.clone())?;
                    } else {
                        t.put(ok.clone(), to_bytes(&json!({"state": state, "alarm": null})))?;
                    }
                    t.del(ak.clone())?;
                    let mut out = Vec::new();
                    for a in &mine {
                        let mut ev = Map::new();
                        ev.insert("trigger".into(), json!("alarm"));
                        ev.insert("singleton".into(), json!({"kind": kind, "name": name, "state": state}));
                        ev.insert("alarmTime".into(), json!(iso_time(at)));
                        let id = enqueue(t, s, &a.name, ev, true, false)?;
                        let st = from_bytes(&t.get(&event_key(s, &id)).await?.ok_or_else(|| corrupt("event"))?, "event")?;
                        out.push(job_of(s, &id, &st, a));
                    }
                    Ok(out)
                })
                .await?;
                self.stats.borrow_mut().alarms += fired.len() as u64;
                jobs.extend(fired);
            }
        }
        // Events whose time has come.
        let lo = s.kind_prefix(b'q');
        let mut hi = lo.clone();
        hi.extend_from_slice(&now.saturating_add(1).to_be_bytes());
        let room = per_space.saturating_sub(jobs.len() - n0);
        if room > 0 {
            let (due, _) = run(&self.db.inner, s, async |t| t.scan(&lo, &hi, room, 1).await).await?;
            for (qk, _) in due {
                if qk.len() < lo.len() + 8 {
                    continue;
                }
                let at = u64::from_be_bytes(qk[lo.len()..lo.len() + 8].try_into().unwrap_or([0; 8]));
                let id = String::from_utf8_lossy(&qk[lo.len() + 8..]).into_owned();
                if let Some(j) = self.claim(s, at, &id, &defs).await? {
                    self.stats.borrow_mut().claimed += 1;
                    jobs.push(j);
                }
            }
        }
        // The run logs trimmed, now and then.
        let last = self.pruned.borrow().get(s.prefix()).copied().unwrap_or(0);
        if last + 60_000 < now {
            self.pruned.borrow_mut().insert(s.prefix().to_vec(), now);
            for a in &defs {
                let lo = named(s, b'l', &a.name);
                run(&self.db.inner, s, async |t| {
                    let (logs, _) = t.scan(&lo, &prefix_end(&lo), 1000, 2).await?;
                    if logs.len() > RUNS_KEPT {
                        for (k, _) in logs.iter().take(logs.len() - RUNS_KEPT) {
                            t.del(k.clone())?;
                        }
                    }
                    Ok(())
                })
                .await?;
            }
        }
        Ok(())
    }

    /// Claim event `id` (due at `at`) to send it: its next try, held by
    /// this node for `LEASE_MS`. None: done, moved, or dropped (its
    /// automation gone or off, too old, or out of tries).
    async fn claim(&self, s: &Space, at: u64, id: &str, defs: &[Automation]) -> Result<Option<Job>, Error> {
        let now = self.now();
        let (ek, qk) = (event_key(s, id), queue_key(s, at, id));
        let mut dropped = false;
        let r = run(&self.db.inner, s, async |t| {
            dropped = false;
            let Some(b) = t.get(&ek).await? else {
                t.del(qk.clone())?;
                return Ok(None);
            };
            let mut st = from_bytes(&b, "event")?;
            if st["due"].as_u64() != Some(at) {
                // A stale entry of the queue: the event is due elsewhen.
                if st["due"].as_u64().is_some_and(|d| d != at) {
                    t.del(qk.clone())?;
                }
                return Ok(None);
            }
            let name = st["automation"].as_str().unwrap_or("").to_string();
            let attempts = st["attempts"].as_u64().unwrap_or(0) as u32;
            let test = st["event"]["trigger"] == "test";
            let def = defs.iter().find(|a| a.name == name);
            let why = match def {
                None => Some("its automation is gone"),
                Some(a) if !a.enabled && !test => Some("its automation is off"),
                _ if st["born"].as_u64().unwrap_or(0) + EXPIRE_MS < now => Some("not done in three days"),
                _ if attempts >= MAX_ATTEMPTS => Some("out of tries"),
                _ => None,
            };
            if let Some(why) = why {
                t.del(ek.clone())?;
                t.del(qk.clone())?;
                if def.is_some() {
                    let e = json!({"event": id, "trigger": st["event"]["trigger"], "status": "failed", "attempt": attempts, "error": why, "time": iso_time(now)});
                    t.put(run_key(s, &name, now, id), to_bytes(&e))?;
                }
                dropped = true;
                return Ok(None);
            }
            let Some(a) = def else { return Ok(None) };
            st["attempts"] = json!(attempts + 1);
            st["due"] = json!(now + LEASE_MS);
            t.put(ek.clone(), to_bytes(&st))?;
            t.del(qk.clone())?;
            t.put(queue_key(s, now + LEASE_MS, id), Vec::new())?;
            Ok(Some(job_of(s, id, &st, a)))
        })
        .await?;
        if dropped {
            self.stats.borrow_mut().dropped += 1;
        }
        Ok(r)
    }

    /// Record how `job`'s try went (`ms`: how long it took): done, it is
    /// deleted; to try again, it waits; failed, it is given up.
    pub async fn finish(&self, job: &Job, outcome: &Outcome, ms: u64) -> Result<(), Error> {
        let now = self.now();
        let s = &job.space;
        let ek = event_key(s, &job.id);
        let what = run(&self.db.inner, s, async |t| {
            let Some(b) = t.get(&ek).await? else { return Ok(0) };
            let mut st = from_bytes(&b, "event")?;
            let due = st["due"].as_u64().unwrap_or(0);
            let attempts = st["attempts"].as_u64().unwrap_or(1) as u32;
            let mut log = json!({"event": job.id, "trigger": st["event"]["trigger"], "attempt": job.attempt, "ms": ms, "time": iso_time(now)});
            let r = match outcome {
                Outcome::Done(code) => {
                    log["status"] = json!("done");
                    log["httpStatus"] = json!(code);
                    t.del(ek.clone())?;
                    t.del(queue_key(s, due, &job.id))?;
                    1
                }
                Outcome::Retry(e) if attempts < MAX_ATTEMPTS => {
                    let next = now + backoff(attempts);
                    log["status"] = json!("retrying");
                    log["error"] = json!(e);
                    log["nextTry"] = json!(iso_time(next));
                    st["due"] = json!(next);
                    st["lastError"] = json!(e);
                    t.put(ek.clone(), to_bytes(&st))?;
                    t.del(queue_key(s, due, &job.id))?;
                    t.put(queue_key(s, next, &job.id), Vec::new())?;
                    2
                }
                Outcome::Retry(e) | Outcome::Failed(e) => {
                    log["status"] = json!("failed");
                    log["error"] = json!(e);
                    t.del(ek.clone())?;
                    t.del(queue_key(s, due, &job.id))?;
                    3
                }
            };
            t.put(run_key(s, &job.automation, now, &job.id), to_bytes(&log))?;
            Ok(r)
        })
        .await?;
        let mut x = self.stats.borrow_mut();
        match what {
            1 => x.done += 1,
            2 => x.retried += 1,
            3 => x.failed += 1,
            _ => {}
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIN: u64 = 60_000;
    const DAY: u64 = 86_400_000;

    #[test]
    fn crons() {
        // 2026-12-25 is a Friday; 00:00 UTC is day 20,812.
        let fri = 20_812 * DAY;
        assert_eq!(iso_time(fri), "2026-12-25T00:00:00.000Z");
        let c = Cron::parse("0 9 * * 1-5").unwrap();
        assert_eq!(iso_time(c.next_after(fri).unwrap()), "2026-12-25T09:00:00.000Z");
        assert_eq!(iso_time(c.next_after(fri + 9 * 60 * MIN).unwrap()), "2026-12-28T09:00:00.000Z", "past Friday's: Monday's");
        let every15 = Cron::parse("*/15 * * * *").unwrap();
        assert_eq!(every15.next_after(fri + 7 * MIN), Some(fri + 15 * MIN));
        assert_eq!(every15.next_after(fri + 15 * MIN), Some(fri + 30 * MIN), "strictly after");
        let leap = Cron::parse("30 12 29 feb *").unwrap();
        assert_eq!(iso_time(leap.next_after(fri).unwrap()), "2028-02-29T12:30:00.000Z");
        // Both day fields: either.
        let either = Cron::parse("0 0 1 * sun").unwrap();
        assert_eq!(iso_time(either.next_after(fri).unwrap()), "2026-12-27T00:00:00.000Z");
        assert_eq!(Cron::parse("0 0 * * 7").unwrap().next_after(fri), Cron::parse("0 0 * * 0").unwrap().next_after(fri));
        for b in ["", "* * * *", "60 * * * *", "* 24 * * *", "* * 0 * *", "*/0 * * * *", "5-1 * * * *", "* * * foo *", "0 0 31 2 *"] {
            assert!(Cron::parse(b).ok().and_then(|c| c.next_after(fri)).is_none(), "{b}");
        }
    }

    #[test]
    fn definitions() {
        let a = Automation::parse("notify", &json!({"table": "Tasks", "on": "created", "function": "notify"})).unwrap();
        assert_eq!(a.json(), json!({"name": "notify", "table": "Tasks", "on": "created", "function": "notify", "path": "/", "enabled": true}));
        let nested = Automation::parse("notify", &json!({"trigger": {"table": "Tasks", "on": "created"}, "action": {"function": "notify"}})).unwrap();
        assert_eq!(a, nested);
        assert_eq!(Automation::parse("x", &a.json()).unwrap().trigger, a.trigger, "what is answered is taken back");
        let e = Automation::parse("daily", &json!({"every": "1d", "function": "report"})).unwrap();
        assert_eq!(e.next_after(DAY + 5), Some(2 * DAY));
        assert_eq!(Automation::parse("al", &json!({"alarm": "*", "function": "f"})).unwrap().trigger, Trigger::Alarm(None));
        for b in [
            json!({"table": "Tasks", "function": "f"}),
            json!({"table": "Tasks", "on": "matches", "function": "f"}),
            json!({"table": "Tasks", "on": "created"}),
            json!({"table": "Tasks", "on": "created", "function": "Has Caps"}),
            json!({"table": "Tasks", "on": "created", "every": "1h", "function": "f"}),
            json!({"table": "Tasks", "on": "created", "fields": ["A"], "function": "f"}),
            json!({"table": "Tasks", "on": "created", "filter": {"A": {"~": 1}}, "function": "f"}),
            json!({"every": "30s", "function": "f"}),
            json!({"every": "1h", "function": "f", "path": "no-slash"}),
            json!({"table": "T", "on": "created", "webhook": "https://example.com/"}),
            json!({"table": "T", "on": "created", "function": "f", "bogus": 1}),
        ] {
            assert!(Automation::parse("a", &b).is_err(), "{b}");
        }
        assert!(Automation::parse("bad name", &json!({"every": "1h", "function": "f"})).is_err());
    }

    #[test]
    fn what_changed() {
        let a = json!({"_id": "r", "c": 0, "f": {"A": 1, "B": 2}});
        let b = json!({"_id": "r", "c": 0, "f": {"A": 1, "B": 3, "C": 4}});
        assert_eq!(changed(&a, &b), ["B", "C"]);
        assert_eq!(changed(&b, &a), ["B", "C"]);
        assert!(changed(&a, &a).is_empty());
    }
}
