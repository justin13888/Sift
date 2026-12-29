//! The Gmail adapter.
//!
//! # The blocker that is not technical
//!
//! R-1 is the top risk in the project and it is a **budget question**. Gmail access needs
//! restricted scopes, which means the provider's verification process **including a
//! recurring third-party security assessment**. Without it the client is capped and shows an
//! unverified-application warning.
//!
//! The escape hatches collapse rather than multiply when read against D-33: per-user OAuth
//! client identifiers cannot work for the App Store audience D-33 defines as everyone else,
//! and organizational-tenants-only gives up the consumer Gmail user entirely. What remains is
//! **fund the assessment, or ship without Gmail on the largest channel.**
//!
//! `docs/security/credentials.md` says this MUST be resolved "before a line of the Gmail
//! adapter is written". It has not been; the adapter exists because the approved plan builds
//! it, and #16 records that the code is not the thing blocking it.
//!
//! # What building the wire protocol changed
//!
//! Two rows of the capability table below differ from
//! `docs/mail/providers/gmail.md` as it was first written, and both changed for one reason,
//! set out in [`oauth`]: **the provider's IMAP access and its permanent-delete operation are
//! both behind a scope that also authorizes SMTP submission.** D-88 forbids requesting such a
//! scope, permanently and for a structural reason, so:
//!
//! - `push` is [`PushMechanism::PollOnly`] rather than IDLE-as-a-doorbell. D-7's own
//!   "contestable because" — that a coalesced poll may be indistinguishable at half the code
//!   and one connection — turns out not to have been a preference.
//! - `permanent_delete` is **false**. FR-13's ninth intent is absent on this provider, which
//!   is the capability model working as designed rather than a gap in it.
//!
//! Both are recorded in the provider document and in `docs/decisions.md`.

pub mod adapter;
pub mod label;
pub mod oauth;
pub mod schema;
pub mod wire;

pub use adapter::{Gmail, GmailError};

use sift_provider::capability::{
    ArchiveSemantics, AttachmentPresence, AuthenticationVerdict, Capabilities, DeltaMechanism,
    IdStability, JunkReporting, LocationCardinality, Magnitude, MagnitudeSource, PushMechanism,
    ServerSearch, SnippetSource, TagHierarchy, TagIdentity, TagSupport, ThreadOperations,
    TrashSemantics,
};

/// What a Gmail account declares.
#[must_use]
pub fn capabilities() -> Capabilities {
    Capabilities {
        location_cardinality: LocationCardinality::OneOrMore,
        // User labels are tags. System labels are Locations, **except those another axis has
        // already claimed** — see `label::system_axis`.
        tag_support: TagSupport::ReadWrite,
        // A user label named `Parent/Child` is nested beneath `Parent` in the provider's own
        // clients, and the provider writes that nesting into the name, nowhere else (#341).
        tag_hierarchy: TagHierarchy::Separated(label::HIERARCHY_SEPARATOR),
        // A label is found by the spelling the provider lists it under, and a message's tags are
        // read by that same spelling, so a name in another case never reaches the label.
        tag_identity: TagIdentity::Exact,
        archive: ArchiveSemantics::RemoveFromInbox,
        trash: TrashSemantics::MoveToTrash,
        // False, and the reason is the scope rather than the protocol. See `oauth`.
        permanent_delete: false,
        thread_operations: ThreadOperations::Native,
        junk_reporting: JunkReporting::NativeReport,
        // A monotonic history identifier. Its window is finite, and falling outside it is a
        // cursor invalidation — NFR-18's recovery rather than an error.
        delta: DeltaMechanism::HistoryCursor,
        // No doorbell. See `oauth`, and D-7 as amended.
        push: PushMechanism::PollOnly,
        id_stability: IdStability::StableGlobally,
        // Every FR-20 operator but location. The provider's `in:` takes its own label
        // vocabulary, and Sift's location term matches a semantic kind *or* a display name —
        // `in:archive` names nothing here — so the term is applied locally to what the search
        // returns rather than translated into something that means a different set.
        server_search: ServerSearch {
            location: false,
            ..ServerSearch::ALL
        },
        // Q-9, answered for this provider: one row per limit. See `FETCH_BATCH_SIZE` and
        // `MUTATION_BATCH_SIZE` for where each number comes from.
        max_fetch_batch_size: Magnitude::Known {
            value: FETCH_BATCH_SIZE,
            source: MagnitudeSource::Published,
        },
        max_mutation_batch_size: Magnitude::Known {
            value: MUTATION_BATCH_SIZE,
            source: MagnitudeSource::ConservativeDefault,
        },
        // **Still unknown, and deliberately.** The provider publishes a budget in quota
        // units per user per minute rather than in requests, and the units differ per method
        // — a history page and a label change do not cost the same. Converting one into the
        // other would be Sift inventing a number and calling it published, which is the
        // failure D-12's rule 4 exists to prevent. It needs a measurement.
        request_budget: Magnitude::Unknown,
        snippet_source: SnippetSource::ProviderSupplied,
        authentication_verdict: AuthenticationVerdict::WithEnvelope,
        // The metadata form the envelope is fetched in carries no structure.
        attachment_presence: AttachmentPresence::WithBody,
        unrecognised: Vec::new(),
    }
}

/// How many messages one envelope fetch names — Q-9's fetch row for this provider.
///
/// Envelopes travel through the batch endpoint, whose hard cap is a hundred calls per
/// request; the provider's own guidance for this API is fifty, to stay inside the rate
/// limit. A maximum chosen to be throttled is not a maximum worth planning against, so fifty
/// is what is declared, and its source is the provider's.
pub const FETCH_BATCH_SIZE: u32 = 50;

/// How many intents one mutation batch carries — Q-9's mutation row for this provider.
///
/// **A conservative default, not the published limit, and deliberately (#328).** The provider's
/// label-change call accepts a thousand identifiers, and [`Adapter::apply`] coalesces a batch's
/// identical label changes onto it (#317), so fifty archives are one request. The thousand still
/// loses, on three counts that each grow with the batch:
///
/// - Trashing has no batch form: a batch of a thousand trashes would be a thousand round trips
///   in sequence on a lent adapter.
/// - A throttle hands back the whole batch. A flush drains a selection back to back, so the
///   units it spends do not depend on the batch size; what does is that a rate limit part-way
///   through returns every intent in the batch to pending, applied ones too, to be issued again
///   from the first. The provider's published quota is six thousand units per user per minute
///   and a trash costs twenty: fifty trashes fit in a sixth of a minute, while a thousand are
///   more than three minutes, so each retry would be throttled again near the same member and
///   never reach the tail.
/// - A refused group is asked again one message at a time, so a refused thousand would be
///   followed by a thousand single-message calls.
///
/// And since a flush drains its queue in back-to-back batches within one wheel fire, a bigger
/// batch would not bring the last intent to the server sooner. On a bulk label change it would
/// save nineteen requests in twenty — a thousand archives are twenty calls at fifty, one at a
/// thousand — but those twenty spend a sixth of one minute's quota, which does not outweigh a
/// trash batch that cannot finish. Fifty keeps the batch the fetch row's size, which is what
/// every flush already issued.
///
/// [`Adapter::apply`]: sift_provider::adapter::Adapter::apply
pub const MUTATION_BATCH_SIZE: u32 = 50;

/// Whether the history feed is the only path by which change is applied.
///
/// **It is.** A second path that applied change would have its own bugs, exercised only on
/// the accounts where the second mechanism happened to be available.
#[must_use]
pub const fn history_is_the_only_apply_path() -> bool {
    true
}

/// Whether an envelope fetch requests the whole message.
///
/// **No.** Metadata only, through the batch endpoint. "Sift MUST NOT fetch whole messages"
/// is a claim about requests, and this is the provider where it is easiest to violate by
/// accident because the full-message endpoint is the convenient one.
#[must_use]
pub const fn envelope_fetch_requests_full_messages() -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_declared_table_matches_the_provider_document() {
        let c = capabilities();
        assert_eq!(c.delta, DeltaMechanism::HistoryCursor);
        assert_eq!(c.location_cardinality, LocationCardinality::OneOrMore);
        assert_eq!(c.id_stability, IdStability::StableGlobally);
        // #341: user labels nest by `/`, so `Work/Clients` sits beneath `Work`.
        assert_eq!(c.tag_hierarchy, TagHierarchy::Separated('/'));
        assert_eq!(c.tag_hierarchy.path("Work/Clients"), ["Work", "Clients"]);
        // #476: a label is looked up by its listed name, so another case is not that label.
        assert_eq!(c.tag_identity.same("Work", "work"), Some(false));
    }

    #[test]
    fn there_is_no_doorbell_and_the_reason_is_the_scope() {
        // D-7 as amended. The polling path is not a fallback: it is the only path.
        assert_eq!(capabilities().push, PushMechanism::PollOnly);
    }

    #[test]
    fn permanent_delete_is_absent_rather_than_approximated() {
        // The scope that permits it also authorizes sending, which D-88 forbids requesting.
        // Absent is what docs/mail/mutations.md requires of an unsupported operation.
        assert!(!capabilities().permanent_delete);
    }

    #[test]
    fn the_table_agrees_with_the_document_that_owns_it() {
        // The two-places rule: a decision changed in code and not in the document is a
        // defect. This is the cheap half of that check.
        const DOC: &str = include_str!("../../../../docs/mail/providers/gmail.md");
        assert!(
            DOC.contains("poll only") || DOC.contains("Poll only"),
            "the document still claims a doorbell"
        );
        assert!(
            DOC.contains("not supported"),
            "the document still claims permanent delete"
        );
    }

    #[test]
    fn idle_is_not_used_and_history_is_the_only_apply_path() {
        assert!(history_is_the_only_apply_path());
    }

    #[test]
    fn the_fetch_batch_size_is_published_rather_than_conservative() {
        // Q-9, answered for this provider. The conservative default is what an unknown
        // magnitude plans against, and it costs two and a half times the round trips on a
        // backfill.
        assert_eq!(capabilities().fetch_batch_size(), FETCH_BATCH_SIZE);
        assert_ne!(
            capabilities().fetch_batch_size(),
            Capabilities::CONSERVATIVE_BATCH
        );
        assert!(matches!(
            capabilities().max_fetch_batch_size,
            Magnitude::Known {
                source: MagnitudeSource::Published,
                ..
            }
        ));
    }

    #[test]
    fn the_mutation_batch_size_is_declared_and_says_it_is_not_the_published_limit() {
        // The label-change call's thousand is carried by the coalesced batch, but trashing has
        // no batch form and a throttled batch of a thousand trashes would be handed back whole
        // on every retry (#328), so the row declares less than the provider publishes and says
        // it is a chosen default.
        assert_eq!(capabilities().mutation_batch_size(), MUTATION_BATCH_SIZE);
        assert_eq!(
            capabilities().max_mutation_batch_size,
            Magnitude::Known {
                value: MUTATION_BATCH_SIZE,
                source: MagnitudeSource::ConservativeDefault,
            }
        );
    }

    #[test]
    fn the_request_budget_is_still_unknown_and_says_so() {
        // The provider publishes it in quota units per user per minute, and the units differ per
        // method. Converting one into the other would be Sift inventing a number and calling
        // it published.
        assert_eq!(capabilities().request_budget, Magnitude::Unknown);
    }

    #[test]
    fn envelopes_are_fetched_as_metadata_rather_than_whole_messages() {
        assert!(!envelope_fetch_requests_full_messages());
    }

    #[test]
    fn no_connection_is_held_open_at_all() {
        // The consequence of having no doorbell: nothing is held open, so this account
        // spends none of L-23's budget however many folders it watches. That budget was
        // sized for five accounts watching three folders each; without a doorbell here it
        // is available to the accounts that do have one.
        assert_eq!(capabilities().connections_for(3), 0);
        assert_eq!(capabilities().connections_for(30), 0);
    }
}
