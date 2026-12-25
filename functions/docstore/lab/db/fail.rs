//! Why a call failed, as the run (or the tenant's `lemmas`) is told: the
//! message, a stable `code` a program can match on, the call of a batch it
//! failed on, and a `hint` saying what to do about it.
//!
//! ```text
//! {"error": "no record rec0Q1w2E3r4T5y6U in Tasks", "kind": "refused",
//!  "code": "LEMMAS_NOT_FOUND", "hint": "..."}
//! ```
//!
//! | code | what |
//! |---|---|
//! | `LEMMAS_BAD_REQUEST` | the request is not a call the API takes (its path, its method, its body's shape) |
//! | `LEMMAS_INVALID` | a filter, sort, field name, update, singleton call or automation the API does not take |
//! | `LEMMAS_TYPE` | an update met a field of another type (an increment of a field holding text) |
//! | `LEMMAS_NOT_FOUND` | no such record (or, for `lemmas`, database or snapshot) |
//! | `LEMMAS_DUPLICATE` | an upsert's fields match more than one record, or a record with the value of a unique field is there already (or, for `lemmas`, a snapshot's name is taken) |
//! | `LEMMAS_RULE` | a value does not meet its field's rule (its schema, or required): nothing written (422) |
//! | `LEMMAS_CONDITION` | an update's `when` did not hold of the record: nothing written (409) |
//! | `LEMMAS_TOO_BIG` | over 10 records a write, 100 calls a batch, 4 MiB a request, or the bytes a call may write (`docs_write_mib=`) |
//! | `LEMMAS_TOO_LONG` | a call read more than it may (`docs_read_k=`, `docs_read_mib=`) |
//! | `LEMMAS_QUOTA` | the tenant stores as many bytes as it may (`docs_tenant_mib=`): only deletes go through (or, for `lemmas`, a database has its 16 snapshots) |
//! | `LEMMAS_NO_DATABASE` | a database the function's line does not give it |
//! | `LEMMAS_CORRUPT` | the store holds something it cannot read (a bug, or damage: tell us) |
//! | `LEMMAS_RETRY` | certainly not applied (`kind` "retry") |
//! | `LEMMAS_UNKNOWN` | it may or may not have been applied (`kind` "unknown") |
//!
//! And for a tenant's own calls (`lemmas`, `POST /call`): `LEMMAS_NO_KEYS` (the
//! node takes none), `LEMMAS_BAD_MESSAGE`, `LEMMAS_FORBIDDEN` (not the key on
//! the signer's line) and `LEMMAS_REPLAY` (a sequence already taken).

use alloc::string::String;

#[derive(Clone, Debug, PartialEq)]
pub struct Fail {
    pub msg: String,
    pub code: &'static str,
    /// The statement of the batch it failed on, from 1.
    pub stmt: Option<usize>,
}

impl Fail {
    pub fn new(code: &'static str, msg: impl Into<String>) -> Fail {
        Fail { msg: msg.into(), code, stmt: None }
    }

    /// The same, as statement `n` of the batch (its message says so).
    pub fn at(mut self, n: usize) -> Fail {
        self.msg = alloc::format!("statement {n}: {}", self.msg);
        self.stmt = Some(n);
        self
    }

    /// What to do about it, if there is something to say.
    pub fn hint(&self) -> Option<&'static str> {
        hint(self.code, &self.msg)
    }
}

/// A request that is not one the task takes.
impl From<String> for Fail {
    fn from(msg: String) -> Fail {
        Fail::new("LEMMAS_BAD_REQUEST", msg)
    }
}

impl From<&str> for Fail {
    fn from(msg: &str) -> Fail {
        Fail::new("LEMMAS_BAD_REQUEST", msg)
    }
}

impl core::ops::Deref for Fail {
    type Target = str;
    fn deref(&self) -> &str {
        &self.msg
    }
}

impl core::fmt::Display for Fail {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(&self.msg)
    }
}

impl PartialEq<&str> for Fail {
    fn eq(&self, o: &&str) -> bool {
        self.msg == *o
    }
}

/// What to do about an error of `code` whose message is `msg`.
pub fn hint(code: &str, msg: &str) -> Option<&'static str> {
    Some(match code {
        "LEMMAS_BAD_REQUEST" if msg.contains("a time is") || msg.contains("snapshot") || msg.contains("restore") => "a snapshot is named by 1 to 32 of a-z, 0-9 and -; a restore is from one by name, or to a time in UTC (core/DOCSTORE.md, \"Snapshots and restores\")",
        "LEMMAS_INVALID" | "LEMMAS_BAD_REQUEST" if msg.contains("automation") => "an automation is {\"table\": T, \"on\": created | updated | deleted | matches, \"function\": F}, or {\"every\": \"15m\"}, {\"cron\": \"0 9 * * 1-5\"} (UTC) or {\"alarm\": KIND} with a function (core/DOCSTORE.md, \"Automations\")",
        "LEMMAS_INVALID" | "LEMMAS_BAD_REQUEST" | "LEMMAS_NOT_FOUND" | "LEMMAS_TOO_BIG" if msg.contains("attachment") || msg.contains("upload") || msg.contains("a file's") => "a file is uploaded with POST /v0/BASE/TABLE/RECORD/FIELD/uploadAttachment, {\"filename\", \"contentType\", \"file\": BASE64} (up to 3 MB), and read with GET /attachments/BASE/ID; a field of attachments holds only [{\"id\": \"att...\"}] (core/DOCSTORE.md, \"Attachments\")",
        "LEMMAS_BAD_REQUEST" => "the calls are Airtable's Web API's paths and bodies (core/DOCSTORE.md, \"Over REST\"): /v0/BASE/TABLE[/RECORD], /v0/BASE/batch, /singleton/BASE/KIND/NAME",
        "LEMMAS_FORBIDDEN" if msg.contains("giving it this database") || msg.contains("of this tenant (or it is suspended)") || msg.contains("which functions a database") => "an automation calls a function of the same tenant whose registry line gives it the database (db for its own, db=NAME for a named one)",
        "LEMMAS_INVALID" if msg.contains("singleton") => "a singleton's call is {\"op\": add | next | take | acquire | release | merge | apply | setAlarm | get, ...} (core/DOCSTORE.md, \"Singletons\")",
        "LEMMAS_INVALID" if ["where is one", "where gives", "where's range", "read through an index", "has no index (its rule", "with where or order", "order is \"asc\""].iter().any(|p| msg.contains(p)) => "a query reads one field's index: where is one condition (=, in, or a range: > >= < <=) on a field with an index, filter is any number checked on each record it gives, and order (\"asc\" or \"desc\") is along that index, with no sort (core/DOCSTORE.md, \"The query builder\")",
        "LEMMAS_INVALID" if msg.contains("record's id") => "a record's id is the one its create gave it: rec and 14 letters or digits",
        "LEMMAS_INVALID" if msg.contains("field") && !msg.contains("filter") => "a field's name is 1 to 255 bytes, with no '.', not beginning with '$', and not AND, OR or NOT",
        "LEMMAS_INVALID" => "filters are JSON: {\"Field\": value, \"Other\": {\">\": 3}}, with = != > >= < <= in notIn contains empty, AND, OR, NOT; a field's name is 1 to 255 bytes, no '.', not beginning with '$'",
        "LEMMAS_TYPE" if msg.contains("increment") => "increment adds to number fields (an empty one counts as 0): set the field to a number first, or increment another",
        "LEMMAS_TYPE" => "the update met a field of another type than it works on: read the state, or $set the field first",
        "LEMMAS_CONDITION" => "the record no longer matches the update's when: read it again and decide, or send the update without when",
        "LEMMAS_DUPLICATE" if msg.contains("snapshot") => "a database's snapshots have names of their own: pick another, or delete that one (lemmas db snapshot-delete)",
        "LEMMAS_RULE" => "the table's field has a rule (GET /v0/BASE/TABLE/_fields lists them): give a value that meets it, or change the rule (PUT /v0/BASE/TABLE/_fields/NAME)",
        "LEMMAS_DUPLICATE" if msg.contains("is there already") => "the field is unique: another record has that value. Change that record, give another value, or upsert on the field to change the one there is",
        "LEMMAS_DUPLICATE" => "an upsert's fieldsToMergeOn matched more than one record: merge on fields whose values are unique, or update those records by id",
        "LEMMAS_TOO_LONG" => "a call may read docs_read_k= entries and docs_read_mib= of records (the db task's line): page with pageSize and offset, or filter on fewer records",
        "LEMMAS_TOO_BIG" if msg.contains("Parquet") => "one column of one file would pass 2 GiB: a record of that table is very large",
        "LEMMAS_TOO_BIG" if msg.contains("may write") => "a call may write docs_write_mib= (the db task's line): send the records in several calls",
        "LEMMAS_TOO_BIG" => "a write is at most 10 records, a batch 100 calls, a request 4 MiB: send the rest in another call",
        "LEMMAS_QUOTA" if msg.contains("snapshots") => "lemmas db snapshots DB lists them; lemmas db snapshot-delete DB NAME deletes one (times after the oldest left can still be restored)",
        "LEMMAS_QUOTA" => "the tenant stores as many bytes as it may (docs_tenant_mib= on the db task's line): delete what is not needed (deletes still go through); the space counts again once the store compacts",
        "LEMMAS_NO_DATABASE" => "a function may use only the databases its registry line gives it (db for its own, db=NAME,... for its tenant's)",
        "LEMMAS_CORRUPT" => "the store holds something the db task cannot read: a bug or damage, not the call's fault",
        "LEMMAS_RETRY" if msg.contains("restore") => "a database is not read or written by others while it is restored, so that no call sees part of it and no write is lost or mixed in. lemmas db snapshots DB shows the restore; when it is done, send the call again. If it stopped: run it again, or lemmas db unlock DB --yes to have the database as it is",
        "LEMMAS_RETRY" => "certainly not applied: the store or the node was busy. The bindings try twice more; then try the call again",
        "LEMMAS_UNKNOWN" => "it may or may not have been applied: the store did not confirm the commit in time. Read before writing again, or make the write safe to repeat (an upsert on a field that is unique)",
        "LEMMAS_NO_KEYS" => "the db task takes a tenant's calls only with keys=PATH on its line (the registry file, with each line's key=)",
        "LEMMAS_BAD_MESSAGE" => "send it with lemmas (lemmas db ...), which signs each request in the form the db task takes",
        "LEMMAS_FORBIDDEN" if msg.contains("grant") || msg.contains("a viewer") || msg.contains("a developer") => "a grant comes from the accounts service for one tenant and lasts 5 minutes: sign in again in the console, or ask an admin of your tenant for a role that may",
        "LEMMAS_FORBIDDEN" => "sign with the key whose public half is key= on the registry line named by --as (lemmas keygen makes a key)",
        "LEMMAS_REPLAY" => "a signed request is taken once: lemmas signs a new one each time. Is another lemmas sending with the same key file at once?",
        "LEMMAS_NOT_FOUND" if msg.contains("snapshot") => "lemmas db snapshots DB lists a database's snapshots; a time can be restored only from its oldest snapshot on",
        "LEMMAS_NOT_FOUND" if msg.contains("database") => "lemmas db list names the databases there are; one comes to be on its first write",
        "LEMMAS_NOT_FOUND" => "no record with that id: it was deleted, or the id is of another table",
        _ => return None,
    })
}
