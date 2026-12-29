//! D-12 — the declared capability set.
//!
//! # The binding rule
//!
//! Sift MUST NOT build "IMAP-with-special-cases". There is one provider abstraction with a
//! declared capability set, and the sync engine, the mutation queue and the UI plan
//! against **capabilities, never provider names**.
//!
//! > **A `match` on provider identity anywhere above the adapter layer is a defect.**
//!
//! That is enforced mechanically rather than by review: `cargo xtask invariants` fails the
//! build on a provider name appearing in the application, presentation or ABI layers, and
//! D-59 puts each adapter in its own crate that cannot see the others — so an adapter's
//! fitness is tested by whether it compiles against *this crate alone*.
//!
//! What that buys is stated as a UI rule: no tag support means no tag affordance; location
//! cardinality of exactly one means "add tag" renders as "move to folder". The interface
//! changes shape because the account's capabilities differ, not because somebody wrote an
//! `if`.
//!
//! # Five rules for growing the set
//!
//! These are what make a fifth provider an append rather than a redesign, so each is
//! encoded in a type rather than left as guidance.
//!
//! 1. **An absent capability means unsupported.** Never "assume yes", never "probe and
//!    hope". [`Capabilities`] has no `Option` that means "don't know" — see rule 5 for the
//!    one case that genuinely does not know.
//! 2. **An unrecognised capability is ignored, not fatal.** The planner MUST ignore and
//!    continue, and MUST NOT refuse the account. See [`Capabilities::unrecognised`].
//!    Deliberately the opposite of D-66's rule at the shell boundary, where an unknown
//!    discriminant is a **build** failure — and the difference is justified: both sides of
//!    that boundary ship in one binary, and a stored capability set does not.
//! 3. **A new capability value is additive within its own row.** Existing values keep their
//!    exact meaning. A value whose meaning shifts is a renumbering, not an addition.
//! 4. **A magnitude-valued capability declares a conservative default, never
//!    "unsupported".** See [`Magnitude`]. This is what makes Q-9 legal to leave open in all
//!    four adapter tables without blocking a single adapter from being written.
//! 5. **A probed capability is a cached observation, and a failed probe is not an
//!    observation.** See [`Probed`].

use sift_foundation::limits::L15_TAG_NAME_CHARS;

use crate::adapter::SearchTerm;

/// How many locations a message can be in at once.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LocationCardinality {
    /// Folders. A message is in exactly one.
    ExactlyOne,
    /// Mailbox or label membership. A message can be in several.
    OneOrMore,
}

/// D-12's second axis, kept separate from Location.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TagSupport {
    None,
    ReadOnly,
    /// Arbitrary user tags, bounded by [`L15_TAG_NAME_CHARS`].
    ReadWrite,
}

/// How a tag's name says where it sits among the account's tags (#341).
///
/// **Declared by the adapter, never assumed above it.** A provider whose tags nest spells the
/// nesting into the name with a separator, and only the adapter knows which character that is
/// or whether there is one at all. A shell that split every name on `/` would nest one
/// provider's tags correctly and break another's names apart.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TagHierarchy {
    /// Tags are a flat set. A separator-looking character in a name is part of the name.
    Flat,
    /// A tag named `a<sep>b` sits beneath a tag named `a`.
    Separated(char),
}

impl TagHierarchy {
    /// The path from the top of the hierarchy down to `name`, one segment per level. A flat
    /// set has one level, so every name is its own path. An empty segment (a separator at the
    /// start or end, or two together) is kept rather than dropped, so two names that differ
    /// only there are not drawn as one tag.
    #[must_use]
    pub fn path(self, name: &str) -> Vec<&str> {
        match self {
            Self::Flat => vec![name],
            Self::Separated(separator) => name.split(separator).collect(),
        }
    }
}

/// When two names are one tag (#476).
///
/// **Declared by the adapter, never assumed above it.** On a provider whose tags are
/// case-insensitive the server may hold `Work` as `work`, so a layer that compared the spelling
/// would take the person's own change for one that never happened. On one whose tags are told
/// apart by spelling, the opposite guess would take one tag for another.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TagIdentity {
    /// Names that differ at all are different tags.
    Exact,
    /// Names that differ only in the case of ASCII letters are one tag.
    CaseInsensitive,
    /// The account's stored set predates the row. Names that differ only in case may be one tag
    /// or two.
    Undeclared,
}

impl TagIdentity {
    /// Whether `a` and `b` name one tag. `None` where it is not known, which is only for names
    /// that differ in case alone on an account that has not declared which it is.
    #[must_use]
    pub fn same(self, a: &str, b: &str) -> Option<bool> {
        if a == b {
            return Some(true);
        }
        if !a.eq_ignore_ascii_case(b) {
            return Some(false);
        }
        match self {
            Self::Exact => Some(false),
            Self::CaseInsensitive => Some(true),
            Self::Undeclared => None,
        }
    }
}

/// What archiving means on this account.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArchiveSemantics {
    /// Remove the inbox from the message's locations. Nothing moves.
    RemoveFromInbox,
    /// Move it to the archive special-use folder.
    MoveToSpecialUse,
    /// The account has nowhere to archive to, so the archive intent is **absent** rather than
    /// offered and refused (D-98) — a provider on which a message must stay in at least one
    /// location, whose account has no archive location (#330).
    None,
}

/// What deleting to trash means on this account.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrashSemantics {
    MoveToTrash,
    /// Set the deleted flag and expunge — the older protocol's model.
    FlagAndExpunge,
}

/// Whether a thread operation is one call or N.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThreadOperations {
    /// The provider applies it to the conversation.
    Native,
    /// Sift expands the intent to its message set. FR-38 governs partial failure.
    ClientFanOut,
}

/// D-40's three-valued row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JunkReporting {
    /// A report call or keyword distinct from moving to the junk folder.
    NativeReport,
    /// Only a move. Sift offers a move **labelled as what it is**, and MUST NOT present a
    /// report affordance that silently does something else.
    FolderMoveOnly,
    /// Neither is offered. FR-39: absent, not approximated — including on an account whose
    /// report needs a junk location it does not have, refined from its folder list (#332).
    None,
}

/// How change is enumerated. Named by mechanism rather than by provider, which is the
/// point: two providers sharing a mechanism share the code path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeltaMechanism {
    /// A monotonic history identifier. Falling outside its retained window is a cursor
    /// invalidation.
    HistoryCursor,
    /// An opaque continuation token, per folder, that expires.
    DeltaLink,
    /// A changes query against a state string.
    ChangesQuery,
    /// Modification-sequence deltas with quick resynchronization.
    ModSeqResync,
    /// No efficient delta. Resync cost is proportional to **mailbox size** rather than
    /// change volume, and NFR-29 requires that be surfaced rather than hidden.
    FullScan,
}

/// How the provider says something changed. A doorbell, never the change itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PushMechanism {
    /// A long-polled stream needing no publicly reachable endpoint.
    EventStream,
    /// Watches many mailboxes over one connection. Preferred where available, because the
    /// connection budget is L-23 and the watched-folder count multiplies NFR-11.
    NotifyManyOverOne,
    /// Watches one mailbox per connection, and must be re-issued before L-27.
    IdleOnePerConnection,
    PollOnly,
}

/// Whether a remote identifier can be used as a key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IdStability {
    StableGlobally,
    /// Stable within a folder, keyed on the folder's validity identifier.
    StablePerFolder,
    /// **Changes when the message moves.** The single most consequential value in this
    /// enum: it forces D-44's corroborated join on every move, and a move that does not
    /// resolve to exactly one candidate presents as a delete plus an arrival.
    UnstableOnMove,
}

/// Where a list row's snippet comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SnippetSource {
    ProviderSupplied,
    /// Derived by Sift — **only from a body it already fetched for its own reasons, and
    /// never by causing a fetch.** On some protocols fetching body text without the peek
    /// form sets the seen flag, so a backfill-derived snippet would mark an entire mailbox
    /// read. A list row with no snippet is honest.
    ClientDerived,
    None,
}

/// Where FR-28's verdict on a message's sender comes from — D-11's input.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuthenticationVerdict {
    /// Every envelope fetch carries it, so it is stored at ingest and nothing is asked later.
    WithEnvelope,
    /// Too costly for the envelope fetch, so it is read **one message at a time** through
    /// [`Adapter::opened_headers`](crate::adapter::Adapter::opened_headers), once, wherever a
    /// body is fetched — and behind an open from the body cache that found none (#269).
    PerMessage,
    /// The provider offers no verdict Sift can believe. Every sender's origin is null, and
    /// nothing is ever asked for one.
    None,
}

/// Where a message's attachment presence comes from — what FR-20's `has:attachment` is
/// evaluated against locally.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttachmentPresence {
    /// Every envelope fetch says it, at no extra cost, so it is recorded at ingest and
    /// `has:attachment` answers for every message the account holds, offline.
    WithEnvelope,
    /// Known only from the structure an open fetched. Until a message is opened its presence
    /// is unknown, and a search that asks for it says so.
    WithBody,
}

/// Rule 4 — a magnitude-valued capability.
///
/// The alternative that was rejected is declaring it *unsupported*, which would make the
/// planner refuse to batch at all rather than batch conservatively. So the value is either
/// known, with its source, or explicitly [`Unknown`](Magnitude::Unknown) — and unknown
/// plans against the most conservative operable value rather than blocking.
///
/// This is what makes Q-9 legal to leave open in all four adapter tables.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Magnitude {
    /// A value, and where it came from. The source is part of the declaration because
    /// "published limit" and "somebody guessed" are not the same claim.
    Known {
        value: u32,
        source: MagnitudeSource,
    },
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MagnitudeSource {
    /// The provider documents it.
    Published,
    /// Sift measured it.
    Measured,
    /// Nobody knows; this is a deliberately small number.
    ConservativeDefault,
}

impl Magnitude {
    /// The value to plan against.
    ///
    /// `Unknown` resolves to `conservative` rather than to zero or to "unlimited" — the
    /// first would refuse all work and the second would invite a throttle.
    #[must_use]
    pub const fn plan_against(self, conservative: u32) -> u32 {
        match self {
            Self::Known { value, .. } => value,
            Self::Unknown => conservative,
        }
    }
}

/// What an account's server-side search can evaluate — FR-21, and the "Server search" row.
///
/// **One flag per FR-20 operator, rather than one flag for the whole feature.** The providers
/// do not agree: one takes every operator Sift's grammar has, another searches mail
/// properties and has no notion of read state or folder. A single boolean would force the
/// application to either send a term a provider cannot evaluate — which it silently ignores
/// or refuses — or to know which provider it is talking to, which D-12 forbids.
///
/// A term whose flag is off is **applied locally to what the server returns**, and a report
/// says so; it is never dropped. Rule 1 holds: a flag that is absent is `false`, which
/// [`ServerSearch::NONE`] spells, and an account that declares nothing is not asked at all.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[allow(clippy::struct_excessive_bools)] // one per operator, which is the point
pub struct ServerSearch {
    /// Free words, anywhere in the message — including its body.
    pub text: bool,
    /// A quoted phrase, whose words must be adjacent.
    pub phrase: bool,
    pub sender: bool,
    pub recipient: bool,
    pub subject: bool,
    pub attachment: bool,
    pub unread: bool,
    pub location: bool,
    /// Received before and after a date.
    pub dates: bool,
}

impl ServerSearch {
    /// Nothing delegable. The account is not asked.
    pub const NONE: Self = Self {
        text: false,
        phrase: false,
        sender: false,
        recipient: false,
        subject: false,
        attachment: false,
        unread: false,
        location: false,
        dates: false,
    };

    /// Every operator FR-20 names.
    pub const ALL: Self = Self {
        text: true,
        phrase: true,
        sender: true,
        recipient: true,
        subject: true,
        attachment: true,
        unread: true,
        location: true,
        dates: true,
    };

    /// Whether this account can be asked to search at all.
    ///
    /// **Text is the question.** FR-21 exists to reach body text the local index does not
    /// hold, and a server that can filter on flags but not on words cannot answer it — every
    /// structured operator is already answered locally over every envelope.
    #[must_use]
    pub const fn offered(self) -> bool {
        self.text
    }

    /// Whether this account evaluates `term` itself.
    #[must_use]
    pub const fn evaluates(self, term: &SearchTerm) -> bool {
        match term {
            SearchTerm::Word(_) => self.text,
            SearchTerm::Phrase(_) => self.phrase,
            SearchTerm::Sender(_) => self.sender,
            SearchTerm::Recipient(_) => self.recipient,
            SearchTerm::Subject(_) => self.subject,
            SearchTerm::HasAttachment(_) => self.attachment,
            SearchTerm::Unread(_) => self.unread,
            SearchTerm::Location(_) => self.location,
            SearchTerm::Before(_) | SearchTerm::After(_) => self.dates,
        }
    }

    /// What two accounts can both delegate — the capability of a selection spanning them.
    #[must_use]
    pub const fn intersection(self, other: Self) -> Self {
        Self {
            text: self.text && other.text,
            phrase: self.phrase && other.phrase,
            sender: self.sender && other.sender,
            recipient: self.recipient && other.recipient,
            subject: self.subject && other.subject,
            attachment: self.attachment && other.attachment,
            unread: self.unread && other.unread,
            location: self.location && other.location,
            dates: self.dates && other.dates,
        }
    }
}

/// Rule 5 — a probed capability, with the fact that it was probed.
///
/// Two absences that must not be stored as the same thing:
///
/// - **Absent at first contact** means unsupported.
/// - **Absent after a successful contact** means the probe failed.
///
/// So an unsuccessful probe **leaves the last successful answer standing**, and a
/// capability that has genuinely disappeared is surfaced under NFR-29 rather than silently
/// reducing what the account can do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Probed<T> {
    value: T,
    /// Milliseconds since the epoch of the last **successful** probe. `None` means the
    /// value was configured or assumed rather than observed.
    observed_at: Option<u64>,
}

impl<T: Copy + PartialEq> Probed<T> {
    /// A value that was never probed — declared statically by an adapter that knows.
    #[must_use]
    pub const fn declared(value: T) -> Self {
        Self {
            value,
            observed_at: None,
        }
    }

    /// A value observed by a successful probe.
    #[must_use]
    pub const fn observed(value: T, at_millis: u64) -> Self {
        Self {
            value,
            observed_at: Some(at_millis),
        }
    }

    #[must_use]
    pub const fn get(&self) -> T {
        self.value
    }

    #[must_use]
    pub const fn was_observed(&self) -> bool {
        self.observed_at.is_some()
    }

    /// Record a **successful** probe.
    ///
    /// Returns whether the capability changed, because a capability that has gone away is
    /// something NFR-29 must surface — and an intent already queued against it must be
    /// quarantined rather than executed or discarded.
    pub fn succeeded(&mut self, value: T, at_millis: u64) -> bool {
        let changed = self.value != value;
        self.value = value;
        self.observed_at = Some(at_millis);
        changed
    }

    /// Record a **failed** probe.
    ///
    /// Deliberately does nothing to the value. "A failed probe is not an observation" — a
    /// server that timed out has not told us it stopped supporting anything, and treating
    /// silence as a retraction would strip an account's capabilities on a bad network.
    pub const fn failed(&mut self) {}
}

/// A capability row an older build does not recognise.
///
/// Preserved rather than dropped, so that a build which does understand it finds it intact
/// — the same discipline NFR-48 applies to an unrecognised queued intent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unrecognised {
    pub row: String,
    pub value: String,
}

/// Everything the planner is allowed to know about an account.
#[derive(Debug, Clone, PartialEq)]
pub struct Capabilities {
    pub location_cardinality: LocationCardinality,
    pub tag_support: TagSupport,
    /// Whether, and by what, a tag's name nests it beneath another (#341).
    pub tag_hierarchy: TagHierarchy,
    /// Whether two names that differ in case are one tag (#476).
    pub tag_identity: TagIdentity,
    pub archive: ArchiveSemantics,
    pub trash: TrashSemantics,
    pub permanent_delete: bool,
    pub thread_operations: ThreadOperations,
    pub junk_reporting: JunkReporting,
    pub delta: DeltaMechanism,
    pub push: PushMechanism,
    pub id_stability: IdStability,
    /// Which FR-20 operators the provider's own search evaluates — FR-21.
    pub server_search: ServerSearch,
    /// Q-9, for reads: how many messages one envelope fetch may name.
    pub max_fetch_batch_size: Magnitude,
    /// Q-9, for writes: how many intents one FR-17 mutation batch may carry.
    ///
    /// A row of its own because providers publish the two limits separately and they
    /// differ — a single row would have to be the minimum of both, and every bulk mutation
    /// would pay for the tighter read limit.
    pub max_mutation_batch_size: Magnitude,
    /// Requests per period, which lets D-87 pace *before* a throttle rather than reacting
    /// to one.
    pub request_budget: Magnitude,
    pub snippet_source: SnippetSource,
    /// Where FR-28's verdict comes from — whether anything may ask for it per message.
    pub authentication_verdict: AuthenticationVerdict,
    /// Where `has:attachment`'s answer comes from — whether ingest can record it.
    pub attachment_presence: AttachmentPresence,
    /// Rule 2: rows this build does not understand, kept rather than dropped.
    pub unrecognised: Vec<Unrecognised>,
}

impl Capabilities {
    /// The conservative batch size used when either batch row is unknown.
    ///
    /// Small enough that no provider is known to refuse it, which is the only property it
    /// needs: an adapter whose limit is learned at run time declares the row unknown until
    /// it has learned it.
    pub const CONSERVATIVE_BATCH: u32 = 20;

    /// How many messages to name in one envelope fetch.
    #[must_use]
    pub fn fetch_batch_size(&self) -> u32 {
        self.max_fetch_batch_size
            .plan_against(Self::CONSERVATIVE_BATCH)
    }

    /// How many intents to issue in one FR-17 mutation batch.
    #[must_use]
    pub fn mutation_batch_size(&self) -> u32 {
        self.max_mutation_batch_size
            .plan_against(Self::CONSERVATIVE_BATCH)
    }

    /// Whether the tag affordance is offered at all — FR-37.
    #[must_use]
    pub const fn offers_tags(&self) -> bool {
        matches!(self.tag_support, TagSupport::ReadWrite)
    }

    /// Whether a tag name is acceptable. L-15's bound, and the charset it names.
    #[must_use]
    pub fn accepts_tag_name(&self, name: &str) -> bool {
        self.offers_tags()
            && !name.is_empty()
            && name.chars().count() <= L15_TAG_NAME_CHARS as usize
            && !name.chars().any(char::is_control)
    }

    /// Whether "add tag" should render as "move to folder" instead — D-12's own example of
    /// the UI binding to capabilities rather than to a provider name.
    #[must_use]
    pub const fn tagging_is_really_moving(&self) -> bool {
        matches!(self.location_cardinality, LocationCardinality::ExactlyOne)
            && matches!(self.tag_support, TagSupport::None)
    }

    /// Whether the archive intent exists on this account at all (#330). Absent, not offered
    /// and then refused, where there is nowhere to archive to.
    #[must_use]
    pub const fn offers_archive(&self) -> bool {
        !matches!(self.archive, ArchiveSemantics::None)
    }

    /// Whether a junk **report** affordance exists, as opposed to a move.
    #[must_use]
    pub const fn offers_junk_report(&self) -> bool {
        matches!(self.junk_reporting, JunkReporting::NativeReport)
    }

    /// Whether a move to the junk folder should be offered, **labelled as a move**.
    #[must_use]
    pub const fn offers_junk_move(&self) -> bool {
        matches!(self.junk_reporting, JunkReporting::FolderMoveOnly)
    }

    /// Whether a remote identifier survives a move, and can therefore key a join.
    ///
    /// `false` forces D-44's corroborated join. It is a capability question rather than a
    /// provider question, which is exactly why the sync engine can ask it without knowing
    /// who it is talking to.
    #[must_use]
    pub const fn identifier_survives_a_move(&self) -> bool {
        !matches!(self.id_stability, IdStability::UnstableOnMove)
    }

    /// Whether push must be dropped in favour of long aligned polls on cellular.
    ///
    /// The rule inverts the usual preference and applies **only** to cellular: a keepalive
    /// is cheap in bytes and each one promotes the radio to a high-power state through the
    /// tail timer, which is what NFR-37 bounds.
    #[must_use]
    pub const fn push_costs_radio_wakeups(&self) -> bool {
        matches!(
            self.push,
            PushMechanism::IdleOnePerConnection | PushMechanism::NotifyManyOverOne
        )
    }

    /// How many connections watching `folders` folders costs.
    ///
    /// The number L-23's budget is spent against, and what decides how many folders may be
    /// watched at all when a provider cannot watch several over one connection.
    #[must_use]
    pub const fn connections_for(&self, folders: u32) -> u32 {
        match self.push {
            PushMechanism::IdleOnePerConnection => folders,
            PushMechanism::EventStream | PushMechanism::NotifyManyOverOne => 1,
            PushMechanism::PollOnly => 0,
        }
    }

    /// Whether FR-28's verdict may be asked for one message at a time — the read an open, a
    /// prefetch and a cached open's background lookup make. Where it may not, nothing asks:
    /// the verdict came with the envelope, or there is none to have (#269).
    #[must_use]
    pub const fn reads_verdict_per_message(&self) -> bool {
        matches!(
            self.authentication_verdict,
            AuthenticationVerdict::PerMessage
        )
    }

    /// Whether ingest records every message's attachment presence, so `has:attachment` is
    /// answered locally for mail nobody has opened.
    #[must_use]
    pub const fn records_attachments_at_ingest(&self) -> bool {
        matches!(self.attachment_presence, AttachmentPresence::WithEnvelope)
    }

    /// Rule 2, as a method: unrecognised rows are ignored and the account is not refused.
    #[must_use]
    pub fn is_usable(&self) -> bool {
        true
    }
}

#[cfg(test)]
mod tests;
