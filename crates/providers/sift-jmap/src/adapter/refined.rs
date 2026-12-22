//! The declared table, refined by what the server says about this account.

use core::cell::{Cell, OnceCell};

use sift_provider::capability::{
    ArchiveSemantics, Capabilities, JunkReporting, Magnitude, MagnitudeSource,
};

use crate::wire::{Mailbox, Session};

/// The capability table [`super::Jmap`] plans against, as the session and the mailbox list
/// refine what [`crate::capabilities`] declares.
///
/// Every table is built once, so the adapter can lend any of them out by reference; which one
/// is in force follows the latest mailbox list.
#[derive(Debug)]
pub(super) struct Refined {
    /// What is planned against until the session has been read.
    declared: Capabilities,
    /// The table as the session refined it. Set once, from the first session read.
    by_session: OnceCell<Capabilities>,
    /// The same, less what a mailbox list lacking a role takes away: one table for each
    /// non-empty [`Absent`], at its [`Absent::index`] less one.
    lacking: [OnceCell<Capabilities>; 3],
    /// Which roles the latest mailbox list had no mailbox in, or `None` before the first one
    /// has been read.
    absent: Cell<Option<Absent>>,
}

/// The roles whose absence from the mailbox list takes an intent away from the account.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Absent {
    /// No mailbox in the archive role (#330).
    archive: bool,
    /// No mailbox in the junk role (#332).
    junk: bool,
}

impl Absent {
    /// What `mailboxes` lacks, matching each role case-insensitively as the patch does, so
    /// the declaration and the patch cannot disagree about whether a mailbox exists.
    fn of(mailboxes: &[Mailbox]) -> Self {
        let lacks = |role: &str| {
            !mailboxes.iter().any(|m| {
                m.role
                    .as_deref()
                    .is_some_and(|r| r.eq_ignore_ascii_case(role))
            })
        };
        Self {
            archive: lacks("archive"),
            junk: lacks("junk"),
        }
    }

    /// Zero where nothing is absent; otherwise one more than the slot in
    /// [`Refined::lacking`] its table is kept in.
    const fn index(self) -> usize {
        self.archive as usize | (self.junk as usize) << 1
    }

    /// `table`, less what is absent.
    fn applied(self, table: &Capabilities) -> Capabilities {
        let mut table = table.clone();
        if self.archive {
            without_archive(&mut table);
        }
        if self.junk {
            without_junk(&mut table);
        }
        table
    }
}

impl Refined {
    pub(super) const fn new(declared: Capabilities) -> Self {
        Self {
            declared,
            by_session: OnceCell::new(),
            lacking: [OnceCell::new(), OnceCell::new(), OnceCell::new()],
            absent: Cell::new(None),
        }
    }

    /// Whether both refinements have been made: the session and a mailbox list have been
    /// read. Until then [`Self::current`] still holds a row of the declared table (#354).
    pub(super) fn is_refined(&self) -> bool {
        self.by_session.get().is_some() && self.absent.get().is_some()
    }

    /// The table in force.
    pub(super) fn current(&self) -> &Capabilities {
        let by_session = self.by_session.get().unwrap_or(&self.declared);
        match self.absent.get() {
            Some(absent) if absent.index() > 0 => {
                self.lacking[absent.index() - 1].get_or_init(|| absent.applied(by_session))
            }
            _ => by_session,
        }
    }

    /// Refine by what the session advertises. Only the first session read counts.
    pub(super) fn session(&self, session: &Session) {
        let _ = self.by_session.set(refine(&self.declared, session));
    }

    /// Refine by the mailbox list just read: archive is absent while no mailbox carries the
    /// archive role, junk reporting while none carries the junk role, and each is back once
    /// one does.
    pub(super) fn mailboxes(&self, mailboxes: &[Mailbox]) {
        self.absent.set(Some(Absent::of(mailboxes)));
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
const fn without_archive(table: &mut Capabilities) {
    table.archive = ArchiveSemantics::None;
}

/// `table` on an account with no junk mailbox (#332).
///
/// A junk report is the junk keywords **and** the move to the junk mailbox; with no junk
/// mailbox the patch refuses it without a request (#313), so the account declares that it has
/// no junk reporting, and D-40's report and not-junk affordances are both absent (FR-39,
/// D-98) rather than offered and refused.
const fn without_junk(table: &mut Capabilities) {
    table.junk_reporting = JunkReporting::None;
}
