//! The adapter contract: seven responsibilities, and nothing more.
//!
//! `docs/mail/provider-model.md` enumerates them and says "nothing more" in as many words.
//! The list is short on purpose — everything an adapter is *not* asked to do is something
//! that would otherwise be done four times, differently. The seventh, FR-21's server-side
//! search, was the last to be named: until it was, nothing above an adapter could ask a
//! provider to search, and the body of any message nobody had opened was unfindable.
//!
//! Notably absent: threading (D-103 assigns local identity), identity joins (D-44 is one
//! rule serving four consumers), retry and backoff (D-87 puts a stated delay on the wheel
//! rather than in a sleep), conflict resolution (D-38 lives in the presentation layer),
//! and any decision about *when* to run (D-25's wheel owns that).

use crate::capability::Capabilities;
use crate::unsubscribe::UnsubscribeReport;

mod failure;

pub use failure::{Denial, Failure, MethodError, Reason};

/// One part of a message, as the provider describes it.
///
/// **Owned by the MIME crate rather than by this one**, and the edge points the way D-59
/// requires: a part descriptor is an internet-message-format concept, the rendering layer's
/// stage 2 chooses among them, and the rendering layer may not reach an adapter. So the type
/// is defined below the adapters and used by them — which is the same shape as the layer
/// table's own rule, that where a lower crate needs something from a higher one, the lower
/// crate defines it.
pub use sift_mime::select::PartDescriptor;

/// FR-45's event, as an adapter that reads one from its provider describes it.
pub use sift_mime::calendar;

/// A cursor into a provider's change feed. Opaque to everything above the adapter.
///
/// D-82 requires it be acquired **before** a folder's backfill walks history: backfill-first
/// loses every change in a window that on a large mailbox is hours, which is silent data
/// loss. The redundancy cursor-first creates is absorbed because reapplication is safe.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cursor(pub Vec<u8>);

/// Whether a message was *delivered* or merely *discovered*.
///
/// **This must be recorded from the first build.** FR-23's notification rule ships three
/// phases later and defines new mail as delivered-and-unread-at-that-moment; it cannot be
/// reconstructed afterwards without a resynchronization NFR-18 forbids.
///
/// D-84's cursor recovery marks everything it observes as `Discovered`, **including rows it
/// inserts**, and D-102's re-ingest after eviction does the same. A backfill discovers; only
/// a delta delivers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Provenance {
    /// The delta reported it as an arrival.
    Delivered,
    /// Backfill, cursor recovery, a full scan, or re-ingest after eviction.
    Discovered,
}

/// What the adapter is asked to do, and nothing more.
pub trait Adapter {
    type Error;

    /// What this account can do. Everything above plans against this and never against a
    /// provider name.
    fn capabilities(&self) -> &Capabilities;

    /// Whether [`Self::capabilities`] is already what this adapter's server says, rather than
    /// the table it declares before it has read anything from it — D-127 (#354).
    ///
    /// An adapter that refines its table from what its server reports answers `false` until
    /// it has read all of that. An account restored with a set an earlier adapter refined keeps
    /// it until then, so a reconnect does not put back a row the server had already ruled out.
    /// Every other adapter declares its whole table up front, so the default is `true`.
    fn capabilities_refined(&self) -> bool {
        true
    }

    /// 1. Enumerate folders.
    ///
    /// D-83: a folder that stops appearing here is **retired, not deleted**, and a new one
    /// is *discovered* rather than adopted — it is backfilled only if it is in FR-43's
    /// watched set.
    fn enumerate_folders(&self) -> Result<Vec<RemoteFolder>, Self::Error>;

    /// 2. Produce a delta against a cursor.
    ///
    /// The **only** path by which change is applied. Push answers "has something changed?";
    /// this answers "what changed?", and there is exactly one code path that applies it.
    fn delta(&self, folder: &RemoteFolderId, cursor: Option<&Cursor>)
    -> Result<Delta, Self::Error>;

    /// 3. Fetch envelopes.
    ///
    /// **Sift MUST NOT fetch whole messages.** Structure first, then only the part decided
    /// for display — a message carrying a 40 MB attachment costs a few kilobytes until the
    /// user asks for the attachment.
    fn fetch_envelopes(&self, ids: &[RemoteMessageId]) -> Result<Vec<Envelope>, Self::Error>;

    /// 4a. Describe a message's structure, without fetching any part's bytes.
    ///
    /// This is what "structure first" means, stated as an operation rather than as an
    /// aspiration: a message carrying a forty-megabyte attachment costs a few kilobytes here,
    /// and the attachment's bytes are fetched only if [`Self::fetch_part`] asks for them.
    ///
    /// It is also stage 2 of [the pipeline](../../../../docs/rendering/pipeline.md)'s input:
    /// choosing which alternative to render is a decision over *this*, and a caller that
    /// could not see the parts would have to guess.
    fn structure(&self, id: &RemoteMessageId) -> Result<Vec<PartDescriptor>, Self::Error>;

    /// 4b. Fetch a specific body part.
    fn fetch_part(&self, id: &RemoteMessageId, part: &str) -> Result<Vec<u8>, Self::Error>;

    /// 4c. Fetch a message's whole RFC 5322 source — FR-9's raw view, and nothing else.
    ///
    /// **The one whole-message fetch, and D-126 is what permits it.** It is made only because
    /// the person asked to see the source; nothing renders, indexes or prefetches through it,
    /// and *Sift MUST NOT fetch whole messages* holds for every other caller. The bytes are
    /// the provider's own whole-message form, never a source reassembled from parts.
    ///
    /// Refuses with a too-large failure past L-36 rather than truncating: a source cut short
    /// is one whose end the sender chose. An adapter that can learn the size before the bytes
    /// checks it there, so the transfer is not spent on an answer that will be refused.
    ///
    /// `None` where the provider has no whole-message form or this adapter has not been taught
    /// to ask, which the view states as unavailable rather than as an error. Not a seventh
    /// responsibility: it is the fourth's, reading the message at a different grain.
    ///
    /// # Errors
    /// The provider could not be reached, refused, or the source exceeds L-36.
    fn fetch_source(&self, _id: &RemoteMessageId) -> Result<Option<Vec<u8>>, Self::Error> {
        Ok(None)
    }

    /// 4d. Read what an open needs of one message's headers — FR-28's verdict and FR-42's
    /// destination — where [`Self::fetch_envelopes`] does not carry them.
    ///
    /// For a provider whose header block costs too much to ask for with every envelope, so the
    /// envelope fetch reports both as unasked and the open path asks here instead, once, for a
    /// message whose origin it needs. **One request for both**: they come out of the same
    /// block. Not a seventh responsibility: it is the third's, read at a different grain.
    ///
    /// Both unasked by default, which is "not offered": an adapter whose envelopes already
    /// carry them has nothing further to say here, and the caller stores nothing for that
    /// answer.
    ///
    /// # Errors
    /// The provider could not be reached or refused.
    fn opened_headers(&self, _id: &RemoteMessageId) -> Result<OpenedHeaders, Self::Error> {
        Ok(OpenedHeaders::default())
    }

    /// 4e. Read the event one invitation describes, from what the provider itself keeps on the
    /// message — FR-45.
    ///
    /// **For a provider that exposes no calendar part.** Where [`Self::structure`] lists one,
    /// the caller reads the event out of that and never asks here. Not a seventh
    /// responsibility: it is the fourth's, reading the message in the one form this provider
    /// offers it.
    ///
    /// `None` where the message is not an invitation, and by default, which asks nothing. The
    /// strings are the sender's, raw; whoever shows one normalizes it under NFR-54.
    ///
    /// # Errors
    /// The provider could not be reached or refused.
    fn invitation(
        &self,
        _id: &RemoteMessageId,
    ) -> Result<Option<calendar::Invitation>, Self::Error> {
        Ok(None)
    }

    /// 5. Apply a batch of mutations.
    ///
    /// Batched to [`Capabilities::batch_size`]. **A batch MUST NOT contain two intents for
    /// the same message**, because intents against one message apply in the order they were
    /// issued — always, including through batching and retry.
    fn apply(&self, batch: &[WireMutation]) -> Result<Vec<MutationOutcome>, Self::Error>;

    /// 6. Hold the change-notification stream once.
    ///
    /// A doorbell. It says something changed; it never says what.
    ///
    /// **One hold, blocking.** It returns `Ok(())` when the provider reports a change, and an
    /// error when the stream could not be held or ended without reporting one — the hold
    /// running out among them. Nothing is retried here: the caller decides when to hold it
    /// again, on the scheduler, and polls meanwhile (#176).
    ///
    /// Called only where [`Capabilities::push`](crate::capability::Capabilities) declares a
    /// stream, and only on an adapter lent to nothing else: it blocks for as long as the
    /// provider withholds its answer, and a sync waiting behind it would be a stalled account.
    fn watch(&self, folders: &[RemoteFolderId]) -> Result<(), Self::Error>;

    /// 7. Answer a server-side search — FR-21.
    ///
    /// **How a query reaches the body of a message nobody has opened.** D-53's backfill does
    /// not fetch bodies, so the local index holds envelopes for everything and bodies only for
    /// what was read (D-81); the provider's own index is the only place the rest is searchable.
    ///
    /// It takes FR-20's terms rather than a provider query string: the translation is this
    /// adapter's, and the layers above never write one. Every term passed is one
    /// [`ServerSearch`](crate::capability::ServerSearch) says this account evaluates — the
    /// caller applies the rest locally — and an adapter handed a term it did not declare
    /// **refuses rather than dropping it**, because a dropped term is a wider result set that
    /// nothing says was widened.
    ///
    /// Answers **identifiers only**, at most `limit` of them (L-32), in the provider's own
    /// order. Envelopes follow through [`Self::fetch_envelopes`] for the ones the store does not
    /// hold, and bodies never: *Sift MUST NOT fetch whole messages* holds here too.
    ///
    /// The query is not retained anywhere by the adapter — privacy's *queries are not
    /// retained* — and it leaves the process only in the request that carries it.
    fn search(
        &self,
        terms: &[SearchTerm],
        limit: usize,
    ) -> Result<Vec<RemoteMessageId>, Self::Error>;

    /// Classify a failure this adapter produced.
    ///
    /// **The adapter says what kind; the scheduler says when.** That split is D-87's and it
    /// is why this is a classification rather than a retry: an adapter that decided when to
    /// try again would be a per-account sleep loop, which D-25 prohibits outright.
    ///
    /// It is required rather than defaulted because every wrong answer here is expensive in
    /// a different direction. A cursor invalidation mistaken for a fault degrades an account
    /// that only needed to recover; a fault mistaken for a cursor invalidation resyncs a
    /// mailbox for nothing. Neither is a sensible default.
    ///
    /// It takes `&self` rather than being an associated function, and that is not a
    /// stylistic choice: **the trait has to be object-safe.** A shell holds one account's
    /// adapter without knowing which of the four it is — that is the whole of D-12 — and an
    /// associated function with no receiver would force the shell to name the type, which is
    /// the special-casing the capability model exists to remove.
    fn classify(&self, error: &Self::Error) -> Failure;

    /// Name the kind of a failure this adapter produced, for NFR-55's log.
    ///
    /// **Not a second classification.** Nothing above the adapters may branch on it; it
    /// exists so that two failures of one [`Failure`] class — a name that did not resolve and
    /// a server error, say — can be told apart by someone reading the log. Defaulted, because
    /// the honest answer from an adapter that has not been taught is [`Reason::Unstated`].
    fn reason(&self, _error: &Self::Error) -> Reason {
        Reason::Unstated
    }

    /// Present a different credential from now on.
    ///
    /// **Not a seventh responsibility.** The six are what an adapter *does*; this is the
    /// material it does them with, and every rule about that material lives in the credential
    /// broker: D-88's single-flight refresh, its write-before-use ordering, and its
    /// classifier. NFR-23 makes the broker the one place credential access is brokered, so
    /// this is the only way a secret reaches an adapter and the broker is the only caller.
    ///
    /// An adapter that authenticates some other way — or not at all — ignores it. Silence is
    /// correct here rather than a refusal: the broker cannot know which adapters take a
    /// bearer, and an error would make it find out by trying.
    fn present_credential(&self, _secret: &str) {}

    /// The address of the mailbox the presented credential reaches, as the provider states it
    /// — D-89's duplicate warning.
    ///
    /// **Not an eighth responsibility, and not an identity.** It is read once, at sign-in, so
    /// the layer above can say *this mailbox appears to be already configured*, and so FR-4's
    /// revocation can tell a second mailbox of one provider from the same one. D-44 makes
    /// address comparison corroboration rather than proof, and D-89 refuses to key an account
    /// on it; nothing may treat the answer as either.
    ///
    /// `None` where the provider has no way to say, or this adapter has not been taught to
    /// ask. That is the conservative answer everywhere it is read: no warning is raised on it,
    /// and no grant is revoked on the strength of it.
    ///
    /// # Errors
    /// The provider could not be reached or refused. A caller at sign-in treats that as
    /// `None` rather than failing a sign-in that has already succeeded.
    fn mailbox_address(&self) -> Result<Option<String>, Self::Error> {
        Ok(None)
    }

    /// Bytes on the wire since this adapter was built — FR-36.
    ///
    /// Zero for an adapter that does not touch a socket. The replay harness is not on
    /// anybody's data plan.
    fn wire_bytes(&self) -> (u64, u64) {
        (0, 0)
    }

    /// How many exchanges a server has answered since this adapter was built, a refusal among
    /// them ([`AnswerCount`](crate::transport::AnswerCount)).
    ///
    /// A call may return without asking a server anything, so a caller that needs to know
    /// whether one was reached compares this before and after (#404). The default never moves:
    /// an adapter that does not count is one whose answers are missed, never invented.
    fn answers(&self) -> u64 {
        0
    }
}

/// One of FR-20's terms, as a provider is asked to evaluate it — FR-21.
///
/// **Defined here rather than taken from the index crate**, because D-59 forbids an adapter
/// reaching storage; the application translates its parsed query into this, and the adapter
/// translates this into whatever its provider accepts. Text is carried as the person typed it
/// (lowercased where the grammar lowercases it), and escaping it for the wire is the adapter's
/// job, so nothing typed can become a provider operator.
///
/// There is no variant for an operator the grammar does not know. FR-20 keeps such a term as
/// text, and the application applies it locally rather than guessing what a provider would
/// make of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SearchTerm {
    /// Free text, anywhere in the message.
    Word(String),
    /// Words that must be adjacent, in order.
    Phrase(String),
    Sender(String),
    Recipient(String),
    Subject(String),
    HasAttachment(bool),
    Unread(bool),
    /// A folder, by its semantic kind or its display name, as the person typed it.
    Location(String),
    /// Received strictly before, in milliseconds since the epoch.
    Before(u64),
    /// Received strictly after, in milliseconds since the epoch.
    After(u64),
}

/// A provider's own folder identifier. An **attribute** of a folder, never its key: D-83
/// gives every folder a local identity assigned on first discovery.
#[derive(Debug, Clone, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RemoteFolderId(pub String);

/// A provider's own message identifier. Also an attribute rather than a key — and under
/// [`IdStability::UnstableOnMove`](crate::capability::IdStability::UnstableOnMove) it does
/// not even survive a move.
#[derive(Debug, Clone, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RemoteMessageId(pub String);

/// The semantic kind of a special-use folder — FR-5.
///
/// Resolved through the provider's own mechanism and **never by string-matching a display
/// name**: "a locale table is a bug". Where nothing resolves, Sift prompts the user once
/// and persists the answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpecialUse {
    Inbox,
    Archive,
    Sent,
    Trash,
    Spam,
    Drafts,
}

impl SpecialUse {
    /// Every special use, in declaration order — the one list of them, kept beside the enum
    /// so that a variant added above is added here in the same edit, and every layer that
    /// enumerates special uses (FR-23's rule grammar among them) reads it rather than keeping
    /// its own copy.
    pub const ALL: [Self; 6] = [
        Self::Inbox,
        Self::Archive,
        Self::Sent,
        Self::Trash,
        Self::Spam,
        Self::Drafts,
    ];
}

/// One folder as the provider enumerates it.
///
/// Everything here is the provider's own declaration, read through its own mechanism, and
/// nothing above the adapter learns which provider declared it (#285).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteFolder {
    pub id: RemoteFolderId,
    pub display_name: String,
    pub special_use: Option<SpecialUse>,
    /// The folder this one sits beneath, by the provider's own identifier, where the provider
    /// nests folders and this one is not at the top. A parent the enumeration does not also
    /// list — a hidden root — is read as the top.
    pub parent: Option<RemoteFolderId>,
    /// Whether the provider declares this folder one of its own standard mailboxes — a role it
    /// names, or a system label — whether or not FR-5 has a [`SpecialUse`] for it. A sidebar
    /// lists these ahead of the folders the user made. **Never inferred from a display name.**
    pub system: bool,
}

/// One page of change, with the cursor that follows it.
///
/// D-82: a page and its cursor advance **in one transaction**. A cursor advancing past
/// change that was not applied is silent data loss.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Delta {
    pub changes: Vec<Change>,
    pub next: Cursor,
    /// Whether more pages follow. A resume rewinds to the last committed page, which is
    /// the granularity L-26 sets.
    pub more: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Change {
    Present {
        id: RemoteMessageId,
        provenance: Provenance,
    },
    Removed {
        id: RemoteMessageId,
    },
    FlagsChanged {
        id: RemoteMessageId,
    },
}

/// One list row's worth of a message, as the adapter recovered it.
///
/// **Everything here is attacker-influenced.** Subject, display name and snippet are written
/// by whoever sent the mail, so nothing above this type may render one without NFR-54's
/// normalization and L-25's bound — which is why the layer that stores them and the layer
/// that shows them share one normalizer in the foundation.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Envelope {
    pub id: RemoteMessageId,
    /// The provider's own conversation identifier where it has one.
    ///
    /// FR-11 prefers it over reconstruction, and D-44 uses it as the **scope** a join is
    /// performed within — never as the join's key.
    pub thread_id: Option<String>,
    /// The `Message-ID` header. D-44: it **narrows and never keys**.
    pub internet_message_id: Option<String>,
    /// `References` and `In-Reply-To`, in order. D-44's reference chain.
    pub references: Vec<String>,
    pub subject: Option<String>,
    /// The originator address, as D-44's digest needs it.
    pub from: Option<String>,
    pub to: Vec<String>,
    /// The `Cc` addresses. FR-20's recipient operator asks about every visible recipient, so
    /// a message one was copied on is found by `to:` as one addressed to them is (#289).
    pub cc: Vec<String>,
    /// **The server's received time**, which D-55 makes the authoritative sort key. Not the
    /// `Date` header, which is the sender's and is only ever displayed.
    pub received_at_millis: u64,
    /// The sender's `Date` header. Displayed, never ordered on.
    pub origination_date_millis: Option<u64>,
    pub snippet: Option<String>,
    /// Every folder this message is in.
    ///
    /// A list rather than a field, because [`LocationCardinality`](crate::capability::LocationCardinality)
    /// is a declared capability: on a provider that says `OneOrMore` a message is in several
    /// places at once, and a single-valued field would silently pick one.
    pub folders: Vec<RemoteFolderId>,
    /// Tags applied to this message, **by name** — FR-37.
    ///
    /// Names, because a tag operation takes one: a shell offers these to remove, and
    /// [`Operation::RemoveTag`](crate::adapter::Operation) is given the same string back. On a
    /// provider whose wire names a tag by an identifier the two differ, and the adapter, which
    /// alone holds the mapping, resolves it before an envelope leaves it (#312).
    pub tags: Vec<String>,
    pub read: bool,
    pub flagged: bool,
    /// What the provider says the whole message would cost to fetch. Advisory: the fetch is
    /// still bounded by L-13 against the transferred length, because a sender controls both.
    pub size_estimate: u64,
    /// Whether the message carries an attachment, where the envelope fetch said — FR-20's
    /// `has:attachment`, answered locally.
    ///
    /// `None` is "this read did not say", which is not "no attachment": an account whose
    /// [`AttachmentPresence`](crate::capability::AttachmentPresence) is not
    /// [`WithEnvelope`](crate::capability::AttachmentPresence::WithEnvelope) always answers
    /// `None`, and ingest then leaves whatever an open already recorded where it is.
    pub attachments: Option<bool>,
    /// FR-28 — what the account's own server established about the sender, where it said.
    ///
    /// Read only from a header that server wrote, and never from one the sender could have
    /// ([`crate::authres`] says how the two are told apart). An envelope fetch that did not
    /// ask says [`AuthenticationReport::Unasked`], which is not the same as a server that
    /// reported nothing: the first leaves a verdict already stored where it is.
    pub authentication: AuthenticationReport,
    /// FR-42 — where the message's `List-Unsubscribe` header says to go, where the fetch asked.
    pub unsubscribe: UnsubscribeReport,
}

impl Envelope {
    /// The recipient text a message is stored and indexed under: To, then Cc.
    ///
    /// One function, so the store's column and the index's text are the same string by
    /// construction — FR-20's `to:` then asks the same question locally that a server asks of
    /// its visible recipients (#289).
    #[must_use]
    pub fn recipient_text(&self) -> String {
        self.to
            .iter()
            .chain(&self.cc)
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join(", ")
    }
}

/// FR-28 — what a read said about a message's authentication verdict, **including whether it
/// asked**.
///
/// A provider whose verdict is too costly to fetch with every envelope reads it once, at open
/// ([`Adapter::opened_headers`]); its later envelope refetches — a flag change, a search hit —
/// did not ask, and must not be mistaken for a server that said nothing, or the next flag
/// change would erase the verdict the open read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AuthenticationReport {
    /// The read did not ask for the verdict. It says nothing about one already held.
    Unasked,
    /// The read asked. `None` is "the server reported nothing this adapter can believe",
    /// which D-11 reads as the strictest origin.
    Reported(Option<crate::authres::Verdict>),
}

impl AuthenticationReport {
    /// The verdict, where one was asked for and believed.
    #[must_use]
    pub const fn verdict(&self) -> Option<&crate::authres::Verdict> {
        match self {
            Self::Reported(Some(verdict)) => Some(verdict),
            Self::Reported(None) | Self::Unasked => None,
        }
    }
}

/// An envelope that names no verdict asked and heard none — the strictest reading, and what
/// every envelope meant before a read could decline to ask.
impl Default for AuthenticationReport {
    fn default() -> Self {
        Self::Reported(None)
    }
}

/// What [`Adapter::opened_headers`] read of one message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenedHeaders {
    pub authentication: AuthenticationReport,
    pub unsubscribe: UnsubscribeReport,
}

/// Nothing was asked, which is what an adapter that does not offer the read answers — and not
/// [`AuthenticationReport`]'s own default, which is an envelope's.
impl Default for OpenedHeaders {
    fn default() -> Self {
        AuthenticationReport::Unasked.into()
    }
}

/// A read of the verdict alone.
impl From<AuthenticationReport> for OpenedHeaders {
    fn from(authentication: AuthenticationReport) -> Self {
        Self {
            authentication,
            unsubscribe: UnsubscribeReport::Unasked,
        }
    }
}

/// A mutation as the adapter will send it. Resolved from a provider-agnostic intent
/// **inside** the adapter — the layers above never construct one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WireMutation {
    pub message: RemoteMessageId,
    /// The client-assigned identifier, sent as an idempotency key where the provider
    /// accepts one.
    pub intent_id: u128,
    pub operation: Operation,
}

/// FR-13's closed set, at the wire boundary.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Operation {
    Archive,
    DeleteToTrash,
    PermanentlyDelete,
    MoveTo(RemoteFolderId),
    SetRead(bool),
    SetFlagged(bool),
    AddTag(String),
    RemoveTag(String),
    ReportJunk,
    ReportNotJunk,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MutationOutcome {
    Applied,
    /// Retryable. The scheduler decides when, under D-87 and L-24 — never the adapter, and
    /// never by sleeping.
    Transient,
    /// The provider explicitly refused.
    Refused,
    /// The request went out and the answer did not come back. D-85 moves the intent to
    /// *Reconciling*, and the adapter establishes server state before retrying rather than
    /// blindly replaying — which is what NFR-17 means by exactly-once *observable*.
    Unknown,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_recipient_text_is_to_then_cc() {
        let e = Envelope {
            to: vec!["a@x.test".into(), "b@x.test".into()],
            cc: vec!["c@x.test".into()],
            ..Envelope::default()
        };
        assert_eq!(e.recipient_text(), "a@x.test, b@x.test, c@x.test");
        let cc_only = Envelope {
            cc: vec!["c@x.test".into()],
            ..Envelope::default()
        };
        assert_eq!(cc_only.recipient_text(), "c@x.test");
        assert_eq!(Envelope::default().recipient_text(), "");
    }

    /// One of every variant, with whatever each carries chosen to cover its arms.
    const EVERY: &[Reason] = &[
        Reason::Unstated,
        Reason::NameUnresolved,
        Reason::AddressRefused,
        Reason::Unreachable,
        Reason::Retryable,
        Reason::TransportRefused,
        Reason::CertificateUntrusted,
        Reason::NoAnswer(crate::transport::Stage::FirstByte),
        Reason::TooLarge,
        Reason::NoFixture,
        Reason::Throttled,
        Reason::CredentialRejected,
        Reason::Status(408),
        Reason::Status(502),
        Reason::Status(302),
        Reason::Status(999),
        Reason::Denied {
            status: 403,
            denial: Denial::ServiceDisabled,
        },
        Reason::Malformed,
        Reason::Method(MethodError::Other),
        Reason::CursorInvalidated,
        Reason::CrossOrigin,
        Reason::NotMail,
        Reason::Unsupported,
    ];

    #[test]
    fn every_reason_is_named_in_the_logs_alphabet() {
        // NFR-55: the log accepts lowercase ASCII, digits and `_`, at most 32 bytes. A name
        // outside that would be refused at the sink, and the line lost.
        for reason in EVERY {
            let name = reason.name();
            assert!(
                !name.is_empty()
                    && name.len() <= 32
                    && name
                        .bytes()
                        .all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'_')),
                "{reason:?} is named `{name}`"
            );
        }
    }

    #[test]
    fn every_method_error_is_named_in_the_logs_alphabet() {
        use MethodError::*;
        for kind in [
            ServerUnavailable,
            ServerFail,
            ServerPartialFail,
            UnknownMethod,
            InvalidArguments,
            InvalidResultReference,
            Forbidden,
            AccountNotFound,
            AccountNotSupported,
            AccountReadOnly,
            RequestTooLarge,
            CannotCalculateChanges,
            StateMismatch,
            AnchorNotFound,
            UnsupportedSort,
            UnsupportedFilter,
            TooManyChanges,
            Other,
        ] {
            let name = kind.name();
            assert!(
                !name.is_empty()
                    && name.len() <= 32
                    && name
                        .bytes()
                        .all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'_')),
                "{kind:?} is named `{name}`"
            );
        }
    }

    #[test]
    fn a_reason_is_small_enough_to_travel_with_every_error() {
        // It rides in every provider error a flush or a sync returns.
        assert!(core::mem::size_of::<Reason>() <= 4);
    }

    #[test]
    fn a_status_is_named_by_its_class() {
        assert_eq!(Reason::Status(408).name(), "http_4xx");
        assert_eq!(Reason::Status(502).name(), "http_5xx");
        assert_eq!(Reason::Status(302).name(), "http_3xx");
        assert_eq!(Reason::Status(42).name(), "http_status");
        assert_eq!(
            Reason::Denied {
                status: 403,
                denial: Denial::ScopeInsufficient
            }
            .name(),
            "http_4xx"
        );
    }

    #[test]
    fn every_stage_is_named_in_the_logs_alphabet() {
        use crate::transport::Stage;
        for stage in [
            Stage::Tls,
            Stage::Write,
            Stage::Reset,
            Stage::FirstByte,
            Stage::Answer,
        ] {
            let name = stage.name();
            assert!(
                !name.is_empty()
                    && name.len() <= 32
                    && name
                        .bytes()
                        .all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'_')),
                "{stage:?} is named `{name}`"
            );
        }
    }

    #[test]
    fn every_denial_is_named_in_the_logs_alphabet() {
        for denial in [
            Denial::ServiceDisabled,
            Denial::ScopeInsufficient,
            Denial::RateLimited,
            Denial::Other,
        ] {
            let name = denial.name();
            assert!(
                !name.is_empty()
                    && name.len() <= 32
                    && name
                        .bytes()
                        .all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'_')),
                "{denial:?} is named `{name}`"
            );
        }
    }
}
