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
use alloc::sync::Arc;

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
    /// This making of the index, of all there have been by its name: a
    /// build or a drop that finds another here stops (0: made before
    /// December 2026).
    pub made: u64,
}

#[derive(Debug, Clone, Default)]
pub struct Catalog {
    pub indexes: Vec<IndexSpec>,
    /// A table's fields: each name its records have had, with its rule if
    /// it has one (`fields`). None: no write has noted them yet.
    pub fields: Option<Map<String, Value>>,
    /// The rollups kept from this table's records, by name (`rollups`):
    /// here, so that a write finds them in the key it reads already.
    pub rollups: Map<String, Value>,
    /// The link fields whose records link to this table's, kept by
    /// `tables::set_field` (`links`): here, so that a delete finds them
    /// in the key it reads already.
    pub linked: Vec<LinkedFrom>,
}

/// A link field whose records link to a table's (`links`).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct LinkedFrom {
    pub table: String,
    pub field: String,
    /// The fields of this table that the linking table's lookup fields
    /// keep, through this link (`lookups`): a write that changes one
    /// has the linking records brought up to date.
    pub lookups: Vec<String>,
}

impl Catalog {
    fn to_json(&self) -> Vec<u8> {
        let ix: Vec<Value> = self
            .indexes
            .iter()
            .map(|i| {
                let mut j = json!({"name": i.name, "field": i.field, "unique": i.unique, "ready": i.ready, "multikey": i.multikey});
                if i.made != 0 {
                    j["made"] = json!(i.made);
                }
                j
            })
            .collect();
        let mut c = json!({ "indexes": ix });
        if let Some(f) = &self.fields {
            c["fields"] = Value::Object(f.clone());
        }
        if !self.rollups.is_empty() {
            c["rollups"] = Value::Object(self.rollups.clone());
        }
        if !self.linked.is_empty() {
            c["linkedFrom"] = self
                .linked
                .iter()
                .map(|l| {
                    let mut j = json!({"table": l.table, "field": l.field});
                    if !l.lookups.is_empty() {
                        j["lookups"] = json!(l.lookups);
                    }
                    j
                })
                .collect();
        }
        serde_json::to_vec(&c).unwrap()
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
                made: i["made"].as_u64().unwrap_or(0),
            });
        }
        c.fields = v.get("fields").and_then(Value::as_object).cloned();
        c.rollups = v.get("rollups").and_then(Value::as_object).cloned().unwrap_or_default();
        for l in v["linkedFrom"].as_array().into_iter().flatten() {
            if let (Some(t), Some(f)) = (l["table"].as_str(), l["field"].as_str()) {
                let lookups = l["lookups"].as_array().into_iter().flatten().filter_map(|s| s.as_str().map(String::from)).collect();
                c.linked.push(LinkedFrom { table: t.into(), field: f.into(), lookups });
            }
        }
        Ok(c)
    }

    /// Do the table's indexes differ from what its fields' rules declare
    /// (`fields`: `index`, `unique`)? One a rule asks for that is not
    /// there, or not ready, or not of its kind; one no rule asks for.
    /// `indexes::step` puts it right.
    pub fn index_work(&self) -> bool {
        let Some(fields) = self.fields.as_ref() else { return false };
        let wanted = |name: &str| fields.get(name).and_then(crate::fields::wants_index);
        let of = |i: &IndexSpec| i.field.strip_prefix("f.").map(String::from);
        self.indexes.iter().any(|i| of(i).is_some_and(|n| !i.ready || wanted(&n) != Some(i.unique)))
            || fields.iter().any(|(name, r)| crate::fields::wants_index(r).is_some() && !self.indexes.iter().any(|i| of(i).as_deref() == Some(name.as_str())))
    }
}

/// Documents a transaction of an index's build, and about how many bytes
/// of them (well within what a call may read and write).
pub const BUILD_BATCH: usize = 500;
pub const BUILD_BYTES: usize = 8 << 20;
/// About how many bytes of entries a transaction of a build writes, at
/// most (a table's every field may have an index).
pub const BUILD_WRITES: usize = 1 << 20;

/// What a transaction of the builds of a collection's indexes did
/// (`Collection::build_step`).
#[derive(Debug)]
pub enum Built {
    /// A batch; there are more documents.
    More,
    /// Every document read: these indexes are ready (none: there was no
    /// index to build).
    Ready(Vec<String>),
    /// This making of an index cannot be: two documents have one value
    /// of a unique one, or one has a value longer than an entry holds.
    /// It is the caller's to drop.
    Refused { name: String, made: u64, why: Error },
}

#[derive(Debug, Clone, Default)]
pub struct FindOpts {
    pub sort: Option<Value>,
    /// The `_id` of the last document of the page before. Where the
    /// documents come from an index in the sort's order, the read begins
    /// past that document's entry and `skip` is not looked at; else
    /// `skip` is.
    pub after: Option<Value>,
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
    /// The field whose index the query read by, if it read by one.
    pub index: Option<String>,
    pub index_keys: usize,
    pub docs_examined: usize,
    /// The documents read that matched the filter (before skip and limit).
    pub matched: usize,
    pub returned: usize,
}

/// A 24-hex-digit id like MongoDB's ObjectId: seconds, random, counter, so
/// ids made on one node sort roughly by time.
pub fn new_object_id<E: Env>(env: &E) -> Value {
    let secs = (env.unix_ms() / 1000) as u32;
    let r = env.random();
    Value::String(format!("{:08x}{:016x}", secs, r))
}

#[derive(Clone)]
enum Plan {
    Ids(Vec<Value>),
    Range { lo: Vec<u8>, hi: Vec<u8> },
    /// `point`: one value's entries (an equality), which come in `_id`
    /// order.
    Index { spec: IndexSpec, ranges: Vec<(Vec<u8>, Vec<u8>)>, covered: bool, point: bool },
}

impl Plan {
    fn describe(&self) -> String {
        match self {
            Plan::Ids(v) => format!("IDS({})", v.len()),
            Plan::Range { .. } => "SCAN(_id)".into(),
            Plan::Index { spec, ranges, covered, .. } => format!("IXSCAN({}, {} ranges{})", spec.name, ranges.len(), if *covered { ", covered" } else { "" }),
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
    // (An object has no entry of its own: `index_keys`.)
    let scalar = |v: &Value| !v.is_array() && !v.is_object();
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

/// The plan that reads the documents in the order of `sort` through an
/// index of its first field, if there is one: every document has an
/// entry (one with no value, at null), so nothing is left out.
fn sort_plan(sp: &Space, cat: &Catalog, coll: &str, sort: &query::SortSpec) -> Option<Plan> {
    let (field, _) = sort.first()?;
    let spec = cat.indexes.iter().find(|i| i.ready && !i.multikey && i.field == *field)?;
    let lo = sp.index_prefix(coll, &spec.name);
    let p = Plan::Index { spec: spec.clone(), ranges: vec![(lo.clone(), prefix_end(&lo))], covered: false, point: false };
    plan_sorted(&p, sort).then_some(p)
}

/// `paged`: the caller wants the first few in the sort's order, so with
/// no index for the filter one for the sort is read, in order, until it
/// has them.
fn plan(sp: &Space, cat: &Catalog, coll: &str, f: &Filter, sort: &query::SortSpec, paged: bool) -> Plan {
    plans(sp, cat, coll, f, sort, paged).0
}

/// The plan, and the others that are as good by what the filter says
/// of their fields (an equality each, say): which reads least is seen
/// by reading a little of each (`Txn::fewest`).
fn plans(sp: &Space, cat: &Catalog, coll: &str, f: &Filter, sort: &query::SortSpec, paged: bool) -> (Plan, Vec<Plan>) {
    let conds = query::top_conds(f);
    let all_top = match f {
        Filter::And(fs) => fs.iter().all(|x| matches!(x, Filter::Field(..))),
        _ => false,
    };
    let on = |path: &str| conds.iter().filter(|(p, _)| *p == path).map(|(_, c)| *c).collect::<Vec<_>>();
    let id_conds = on("_id");
    for c in &id_conds {
        match c {
            Cond::Eq(v) if !v.is_array() => return (Plan::Ids(vec![v.clone()]), Vec::new()),
            Cond::In(vs) if vs.iter().all(|v| !v.is_array()) => return (Plan::Ids(vs.clone()), Vec::new()),
            _ => {}
        }
    }
    let pfx = sp.doc_prefix(coll);
    let id_range = id_bounds(&pfx, &id_conds);
    // Index candidates: (rank, matches sort, plan).
    let mut best: Option<(u8, bool, Plan)> = None;
    let mut others: Vec<(u8, bool, Plan)> = Vec::new();
    for spec in cat.indexes.iter().filter(|i| i.ready) {
        let cs = on(&spec.field);
        if cs.is_empty() {
            continue;
        }
        let Some((mut ranges, exact)) = bounds(&sp.index_prefix(coll, &spec.name), &cs, spec.multikey) else { continue };
        // One value's entries are (value, _id): in _id order, and the
        // bounds on _id (a page's "after the last one") narrow them.
        let point = ranges.len() == 1 && cs.iter().any(|c| matches!(c, Cond::Eq(v) if !v.is_array()));
        if point {
            if let Some((lo, hi)) = &id_range {
                if lo.starts_with(&pfx) && hi.starts_with(&pfx) {
                    let at = ranges[0].0.clone();
                    let under = |b: &[u8]| {
                        let mut k = at.clone();
                        k.extend_from_slice(&b[pfx.len()..]);
                        k
                    };
                    ranges[0] = (under(lo), under(hi));
                }
            }
        }
        let rank = if cs.iter().any(|c| matches!(c, Cond::Eq(_))) {
            3
        } else if cs.iter().any(|c| matches!(c, Cond::In(_))) {
            2
        } else {
            1
        };
        let covered = exact && all_top && conds.iter().all(|(p, _)| *p == spec.field);
        let p = Plan::Index { spec: spec.clone(), ranges, covered, point };
        let cand = (rank, plan_sorted(&p, sort), p);
        if best.as_ref().is_none_or(|b| (cand.0, cand.1) > (b.0, b.1)) {
            others.extend(best.replace(cand));
        } else {
            others.push(cand);
        }
    }
    let alike = |b: &(u8, bool, Plan)| others.iter().filter(|o| (o.0, o.1) == (b.0, b.1)).map(|o| o.2.clone()).collect::<Vec<_>>();
    match (best, id_range) {
        (Some(b), _) if b.0 >= 2 => {
            let a = alike(&b);
            (b.2, a)
        }
        (_, Some((lo, hi))) => (Plan::Range { lo, hi }, Vec::new()),
        (Some(b), None) => {
            let a = alike(&b);
            (b.2, a)
        }
        (None, None) => match sort_plan(sp, cat, coll, sort).filter(|_| paged) {
            Some(p) => (p, Vec::new()),
            None => (Plan::Range { hi: prefix_end(&pfx), lo: pfx }, Vec::new()),
        },
    }
}

/// The entries read of each of several indexes a filter could go by, to
/// see which has the fewest for it.
const PROBE: usize = 64;
/// The indexes so compared, at most.
const PROBED: usize = 4;

/// The document keys the conditions on `_id` allow, if they are a range.
fn id_bounds(pfx: &[u8], id_conds: &[&Cond]) -> Option<(Vec<u8>, Vec<u8>)> {
    if id_conds.is_empty() {
        return None;
    }
    let (mut rs, _) = bounds(pfx, id_conds, false)?;
    (rs.len() == 1).then(|| rs.remove(0))
}

/// The plan with no index: the documents by `_id`, within its bounds.
fn scan_plan(sp: &Space, coll: &str, f: &Filter) -> Plan {
    let pfx = sp.doc_prefix(coll);
    let conds = query::top_conds(f);
    let id_conds: Vec<&Cond> = conds.iter().filter(|(p, _)| *p == "_id").map(|(_, c)| *c).collect();
    match id_bounds(&pfx, &id_conds) {
        Some((lo, hi)) => Plan::Range { lo, hi },
        None => Plan::Range { hi: prefix_end(&pfx), lo: pfx },
    }
}

/// Does the plan yield documents in the order of `sort`?
fn plan_sorted(p: &Plan, sort: &query::SortSpec) -> bool {
    plan_order(p, sort).is_some()
}

/// How the plan yields documents in the order of `sort`, if it does:
/// read forwards (false), or from its last key back (true), which is
/// the order the other way, ties and all.
fn plan_order(p: &Plan, sort: &query::SortSpec) -> Option<bool> {
    if sort.is_empty() {
        return Some(false);
    }
    // (A direction is 1 or -1: `query::parse_sort`.)
    let rev = sort[0].1 < 0;
    let dir = sort[0].1;
    let by_id = |s: &(String, i32)| s.0 == "_id" && s.1 == dir;
    let ordered = match p {
        Plan::Range { .. } => sort.len() == 1 && by_id(&sort[0]),
        // An index's entries are (value, _id): one value's are in _id
        // order; one range's in the field's, and then (where no document
        // has two entries) in _id order. Several ranges are an $in's,
        // one value's entries each, in the order of their values and
        // apart (a value's key is no other's prefix: `keys::enc_value`),
        // so read one after another they are in the field's order too.
        // (A document with a list has an entry for each item, and is
        // sorted as the list.)
        Plan::Index { spec, point, .. } => {
            let by_field = sort[0].0 == spec.field && !spec.multikey;
            match sort.len() {
                1 => by_field || (*point && by_id(&sort[0])),
                2 => by_field && by_id(&sort[1]),
                _ => false,
            }
        }
        // The documents of a list of ids are read in key order.
        Plan::Ids(v) => v.len() <= 1 || (sort.len() == 1 && by_id(&sort[0])),
    };
    ordered.then_some(rev)
}

fn parse_doc(b: &[u8]) -> Result<Value, Error> {
    serde_json::from_slice(b).map_err(|e| Error::Corrupt(format!("document: {e}")))
}

/// The index keys of a document: one per distinct value at the path (each
/// element of an array), null when missing. An object is in the index
/// as an object and no more (every object has one entry, the same but
/// for the document's id): none is found by its value through an index,
/// they sort after everything else in the order of their documents'
/// ids, and an index's entry need not hold all of one.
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
    for v in out.iter_mut().filter(|v| v.is_object()) {
        *v = Value::Object(Default::default());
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
    pub(crate) fn sp(&self) -> Result<&Space, Error> {
        self.space().ok_or_else(|| Error::Invalid("a document call outside a database".into()))
    }
}

impl<E: Env> Txn<E> {
    pub async fn catalog(&mut self, coll: &str) -> Result<Catalog, Error> {
        if let Some((_, c)) = self.catalog.as_ref().filter(|(of, _)| of == coll) {
            return Ok(c.clone());
        }
        let c = match self.get(&self.sp()?.catalog_key(coll)).await? {
            Some(b) => Catalog::from_json(&b)?,
            None => Catalog::default(),
        };
        self.catalog = Some((coll.to_string(), c.clone()));
        Ok(c)
    }

    pub(crate) fn put_catalog(&mut self, coll: &str, c: &Catalog) -> Result<(), Error> {
        let k = self.sp()?.catalog_key(coll);
        self.put(k, c.to_json())?;
        self.catalog = Some((coll.to_string(), c.clone()));
        Ok(())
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
                if spec.unique && !v.is_null() && !v.is_object() {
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
    /// `rev`: from the plan's last key back (the reverse of its order).
    async fn each_candidate(&mut self, coll: &str, p: &Plan, ex: &mut Explain, first: usize, rev: bool, mut f: impl FnMut(Value) -> bool) -> Result<(), Error> {
        match p {
            Plan::Ids(ids) => {
                let sp = self.sp()?.clone();
                let mut keys: Vec<Vec<u8>> = ids.iter().map(|i| sp.doc_key(coll, i)).collect();
                keys.sort();
                keys.dedup();
                if rev {
                    keys.reverse();
                }
                // In growing batches: a caller with a limit stops early.
                let (mut at, mut n) = (0, first.clamp(1, 256));
                while at < keys.len() {
                    let end = at.saturating_add(n).min(keys.len());
                    for d in self.get_many(&keys[at..end]).await?.into_iter().flatten() {
                        ex.docs_examined += 1;
                        if !f(parse_doc(&d)?) {
                            return Ok(());
                        }
                    }
                    at = end;
                    n = (n * 2).min(1024);
                }
            }
            Plan::Range { lo, hi } => {
                let (mut lo, mut hi) = (lo.clone(), hi.clone());
                let (mut n, mut ahead) = (first.clamp(1, 256), 1);
                loop {
                    let (batch, more) = if rev { self.scan_rev(&lo, &hi, n, ahead).await? } else { self.scan(&lo, &hi, n, ahead).await? };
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
                    let Some(last) = batch.last() else { break };
                    if rev {
                        hi = last.0.clone();
                    } else {
                        lo = last.0.clone();
                        lo.push(0);
                    }
                }
            }
            Plan::Index { ranges, .. } => {
                let mut seen = BTreeSet::new();
                // (Back to front: the ranges are in order, and one only
                // where the order is the caller's.)
                let ranges: Vec<&(Vec<u8>, Vec<u8>)> = if rev { ranges.iter().rev().collect() } else { ranges.iter().collect() };
                for (lo, hi) in ranges {
                    let (mut lo, mut hi) = (lo.clone(), hi.clone());
                    let (mut n, mut ahead) = (first.clamp(1, 32), 1); // fetch in growing batches
                    loop {
                        let (batch, more) = if rev { self.scan_rev(&lo, &hi, n, ahead).await? } else { self.scan(&lo, &hi, n, ahead).await? };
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
                        let Some(last) = batch.last() else { break };
                        if rev {
                            hi = last.0.clone();
                        } else {
                            lo = last.0.clone();
                            lo.push(0);
                        }
                        n = (n * 2).min(1024);
                    }
                }
            }
        }
        Ok(())
    }

    /// Of plans through different indexes that the filter makes as good
    /// as each other, the one whose index has the fewest entries for it:
    /// up to [`PROBE`] of each are read (a table's every field has an
    /// index, and a filter on two of them is best read by the one that
    /// keeps less).
    async fn fewest(&mut self, first: Plan, others: Vec<Plan>, ex: &mut Explain) -> Result<Plan, Error> {
        if others.is_empty() {
            return Ok(first);
        }
        let mut best: Option<(usize, Plan)> = None;
        for p in core::iter::once(first).chain(others).take(PROBED) {
            let Plan::Index { ranges, .. } = &p else { continue };
            let mut n = 0;
            for (lo, hi) in ranges {
                if n > PROBE {
                    break;
                }
                let (found, more) = self.scan(lo, hi, PROBE + 1 - n, 1).await?;
                n += found.len() + more as usize;
            }
            ex.index_keys += n.min(PROBE + 1);
            if best.as_ref().is_none_or(|b| n < b.0) {
                best = Some((n, p));
            }
        }
        best.map(|b| b.1).ok_or_else(|| Error::Invalid("no plan".into()))
    }

    /// The ids an index's ranges hold, each once; None past `cap` of them.
    async fn index_ids(&mut self, ranges: &[(Vec<u8>, Vec<u8>)], cap: usize, ex: &mut Explain) -> Result<Option<Vec<Value>>, Error> {
        let mut seen: BTreeSet<Arc<Vec<u8>>> = BTreeSet::new();
        for (lo, hi) in ranges {
            let mut lo = lo.clone();
            let mut ahead = 1;
            loop {
                let (batch, more) = self.scan(&lo, hi, 1024, ahead).await?;
                ahead = 16;
                ex.index_keys += batch.len();
                for (_, id) in &batch {
                    seen.insert(id.clone());
                    if seen.len() > cap {
                        return Ok(None);
                    }
                }
                if !more {
                    break;
                }
                lo = match batch.last() { Some(b) => b.0.clone(), None => break };
                lo.push(0);
            }
        }
        let mut ids = Vec::with_capacity(seen.len());
        for b in &seen {
            ids.push(serde_json::from_slice(b).map_err(|e| Error::Corrupt(format!("index entry: {e}")))?);
        }
        Ok(Some(ids))
    }

    pub async fn find_explain(&mut self, coll: &str, filter: &Value, o: &FindOpts) -> Result<(Vec<Value>, Explain), Error> {
        let f = query::parse_filter(filter)?;
        let sort = match &o.sort {
            Some(s) => query::parse_sort(s)?,
            None => Vec::new(),
        };
        let cat = self.catalog(coll).await?;
        let sp = self.sp()?.clone();
        let (first, others) = plans(&sp, &cat, coll, &f, &sort, o.limit.is_some());
        let mut ex = Explain::default();
        let mut p = self.fewest(first, others, &mut ex).await?;
        ex.plan = p.describe();
        if let Plan::Index { spec, .. } = &p {
            ex.index = Some(spec.field.clone());
        }
        let io = self.db().opts.index.clone();
        let mut order = plan_order(&p, &sort);
        if order.is_none() {
            // Every match is wanted before the first is given (to sort
            // them, or to give them in _id order). Through an index that
            // is its ids, then those documents in _id order; unless they
            // are so many that reading the documents in order, as if
            // there were no index, is the cheaper way.
            let ids = match &p {
                Plan::Index { spec, ranges, .. } => Some((spec.name.clone(), self.index_ids(ranges, io.ids, &mut ex).await?)),
                _ => None,
            };
            match ids {
                Some((_, Some(mut ids))) => {
                    if let Plan::Range { lo, hi } = scan_plan(&sp, coll, &f) {
                        ids.retain(|i| {
                            let k = sp.doc_key(coll, i);
                            k >= lo && k < hi
                        });
                    }
                    p = Plan::Ids(ids);
                }
                Some((name, None)) => {
                    p = scan_plan(&sp, coll, &f);
                    ex.plan = format!("{}, not {name}: over {} entries", p.describe(), io.ids);
                    ex.index = None;
                }
                None => {}
            }
            order = plan_order(&p, &sort);
        }
        let (ordered, rev) = (order.is_some(), order == Some(true));
        // The page after a document, in an index's order: from past that
        // document's entry, whatever came or went before it (and however
        // many did: the entries before are not read again).
        let mut skip = o.skip;
        // (Of several ranges, an $in's: from that entry's range on, the
        // ranges before it left out.)
        if let (Some(last), true, Plan::Index { spec, ranges, .. }) = (&o.after, ordered, &mut p) {
            if !spec.multikey && sort.first().is_some_and(|s| s.0 == spec.field) {
                if let Some((d, _)) = self.get_versioned_doc(coll, last).await? {
                    let (mut keys, many) = index_keys(&sp, coll, spec, &d, last);
                    if let (false, 1, Some((k, _))) = (many, keys.len(), keys.pop()) {
                        if let Some(i) = ranges.iter().position(|r| k >= r.0 && k < r.1) {
                            if rev {
                                ranges.truncate(i + 1);
                                ranges[i].1 = k;
                            } else {
                                ranges.drain(..i);
                                ranges[0].0 = k;
                                ranges[0].0.push(0);
                            }
                            skip = 0;
                        }
                    }
                }
            }
        }
        // And in the order of the ids: from past that document's key.
        if let (Some(last), true, Plan::Range { lo, hi }) = (&o.after, ordered, &mut p) {
            let k = sp.doc_key(coll, last);
            if k >= *lo && k < *hi {
                if rev {
                    *hi = k;
                } else {
                    *lo = k;
                    lo.push(0);
                }
                skip = 0;
            }
        }
        let want = o.limit.map(|l| l + skip);
        let mut out = Vec::new();
        let first = if ordered { want.unwrap_or(usize::MAX) } else { usize::MAX };
        self.each_candidate(coll, &p, &mut ex, first, rev, |d| {
            if query::matches(&f, &d) {
                out.push(d);
            }
            !(ordered && want.is_some_and(|w| out.len() >= w))
        })
        .await?;
        ex.matched = out.len();
        if !ordered {
            out.sort_by(|a, b| query::cmp_docs(a, b, &sort));
        }
        let mut out: Vec<Value> = out.into_iter().skip(skip).take(o.limit.unwrap_or(usize::MAX)).collect();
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
        let p = plan(self.sp()?, &cat, coll, &f, &Vec::new(), false);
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
        self.each_candidate(coll, &p, &mut ex, usize::MAX, false, |d| {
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
    run_with(db, || Ok(db.begin(space.clone())), f).await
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
pub(crate) async fn delete_range<E: Env>(db: &Rc<Inner<E>>, space: &Space, lo: &[u8], hi: &[u8]) -> Result<u64, Error> {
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
    /// (All of it here, in the call: `begin_index` and `build_step` are
    /// its parts, for a build done a batch at a time beside the calls.)
    /// A build that is refused (a unique index, of documents that share
    /// a value) leaves no index. One that stops on another error is left
    /// where it came to, since the batches are shared and others may be
    /// at the same build: call again to go on with it, or drop the index.
    pub async fn create_index(&self, field: &str, unique: bool) -> Result<String, Error> {
        let (name, made) = self.begin_index(field, unique).await?;
        let mut lost = 0;
        loop {
            match self.build_step().await {
                Ok(Built::More) => lost = 0,
                // (A batch lost, time after time, to another node's of
                // the same build is that build going on.)
                Err(Error::Conflict) if lost < 20 => lost += 1,
                // (Its own, or others' the batch went on with.)
                Ok(Built::Ready(_)) => match self.indexes().await?.iter().find(|i| i.name == name) {
                    Some(i) if i.made == made && i.ready => return Ok(name),
                    Some(i) if i.made == made => {}
                    _ => return Err(Error::Invalid("index dropped while building".into())),
                },
                Ok(Built::Refused { name: n, made: m, why }) => {
                    let _ = self.drop_made(&n, Some(m)).await;
                    if n == name {
                        return Err(why);
                    }
                }
                Err(e) => return Err(e),
            }
        }
    }

    /// Name an index on `field` in the catalog, not ready: every write
    /// from then on keeps it, and `build_step` fills it. Its name and
    /// the number of this making of it. One there already is under the
    /// name (ready, or its build begun) is that one.
    pub async fn begin_index(&self, field: &str, unique: bool) -> Result<(String, u64), Error> {
        let name = field.replace('.', "_");
        let new = self.db.tree.env.random().max(1);
        let entries = self.space.index_prefix(&self.name, &name);
        // A new one begins with no entries, so what a drop that stopped
        // half way left goes first.
        loop {
            let made = run(&self.db, &self.space, async |t| {
                let mut c = t.catalog(&self.name).await?;
                if let Some(i) = c.indexes.iter().find(|i| i.name == name) {
                    return Ok(Some(i.made));
                }
                let (left, _) = t.scan(&entries, &prefix_end(&entries), 1000, 1).await?;
                if !left.is_empty() {
                    for (k, _) in left {
                        t.del(k)?;
                    }
                    return Ok(None);
                }
                c.indexes.push(IndexSpec { name: name.clone(), field: field.into(), unique, ready: false, multikey: false, made: new });
                t.put_catalog(&self.name, &c)?;
                Ok(Some(new))
            })
            .await?;
            if let Some(m) = made {
                return Ok((name, m));
            }
        }
    }

    /// One transaction of the builds of the collection's indexes that are
    /// not ready: the next [`BUILD_BATCH`] documents in the order of their
    /// keys (fewer if they are large, or their entries many) given their
    /// entries in each. How far each index has come is kept at a key of
    /// its own (`Space::index_cursor`), so a build goes on from there
    /// after its node stopped, on any node, and indexes named together
    /// are built in one reading of the documents. The transaction that
    /// reads to the collection's end marks them ready.
    ///
    /// A batch is a conflict with a write to a document it read, and is
    /// done again. It is none with a document made meanwhile, which it
    /// did not read (only the documents it found are recorded as read,
    /// not their range): that one is in the index by its own write, the
    /// catalog having named the index since before the build's first
    /// batch. So records added without end at a table's end, by this
    /// node or another, do not keep its last batch from being the last.
    pub async fn build_step(&self) -> Result<Built, Error> {
        let pfx = self.space.doc_prefix(&self.name);
        let end = prefix_end(&pfx);
        run(&self.db, &self.space, async |t| {
            let mut cat = t.catalog(&self.name).await?;
            // Each with the key of the last document it has.
            let mut building: Vec<(usize, Vec<u8>)> = Vec::new();
            for (n, i) in cat.indexes.iter().enumerate().filter(|(_, i)| !i.ready) {
                let at = t.get(&self.space.index_cursor(&self.name, &i.name, i.made)).await?;
                building.push((n, at.map(|b| b.to_vec()).unwrap_or_default()));
            }
            let Some(from) = building.iter().map(|(_, at)| at).min().cloned() else { return Ok(Built::Ready(Vec::new())) };
            let mut lo = if from.is_empty() { pfx.clone() } else { from };
            if lo != pfx {
                lo.push(0);
            }
            let batch = BUILD_BATCH;
            let (mut docs, mut bytes, mut more) = (Vec::new(), 0usize, true);
            while more && docs.len() < batch && bytes < BUILD_BYTES {
                // (Ten first, then as many as their size says fit.)
                let fit = if docs.is_empty() { 10 } else { (BUILD_BYTES - bytes) / (bytes / docs.len()).max(1) };
                let (found, rest) = t.scan_keys(&lo, &end, fit.max(10).min(batch - docs.len()), 4).await?;
                more = rest;
                if let Some((k, _)) = found.last() {
                    lo = k.clone();
                    lo.push(0);
                }
                bytes += found.iter().map(|(k, v)| k.len() + v.len()).sum::<usize>();
                docs.extend(found);
            }
            // (As many of them as their entries are within a
            // transaction's writes: the rest are the next batch's.)
            let (mut changed, mut wrote, mut done) = (false, 0usize, 0usize);
            for (key, b) in &docs {
                if wrote > BUILD_WRITES {
                    more = true;
                    break;
                }
                done += 1;
                let d = parse_doc(b)?;
                let id = d["_id"].clone();
                let id_json = serde_json::to_vec(&id).map_err(|e| Error::Invalid(format!("{e}")))?;
                for (n, at) in &building {
                    // (One that has come further has this document.)
                    if !at.is_empty() && key <= at {
                        continue;
                    }
                    let spec = cat.indexes[*n].clone();
                    let (keys, many) = index_keys(&self.space, &self.name, &spec, &d, &id);
                    for (k, v) in keys {
                        // A value longer than an entry holds, written
                        // before the field had an index.
                        let n = crate::fields::entry_bytes(&v);
                        if n > crate::fields::INDEXED_BYTES {
                            let field = spec.field.strip_prefix("f.").unwrap_or(&spec.field);
                            let why = format!("record {} has {n} bytes in {field}, and a field with an index holds {} at most", id.as_str().unwrap_or("?"), crate::fields::INDEXED_BYTES);
                            return Ok(Built::Refused { name: spec.name.clone(), made: spec.made, why: Error::Rule(why) });
                        }
                        wrote += k.len() + id_json.len();
                        if spec.unique && !v.is_null() && !v.is_object() {
                            let mut p = self.space.index_prefix(&self.name, &spec.name);
                            keys::enc_value(&mut p, &v);
                            let (hits, _) = t.scan(&p, &prefix_end(&p), 2, 1).await?;
                            if hits.iter().any(|(_, o)| o.as_slice() != id_json.as_slice()) {
                                return Ok(Built::Refused { name: spec.name.clone(), made: spec.made, why: Error::Duplicate(format!("{} = {} while building {}", spec.field, v, spec.name)) });
                            }
                        }
                        t.put(k, id_json.clone())?;
                    }
                    if many && !cat.indexes[*n].multikey {
                        cat.indexes[*n].multikey = true;
                        changed = true;
                    }
                }
            }
            let mut ready = Vec::new();
            match docs[..done].last().filter(|_| more) {
                Some((last, _)) => {
                    for (n, at) in &building {
                        if at.is_empty() || at < last {
                            let i = &cat.indexes[*n];
                            t.put(self.space.index_cursor(&self.name, &i.name, i.made), last.clone())?;
                        }
                    }
                }
                None => {
                    for (n, _) in &building {
                        let i = &mut cat.indexes[*n];
                        i.ready = true;
                        t.del(self.space.index_cursor(&self.name, &i.name, i.made))?;
                        ready.push(i.name.clone());
                    }
                    changed = true;
                }
            }
            if changed {
                t.put_catalog(&self.name, &cat)?;
            }
            Ok(if ready.is_empty() { Built::More } else { Built::Ready(ready) })
        })
        .await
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
        let at = self.space.index_cursors(&self.name);
        delete_range(&self.db, &self.space, &at, &prefix_end(&at)).await?;
        let k = self.space.catalog_key(&self.name);
        run(&self.db, &self.space, async |t| t.del(k.clone())).await?;
        Ok(n)
    }

    pub async fn drop_index(&self, name: &str) -> Result<(), Error> {
        self.drop_made(name, None).await
    }

    /// Drop index `name`, only this making of it if one is given.
    pub(crate) async fn drop_made(&self, name: &str, made: Option<u64>) -> Result<(), Error> {
        run(&self.db, &self.space, async |t| {
            let mut c = t.catalog(&self.name).await?;
            let gone = |i: &IndexSpec| i.name == name && made.is_none_or(|m| i.made == m);
            for i in c.indexes.iter().filter(|i| gone(i)) {
                // (How far its build had come, with it.)
                t.del(self.space.index_cursor(&self.name, &i.name, i.made))?;
            }
            c.indexes.retain(|i| !gone(i));
            t.put_catalog(&self.name, &c)?;
            Ok(())
        }).await?;
        let p = self.space.index_prefix(&self.name, name);
        let end = prefix_end(&p);
        loop {
            let more = run(&self.db, &self.space, async |t| {
                // Made again meanwhile: the entries are the new one's.
                if t.catalog(&self.name).await?.indexes.iter().any(|i| i.name == name) {
                    return Ok(false);
                }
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
