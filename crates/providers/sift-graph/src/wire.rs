//! What Sift asks this provider for, and how it reads the answers.
//!
//! Everything here is a pure function over bytes, which is what makes D-65's fixture corpus
//! worth having: a request builder can be asserted on without a socket, and "Sift MUST NOT
//! fetch whole messages" is a claim about a *target string* that a test can read.
//!
//! # Four rules from `docs/mail/providers/microsoft-graph.md`, made mechanical
//!
//! 1. **Every read names its fields.** [`ENVELOPE_SELECT`] is the whole of what an envelope
//!    fetch asks for, and no target here carries `$expand` — the option that turns a list of
//!    messages into a list of messages *with their attachments' bytes*.
//! 2. **The delta is the only path by which change is applied.** Nothing else in this module
//!    produces a [`Change`].
//! 3. **An expired delta link is a recovery, not an error.** It leaves here as
//!    [`Refusal::CursorInvalidated`], never as a denial.
//! 4. **A paging link is followed only to the host it was issued by.** The provider hands back
//!    absolute URLs; one naming any other host is refused rather than fetched, because the
//!    bearer token travels with every request this adapter makes.

use sift_provider::adapter::calendar::{self, Invitation, Kind, Moment, Organizer};
use sift_provider::adapter::{
    AuthenticationReport, Change, Envelope, OpenedHeaders, Provenance, RemoteFolderId,
    RemoteMessageId, SearchTerm,
};
use sift_provider::authres::{self, Verdict};
use sift_provider::unsubscribe::{self, UnsubscribeReport};

use crate::folder::Folder;

mod batch;
mod date;
mod message;
mod parse;
mod target;

pub use batch::*;
pub use date::*;
pub use message::*;
pub use parse::*;
pub use target::*;

/// The one host this adapter speaks to. Consumer and organizational accounts share it.
pub const API_HOST: &str = "graph.microsoft.com";

/// The version every direct request is rooted at. Requests inside a batch are relative to it.
pub const ROOT: &str = "/v1.0";

/// The published cap on requests inside one batch.
///
/// Both of the capability table's batch rows declare it, with its published source, because
/// an envelope fetch and a mutation batch each travel as one batch. The adapter chunks to it
/// regardless, so that a caller planning against a larger figure cannot build a batch the
/// provider refuses whole.
pub const BATCH_CAP: u32 = 20;

/// [`BATCH_CAP`], as the length a slice is chunked to.
pub const BATCH_LIMIT: usize = BATCH_CAP as usize;

/// The fields an envelope fetch asks for, and the whole of it.
///
/// Each is needed by something named: the list row, FR-37's tags, the read and flagged axes,
/// FR-20's attachment presence, D-55's sort key, and D-44 — whose join is scoped on `conversationId`, narrowed by
/// `internetMessageId`, and corroborated by a digest over the sender, the origination date
/// and the subject.
///
/// **The reference chain is not here.** The published resource exposes `References` and
/// `In-Reply-To` only inside the whole header block, and asking for that block on every
/// envelope would cost more than the rest of the envelope together. Threading does not need
/// it — this provider supplies a native conversation identifier, which FR-11 prefers — and a
/// digest computed without it is computed without it on both sides of every move, so it still
/// corroborates like with like.
pub const ENVELOPE_SELECT: &[&str] = &[
    "id",
    "conversationId",
    "internetMessageId",
    "subject",
    "from",
    "toRecipients",
    // FR-20's recipient operator covers everyone the message was visibly sent to (#289).
    "ccRecipients",
    "receivedDateTime",
    "sentDateTime",
    "bodyPreview",
    "parentFolderId",
    "categories",
    "isRead",
    "flag",
    "hasAttachments",
];

/// What FR-28's verdict and FR-42's destination are read from: the header block, and the sender
/// alignment is measured against.
///
/// **Not part of [`ENVELOPE_SELECT`].** The block cannot be narrowed to one header, and on
/// Exchange Online mail it is about ten kilobytes before compression — several times the rest
/// of the envelope — so it is asked for only by [`authentication_target`].
pub const AUTHENTICATION_SELECT: &[&str] = &["from", "internetMessageHeaders"];

/// What FR-45's summary is read from: the meeting fields the provider keeps on the message.
///
/// **Not the event behind them.** That is the `event` navigation property, which belongs to
/// the person's calendar and needs a calendar scope; these are properties of the message and
/// are read under the mail scope alone. They belong to two types derived from the message, so
/// each is named with its type, which is the form a selection on the base type takes.
pub const INVITATION_SELECT: &[&str] = &[
    "subject",
    "from",
    "microsoft.graph.eventMessage/meetingMessageType",
    "microsoft.graph.eventMessage/startDateTime",
    "microsoft.graph.eventMessage/endDateTime",
    "microsoft.graph.eventMessage/isAllDay",
    "microsoft.graph.eventMessage/location",
    "microsoft.graph.eventMessage/recurrence",
    "microsoft.graph.eventMessageRequest/meetingRequestType",
];

/// The preference header an invitation's read sends: every time in UTC, stated rather than
/// left to a default the provider may change.
pub const INVITATION_PREFERENCE: &str = "outlook.timezone=\"UTC\"";

/// What a folder listing asks for.
pub const FOLDER_SELECT: &[&str] = &["id", "displayName", "parentFolderId", "childFolderCount"];

/// What an attachment listing asks for. **Not `contentBytes`**: the listing is the structure,
/// and the bytes are fetched one attachment at a time only when somebody asks.
pub const ATTACHMENT_SELECT: &[&str] = &["id", "name", "contentType", "size", "isInline"];

/// What a delta page asks for: the identifier, and nothing the envelope fetch will ask again.
pub const DELTA_SELECT: &[&str] = &["id"];

/// What the signed-in user's profile is asked for — D-89's address, and nothing else about
/// the person. `mail` is the mailbox's primary address; `userPrincipalName` is the sign-in
/// name, which for a personal account is the address and for a work or school account
/// usually is.
pub const USER_SELECT: &[&str] = &["mail", "userPrincipalName"];

/// How many folders a listing page asks for.
pub const FOLDER_PAGE: u32 = 100;

/// The body part identifiers [`crate::Graph::structure`] describes.
///
/// The provider exposes one body per message rather than a MIME tree, and converts between
/// the two representations on request. Both are offered so that stage 2's choice is made
/// above the adapter, where it is made for every provider alike.
pub const BODY_HTML: &str = "body.html";
pub const BODY_TEXT: &str = "body.text";

/// The prefix of an attachment's part identifier.
pub const ATTACHMENT_PART: &str = "attachment:";

/// What went wrong that is not a transport failure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// The answer did not parse as this provider's own JSON.
    Malformed(&'static str),
    /// The stored delta link has expired.
    ///
    /// **Not an error.** D-82 moves the folder to `Invalidated` and NFR-18's recovery
    /// follows without asking the user anything.
    CursorInvalidated,
    /// The provider refused in its own terms, with its own message.
    Denied { status: u16, message: String },
}

#[cfg(test)]
mod tests;
