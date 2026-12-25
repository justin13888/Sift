//! What Sift asks this provider for, and how it reads the answers.
//!
//! Everything here is a pure function over bytes. That is deliberate and it is what makes
//! D-65's fixture corpus worth having: the request builders can be asserted on without a
//! socket, and "Sift MUST NOT fetch whole messages" is a claim about a *target string* that
//! a test can read.
//!
//! # Three rules from `docs/mail/providers/gmail.md`, made mechanical
//!
//! 1. **Envelope fetches request metadata only, through the batch endpoint.** The
//!    full-message endpoint is the convenient one, which is why this is the provider where
//!    the rule is easiest to break by accident. [`envelope_target`] cannot express it.
//! 2. **The history feed is the only path by which change is applied.** Nothing else in this
//!    module produces a [`Change`].
//! 3. **A cursor outside the retained window is a recovery, not an error.** It arrives as a
//!    404 from the history endpoint and leaves here as [`Refusal::CursorInvalidated`].

use base64::Engine as _;
use sift_provider::adapter::{
    AuthenticationReport, Change, Denial, Envelope, Provenance, RemoteFolderId, RemoteMessageId,
    SearchTerm,
};
use sift_provider::unsubscribe::{self, UnsubscribeReport};
use sift_provider::{authres, rfc5322};

use crate::label::Label;

mod batch;
mod list;
mod message;
mod refusal;
mod target;

pub use batch::*;
pub use list::*;
pub use message::*;
pub use refusal::*;
pub use target::*;

/// The version prefix every path shares. `me` rather than an address: the token identifies
/// the account, and putting the address in the path would mean the adapter had to know it.
pub const USER: &str = "/gmail/v1/users/me";

/// The headers an envelope fetch asks for, and the whole of it.
///
/// Each one is needed by something named: the first five by the list row and FR-20's
/// operators, whose `to:` asks about `To` and `Cc` together (#289); the next three by D-44,
/// whose corroborating digest is over the originator address, the origination date, the
/// normalized subject and the reference chain; then FR-28's, which reads the verdict the
/// account's server wrote at delivery; and the last by FR-42. The header that offers one-click
/// unsubscribing is not asked for, because Sift never makes the request it offers (D-138).
pub const ENVELOPE_HEADERS: &[&str] = &[
    "Subject",
    "From",
    "To",
    "Cc",
    "Date",
    "Message-ID",
    "References",
    "In-Reply-To",
    "Authentication-Results",
    "List-Unsubscribe",
];

/// The authserv-id Gmail's receiving servers write on `Authentication-Results`, and the only
/// one FR-28 believes on this provider.
pub const AUTHSERV_ID: &str = "mx.google.com";

/// What went wrong that is not a transport failure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// The answer did not parse as this provider's own JSON.
    Malformed(&'static str),
    /// The stored cursor is outside the provider's retained history window.
    ///
    /// **Not an error.** D-82 moves the folder to `Invalidated` and NFR-18's recovery
    /// follows without asking the user anything.
    CursorInvalidated,
    /// The provider refused in its own terms, with its own message — and, where its error
    /// document carries a machine reason this adapter's table holds, what that reason means.
    ///
    /// The message is the provider's prose and quotes project numbers and addresses back; it
    /// is for the error a caller is handed, never for the diagnostic log. Only `denial`, a
    /// closed-table value, travels to the log.
    Denied {
        status: u16,
        message: String,
        denial: Option<Denial>,
    },
}

#[cfg(test)]
mod tests;
