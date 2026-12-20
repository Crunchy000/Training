//! Why a batch failed, as the run (or the tenant's `lab`) is told: the
//! message, a stable `code` a program can match on, the statement of the
//! batch it failed on, and a `hint` saying what to do about it.
//!
//! ```text
//! {"error": "statement 2: UNIQUE constraint failed: kv.k", "kind": "sql",
//!  "code": "SQLITE_CONSTRAINT_PRIMARYKEY", "statement": 2,
//!  "hint": "a row with that key is there already: ..."}
//! ```
//!
//! A code is SQLite's extended result code by its C name
//! (`SQLITE_CONSTRAINT_UNIQUE`, `SQLITE_ERROR`, ...) when SQLite refused
//! the statement, else one of the task's own, `LAB_...`:
//!
//! | code | what |
//! |---|---|
//! | `LAB_BAD_REQUEST` | the request is not a batch the task takes |
//! | `LAB_TOO_BIG` | over 100 statements, or 4 MiB, in one batch (or of a document batch's writes, `docs_write_mib=`) |
//! | `LAB_PARAMS` | a statement given more or fewer values than it takes |
//! | `LAB_NOT_ALLOWED` | a statement a batch may not run (BEGIN, ATTACH, most PRAGMAs) |
//! | `LAB_TOO_LONG` | the batch ran past its budget of SQLite steps (`steps_k=`), or a document batch read more than it may (`docs_read_k=`, `docs_read_mib=`) |
//! | `LAB_QUOTA` | the tenant stores as many document bytes as it may (`docs_tenant_mib=`): only deletes go through |
//! | `LAB_DB_FULL` | the database is at its largest size (`max_gib=`) |
//! | `LAB_NO_MEMORY` | the batch needed more memory than its share (`batch_mib=`) |
//! | `LAB_ANSWER_TOO_BIG` | the batch's rows took more than its share (`batch_mib=`) |
//! | `LAB_NO_DATABASE` | a database the function's line does not give it |
//! | `LAB_RETRY` | certainly not applied (`kind` "retry") |
//! | `LAB_UNKNOWN` | it may or may not have been applied (`kind` "unknown") |
//! | `LAB_DOC_QUERY` | a document call's filter, update, sort or index the task does not take (`docs`) |
//! | `LAB_DOC_TYPE` | an update met a field of another type (`$inc` on a string, `$push` on a number) |
//! | `LAB_NOT_A_COLLECTION` | a document call on a table (or view) of the database that is not a collection |
//! | `LAB_INTERNAL` | the task's own statement failed (a bug: tell us) |
//!
//! And for a tenant's own calls (`lab`, `POST /sql`): `LAB_NO_KEYS` (the
//! node takes none), `LAB_BAD_MESSAGE`, `LAB_FORBIDDEN` (not the key on
//! the signer's line), `LAB_REPLAY` (a sequence already taken) and
//! `LAB_NOT_FOUND` (no such database); for its history (`lab db history`,
//! `export --at`, `restore --at`): `LAB_TOO_EARLY` (before the history
//! kept), `LAB_TOO_LATE` (after the last commit), `LAB_RESTORE_TOO_BIG`.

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
        Fail::new("LAB_BAD_REQUEST", msg)
    }
}

impl From<&str> for Fail {
    fn from(msg: &str) -> Fail {
        Fail::new("LAB_BAD_REQUEST", msg)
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

/// SQLite's result code `rc` (extended, as the task opens its databases)
/// by its C name; an extended code this does not know by its primary's.
pub fn code_name(rc: i32) -> &'static str {
    match rc {
        // The extended codes a batch is likely to meet.
        257 => "SQLITE_ERROR_MISSING_COLLSEQ",
        513 => "SQLITE_ERROR_RETRY",
        275 => "SQLITE_CONSTRAINT_CHECK",
        531 => "SQLITE_CONSTRAINT_COMMITHOOK",
        787 => "SQLITE_CONSTRAINT_FOREIGNKEY",
        1043 => "SQLITE_CONSTRAINT_FUNCTION",
        1299 => "SQLITE_CONSTRAINT_NOTNULL",
        1555 => "SQLITE_CONSTRAINT_PRIMARYKEY",
        1811 => "SQLITE_CONSTRAINT_TRIGGER",
        2067 => "SQLITE_CONSTRAINT_UNIQUE",
        2323 => "SQLITE_CONSTRAINT_VTAB",
        2579 => "SQLITE_CONSTRAINT_ROWID",
        2835 => "SQLITE_CONSTRAINT_PINNED",
        3091 => "SQLITE_CONSTRAINT_DATATYPE",
        _ => match rc & 0xff {
            1 => "SQLITE_ERROR",
            2 => "SQLITE_INTERNAL",
            3 => "SQLITE_PERM",
            4 => "SQLITE_ABORT",
            5 => "SQLITE_BUSY",
            6 => "SQLITE_LOCKED",
            7 => "SQLITE_NOMEM",
            8 => "SQLITE_READONLY",
            9 => "SQLITE_INTERRUPT",
            10 => "SQLITE_IOERR",
            11 => "SQLITE_CORRUPT",
            12 => "SQLITE_NOTFOUND",
            13 => "SQLITE_FULL",
            14 => "SQLITE_CANTOPEN",
            15 => "SQLITE_PROTOCOL",
            16 => "SQLITE_EMPTY",
            17 => "SQLITE_SCHEMA",
            18 => "SQLITE_TOOBIG",
            19 => "SQLITE_CONSTRAINT",
            20 => "SQLITE_MISMATCH",
            21 => "SQLITE_MISUSE",
            22 => "SQLITE_NOLFS",
            23 => "SQLITE_AUTH",
            24 => "SQLITE_FORMAT",
            25 => "SQLITE_RANGE",
            26 => "SQLITE_NOTADB",
            _ => "SQLITE_ERROR",
        },
    }
}

/// What to do about an error of `code` whose message is `msg`.
pub fn hint(code: &str, msg: &str) -> Option<&'static str> {
    Some(match code {
        "SQLITE_CONSTRAINT_PRIMARYKEY" if msg.contains("._id") => {
            "a document with that _id is in the collection already: to change it, update or replace it (with upsert to make it if it is not there)"
        }
        "SQLITE_CONSTRAINT_UNIQUE" if msg.contains("index '") && msg.contains('.') => "a unique index of the collection has a document with that value already",
        "SQLITE_CONSTRAINT_CHECK" if msg.contains("a document is a JSON object") => "each document is a JSON object: {\"name\": \"ada\"}, not a number, a string or a list",
        "SQLITE_CONSTRAINT_CHECK" if msg.contains("an _id is a string or an integer") => "give a document's _id as a string or an integer, or none, and one is made",
        "LAB_DOC_QUERY" => "the document calls take a subset of MongoDB's filters and updates (SQLSHARD.md, \"Documents\"); for anything else, SQL on the collection's table (its columns _id and doc)",
        "LAB_DOC_TYPE" => "the update met a field of another type than it works on: look at the document, or $set the field first",
        "LAB_NOT_A_COLLECTION" => "a collection's table is made by its first insert (or index); a table made by SQL is not one: give the collection another name",
        "SQLITE_CONSTRAINT_UNIQUE" | "SQLITE_CONSTRAINT_PRIMARYKEY" | "SQLITE_CONSTRAINT_ROWID" => {
            "a row with that key is there already: to change it, use INSERT OR REPLACE, or INSERT ... ON CONFLICT DO UPDATE; to keep the one there, INSERT OR IGNORE"
        }
        "SQLITE_CONSTRAINT_FOREIGNKEY" => "foreign keys are on: insert the row it refers to first, or delete the rows that refer to one before deleting it",
        "SQLITE_CONSTRAINT_NOTNULL" => "the column is NOT NULL: give it a value, or give the column a DEFAULT",
        "SQLITE_CONSTRAINT_CHECK" => "a CHECK constraint of the table refused the value",
        "SQLITE_CONSTRAINT_DATATYPE" | "SQLITE_MISMATCH" => "a value of the wrong type for its column (a STRICT table's, or an INTEGER PRIMARY KEY, which takes integers)",
        "SQLITE_TOOBIG" => "a value may be at most 2 MB and a statement's SQL at most 100 KB: keep big values in object storage, and their keys here",
        "SQLITE_RANGE" => "a parameter's number is beyond those the statement has",
        "LAB_PARAMS" => "give a value for each parameter the statement has (each ?, ?N, :name), with bind(...)",
        "LAB_NOT_ALLOWED" => {
            "a batch is one transaction on one database: send statements that belong together as one batch (batch([...]), or exec() for SQL text), and only the PRAGMAs that read or check the schema"
        }
        "LAB_TOO_LONG" if msg.contains("a call may read") => "a document batch may read docs_read_k= entries and docs_read_mib= of documents (the db task's line): give the filter an index, or page with a limit and a range on _id",
        "LAB_TOO_BIG" if msg.contains("a call may write") => "a document batch may write docs_write_mib= (the db task's line): send the documents in several batches",
        "LAB_QUOTA" => "the tenant stores as many document bytes as it may (docs_tenant_mib= on the db task's line): delete what is not needed (deletes still go through); the space counts again once the store compacts",
        "LAB_TOO_LONG" => "the batch ran past its budget of SQLite steps (steps_k= on the db task's line): give its WHERE and ORDER BY an index, or do the work in smaller batches",
        "LAB_DB_FULL" => "the database is at its largest size (max_gib= on the db task's line): delete what is not needed, then VACUUM",
        "LAB_TOO_BIG" => "a batch is at most 100 statements and 4 MiB: send the rest in another batch",
        "LAB_NO_DATABASE" => "a function may use only the databases its registry line gives it (db for its own, db=NAME,... for its tenant's)",
        "LAB_BAD_REQUEST" if msg.contains("more than one statement") => "a statement is one SQL statement: give each its own entry, or run SQL text of several with exec()",
        "LAB_RETRY" => "certainly not applied: no node could serve the database just now (a lease moving between nodes). The bindings try twice more; then try the request again",
        "LAB_UNKNOWN" => "it may or may not have been applied: the store did not confirm the commit in time. Read before writing again, or make the write safe to repeat (a unique key with INSERT OR IGNORE, or ON CONFLICT)",
        "LAB_INTERNAL" => "the db task's own statement failed: a bug, not the batch's fault",
        "LAB_NO_KEYS" => "the db task takes a tenant's calls only with keys=PATH on its line (the registry file, with each line's key=)",
        "LAB_BAD_MESSAGE" => "send it with lab (lab db ...), which signs each request in the form the db task takes",
        "LAB_FORBIDDEN" => "sign with the key whose public half is key= on the registry line named by --as (lab keygen makes a key)",
        "LAB_REPLAY" => "a signed request is taken once: lab signs a new one each time. Is another lab sending with the same key file at once?",
        "LAB_NOT_FOUND" => "lab db list names the databases there are; one comes to be on its first write",
        "LAB_NO_MEMORY" => "a batch may take batch_mib= of memory (the db task's line): sort or group fewer rows at once, give its ORDER BY or GROUP BY an index, or split the work into smaller batches",
        "LAB_ANSWER_TOO_BIG" => "a batch's rows, all of them, may take batch_mib= (the db task's line): select fewer columns, or page with WHERE key > last ORDER BY key LIMIT n",
        "LAB_TOO_EARLY" => "the store keeps a database's history for keep= on the db task's line (lab db history DB shows from when): give a later --at",
        "LAB_TOO_LATE" => "that time is after the last commit: leave --at out for the database as it is now",
        "LAB_RESTORE_TOO_BIG" => "a restore in place changes at most 48 MiB of the database in one commit: export the database at that time (lab db export DB --at TIME) and load what you need from it",
        "SQLITE_ERROR" if msg.contains("no such table") => "make the table first: a migration (lab db migrations apply), or CREATE TABLE IF NOT EXISTS",
        "SQLITE_ERROR" if msg.contains("no such column") => "the table has no column of that name: PRAGMA table_info(TABLE) lists those it has",
        "SQLITE_ERROR" if msg.contains("syntax error") => "SQLite's SQL: https://sqlite.org/lang.html",
        _ => return None,
    })
}
