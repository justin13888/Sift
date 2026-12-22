//! The declared table, refined by what the server says about this account.

use core::cell::{Cell, OnceCell};

use sift_provider::capability::{ArchiveSemantics, Capabilities, Magnitude, MagnitudeSource};

use crate::wire::{Mailbox, Session};

/// The capability table [`super::Jmap`] plans against, as the session and the mailbox list
/// refine what [`crate::capabilities`] declares.
///
/// Both tables are built once, so the adapter can lend either out by reference; which one is
/// in force follows the latest mailbox list.
#[derive(Debug)]
pub(super) struct Refined {
    /// What is planned against until the session has been read.
    declared: Capabilities,
    /// The table as the session refined it. Set once, from the first session read.
    by_session: OnceCell<Capabilities>,
    /// The same, on an account with no mailbox in the archive role.
    without_archive: OnceCell<Capabilities>,
    /// Whether the latest mailbox list had no mailbox in the archive role, or `None` before
    /// the first one has been read.
    archive_absent: Cell<Option<bool>>,
}

impl Refined {
    pub(super) const fn new(declared: Capabilities) -> Self {
        Self {
            declared,
            by_session: OnceCell::new(),
            without_archive: OnceCell::new(),
            archive_absent: Cell::new(None),
        }
    }

    /// Whether both refinements have been made: the session and a mailbox list have been
    /// read. Until then [`Self::current`] still holds a row of the declared table (#354).
    pub(super) fn is_refined(&self) -> bool {
        self.by_session.get().is_some() && self.archive_absent.get().is_some()
    }

    /// The table in force.
    pub(super) fn current(&self) -> &Capabilities {
        let by_session = self.by_session.get().unwrap_or(&self.declared);
        if self.archive_absent.get() == Some(true) {
            self.without_archive
                .get_or_init(|| without_archive(by_session))
        } else {
            by_session
        }
    }

    /// Refine by what the session advertises. Only the first session read counts.
    pub(super) fn session(&self, session: &Session) {
        let _ = self.by_session.set(refine(&self.declared, session));
    }

    /// Refine by the mailbox list just read: archive is absent while no mailbox carries the
    /// archive role, and back once one does.
    pub(super) fn mailboxes(&self, mailboxes: &[Mailbox]) {
        self.archive_absent.set(Some(!mailboxes.iter().any(|m| {
            m.role
                .as_deref()
                .is_some_and(|r| r.eq_ignore_ascii_case("archive"))
        })));
    }
}

/// `declared`, refined by what `session` advertises.
///
/// JMAP is the one provider whose limits are **fetched rather than assumed**: the session
/// states how many objects one call may get and how many it may set, and Q-9's two batch
/// rows are those two numbers: a fetch is one get, and a mutation batch is one set.
fn refine(declared: &Capabilities, session: &Session) -> Capabilities {
    let mut table = declared.clone();
    // The server states them, in the protocol's own terms, for this account — which is
    // the claim `Published` makes, rather than a number somebody chose.
    table.max_fetch_batch_size = Magnitude::Known {
        value: session.max_objects_in_get,
        source: MagnitudeSource::Published,
    };
    table.max_mutation_batch_size = Magnitude::Known {
        value: session.max_objects_in_set,
        source: MagnitudeSource::Published,
    };
    table
}

/// `table` on an account with no archive mailbox (#330).
///
/// A message must stay in at least one mailbox, so archive is the inbox removed **and** the
/// archive mailbox added; with no archive mailbox there is nowhere to land it, and the patch
/// refuses it without a request. D-98 makes such an intent absent rather than offered and
/// refused, so the account declares that there is no archive.
fn without_archive(table: &Capabilities) -> Capabilities {
    Capabilities {
        archive: ArchiveSemantics::None,
        ..table.clone()
    }
}
