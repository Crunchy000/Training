//! Singletons (like Cloudflare's Durable Objects) on the document store: a
//! named piece of state (a JSON value) of a tenant's database, changed only
//! by calls that run one at a time, in order, for each name. The API calls
//! them singletons (matt, 2026-12-20); the code, objects.
//!
//! The db task of the node a call reaches runs it (`/singleton/...`, its
//! `db::rest`): the calls queue on the object, and whoever finds it idle runs the queue: each call
//! in turn on the state the one before left (a call that fails leaves the
//! state as it was), then one transaction writes the final state. So a
//! burst of calls on one object costs one write, and joins the node's group
//! commit with every other write.
//!
//! Each call says when it wants its answer:
//! * [`Answer::Durable`]: once the write that holds it is stored.
//! * [`Answer::Memory`]: as soon as it has run. Faster, but a crash, or a
//!   write that fails, can lose it (the object then reloads what is
//!   stored); for state that can be rebuilt or lost, like presence in a
//!   room or a cache.
//!
//! Routing is not trusted for safety: the transaction read the object's
//! state, so if another node changed it meanwhile (a call misrouted while
//! routes changed) the write conflicts, the object reloads, and the queue
//! runs again on the stored state. Durable answers are therefore always
//! the result of calls applied in one order to the stored state.
//!
//! Each object may hold an alarm (a time); [`Objects::due`] lists the
//! objects whose alarm has come. An automation on the alarms of a kind
//! (`automations`, `{"alarm": KIND, "function": F}`) fires when one comes:
//! the alarm cleared and the event queued in one transaction.
//!
//! Keys: within the database's space, `o` class NUL name NUL for the
//! state, and `a` time (8 bytes, big-endian) class NUL name NUL for an
//! alarm, so the alarms due are one range scan. The transaction is bound
//! to the space like every document call.

use alloc::collections::{BTreeMap, VecDeque};
use alloc::rc::Rc;
use core::cell::RefCell;
use core::future::Future;
use core::pin::Pin;
use core::task::{Context, Poll, Waker};

use serde_json::{json, Value};

use crate::docs::run;
use crate::keys::{self, prefix_end, Space};
use crate::log::Db;
use crate::prelude::*;
use crate::store::Env;
use crate::Error;

/// When a call is answered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Answer {
    /// Once its write is stored.
    Durable,
    /// As soon as it has run (may be lost by a crash or a failed write).
    Memory,
}

/// A call: changes the state (the JSON value; `Null` for a new object) and
/// the alarm, and gives an answer. It sees only its object. An error
/// leaves both as they were.
pub type Method = Box<dyn FnMut(&mut State) -> Result<Value, Error>>;

/// An object's state as a call sees it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct State {
    pub value: Value,
    /// Unix ms at which the object wants a call; None: no alarm.
    pub alarm: Option<u64>,
    /// The time the call runs at, unix ms (for rate limits, leases).
    pub now: u64,
}

#[derive(Default, Debug, Clone, Copy)]
pub struct ObjectStats {
    pub calls: u64,
    /// Writes (each holding one or more calls).
    pub writes: u64,
    /// Writes refused because the stored state had changed.
    pub conflicts: u64,
    pub reloads: u64,
}

struct Call {
    method: Method,
    mode: Answer,
    slot: Rc<RefCell<Slot>>,
}

#[derive(Default)]
struct Slot {
    answer: Option<Result<Value, Error>>,
    waker: Option<Waker>,
}

struct Object {
    /// What is stored: (value, alarm), once loaded.
    stored: Option<(Value, Option<u64>)>,
    queue: VecDeque<Call>,
    running: bool,
}

/// The objects of one node, for every tenant.
pub struct Objects<E: Env> {
    db: Db<E>,
    live: RefCell<BTreeMap<Vec<u8>, Rc<RefCell<Object>>>>,
    pub stats: RefCell<ObjectStats>,
}

pub(crate) fn object_key(space: &Space, class: &str, name: &str) -> Vec<u8> {
    let mut k = space.kind_prefix(b'o');
    k.extend_from_slice(class.as_bytes());
    k.push(0);
    k.extend_from_slice(name.as_bytes());
    k.push(0);
    k
}

pub(crate) fn alarm_key(space: &Space, at: u64, class: &str, name: &str) -> Vec<u8> {
    let mut k = space.kind_prefix(b'a');
    k.extend_from_slice(&at.to_be_bytes());
    k.extend_from_slice(class.as_bytes());
    k.push(0);
    k.extend_from_slice(name.as_bytes());
    k.push(0);
    k
}

pub(crate) fn decode(b: &[u8]) -> Result<(Value, Option<u64>), Error> {
    let v: Value = serde_json::from_slice(b).map_err(|e| Error::Corrupt(format!("object: {e}")))?;
    Ok((v["state"].clone(), v["alarm"].as_u64()))
}

impl<E: Env> Objects<E> {
    pub fn new(db: Db<E>) -> Objects<E> {
        Objects { db, live: RefCell::new(BTreeMap::new()), stats: RefCell::new(ObjectStats::default()) }
    }

    fn object(&self, key: &[u8]) -> Rc<RefCell<Object>> {
        self.live.borrow_mut().entry(key.to_vec()).or_insert_with(|| Rc::new(RefCell::new(Object { stored: None, queue: VecDeque::new(), running: false }))).clone()
    }

    /// Forget objects that have nothing queued (memory; they reload).
    pub fn evict_idle(&self) {
        self.live.borrow_mut().retain(|_, o| {
            let o = o.borrow();
            o.running || !o.queue.is_empty()
        });
    }

    /// Run `method` on object `class`/`name` of `space`, after every call
    /// queued on it before.
    pub async fn call(&self, space: &Space, class: &str, name: &str, mode: Answer, method: Method) -> Result<Value, Error> {
        keys::check_name("object class", class)?;
        keys::check_name("object", name)?;
        let key = object_key(space, class, name);
        let obj = self.object(&key);
        let slot = Rc::new(RefCell::new(Slot::default()));
        obj.borrow_mut().queue.push_back(Call { method, mode, slot: slot.clone() });
        self.stats.borrow_mut().calls += 1;
        loop {
            if let Some(a) = slot.borrow_mut().answer.take() {
                return a;
            }
            let idle = !obj.borrow().running;
            if idle {
                obj.borrow_mut().running = true;
                let r = self.run_queue(space, class, name, &key, &obj).await;
                obj.borrow_mut().running = false;
                // Someone may have queued meanwhile: let the first lead.
                if let Some(c) = obj.borrow().queue.front() {
                    if let Some(w) = c.slot.borrow_mut().waker.take() {
                        w.wake();
                    }
                }
                if let Err(e) = r {
                    if let Some(a) = slot.borrow_mut().answer.take() {
                        return a;
                    }
                    return Err(e);
                }
                continue;
            }
            Wait(slot.clone(), false).await;
        }
    }

    /// Run everything queued on the object now, write the state once,
    /// answer.
    async fn run_queue(&self, space: &Space, class: &str, name: &str, key: &[u8], obj: &Rc<RefCell<Object>>) -> Result<(), Error> {
        let mut calls: Vec<Call> = obj.borrow_mut().queue.drain(..).collect();
        if calls.is_empty() {
            return Ok(());
        }
        let env = &*self.db.inner.tree.env;
        let answer = |c: &Call, a: Result<Value, Error>| {
            let mut s = c.slot.borrow_mut();
            s.answer = Some(a);
            if let Some(w) = s.waker.take() {
                w.wake();
            }
        };
        for _attempt in 0..20 {
            let mut tx = self.db.begin(space.clone());
            // The stored state: from memory, but read through the
            // transaction either way, so the write conflicts if it changed.
            let got = tx.get(key).await;
            let stored = match got {
                Ok(Some(b)) => decode(&b),
                Ok(None) => Ok((Value::Null, None)),
                Err(e) => Err(e),
            };
            let stored = match stored {
                Ok(s) => s,
                Err(e) => {
                    for c in calls.drain(..) {
                        answer(&c, Err(e.clone()));
                    }
                    return Err(e);
                }
            };
            if obj.borrow().stored.as_ref() != Some(&stored) {
                if obj.borrow().stored.is_some() {
                    self.stats.borrow_mut().reloads += 1;
                }
                obj.borrow_mut().stored = Some(stored.clone());
            }
            let now = env.unix_ms();
            let mut st = State { value: stored.0.clone(), alarm: stored.1, now };
            let mut answers = Vec::with_capacity(calls.len());
            for c in calls.iter_mut() {
                let mut next = st.clone();
                let a = (c.method)(&mut next);
                if a.is_ok() {
                    st = next;
                }
                answers.push(a);
            }
            // Memory answers go now (once; a rerun after a conflict does
            // not answer them again).
            for (c, a) in calls.iter().zip(answers.iter()) {
                if c.mode == Answer::Memory && c.slot.borrow().answer.is_none() {
                    answer(c, a.clone());
                }
            }
            let new = (st.value.clone(), st.alarm);
            if new == stored {
                // Nothing changed: answered as of the stored state.
                for (c, a) in calls.iter().zip(answers) {
                    if c.mode == Answer::Durable {
                        answer(c, a);
                    }
                }
                return Ok(());
            }
            let w: Result<(), Error> = (|| {
                if let Some(at) = stored.1 {
                    tx.del(alarm_key(space, at, class, name))?;
                }
                if new.0.is_null() && new.1.is_none() {
                    tx.del(key.to_vec())?;
                } else {
                    let body = serde_json::to_vec(&json!({"state": new.0, "alarm": new.1})).map_err(|e| Error::Invalid(format!("{e}")))?;
                    tx.put(key.to_vec(), body)?;
                }
                if let Some(at) = new.1 {
                    tx.put(alarm_key(space, at, class, name), Vec::new())?;
                }
                Ok(())
            })();
            let r = match w {
                Ok(()) => tx.commit().await.map(|_| ()),
                Err(e) => Err(e),
            };
            match r {
                Ok(()) => {
                    self.stats.borrow_mut().writes += 1;
                    obj.borrow_mut().stored = Some(new);
                    for (c, a) in calls.iter().zip(answers) {
                        if c.mode == Answer::Durable {
                            answer(c, a);
                        }
                    }
                    return Ok(());
                }
                Err(Error::Conflict) => {
                    // Changed elsewhere: reload and run the calls again.
                    self.stats.borrow_mut().conflicts += 1;
                    obj.borrow_mut().stored = None;
                    env.sleep_ms(env.random() % 5).await;
                }
                Err(e) => {
                    obj.borrow_mut().stored = None;
                    for c in calls.drain(..) {
                        if c.mode == Answer::Durable {
                            answer(&c, Err(e.clone()));
                        }
                    }
                    return Err(e);
                }
            }
        }
        for c in calls.drain(..) {
            if c.mode == Answer::Durable {
                answer(&c, Err(Error::Conflict));
            }
        }
        Ok(())
    }

    /// The stored state of an object (a read, not a call: it does not wait
    /// for calls queued on it).
    pub async fn peek(&self, space: &Space, class: &str, name: &str) -> Result<State, Error> {
        keys::check_name("object class", class)?;
        keys::check_name("object", name)?;
        let key = object_key(space, class, name);
        let mut tx = self.db.begin(space.clone());
        let (value, alarm) = match tx.get(&key).await? {
            Some(b) => decode(&b)?,
            None => (Value::Null, None),
        };
        Ok(State { value, alarm, now: self.db.inner.tree.env.unix_ms() })
    }

    /// Objects of `space` whose alarm is at or before `now`: (class, name,
    /// alarm), earliest first, at most `max`.
    pub async fn due(&self, space: &Space, now: u64, max: usize) -> Result<Vec<(String, String, u64)>, Error> {
        let lo = space.kind_prefix(b'a');
        let mut hi = lo.clone();
        hi.extend_from_slice(&now.saturating_add(1).to_be_bytes());
        let end = prefix_end(&lo);
        let hi = if hi > end { end } else { hi };
        let (hits, _) = run(&self.db.inner, space, async |t| t.scan(&lo, &hi, max, 1).await).await?;
        let mut out = Vec::new();
        for (k, _) in hits {
            let rest = &k[lo.len()..];
            if rest.len() < 10 {
                return Err(Error::Corrupt("an alarm key".into()));
            }
            let mut at = [0u8; 8];
            at.copy_from_slice(&rest[..8]);
            let mut parts = rest[8..].split(|b| *b == 0);
            let class = String::from_utf8_lossy(parts.next().unwrap_or_default()).into_owned();
            let name = String::from_utf8_lossy(parts.next().unwrap_or_default()).into_owned();
            out.push((class, name, u64::from_be_bytes(at)));
        }
        Ok(out)
    }
}

/// Waits for an answer, or for a wake (the runner stepping down: this one
/// may run the queue next).
struct Wait(Rc<RefCell<Slot>>, bool);

impl Future for Wait {
    type Output = ();
    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        if self.1 || self.0.borrow().answer.is_some() {
            return Poll::Ready(());
        }
        self.0.borrow_mut().waker = Some(cx.waker().clone());
        self.1 = true;
        Poll::Pending
    }
}

/// Ready-made methods: the common uses.
pub mod kinds {
    use super::*;

    fn int(v: &Value, f: &str) -> i64 {
        v[f].as_i64().unwrap_or(0)
    }

    /// A counter: add `n` (0 reads it); the new value.
    pub fn counter_add(n: i64) -> Method {
        Box::new(move |s: &mut State| {
            let v = int(&s.value, "n").checked_add(n).ok_or_else(|| Error::Invalid("counter overflow".into()))?;
            s.value = json!({ "n": v });
            Ok(json!(v))
        })
    }

    /// A sequence: the next number, from 1, never given twice (with
    /// [`Answer::Durable`]).
    pub fn sequence_next() -> Method {
        counter_add(1)
    }

    /// A token bucket: `capacity` tokens, `per_s` added a second; take
    /// `cost` if there are that many. {"allowed", "remaining"}.
    pub fn rate_limit(capacity: u64, per_s: u64, cost: u64) -> Method {
        Box::new(move |s: &mut State| {
            let last = s.value["t"].as_u64().unwrap_or(s.now);
            let had = s.value["tokens"].as_u64().unwrap_or(capacity * 1000);
            // Milli-tokens, so a slow rate still refills between calls.
            let add = s.now.saturating_sub(last).saturating_mul(per_s);
            let have = had.saturating_add(add).min(capacity * 1000);
            let allowed = have >= cost * 1000;
            let left = if allowed { have - cost * 1000 } else { have };
            s.value = json!({ "tokens": left, "t": s.now.max(last) });
            Ok(json!({ "allowed": allowed, "remaining": left / 1000 }))
        })
    }

    /// A lock with a lease: `holder` takes it for `lease_ms` if it is free,
    /// expired, or already theirs (renewing). {"ok", "holder", "until"}.
    pub fn lock_acquire(holder: String, lease_ms: u64) -> Method {
        Box::new(move |s: &mut State| {
            let cur = s.value["holder"].as_str().map(String::from);
            let until = s.value["until"].as_u64().unwrap_or(0);
            let free = cur.is_none() || until <= s.now || cur.as_deref() == Some(holder.as_str());
            if free {
                let u = s.now.saturating_add(lease_ms);
                s.value = json!({ "holder": holder, "until": u });
                return Ok(json!({ "ok": true, "holder": holder, "until": u }));
            }
            Ok(json!({ "ok": false, "holder": cur, "until": until }))
        })
    }

    /// Give the lock back, if `holder` has it. {"ok"}.
    pub fn lock_release(holder: String) -> Method {
        Box::new(move |s: &mut State| {
            if s.value["holder"].as_str() == Some(holder.as_str()) {
                s.value = Value::Null;
                return Ok(json!({ "ok": true }));
            }
            Ok(json!({ "ok": false }))
        })
    }

    /// Merge `patch` into the state (an object): per-room state, presence.
    pub fn merge(patch: Value) -> Method {
        Box::new(move |s: &mut State| {
            let Value::Object(p) = &patch else { return Err(Error::Invalid("a patch is an object".into())) };
            if !s.value.is_object() {
                s.value = json!({});
            }
            if let Value::Object(m) = &mut s.value {
                for (k, v) in p {
                    if v.is_null() {
                        m.remove(k);
                    } else {
                        m.insert(k.clone(), v.clone());
                    }
                }
            }
            Ok(s.value.clone())
        })
    }

    /// Your own state change, as document update operators (`$set`,
    /// `$inc`, `$push`, ...) on the state (an object), applied only if the
    /// state matches `when` (a filter; None: always). {"applied", "state"}.
    pub fn apply(update: Value, when: Option<Value>) -> Method {
        Box::new(move |s: &mut State| {
            if !s.value.is_object() {
                s.value = json!({});
            }
            if let Some(w) = &when {
                // (What a request sent into it is a value, or refused.)
                crate::query::check_named(w)?;
                let f = crate::query::parse_filter(w)?;
                if !crate::query::matches(&f, &s.value) {
                    return Ok(json!({ "applied": false, "state": s.value }));
                }
            }
            s.value = crate::query::apply_update(&s.value, &update, false)?;
            Ok(json!({ "applied": true, "state": s.value }))
        })
    }

    /// Set (or with None clear) the object's alarm.
    pub fn set_alarm(at: Option<u64>) -> Method {
        Box::new(move |s: &mut State| {
            s.alarm = at;
            Ok(json!(at))
        })
    }

    /// The state as it is, in turn with the other calls (it writes
    /// nothing). {"state", "alarm"}.
    pub fn get() -> Method {
        Box::new(|s: &mut State| Ok(json!({ "state": s.value, "alarm": s.alarm })))
    }

    /// A call as JSON (the db task's `/singleton/...`): `{"op", ...}` with `op`
    /// one of add {n}, next, take {capacity, perSecond, cost}, acquire
    /// {holder, leaseMs}, release {holder}, merge {patch}, apply {update,
    /// when}, setAlarm {at} and get.
    pub fn from_json(c: &Value) -> Result<Method, Error> {
        let bad = |m: &str| Error::Invalid(m.into());
        let u = |k: &str| c.get(k).and_then(|v| v.as_u64());
        let s = |k: &str| c.get(k).and_then(|v| v.as_str()).map(String::from);
        Ok(match c.get("op").and_then(|v| v.as_str()).unwrap_or("") {
            "add" => counter_add(c.get("n").map_or(Some(1), |v| v.as_i64()).ok_or_else(|| bad("add takes n, a whole number"))?),
            "next" => sequence_next(),
            "take" => {
                let cap = u("capacity").filter(|n| *n > 0 && *n <= 1 << 40).ok_or_else(|| bad("take gives capacity, a number of 1 or more"))?;
                let per = u("perSecond").filter(|n| *n <= 1 << 40).ok_or_else(|| bad("take gives perSecond, a number"))?;
                let cost = c.get("cost").map_or(Some(1), |v| v.as_u64()).filter(|n| *n <= cap).ok_or_else(|| bad("take's cost is a number, at most its capacity"))?;
                rate_limit(cap, per, cost)
            }
            "acquire" => lock_acquire(s("holder").ok_or_else(|| bad("acquire gives holder"))?, u("leaseMs").ok_or_else(|| bad("acquire gives leaseMs"))?),
            "release" => lock_release(s("holder").ok_or_else(|| bad("release gives holder"))?),
            "merge" => merge(c.get("patch").cloned().ok_or_else(|| bad("merge gives patch, an object"))?),
            "apply" => apply(c.get("update").cloned().ok_or_else(|| bad("apply gives update"))?, c.get("when").filter(|w| !w.is_null()).cloned()),
            "setAlarm" => set_alarm(match c.get("at") {
                None | Some(Value::Null) => None,
                Some(v) => Some(v.as_u64().ok_or_else(|| bad("setAlarm takes at, unix ms, or null"))?),
            }),
            "get" => get(),
            op => return Err(Error::Invalid(format!("{op:?} is not a singleton's call (add, next, take, acquire, release, merge, apply, setAlarm, get)"))),
        })
    }
}
