//! Attachments (`DOCSTORE.md`, "Attachments"): files in a record's field,
//! as in Airtable. A field holding attachments holds a list of them,
//!
//! ```json
//! [{"id": "attK2vB6m1uQx8sJ0a", "filename": "plan.pdf", "size": 48213, "type": "application/pdf"}]
//! ```
//!
//! and the bytes are in the database itself, beside the record: one key
//! for what the attachment is, and its bytes in chunks of `CHUNK`. So
//! nothing is set up first, an attachment is written and deleted in the
//! same transaction as its record (never one without the other), counts
//! in the tenant's bytes, is in the database's snapshots, comes back with
//! a restore, and goes with the database.
//!
//! **Upload** ([`upload`]): the record's id, the field, a filename, a
//! type and up to `MAX_ATTACHMENT` bytes; the attachment is added to the
//! field's list, and the record answered.
//!
//! **A record's write** ([`record_written`], from `tables`): every list
//! of `{"id": "att..."}` in a field is an attachment field. Each id must
//! be an attachment of this database's, and is written back as it is
//! stored (a filename or size given is not taken). One that belongs to
//! another record or field (a record copied, an attachment moved) is
//! copied to a new id for this one. An attachment the record held and
//! holds no longer (taken out of the list, the field cleared, the record
//! deleted) is deleted.
//!
//! Keys, within the database's space: `b` ID, the attachment (its table,
//! record, field, filename, type, size and chunks); `b` ID NUL N(2), its
//! bytes, chunk N.

use alloc::collections::{BTreeMap, BTreeSet};

use serde_json::{json, Map, Value};

use crate::keys::{prefix_end, Space};
use crate::log::Txn;
use crate::prelude::*;
use crate::store::Env;
use crate::tables::check_field;
use crate::Error;

/// The most bytes of one attachment, 3 MB: under a call's 4 MiB of
/// writes, and in base64 under a request's 4 MiB.
pub const MAX_ATTACHMENT: usize = 3_000_000;
/// Bytes a chunk key holds.
pub const CHUNK: usize = 256 << 10;
/// Attachments one field may hold.
pub const MAX_PER_FIELD: usize = 100;

fn bad(m: impl Into<String>) -> Error {
    Error::Invalid(m.into())
}

/// `att` and 14 of base 62's digits.
pub fn check_att_id(id: &str) -> Result<(), Error> {
    if is_att_id(id) {
        Ok(())
    } else {
        Err(bad(format!("{id:?} is not an attachment's id (att and 14 letters or digits)")))
    }
}

fn is_att_id(id: &str) -> bool {
    id.len() == 17 && id.starts_with("att") && id.bytes().skip(3).all(|b| b.is_ascii_alphanumeric())
}

fn new_att_id<E: Env>(t: &Txn<E>) -> String {
    let rec = crate::tables::new_id(t.db());
    format!("att{}", &rec[3..])
}

fn meta_key(s: &Space, id: &str) -> Vec<u8> {
    let mut k = s.kind_prefix(b'b');
    k.extend_from_slice(id.as_bytes());
    k
}

fn chunk_key(s: &Space, id: &str, n: usize) -> Vec<u8> {
    let mut k = meta_key(s, id);
    k.push(0);
    k.extend_from_slice(&(n as u16).to_be_bytes());
    k
}

fn space<E: Env>(t: &Txn<E>) -> Result<Space, Error> {
    t.space().cloned().ok_or_else(|| bad("attachments are a database's"))
}

/// The ids of a field's value if it is a list of attachments; `None` if
/// it is anything else. A list with an attachment and something else is
/// refused.
pub fn refs(v: &Value) -> Result<Option<Vec<&str>>, Error> {
    fn id_of(e: &Value) -> Option<&str> {
        e.as_object().and_then(|o| o.get("id")).and_then(|i| i.as_str()).filter(|i| is_att_id(i))
    }
    let Value::Array(a) = v else { return Ok(None) };
    if !a.iter().any(|e| id_of(e).is_some()) {
        return Ok(None);
    }
    let mut ids = Vec::with_capacity(a.len());
    for e in a {
        match id_of(e) {
            Some(i) => ids.push(i),
            None => return Err(bad("a field holding attachments holds only attachments, each {\"id\": \"att...\"}")),
        }
    }
    Ok(Some(ids))
}

/// Whether any field of a stored record holds attachments (cheap: no reads).
fn any_refs(doc: Option<&Value>) -> bool {
    doc.and_then(|d| d.get("f")).and_then(|f| f.as_object()).is_some_and(|f| f.values().any(|v| matches!(refs(v), Ok(Some(_)) | Err(_))))
}

/// What an attachment is, as stored.
struct Meta {
    table: String,
    record: String,
    field: String,
    filename: String,
    typ: String,
    size: usize,
    chunks: usize,
}

impl Meta {
    fn to_bytes(&self) -> Vec<u8> {
        serde_json::to_vec(&json!({"t": self.table, "r": self.record, "f": self.field, "n": self.filename, "y": self.typ, "s": self.size, "k": self.chunks})).unwrap_or_default()
    }

    fn from_bytes(b: &[u8]) -> Result<Meta, Error> {
        let v: Value = serde_json::from_slice(b).map_err(|_| Error::Corrupt("an attachment".into()))?;
        let s = |k: &str| v[k].as_str().map(String::from).ok_or_else(|| Error::Corrupt("an attachment".into()));
        let n = |k: &str| v[k].as_u64().map(|n| n as usize).ok_or_else(|| Error::Corrupt("an attachment".into()));
        Ok(Meta { table: s("t")?, record: s("r")?, field: s("f")?, filename: s("n")?, typ: s("y")?, size: n("s")?, chunks: n("k")? })
    }

    /// As a record's field holds it.
    fn json(&self, id: &str) -> Value {
        json!({"id": id, "filename": self.filename, "size": self.size, "type": self.typ})
    }
}

async fn meta<E: Env>(t: &mut Txn<E>, s: &Space, id: &str) -> Result<Option<Meta>, Error> {
    match t.get(&meta_key(s, id)).await? {
        Some(b) => Ok(Some(Meta::from_bytes(&b)?)),
        None => Ok(None),
    }
}

fn put<E: Env>(t: &mut Txn<E>, s: &Space, id: &str, m: &Meta, bytes: &[u8]) -> Result<(), Error> {
    t.put(meta_key(s, id), m.to_bytes())?;
    for (n, c) in bytes.chunks(CHUNK).enumerate() {
        t.put(chunk_key(s, id, n), c.to_vec())?;
    }
    Ok(())
}

async fn bytes_of<E: Env>(t: &mut Txn<E>, s: &Space, id: &str, m: &Meta) -> Result<Vec<u8>, Error> {
    let mut out = Vec::with_capacity(m.size);
    for n in 0..m.chunks {
        let c = t.get(&chunk_key(s, id, n)).await?.ok_or_else(|| Error::Corrupt(format!("attachment {id}: a chunk missing")))?;
        out.extend_from_slice(&c);
    }
    if out.len() != m.size {
        return Err(Error::Corrupt(format!("attachment {id}: {} bytes, not {}", out.len(), m.size)));
    }
    Ok(out)
}

async fn delete<E: Env>(t: &mut Txn<E>, s: &Space, id: &str) -> Result<(), Error> {
    let lo = meta_key(s, id);
    let (keys, _) = t.scan(&lo, &prefix_end(&lo), MAX_ATTACHMENT / CHUNK + 2, 2).await?;
    for (k, _) in keys {
        t.del(k)?;
    }
    Ok(())
}

/// A record of `table` is about to be written in `t` (`old`, `new`: the
/// stored documents, `None` for a create or a delete): `new`'s
/// attachments made as stored (copied if another's), and those `old`
/// held that `new` does not deleted.
pub async fn record_written<E: Env>(t: &mut Txn<E>, table: &str, old: Option<&Value>, new: Option<&mut Value>) -> Result<(), Error> {
    let new_has = any_refs(new.as_deref());
    if !new_has && !any_refs(old) {
        return Ok(());
    }
    let s = space(t)?;
    let record = new.as_deref().or(old).and_then(|d| d["_id"].as_str()).unwrap_or("").to_string();
    let mut keep: BTreeSet<String> = BTreeSet::new();
    if let (true, Some(new)) = (new_has, new) {
        let Some(fields) = new.get_mut("f").and_then(|f| f.as_object_mut()) else { return Ok(()) };
        let mut lists: Vec<(String, Vec<String>)> = Vec::new();
        for (field, v) in fields.iter() {
            if let Some(ids) = refs(v)? {
                lists.push((field.clone(), ids.into_iter().map(String::from).collect()));
            }
        }
        for (field, ids) in lists {
            let mut out = Vec::new();
            let mut seen = BTreeSet::new();
            for id in ids {
                if !seen.insert(id.clone()) {
                    continue;
                }
                let Some(m) = meta(t, &s, &id).await? else {
                    return Err(Error::NotFound(format!("no attachment {id} in this database: upload the file to the record's field (uploadAttachment)")));
                };
                let mine = m.table == table && m.record == record && m.field == field && !keep.contains(&id);
                let id = if mine {
                    id
                } else {
                    // Another record's or field's: a copy of its own.
                    let b = bytes_of(t, &s, &id, &m).await?;
                    let id2 = new_att_id(t);
                    let m2 = Meta { table: table.to_string(), record: record.clone(), field: field.clone(), ..m };
                    put(t, &s, &id2, &m2, &b)?;
                    out.push(m2.json(&id2));
                    keep.insert(id2);
                    continue;
                };
                out.push(m.json(&id));
                keep.insert(id);
            }
            if out.len() > MAX_PER_FIELD {
                return Err(bad(format!("a field holds at most {MAX_PER_FIELD} attachments")));
            }
            fields.insert(field, Value::Array(out));
        }
    }
    // What the record held and holds no longer.
    let mut gone: BTreeMap<String, String> = BTreeMap::new();
    if let Some(f) = old.and_then(|d| d.get("f")).and_then(|f| f.as_object()) {
        for (field, v) in f {
            if let Ok(Some(ids)) = refs(v) {
                for id in ids {
                    if !keep.contains(id) {
                        gone.insert(id.to_string(), field.clone());
                    }
                }
            }
        }
    }
    for (id, field) in gone {
        // Only an attachment that is this record's field's.
        if let Some(m) = meta(t, &s, &id).await? {
            if m.table == table && m.record == record && m.field == field {
                delete(t, &s, &id).await?;
            }
        }
    }
    Ok(())
}

/// A file's name: 1 to 255 bytes, no control character, `/` or `\`.
fn check_filename(n: &str) -> Result<(), Error> {
    if n.is_empty() || n.len() > 255 || n.chars().any(|c| c.is_control() || c == '/' || c == '\\') {
        return Err(bad(format!("a file's name is 1 to 255 bytes, with no control character, / or \\: {n:?}")));
    }
    Ok(())
}

/// A content type: `TYPE/SUBTYPE[; params]`, printable ASCII, 1 to 127
/// bytes.
fn check_type(y: &str) -> Result<(), Error> {
    if y.is_empty() || y.len() > 127 || !y.contains('/') || !y.bytes().all(|b| (0x20..0x7f).contains(&b)) {
        return Err(bad(format!("a file's type is a MIME type such as image/png: {y:?}")));
    }
    Ok(())
}

/// Add a file to `field` of record `record` of `table`: the record
/// as it is now.
pub async fn upload<E: Env>(t: &mut Txn<E>, table: &str, record: &str, field: &str, filename: &str, typ: Option<&str>, bytes: &[u8]) -> Result<Value, Error> {
    t.check_record_id(table, record).await?;
    check_field(field)?;
    check_filename(filename)?;
    let typ = typ.filter(|y| !y.is_empty()).unwrap_or("application/octet-stream");
    check_type(typ)?;
    if bytes.len() > MAX_ATTACHMENT {
        return Err(Error::Limit(format!("an attachment is at most {MAX_ATTACHMENT} bytes (3 MB); this is {} bytes", bytes.len())));
    }
    let s = space(t)?;
    let Some((doc, _)) = t.get_versioned_doc(table, &Value::String(record.into())).await? else {
        return Err(Error::NotFound(format!("no record {record} in table {table}")));
    };
    let mut list: Vec<Value> = match doc.get("f").and_then(|f| f.get(field)) {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(a)) if a.is_empty() => Vec::new(),
        Some(v) => match refs(v)? {
            Some(ids) => ids.into_iter().map(|i| json!({"id": i})).collect(),
            None => return Err(bad(format!("{field} holds something other than attachments: clear it first"))),
        },
    };
    if list.len() >= MAX_PER_FIELD {
        return Err(bad(format!("a field holds at most {MAX_PER_FIELD} attachments")));
    }
    let id = new_att_id(t);
    let m = Meta { table: table.into(), record: record.into(), field: field.into(), filename: filename.into(), typ: typ.into(), size: bytes.len(), chunks: bytes.len().div_ceil(CHUNK) };
    put(t, &s, &id, &m, bytes)?;
    list.push(json!({"id": id}));
    let mut f = Map::new();
    f.insert(field.into(), Value::Array(list));
    let mut out = t.update_records(table, &[json!({"id": record, "fields": f})], false).await?;
    Ok(out.pop().unwrap_or(Value::Null))
}

/// An attachment of this database's: what it is (with its table,
/// `recordId` and field) and its bytes.
pub async fn read<E: Env>(t: &mut Txn<E>, id: &str) -> Result<(Value, Vec<u8>), Error> {
    check_att_id(id)?;
    let s = space(t)?;
    let m = meta(t, &s, id).await?.ok_or_else(|| Error::NotFound(format!("no attachment {id}")))?;
    let b = bytes_of(t, &s, id, &m).await?;
    let mut j = m.json(id);
    j["table"] = json!(m.table);
    j["recordId"] = json!(m.record);
    j["field"] = json!(m.field);
    Ok((j, b))
}

/// The call (`tables::call`) `{"table", "upload": {"record", "field",
/// "filename", "contentType", "file"}}` (the file in base64, as
/// Airtable's uploadAttachment): the record.
pub async fn upload_call<E: Env>(t: &mut Txn<E>, table: &str, u: &Value) -> Result<Value, Error> {
    crate::tables::only_keys(u, "an upload", &["record", "field", "filename", "contentType", "file"])?;
    let s = |k: &str| u.get(k).and_then(|v| v.as_str()).ok_or_else(|| bad(format!("an upload gives {k}")));
    let bytes = base64_decode(s("file")?).ok_or_else(|| bad("an upload's file is its bytes in base64"))?;
    upload(t, table, s("record")?, s("field")?, s("filename")?, u.get("contentType").and_then(|v| v.as_str()), &bytes).await
}

/// The call `{"attachment": "att..."}`: what it is, and `file`, its bytes
/// in base64.
pub async fn read_call<E: Env>(t: &mut Txn<E>, id: &str) -> Result<Value, Error> {
    let (mut j, b) = read(t, id).await?;
    j["file"] = Value::String(base64_encode(&b));
    Ok(j)
}

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// Standard base64, padded.
pub fn base64_encode(b: &[u8]) -> String {
    let mut s = String::with_capacity(b.len().div_ceil(3) * 4);
    for c in b.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        for i in 0..4 {
            if i <= c.len() {
                s.push(B64[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                s.push('=');
            }
        }
    }
    s
}

/// Standard base64 (padded or not; `-` and `_` taken too); `None` if it
/// is not.
pub fn base64_decode(s: &str) -> Option<Vec<u8>> {
    let s = s.trim_end_matches('=');
    let mut out = Vec::with_capacity(s.len() * 3 / 4);
    let (mut acc, mut bits) = (0u32, 0u32);
    for c in s.bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            _ => return None,
        } as u32;
        acc = acc << 6 | v;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    if bits >= 6 {
        return None;
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64() {
        for (raw, enc) in [(&b""[..], ""), (b"f", "Zg=="), (b"fo", "Zm8="), (b"foo", "Zm9v"), (b"foobar", "Zm9vYmFy")] {
            assert_eq!(base64_encode(raw), enc);
            assert_eq!(base64_decode(enc).unwrap(), raw);
        }
        let all: Vec<u8> = (0..=255).collect();
        assert_eq!(base64_decode(&base64_encode(&all)).unwrap(), all);
        assert!(base64_decode("Zm9v!").is_none());
        assert!(base64_decode("Z").is_none());
    }

    #[test]
    fn what_is_an_attachment_field() {
        assert_eq!(refs(&json!("x")).unwrap(), None);
        assert_eq!(refs(&json!([1, 2])).unwrap(), None);
        assert_eq!(refs(&json!([{"id": "recABCDEFGH123456"}])).unwrap(), None);
        assert_eq!(refs(&json!([{"id": "attABCDEFGH123456", "filename": "a"}])).unwrap(), Some(vec!["attABCDEFGH123456"]));
        assert!(refs(&json!([{"id": "attABCDEFGH123456"}, 3])).is_err());
        assert!(check_filename("a.pdf").is_ok() && check_filename("../a").is_err() && check_filename("").is_err());
        assert!(check_type("image/png").is_ok() && check_type("png").is_err());
    }
}
