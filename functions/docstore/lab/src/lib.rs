//! The document store on object storage (`../../../../DOCSTORE.md`).
//!
//! One sorted keyspace, shared by every tenant's databases on a log, kept
//! as a log of numbered records (each put only if its number is free) and
//! levels of sorted runs. Documents, secondary indexes and multi-document
//! transactions on top, checked optimistically: any node may write, and a
//! commit is refused if a newer record changed anything it read; and on
//! them the API, tables of records in the shape of Airtable's and
//! singletons.
//!
//! * [`keys`]: where a tenant's database sits in the keyspace (the
//!   verified `dockeys`), and order-preserving keys for documents and
//!   index entries within it.
//! * [`query`]: filters, updates, sorts and projections.
//! * [`docs`]: documents in collections, the layer under the API.
//! * [`tables`]: tables of records, the API (`db::rest` over REST).
//! * [`indexes`]: the indexes a table's fields declare, built beside the
//!   calls, a batch at a time.
//! * [`objects`]: singletons, one state per kind and name.
//! * [`automations`]: a function run when records change, at a schedule
//!   or at a singleton's alarm, from an event queued in the same commit.
//! * [`attachments`]: files in a record's field, kept beside the record.
//! * [`snapshots`]: a database copied out as of one record, and restored
//!   from a snapshot or to a time.
//! * [`parquet`]: a snapshot's tables written as Parquet files ([`lz4`]
//!   compresses their pages).
//!
//! No I/O: the db task gives it a store and a clock ([`store::Env`]).

#![no_std]
#![forbid(unsafe_code)]
#![allow(async_fn_in_trait)]

extern crate alloc;
#[cfg(test)]
extern crate std;

#[path = "../core/dockeys.rs"]
#[allow(dead_code, unused_imports, unused_variables)]
pub mod dockeys;

#[path = "../core/docconflict.rs"]
#[allow(dead_code, unused_imports, unused_variables)]
pub mod docconflict;

#[path = "../core/sha256.rs"]
#[allow(dead_code, unused_imports, unused_variables)]
mod sha256_impl;

pub mod attachments;
pub mod cel;
pub mod details;
pub mod indexes;
pub mod links;
pub mod lookups;
pub mod automations;
pub mod fields;
pub mod formulas;
pub mod rollups;
pub mod docs;
pub mod keys;
pub mod log;
pub mod lsm;
pub mod mem;
pub mod objects;
pub mod query;
pub mod lz4;
pub mod parquet;
pub mod snapshots;
pub mod sst;
pub mod store;
pub mod tables;
pub mod tables_parquet;

/// What every module uses of `alloc`.
pub(crate) mod prelude {
    pub use alloc::boxed::Box;
    pub use alloc::format;
    pub use alloc::string::{String, ToString};
    pub use alloc::vec;
    pub use alloc::vec::Vec;
}

#[derive(Debug, Clone, PartialEq)]
pub enum Error {
    /// A newer commit changed what the transaction read: certainly not
    /// applied, safe to run again.
    Conflict,
    /// The document is no longer at the version given (If-Match failed).
    Precondition,
    /// A unique index (or _id) already has the value.
    Duplicate(alloc::string::String),
    Invalid(alloc::string::String),
    /// The commit's put went unanswered: it may or may not have stored.
    Unknown(alloc::string::String),
    Store(alloc::string::String),
    Corrupt(alloc::string::String),
    /// Over a limit of the call's (what it may read or write).
    Limit(alloc::string::String),
    /// The tenant stores as much as it may: only deletes go through.
    Quota(alloc::string::String),
    /// Too many of the tenant's commits wait on this node: certainly not
    /// applied, try again shortly.
    Busy(alloc::string::String),
    /// No such record.
    NotFound(alloc::string::String),
    /// A value does not meet its field's rule (`fields`): nothing written.
    Rule(alloc::string::String),
    /// An update's `when` did not hold of the record: nothing written.
    Condition(alloc::string::String),
}

impl core::fmt::Display for Error {
    fn fmt(&self, f: &mut core::fmt::Formatter) -> core::fmt::Result {
        write!(f, "{self:?}")
    }
}

/// SHA-256 of the parts, one after the other (verified: `src/sha256.rs`).
pub fn sha256(parts: &[&[u8]]) -> [u8; 32] {
    let mut h = sha256_impl::Sha256::new();
    for p in parts {
        // Only past 2^61 bytes is anything refused.
        let _ = h.update(p);
    }
    h.finish()
}
