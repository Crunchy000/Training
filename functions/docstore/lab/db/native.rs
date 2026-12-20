//! The calls on the native store (`core/DOCSTORE.md`; matt, 2026-12-20:
//! tables of records and singletons replace SQLite and the MongoDB-style
//! calls).
//!
//! Every call runs on the one log every tenant's databases share, on any
//! node (no lease, no owner: the log's conditional puts order the
//! commits), in the tenant's own space: tenant `T`'s database key `K`
//! (`T.NAME`, or a function's own `FUNC`) is the space (T, K), so no call
//! reaches another tenant's or another database's keys (proven:
//! `core/src/dockeys.rs`).

use alloc::format;
use alloc::vec::Vec;
use serde_json::Value as J;

use crate::fail::Fail;
use crate::wire::Answer;

/// Tenant `t`'s database `key` as a space of the store.
pub fn space(t: &str, key: &str) -> Result<docstore::keys::Space, Fail> {
    docstore::keys::Space::new(t, key).map_err(|e| Fail::new("LAB_BAD_REQUEST", format!("{e:?}")))
}

/// The answer of tables' calls (`rest`): their JSON, shaped.
pub fn tables_answer(r: Result<Vec<J>, (usize, docstore::Error)>, shape: crate::rest::Shape) -> Answer {
    match r {
        Ok(outs) => Answer::Json(crate::rest::shape(shape, outs)),
        Err((i, e)) => answer(i, e),
    }
}

/// Tables' calls on `space`, one transaction (again on a conflict): each
/// call's answer, or the call that failed (from 1 in a batch of several).
pub async fn tables<E: docstore::store::Env>(db: &docstore::log::Db<E>, space: &docstore::keys::Space, calls: &[J]) -> Result<Vec<J>, (usize, docstore::Error)> {
    let mut at = 0usize;
    let r = docstore::docs::run(&db.inner, space, async |t| {
        let mut outs = Vec::with_capacity(calls.len());
        for (i, c) in calls.iter().enumerate() {
            at = i;
            outs.push(docstore::tables::call(t, c).await?);
        }
        Ok(outs)
    })
    .await;
    r.map_err(|e| (if calls.len() > 1 { at + 1 } else { 0 }, e))
}

/// A call on a singleton of `space` (`rest::parse_singleton`): its answer.
pub async fn singleton<E: docstore::store::Env>(objs: &docstore::objects::Objects<E>, space: &docstore::keys::Space, c: &crate::rest::SingletonCall) -> Answer {
    use docstore::objects::{kinds, Answer as When};
    let r = match kinds::from_json(&c.call) {
        Ok(m) => objs.call(space, &c.kind, &c.name, if c.durable { When::Durable } else { When::Memory }, m).await,
        Err(e) => Err(e),
    };
    match r {
        Ok(v) => Answer::Json(v),
        Err(e) => answer(0, e),
    }
}

/// The store's error, as the db task answers it: of call `i` of a batch
/// (from 1; 0: not one of several).
pub fn answer(i: usize, e: docstore::Error) -> Answer {
    use docstore::Error as E;
    let f = |code: &'static str, m: alloc::string::String| {
        let f = Fail::new(code, m);
        Answer::Fail(if i > 0 { f.at(i) } else { f })
    };
    match e {
        // A wrong type for an update (an $inc of a string).
        E::Invalid(m) if ["a non-number", "on a non-array", "cannot traverse", "under a non-object", "cannot set"].iter().any(|w| m.contains(w)) => f("LAB_TYPE", m),
        E::Invalid(m) if m.contains("more than one record") => f("LAB_DUPLICATE", m),
        E::Invalid(m) => f("LAB_INVALID", m),
        E::Duplicate(m) => f("LAB_DUPLICATE", format!("a record with {m} is there already")),
        E::Limit(m) if m.contains("may read") => f("LAB_TOO_LONG", m),
        E::Limit(m) => f("LAB_TOO_BIG", m),
        E::Quota(m) => f("LAB_QUOTA", m),
        E::NotFound(m) => f("LAB_NOT_FOUND", m),
        E::Precondition => f("LAB_INVALID", "the record is no longer at that version".into()),
        E::Corrupt(m) => f("LAB_CORRUPT", m),
        // Certainly not applied: the node's queue for the tenant is full,
        // others' writes kept meeting this one's, or the store refused.
        E::Busy(m) => Answer::Retry(m),
        E::Conflict => Answer::Retry("the call kept meeting others' writes to the same records".into()),
        E::Store(m) => Answer::Retry(format!("the store: {m}")),
        // Maybe applied.
        E::Unknown(m) => Answer::Unknown(format!("the store did not answer the commit in time: {m}")),
    }
}
