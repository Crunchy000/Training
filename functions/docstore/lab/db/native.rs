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
    docstore::keys::Space::new(t, key).map_err(|e| Fail::new("LEMMAS_BAD_REQUEST", format!("{e:?}")))
}

/// The answer of tables' calls (`rest`): their JSON, shaped.
pub fn tables_answer(r: Result<Vec<J>, (usize, docstore::Error)>, shape: crate::rest::Shape) -> Answer {
    match r {
        Ok(outs) if shape == crate::rest::Shape::File => Answer::File(crate::rest::shape(shape, outs)),
        Ok(outs) => Answer::Json(crate::rest::shape(shape, outs)),
        Err((i, e)) => answer(i, e),
    }
}

/// Tables' calls on `space`, one transaction (again on a conflict): each
/// call's answer, or the call that failed (from 1 in a batch of several).
pub async fn tables<E: docstore::store::Env>(db: &docstore::log::Db<E>, space: &docstore::keys::Space, calls: &[J]) -> Result<Vec<J>, (usize, docstore::Error)> {
    tables_by(db, space, calls, None).await
}

/// `tables`, from `by`: who the calls are from (`fn:NAME`, a function;
/// `key:NAME`, a request a tenant's key signed; `account:HEX`, a person's
/// grant), kept on the records they make and change (`docstore::details`).
pub async fn tables_by<E: docstore::store::Env>(db: &docstore::log::Db<E>, space: &docstore::keys::Space, calls: &[J], by: Option<&str>) -> Result<Vec<J>, (usize, docstore::Error)> {
    let mut at = 0usize;
    let r = docstore::docs::run(&db.inner, space, async |t| {
        t.by = by.map(alloc::string::String::from);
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
        E::Invalid(m) if ["a non-number", "on a non-array", "cannot traverse", "under a non-object", "cannot set"].iter().any(|w| m.contains(w)) => f("LEMMAS_TYPE", m),
        E::Invalid(m) if m.contains("more than one record") => f("LEMMAS_DUPLICATE", m),
        E::Invalid(m) => f("LEMMAS_INVALID", m),
        E::Duplicate(m) => f("LEMMAS_DUPLICATE", format!("a record with {m} is there already")),
        E::Rule(m) => f("LEMMAS_RULE", m),
        E::Limit(m) if m.contains("may read") => f("LEMMAS_TOO_LONG", m),
        E::Limit(m) => f("LEMMAS_TOO_BIG", m),
        E::Quota(m) => f("LEMMAS_QUOTA", m),
        E::NotFound(m) => f("LEMMAS_NOT_FOUND", m),
        E::Condition(m) => f("LEMMAS_CONDITION", m),
        E::Precondition => f("LEMMAS_INVALID", "the record is no longer at that version".into()),
        E::Corrupt(m) => f("LEMMAS_CORRUPT", m),
        // Certainly not applied: the node's queue for the tenant is full,
        // others' writes kept meeting this one's, or the store refused.
        E::Busy(m) => Answer::Retry(m),
        E::Conflict => Answer::Retry("the call kept meeting others' writes to the same records".into()),
        E::Store(m) => Answer::Retry(format!("the store: {m}")),
        // Maybe applied.
        E::Unknown(m) => Answer::Unknown(format!("the store did not answer the commit in time: {m}")),
    }
}

/// A snapshot call (`admin::Snap`) on `space`; a restore is onto `to`.
pub async fn snap<E: docstore::store::Env>(db: &docstore::log::Db<E>, space: &docstore::keys::Space, to: &docstore::keys::Space, what: &crate::admin::Snap) -> Answer {
    use crate::admin::Snap;
    use docstore::snapshots as s;
    use docstore::Error as E;
    let r = match what {
        Snap::Take(name) => {
            // No name: one from the time, s20261220-101500.
            let name = name.clone().unwrap_or_else(|| {
                let d: alloc::string::String = docstore::tables::iso_time(db.inner.tree.env.unix_ms()).chars().filter(char::is_ascii_digit).collect();
                format!("s{}-{}", &d[..8], &d[8..14])
            });
            s::take(&db.inner, space, &name).await.map(|i| i.json())
        }
        // With the restore that holds the database, if one does.
        Snap::List => match (s::list(&db.inner, space).await, s::held(&db.inner, space).await) {
            (Ok(l), Ok(held)) => {
                let mut j = serde_json::json!({"snapshots": l.iter().map(s::Info::json).collect::<Vec<_>>()});
                if let Some(h) = held {
                    j["restoring"] = h;
                }
                Ok(j)
            }
            (Err(e), _) | (_, Err(e)) => Err(e),
        },
        Snap::Unlock => s::unlock(&db.inner, space).await.map(|was| serde_json::json!({"unlocked": was})),
        Snap::Delete(name) => s::delete(&db.inner, space, name).await.map(|()| serde_json::json!({"deleted": true, "name": name})),
        Snap::Parquet(name) => s::parquet(&db.inner, space, name, s::PARQUET_BYTES).await,
        Snap::Restore(from) => s::restore(&db.inner, space, from, to).await.map(|r| r.json()),
    };
    match r {
        Ok(j) => Answer::Json(j),
        Err(E::Duplicate(m)) => Answer::Fail(Fail::new("LEMMAS_DUPLICATE", format!("a snapshot with {m} is there already"))),
        Err(E::Limit(m)) if m.contains("snapshots") => Answer::Fail(Fail::new("LEMMAS_QUOTA", m)),
        Err(E::Conflict) => Answer::Retry("the store was compacted under the copy, or others' writes kept meeting the restore's: try again".into()),
        Err(e) => answer(0, e),
    }
}

/// A database deleted, and its snapshots: the entries and snapshots there
/// were.
pub async fn drop_database<E: docstore::store::Env>(db: &docstore::log::Db<E>, space: &docstore::keys::Space) -> Result<(u64, u64), docstore::Error> {
    let entries = db.drop_database(space).await?;
    let snaps = docstore::snapshots::delete_all(&db.inner, space).await?;
    Ok((entries, snaps))
}
