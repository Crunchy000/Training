//! Collections of JSON documents on the keyspace: MongoDB-style insert,
//! find, update, delete, count, secondary indexes (unique and multikey)
//! and multi-document transactions, each within one tenant's database
//! (a [`Space`]: every key a call builds is the space's, and the
//! transaction refuses any other).
//!
//! Every operation runs in a transaction, so its index entries change with
//! its documents in one record, and the planner's reads (the index range
//! it walked, each document it fetched) are what the commit checks for
//! conflicts.

use alloc::collections::BTreeSet;
use alloc::rc::Rc;

use serde_json::{json, Map, Value};

use crate::keys::{self, prefix_end, type_rank, Space};
use crate::log::{Db, Inner, Txn};
use crate::prelude::*;
use crate::query::{self, Cond, Filter};
use crate::store::Env;
use crate::Error;

#[derive(Debug, Clone, PartialEq)]
pub struct IndexSpec {
    pub name: String,
    pub field: String,
    pub unique: bool,
    /// Usable by queries (false while it is being built).
    pub ready: bool,
    /// Some document had an array here: range bounds may not be intersected.
    pub multikey: bool,
}

#[derive(Debug, Clone, Default)]
pub struct Catalog {
    pub indexes: Vec<IndexSpec>,
}

impl Catalog {
    fn to_json(&self) -> Vec<u8> {
        let ix: Vec<Value> = self
            .indexes
            .iter()
            .map(|i| json!({"name": i.name, "field": i.field, "unique": i.unique, "ready": i.ready, "multikey": i.multikey}))
            .collect();
        serde_json::to_vec(&json!({ "indexes": ix })).unwrap()
    }
    fn from_json(b: &[u8]) -> Result<Catalog, Error> {
        let v: Value = serde_json::from_slice(b).map_err(|e| Error::Corrupt(format!("catalog: {e}")))?;
        let mut c = Catalog::default();
        for i in v["indexes"].as_array().into_iter().flatten() {
            c.indexes.push(IndexSpec {
                name: i["name"].as_str().unwrap_or_default().into(),
                field: i["field"].as_str().unwrap_or_default().into(),
                unique: i["unique"].as_bool().unwrap_or(false),
                ready: i["ready"].as_bool().unwrap_or(false),
                multikey: i["multikey"].as_bool().unwrap_or(false),
            });
        }
        Ok(c)
    }
}

#[derive(Debug, Clone, Default)]
pub struct FindOpts {
    pub sort: Option<Value>,
    pub skip: usize,
    pub limit: Option<usize>,
    pub projection: Option<Value>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct UpdateResult {
    pub matched: u64,
    pub modified: u64,
    pub upserted_id: Option<Value>,
}

/// How a query ran.
#[derive(Debug, Clone, Default)]
pub struct Explain {
    pub plan: String,
    pub index_keys: usize,
    pub docs_examined: usize,
    pub returned: usize,
}

/// A 24-hex-digit id like MongoDB's ObjectId: seconds, random, counter, so
/// ids made on one node sort roughly by time.
pub fn new_object_id<E: Env>(env: &E) -> Value {
    let secs = (env.unix_ms() / 1000) as u32;
    let r = env.random();
    Value::String(format!("{:08x}{:016x}", secs, r))
}

enum Plan {
    Ids(Vec<Value>),
    Range { lo: Vec<u8>, hi: Vec<u8> },
    Index { spec: IndexSpec, ranges: Vec<(Vec<u8>, Vec<u8>)>, covered: bool },
}

impl Plan {
    fn describe(&self) -> String {
        match self {
            Plan::Ids(v) => format!("IDS({})", v.len()),
            Plan::Range { .. } => "SCAN(_id)".into(),
            Plan::Index { spec, ranges, covered } => format!("IXSCAN({}, {} ranges{})", spec.name, ranges.len(), if *covered { ", covered" } else { "" }),
        }
    }
}

/// Key bounds, within the prefix `p`, for the values the conditions on one
/// path allow; None if they cannot be turned into ranges. The bool: every
/// condition was used (the ranges are exact, not a superset).
fn bounds(p: &[u8], conds: &[&Cond], multikey: bool) -> Option<(Vec<(Vec<u8>, Vec<u8>)>, bool)> {
    let at = |v: &Value| {
        let mut k = p.to_vec();
        keys::enc_value(&mut k, v);
        k
    };
    let scalar = |v: &Value| !v.is_array();
    // Equality first, then $in, then a range.
    for c in conds {
        if let Cond::Eq(v) = c {
            if scalar(v) {
                let k = at(v);
                return Some((vec![(k.clone(), prefix_end(&k))], conds.len() == 1));
            }
        }
    }
    for c in conds {
        if let Cond::In(vs) = c {
            if vs.iter().all(scalar) {
                let mut keys: Vec<Vec<u8>> = vs.iter().map(at).collect();
                keys.sort();
                keys.dedup();
                return Some((keys.into_iter().map(|k| { let e = prefix_end(&k); (k, e) }).collect(), conds.len() == 1));
            }
        }
    }
    let mut lo: Option<(Vec<u8>, u8)> = None;
    let mut hi: Option<(Vec<u8>, u8)> = None;
    let mut used = 0;
    for c in conds {
        match c {
            Cond::Gt(v) | Cond::Gte(v) if lo.is_none() && scalar(v) => {
                let k = at(v);
                lo = Some((if matches!(c, Cond::Gt(_)) { prefix_end(&k) } else { k }, type_rank(v)));
                used += 1;
            }
            Cond::Lt(v) | Cond::Lte(v) if hi.is_none() && scalar(v) => {
                let k = at(v);
                hi = Some((if matches!(c, Cond::Lte(_)) { prefix_end(&k) } else { k }, type_rank(v)));
                used += 1;
            }
            _ => {}
        }
    }
    // A multikey index cannot intersect two bounds ([1, 10] is $gt 5 and
    // $lt 8 by different elements): use one, check the other on the doc.
    if multikey && lo.is_some() && hi.is_some() {
        hi = None;
        used -= 1;
    }
    let bracket = |t: u8, end: bool| {
        let mut k = p.to_vec();
        k.push(if end { t + 1 } else { t });
        k
    };
    match (lo, hi) {
        (Some((l, t1)), Some((h, t2))) if t1 == t2 => Some((vec![(l, h)], used == conds.len())),
        (Some((l, t)), None) => Some((vec![(l, bracket(t, true))], used == conds.len())),
        (None, Some((h, t))) => Some((vec![(bracket(t, false), h)], used == conds.len())),
        _ => None,
    }
}

fn plan(sp: &Space, cat: &Catalog, coll: &str, f: &Filter, sort: &query::SortSpec) -> Plan {
    let conds = query::top_conds(f);
    let all_top = match f {
        Filter::And(fs) => fs.iter().all(|x| matches!(x, Filter::Field(..))),
        _ => false,
    };
    let on = |path: &str| conds.iter().filter(|(p, _)| *p == path).map(|(_, c)| *c).collect::<Vec<_>>();
    let id_conds = on("_id");
    for c in &id_conds {
        match c {
            Cond::Eq(v) if !v.is_array() => return Plan::Ids(vec![v.clone()]),
            Cond::In(vs) if vs.iter().all(|v| !v.is_array()) => return Plan::Ids(vs.clone()),
            _ => {}
        }
    }
    // Index candidates: (rank, matches sort, plan).
    let mut best: Option<(u8, bool, Plan)> = None;
    for spec in cat.indexes.iter().filter(|i| i.ready) {
        let cs = on(&spec.field);
        if cs.is_empty() {
            continue;
        }
        let Some((ranges, exact)) = bounds(&sp.index_prefix(coll, &spec.name), &cs, spec.multikey) else { continue };
        let rank = if cs.iter().any(|c| matches!(c, Cond::Eq(_))) {
            3
        } else if cs.iter().any(|c| matches!(c, Cond::In(_))) {
            2
        } else {
            1
        };
        let sorted = sort.len() == 1 && sort[0].0 == spec.field && sort[0].1 == 1 && ranges.len() == 1;
        let covered = exact && all_top && conds.iter().all(|(p, _)| *p == spec.field);
        let cand = (rank, sorted, Plan::Index { spec: spec.clone(), ranges, covered });
        if best.as_ref().is_none_or(|b| (cand.0, cand.1) > (b.0, b.1)) {
            best = Some(cand);
        }
    }
    let pfx = sp.doc_prefix(coll);
    let id_range = if id_conds.is_empty() { None } else { bounds(&pfx, &id_conds, false) };
    match (best, id_range) {
        (Some((r, _, p)), _) if r >= 2 => p,
        (_, Some((mut rs, _))) => {
            let (lo, hi) = rs.remove(0);
            Plan::Range { lo, hi }
        }
        (Some((_, _, p)), None) => p,
        (None, None) => Plan::Range { hi: prefix_end(&pfx), lo: pfx },
    }
}

/// Does the plan yield documents in the order of `sort`?
fn plan_sorted(p: &Plan, sort: &query::SortSpec) -> bool {
    if sort.is_empty() {
        return true;
    }
    match p {
        Plan::Range { .. } => sort.len() == 1 && sort[0] == ("_id".to_string(), 1),
        Plan::Index { spec, ranges, .. } => sort.len() == 1 && sort[0].0 == spec.field && sort[0].1 == 1 && ranges.len() == 1,
        Plan::Ids(v) => v.len() <= 1,
    }
}

fn parse_doc(b: &[u8]) -> Result<Value, Error> {
    serde_json::from_slice(b).map_err(|e| Error::Corrupt(format!("document: {e}")))
}

/// The index keys of a document: one per distinct value at the path (each
/// element of an array), null when missing.
fn index_keys(sp: &Space, coll: &str, spec: &IndexSpec, doc: &Value, id: &Value) -> (Vec<(Vec<u8>, Value)>, bool) {
    let vals = query::resolve(doc, &spec.field);
    let mut multikey = false;
    let mut out: Vec<Value> = Vec::new();
    for v in &vals {
        match v {
            Value::Array(a) => {
                multikey = true;
                if a.is_empty() {
                    out.push(Value::Null);
                }
                out.extend(a.iter().cloned());
            }
            v => out.push((*v).clone()),
        }
    }
    if out.is_empty() {
        out.push(Value::Null);
    }
    let mut keys: Vec<(Vec<u8>, Value)> = out
        .into_iter()
        .map(|v| {
            let mut k = sp.index_prefix(coll, &spec.name);
            keys::enc_value(&mut k, &v);
            keys::enc_value(&mut k, id);
            (k, v)
        })
        .collect();
    keys.sort_by(|a, b| a.0.cmp(&b.0));
    keys.dedup_by(|a, b| a.0 == b.0);
    (keys, multikey)
}

impl<E: Env> Txn<E> {
    /// The database this transaction is for.
    fn sp(&self) -> Result<&Space, Error> {
        self.space.as_ref().ok_or_else(|| Error::Invalid("a document call outside a database".into()))
    }
}

impl<E: Env> Txn<E> {
    pub async fn catalog(&mut self, coll: &str) -> Result<Catalog, Error> {
        match self.get(&self.sp()?.catalog_key(coll)).await? {
            Some(b) => Catalog::from_json(&b),
            None => Ok(Catalog::default()),
        }
    }

    fn put_catalog(&mut self, coll: &str, c: &Catalog) -> Result<(), Error> {
        let k = self.sp()?.catalog_key(coll);
        self.put(k, c.to_json())
    }

    /// Write (or delete, `new` None) a document and its index entries.
    pub(crate) async fn write_doc(&mut self, coll: &str, cat: &mut Catalog, id: &Value, old: Option<&Value>, new: Option<&Value>) -> Result<(), Error> {
        let mut cat_changed = false;
        for spec in cat.indexes.iter_mut() {
            let sp = self.sp()?.clone();
            let (old_k, _) = old.map_or((Vec::new(), false), |d| index_keys(&sp, coll, spec, d, id));
            let (new_k, mk) = new.map_or((Vec::new(), false), |d| index_keys(&sp, coll, spec, d, id));
            let old_set: BTreeSet<&Vec<u8>> = old_k.iter().map(|(k, _)| k).collect();
            let new_set: BTreeSet<&Vec<u8>> = new_k.iter().map(|(k, _)| k).collect();
            for (k, _) in &old_k {
                if !new_set.contains(k) {
                    self.del(k.clone())?;
                }
            }
            let id_json = serde_json::to_vec(id).map_err(|e| Error::Invalid(format!("{e}")))?;
            for (k, v) in &new_k {
                if old_set.contains(k) {
                    continue;
                }
                if spec.unique && !v.is_null() {
                    let mut p = self.sp()?.index_prefix(coll, &spec.name);
                    keys::enc_value(&mut p, v);
                    let (hits, _) = self.scan(&p, &prefix_end(&p), 2, 1).await?;
                    if hits.iter().any(|(_, other)| other.as_slice() != id_json.as_slice()) {
                        return Err(Error::Duplicate(format!("{} = {} in index {}", spec.field, v, spec.name)));
                    }
                }
                self.put(k.clone(), id_json.clone())?;
            }
            if mk && !spec.multikey {
                spec.multikey = true;
                cat_changed = true;
            }
        }
        if cat_changed {
            self.put_catalog(coll, cat)?;
        }
        let k = self.sp()?.doc_key(coll, id);
        match new {
            Some(d) => self.put(k, serde_json::to_vec(d).map_err(|e| Error::Invalid(format!("{e}")))?),
            None => self.del(k),
        }
    }

    pub async fn insert_one(&mut self, coll: &str, doc: Value) -> Result<Value, Error> {
        let Value::Object(mut m) = doc else { return Err(Error::Invalid("a document is an object".into())) };
        let id = match m.get("_id") {
            Some(Value::Array(_)) => return Err(Error::Invalid("_id may not be an array".into())),
            Some(v) => v.clone(),
            None => {
                let id = new_object_id(&*self.db().tree.env);
                let mut n = Map::new();
                n.insert("_id".into(), id.clone());
                n.extend(m);
                m = n;
                id
            }
        };
        let doc = Value::Object(m);
        let mut cat = self.catalog(coll).await?;
        if self.get(&self.sp()?.doc_key(coll, &id)).await?.is_some() {
            return Err(Error::Duplicate(format!("_id {id}")));
        }
        self.write_doc(coll, &mut cat, &id, None, Some(&doc)).await?;
        Ok(id)
    }

    /// Run the plan, handing each candidate document (in plan order) to `f`
    /// until it says stop.
    /// `first`: how many candidates the caller expects to need (a limit).
    async fn each_candidate(&mut self, coll: &str, p: &Plan, ex: &mut Explain, first: usize, mut f: impl FnMut(Value) -> bool) -> Result<(), Error> {
        match p {
            Plan::Ids(ids) => {
                let sp = self.sp()?.clone();
                let mut keys: Vec<Vec<u8>> = ids.iter().map(|i| sp.doc_key(coll, i)).collect();
                keys.sort();
                keys.dedup();
                for d in self.get_many(&keys).await?.into_iter().flatten() {
                    ex.docs_examined += 1;
                    if !f(parse_doc(&d)?) {
                        break;
                    }
                }
            }
            Plan::Range { lo, hi } => {
                let mut lo = lo.clone();
                let (mut n, mut ahead) = (first.clamp(1, 256), 1);
                loop {
                    let (batch, more) = self.scan(&lo, hi, n, ahead).await?;
                    n = (n * 4).min(4096);
                    ahead = 16;
                    for (_, d) in &batch {
                        ex.docs_examined += 1;
                        if !f(parse_doc(d)?) {
                            return Ok(());
                        }
                    }
                    if !more {
                        return Ok(());
                    }
                    lo = match batch.last() { Some(b) => b.0.clone(), None => break };
                    lo.push(0);
                }
            }
            Plan::Index { ranges, .. } => {
                let mut seen = BTreeSet::new();
                for (lo, hi) in ranges {
                    let mut lo = lo.clone();
                    let (mut n, mut ahead) = (first.clamp(1, 32), 1); // fetch in growing batches
                    loop {
                        let (batch, more) = self.scan(&lo, hi, n, ahead).await?;
                        ahead = 16;
                        ex.index_keys += batch.len();
                        let mut keys = Vec::new();
                        for (_, idb) in &batch {
                            if seen.insert(idb.clone()) {
                                let id: Value = serde_json::from_slice(idb).map_err(|e| Error::Corrupt(format!("index entry: {e}")))?;
                                keys.push(self.sp()?.doc_key(coll, &id));
                            }
                        }
                        for d in self.get_many(&keys).await?.into_iter().flatten() {
                            ex.docs_examined += 1;
                            if !f(parse_doc(&d)?) {
                                return Ok(());
                            }
                        }
                        if !more {
                            break;
                        }
                        lo = match batch.last() { Some(b) => b.0.clone(), None => break };
                        lo.push(0);
                        n = (n * 2).min(1024);
                    }
                }
            }
        }
        Ok(())
    }

    pub async fn find_explain(&mut self, coll: &str, filter: &Value, o: &FindOpts) -> Result<(Vec<Value>, Explain), Error> {
        let f = query::parse_filter(filter)?;
        let sort = match &o.sort {
            Some(s) => query::parse_sort(s)?,
            None => Vec::new(),
        };
        let cat = self.catalog(coll).await?;
        let p = plan(self.sp()?, &cat, coll, &f, &sort);
        let mut ex = Explain { plan: p.describe(), ..Default::default() };
        let ordered = plan_sorted(&p, &sort);
        let want = o.limit.map(|l| l + o.skip);
        let mut out = Vec::new();
        let first = if ordered { want.unwrap_or(usize::MAX) } else { usize::MAX };
        self.each_candidate(coll, &p, &mut ex, first, |d| {
            if query::matches(&f, &d) {
                out.push(d);
            }
            !(ordered && want.is_some_and(|w| out.len() >= w))
        }).await?;
        if !ordered {
            out.sort_by(|a, b| query::cmp_docs(a, b, &sort));
        }
        let mut out: Vec<Value> = out.into_iter().skip(o.skip).take(o.limit.unwrap_or(usize::MAX)).collect();
        if let Some(pr) = &o.projection {
            out = out.iter().map(|d| query::project(d, pr)).collect::<Result<_, _>>()?;
        }
        ex.returned = out.len();
        Ok((out, ex))
    }

    pub async fn find(&mut self, coll: &str, filter: &Value, o: &FindOpts) -> Result<Vec<Value>, Error> {
        Ok(self.find_explain(coll, filter, o).await?.0)
    }

    pub async fn find_one(&mut self, coll: &str, filter: &Value) -> Result<Option<Value>, Error> {
        Ok(self.find(coll, filter, &FindOpts { limit: Some(1), ..Default::default() }).await?.pop())
    }

    pub async fn count_explain(&mut self, coll: &str, filter: &Value) -> Result<(u64, Explain), Error> {
        let f = query::parse_filter(filter)?;
        let cat = self.catalog(coll).await?;
        let p = plan(self.sp()?, &cat, coll, &f, &Vec::new());
        let mut ex = Explain { plan: p.describe(), ..Default::default() };
        if let Plan::Index { ranges, covered: true, .. } = &p {
            // Count index entries alone: no document is read.
            let mut seen = BTreeSet::new();
            for (lo, hi) in ranges {
                let mut lo = lo.clone();
                let mut ahead = 1;
                loop {
                    let (batch, more) = self.scan(&lo, hi, 4096, ahead).await?;
                    ahead = 16;
                    ex.index_keys += batch.len();
                    for (_, id) in &batch {
                        seen.insert(id.clone());
                    }
                    if !more {
                        break;
                    }
                    lo = match batch.last() { Some(b) => b.0.clone(), None => break };
                    lo.push(0);
                }
            }
            return Ok((seen.len() as u64, ex));
        }
        let mut n = 0;
        self.each_candidate(coll, &p, &mut ex, usize::MAX, |d| {
            if query::matches(&f, &d) {
                n += 1;
            }
            true
        }).await?;
        Ok((n, ex))
    }

    pub async fn count(&mut self, coll: &str, filter: &Value) -> Result<u64, Error> {
        Ok(self.count_explain(coll, filter).await?.0)
    }

    pub async fn update(&mut self, coll: &str, filter: &Value, update: &Value, multi: bool, upsert: bool) -> Result<UpdateResult, Error> {
        self.latest = true;
        let docs = self.find(coll, filter, &FindOpts { limit: if multi { None } else { Some(1) }, ..Default::default() }).await?;
        let mut cat = self.catalog(coll).await?;
        let mut r = UpdateResult::default();
        for d in docs {
            r.matched += 1;
            let nd = query::apply_update(&d, update, false)?;
            if nd != d {
                let id = d["_id"].clone();
                self.write_doc(coll, &mut cat, &id, Some(&d), Some(&nd)).await?;
                r.modified += 1;
            }
        }
        if r.matched == 0 && upsert {
            let f = query::parse_filter(filter)?;
            let seed = query::upsert_seed(&f)?;
            let mut nd = query::apply_update(&seed, update, true)?;
            if !query::is_operator_update(update) {
                if let (Some(id), Value::Object(m)) = (seed.get("_id"), &mut nd) {
                    m.insert("_id".into(), id.clone());
                }
            }
            r.upserted_id = Some(self.insert_one(coll, nd).await?);
        }
        Ok(r)
    }

    pub async fn update_one(&mut self, coll: &str, filter: &Value, update: &Value) -> Result<UpdateResult, Error> {
        self.update(coll, filter, update, false, false).await
    }

    pub async fn update_many(&mut self, coll: &str, filter: &Value, update: &Value) -> Result<UpdateResult, Error> {
        self.update(coll, filter, update, true, false).await
    }

    pub async fn delete(&mut self, coll: &str, filter: &Value, multi: bool) -> Result<u64, Error> {
        self.latest = true;
        let docs = self.find(coll, filter, &FindOpts { limit: if multi { None } else { Some(1) }, ..Default::default() }).await?;
        let mut cat = self.catalog(coll).await?;
        for d in &docs {
            let id = d["_id"].clone();
            self.write_doc(coll, &mut cat, &id, Some(d), None).await?;
        }
        Ok(docs.len() as u64)
    }

    /// A document and its version (the log number of the record that last
    /// wrote it), for optimistic locking across requests (an ETag).
    pub async fn get_versioned_doc(&mut self, coll: &str, id: &Value) -> Result<Option<(Value, u64)>, Error> {
        match self.get_versioned(&self.sp()?.doc_key(coll, id)).await? {
            Some((v, b)) => Ok(Some((parse_doc(&b)?, v))),
            None => Ok(None),
        }
    }

    /// Replace a document only if it is still at `version` (If-Match).
    pub async fn replace_if_version(&mut self, coll: &str, id: &Value, version: u64, doc: Value) -> Result<(), Error> {
        let Some((old, v)) = self.get_versioned_doc(coll, id).await? else { return Err(Error::Precondition) };
        if v != version {
            return Err(Error::Precondition);
        }
        let nd = query::apply_update(&old, &doc, false)?;
        let mut cat = self.catalog(coll).await?;
        self.write_doc(coll, &mut cat, id, Some(&old), Some(&nd)).await
    }
}


/// Run `f` in a transaction on `space`, again on `Conflict` (up to 100
/// times, with a little random backoff).
pub async fn run<E: Env, T>(db: &Rc<Inner<E>>, space: &Space, f: impl AsyncFnMut(&mut Txn<E>) -> Result<T, Error>) -> Result<T, Error> {
    run_with(db, || Ok(db.begin(Some(space.clone()))), f).await
}

/// `run` for a transaction `begin` makes.
pub async fn run_with<E: Env, T>(db: &Rc<Inner<E>>, begin: impl Fn() -> Result<Txn<E>, Error>, mut f: impl AsyncFnMut(&mut Txn<E>) -> Result<T, Error>) -> Result<T, Error> {
    let env = &*db.tree.env;
    let mut wait = 1u64;
    for _ in 0..100 {
        let mut tx = begin()?;
        let out = match f(&mut tx).await {
            Ok(v) => v,
            Err(Error::Conflict) => {
                // A read found a run gone: this node's manifest is behind.
                db.adopt_newer().await?;
                continue;
            }
            Err(e) => return Err(e),
        };
        match tx.commit().await {
            Ok(_) => return Ok(out),
            Err(Error::Conflict) => {
                env.sleep_ms(env.random() % wait).await;
                wait = (wait * 2).min(20);
            }
            Err(e) => return Err(e),
        }
    }
    Err(Error::Conflict)
}

/// The distinct names that follow `prefix` (each ended by a zero byte),
/// one short scan per name: the first key, then past every key with its
/// name.
async fn skip_scan<E: Env>(t: &mut Txn<E>, prefix: &[u8]) -> Result<Vec<String>, Error> {
    let mut names = Vec::new();
    let hi = prefix_end(prefix);
    let mut lo = prefix.to_vec();
    loop {
        let (hit, _) = t.scan(&lo, &hi, 1, 1).await?;
        let Some((k, _)) = hit.into_iter().next() else { break };
        let rest = &k[prefix.len()..];
        let z = rest.iter().position(|b| *b == 0).ok_or_else(|| Error::Corrupt("a key without its name's end".into()))?;
        names.push(String::from_utf8_lossy(&rest[..z]).into_owned());
        let mut p = prefix.to_vec();
        p.extend_from_slice(&rest[..=z]);
        lo = prefix_end(&p);
    }
    Ok(names)
}

/// Delete every key in [lo, hi), a thousand a transaction (not atomic as
/// a whole: a crash midway leaves part, and doing it again finishes it).
async fn delete_range<E: Env>(db: &Rc<Inner<E>>, space: &Space, lo: &[u8], hi: &[u8]) -> Result<u64, Error> {
    let mut n = 0;
    loop {
        let done = run(db, space, async |t| {
            let (keys, _) = t.scan(lo, hi, 1000, 4).await?;
            let k = keys.len() as u64;
            for (key, _) in keys {
                t.del(key)?;
            }
            Ok(k)
        })
        .await?;
        n += done;
        if done == 0 {
            return Ok(n);
        }
    }
}

impl<E: Env> Db<E> {
    /// The databases `tenant` has (any with a key), sorted.
    pub async fn databases(&self, tenant: &str) -> Result<Vec<String>, Error> {
        keys::check_name("tenant", tenant)?;
        let p = keys::tenant_prefix(tenant)?;
        run_with(&self.inner, || self.inner.begin_tenant(tenant), async |t| skip_scan(t, &p).await).await
    }

    /// The collections of `space` (any with a catalog or a document).
    pub async fn collections(&self, space: &Space) -> Result<Vec<String>, Error> {
        let mut out = BTreeSet::new();
        for kind in [b'c', b'd'] {
            let p = space.kind_prefix(kind);
            for n in run(&self.inner, space, async |t| skip_scan(t, &p).await).await? {
                out.insert(n);
            }
        }
        Ok(out.into_iter().collect())
    }

    /// Delete the whole database; the keys deleted.
    pub async fn drop_database(&self, space: &Space) -> Result<u64, Error> {
        let p = space.prefix().to_vec();
        delete_range(&self.inner, space, &p, &prefix_end(&p)).await
    }
}

/// A collection of one tenant's database: each call is one transaction,
/// run again on conflict.
#[derive(Clone)]
pub struct Collection<E: Env> {
    pub db: Rc<Inner<E>>,
    pub space: Space,
    pub name: String,
}

impl<E: Env> Db<E> {
    /// Collection `name` of `space`.
    pub fn collection(&self, space: &Space, name: &str) -> Result<Collection<E>, Error> {
        keys::check_name("collection", name)?;
        Ok(Collection { db: self.inner.clone(), space: space.clone(), name: name.to_string() })
    }
}

impl<E: Env> Collection<E> {
    pub async fn insert_one(&self, doc: Value) -> Result<Value, Error> {
        run(&self.db, &self.space, async |t| t.insert_one(&self.name, doc.clone()).await).await
    }
    pub async fn insert_many(&self, docs: &[Value]) -> Result<Vec<Value>, Error> {
        run(&self.db, &self.space, async |t| {
            let mut ids = Vec::with_capacity(docs.len());
            for d in docs {
                ids.push(t.insert_one(&self.name, d.clone()).await?);
            }
            Ok(ids)
        })
        .await
    }
    pub async fn find(&self, filter: Value, o: FindOpts) -> Result<Vec<Value>, Error> {
        run(&self.db, &self.space, async |t| t.find(&self.name, &filter, &o).await).await
    }
    pub async fn find_explain(&self, filter: Value, o: FindOpts) -> Result<(Vec<Value>, Explain), Error> {
        run(&self.db, &self.space, async |t| t.find_explain(&self.name, &filter, &o).await).await
    }
    pub async fn find_one(&self, filter: Value) -> Result<Option<Value>, Error> {
        run(&self.db, &self.space, async |t| t.find_one(&self.name, &filter).await).await
    }
    pub async fn count(&self, filter: Value) -> Result<u64, Error> {
        run(&self.db, &self.space, async |t| t.count(&self.name, &filter).await).await
    }
    pub async fn count_explain(&self, filter: Value) -> Result<(u64, Explain), Error> {
        run(&self.db, &self.space, async |t| t.count_explain(&self.name, &filter).await).await
    }
    pub async fn update_one(&self, filter: Value, update: Value) -> Result<UpdateResult, Error> {
        run(&self.db, &self.space, async |t| t.update(&self.name, &filter, &update, false, false).await).await
    }
    pub async fn update_many(&self, filter: Value, update: Value) -> Result<UpdateResult, Error> {
        run(&self.db, &self.space, async |t| t.update(&self.name, &filter, &update, true, false).await).await
    }
    pub async fn upsert_one(&self, filter: Value, update: Value) -> Result<UpdateResult, Error> {
        run(&self.db, &self.space, async |t| t.update(&self.name, &filter, &update, false, true).await).await
    }
    pub async fn replace_one(&self, filter: Value, doc: Value) -> Result<UpdateResult, Error> {
        if query::is_operator_update(&doc) {
            return Err(Error::Invalid("a replacement has no operators".into()));
        }
        run(&self.db, &self.space, async |t| t.update(&self.name, &filter, &doc, false, false).await).await
    }
    /// The document after the update (or None if nothing matched).
    pub async fn find_one_and_update(&self, filter: Value, update: Value) -> Result<Option<Value>, Error> {
        run(&self.db, &self.space, async |t| {
            let Some(d) = t.find_one(&self.name, &filter).await? else { return Ok(None) };
            let id = d["_id"].clone();
            t.update(&self.name, &json!({"_id": id.clone()}), &update, false, false).await?;
            t.find_one(&self.name, &json!({ "_id": id })).await
        }).await
    }
    pub async fn delete_one(&self, filter: Value) -> Result<u64, Error> {
        run(&self.db, &self.space, async |t| t.delete(&self.name, &filter, false).await).await
    }
    pub async fn delete_many(&self, filter: Value) -> Result<u64, Error> {
        run(&self.db, &self.space, async |t| t.delete(&self.name, &filter, true).await).await
    }

    pub async fn indexes(&self) -> Result<Vec<IndexSpec>, Error> {
        Ok(run(&self.db, &self.space, async |t| t.catalog(&self.name).await).await?.indexes)
    }

    /// Add an index on `field` and build it while writes go on: the catalog
    /// first names it (so every write from then on maintains it), then the
    /// existing documents are indexed in batches, each a transaction that
    /// read the documents it indexed, then it is marked ready for queries.
    pub async fn create_index(&self, field: &str, unique: bool) -> Result<String, Error> {
        let name = field.replace('.', "_");
        run(&self.db, &self.space, async |t| {
            let mut c = t.catalog(&self.name).await?;
            if c.indexes.iter().any(|i| i.name == name) {
                return Ok(());
            }
            c.indexes.push(IndexSpec { name: name.clone(), field: field.into(), unique, ready: false, multikey: false });
            t.put_catalog(&self.name, &c)?;
            Ok(())
        }).await?;
        let pfx = self.space.doc_prefix(&self.name);
        let end = prefix_end(&pfx);
        let mut lo = pfx.clone();
        loop {
            let r = run(&self.db, &self.space, async |t| {
                let mut cat = t.catalog(&self.name).await?;
                let Some(spec) = cat.indexes.iter().find(|i| i.name == name).cloned() else {
                    return Err(Error::Invalid("index dropped while building".into()));
                };
                let (batch, more) = t.scan(&lo, &end, 500, 1).await?;
                let mut multikey = false;
                let Some(id_ix) = cat.indexes.iter().position(|i| i.name == name) else { return Err(Error::Invalid("index dropped while building".into())) };
                for (_, b) in &batch {
                    let d = parse_doc(b)?;
                    let id = d["_id"].clone();
                    let (keys, mk) = index_keys(&self.space, &self.name, &spec, &d, &id);
                    multikey |= mk;
                    let id_json = serde_json::to_vec(&id).map_err(|e| Error::Invalid(format!("{e}")))?;
                    for (k, v) in keys {
                        if spec.unique && !v.is_null() {
                            let mut p = self.space.index_prefix(&self.name, &spec.name);
                            keys::enc_value(&mut p, &v);
                            let (hits, _) = t.scan(&p, &prefix_end(&p), 2, 1).await?;
                            if hits.iter().any(|(_, o)| o.as_slice() != id_json.as_slice()) {
                                return Err(Error::Duplicate(format!("{} = {} while building {}", spec.field, v, spec.name)));
                            }
                        }
                        t.put(k, id_json.clone())?;
                    }
                }
                if multikey && !cat.indexes[id_ix].multikey {
                    cat.indexes[id_ix].multikey = true;
                    t.put_catalog(&self.name, &cat)?;
                }
                Ok((batch.last().map(|b| b.0.clone()), more))
            }).await;
            match r {
                Ok((last, more)) => {
                    if !more {
                        break;
                    }
                    let Some(last) = last else { break };
                    lo = last;
                    lo.push(0);
                }
                Err(e) => {
                    let _ = self.drop_index(&name).await;
                    return Err(e);
                }
            }
        }
        run(&self.db, &self.space, async |t| {
            let mut c = t.catalog(&self.name).await?;
            for i in c.indexes.iter_mut().filter(|i| i.name == name) {
                i.ready = true;
            }
            t.put_catalog(&self.name, &c)?;
            Ok(())
        }).await?;
        Ok(name)
    }

    /// Delete the collection: its documents, index entries and catalog.
    pub async fn drop(&self) -> Result<u64, Error> {
        let mut n = 0;
        let mut ix = self.space.kind_prefix(b'i');
        ix.extend_from_slice(self.name.as_bytes());
        ix.push(0);
        for p in [self.space.doc_prefix(&self.name), ix] {
            n += delete_range(&self.db, &self.space, &p, &prefix_end(&p)).await?;
        }
        let k = self.space.catalog_key(&self.name);
        run(&self.db, &self.space, async |t| t.del(k.clone())).await?;
        Ok(n)
    }

    pub async fn drop_index(&self, name: &str) -> Result<(), Error> {
        run(&self.db, &self.space, async |t| {
            let mut c = t.catalog(&self.name).await?;
            c.indexes.retain(|i| i.name != name);
            t.put_catalog(&self.name, &c)?;
            Ok(())
        }).await?;
        let p = self.space.index_prefix(&self.name, name);
        let end = prefix_end(&p);
        loop {
            let more = run(&self.db, &self.space, async |t| {
                let (batch, more) = t.scan(&p, &end, 1000, 1).await?;
                for (k, _) in batch {
                    t.del(k)?;
                }
                Ok(more)
            }).await?;
            if !more {
                return Ok(());
            }
        }
    }
}
