//! Where a delta page becomes rows — and the one transaction that makes it safe.
//!
//! # The rule this module exists to keep
//!
//! **A delta page and the cursor that follows it advance in one transaction.** D-82 states
//! it and gives the reason in four words: a cursor advancing past change that was not
//! applied is silent data loss. Silent in the worst way, too — the messages were never seen,
//! so nothing afterwards is inconsistent. There is no repair pass that could find it.
//!
//! Everything else here follows from that. The adapter is asked for a page, envelopes are
//! fetched for what the page names, and only then is one transaction opened that writes the
//! rows and the cursor together. If anything fails before the commit, the cursor is where it
//! was and the page is re-applied — which is safe because reapplication is safe, the property
//! D-82 leans on and records as its weak point.
//!
//! # What is *not* here
//!
//! Retry, backoff, and any decision about when to run. D-87 puts a stated delay on D-25's
//! wheel; this module is called when the scheduler says so and returns when it is done.

use crate::join;
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use sift_foundation::identity::{LocalId, LocalIdGenerator};
use sift_foundation::normalize;
use sift_provider::adapter::{
    AuthenticationReport, Change, Delta, Envelope, OpenedHeaders, Provenance, RemoteFolder,
    RemoteFolderId, RemoteMessageId, SpecialUse,
};
use sift_provider::unsubscribe::UnsubscribeReport;
use sift_store::flags;
use sift_store::schema::{HELD_DEPARTURES, HELD_SELECT};

mod folders;
mod moves;
mod page;
mod presence;
mod threads;
mod write;

pub use folders::*;
pub use moves::*;
pub use page::*;
pub use presence::*;
pub use write::*;

/// What went wrong writing.
#[derive(Debug)]
pub enum IngestError {
    Store(rusqlite::Error),
    /// A folder the page names is not one this account knows about.
    UnknownFolder(RemoteFolderId),
}

impl From<rusqlite::Error> for IngestError {
    fn from(e: rusqlite::Error) -> Self {
        Self::Store(e)
    }
}

impl core::fmt::Display for IngestError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Store(e) => write!(f, "the store refused: {e}"),
            Self::UnknownFolder(id) => write!(f, "no folder `{}` in this account", id.0),
        }
    }
}

impl std::error::Error for IngestError {}
