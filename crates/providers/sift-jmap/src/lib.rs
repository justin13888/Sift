//! The JMAP adapter.
//!
//! **The best-behaved of the four, and therefore the first implemented.** The roadmap builds
//! P1 against it deliberately: shape the abstraction against the cleanest protocol first,
//! then stretch it. An abstraction shaped against the worst protocol first would encode that
//! protocol's compromises as though they were the model.
//!
//! It is also the only provider where **push is both good and practical**: a long-polled
//! event stream needing no publicly reachable endpoint. The other three either need one — and
//! so cannot have it — or hold a connection per mailbox.
//!
//! R-1's note deserves repeating beside this: P1 builds against JMAP, so **the first working
//! client serves the smallest provider population** while the largest sits behind a
//! verification process nobody has started.
//!
//! # What is built, and what is not yet
//!
//! The adapter speaks the whole of what Sift reads: session discovery, mailboxes, a walk and a
//! changes feed, envelopes, structure, parts, the FR-13 intent set and FR-21's search — and
//! the **event stream**, held once per [`watch`](sift_provider::adapter::Adapter::watch) as
//! the doorbell that says a delta is worth taking now rather than at the next poll (#176).
//!
//! # Where the credential may go
//!
//! The account is a server address the person typed in, a user name and a password. The
//! address is the adapter's [`wire::Origin`], taken from the caller, and it is **the only
//! place the password is ever sent**: discovery follows a redirect only within it, and a
//! session that names its API or downloads anywhere else is refused, not followed. HTTPS is
//! the only scheme an origin can have.
//!
//! # No send path
//!
//! Every request declares exactly [`wire::USING`] — core and mail — and names only
//! [`wire::METHODS`]. The submission capability is never declared and no submission or
//! identity method is ever named; [`schema`]'s tests assert both over every request the
//! adapter can build.

pub mod adapter;
pub mod schema;
pub mod wire;

pub use adapter::{Jmap, JmapError};
pub use wire::Origin;

use sift_provider::capability::{
    ArchiveSemantics, AttachmentPresence, AuthenticationVerdict, Capabilities, DeltaMechanism,
    IdStability, JunkReporting, LocationCardinality, Magnitude, PushMechanism, SnippetSource,
    TagSupport, ThreadOperations, TrashSemantics,
};

/// What a JMAP account declares.
#[must_use]
pub fn capabilities() -> Capabilities {
    Capabilities {
        // Mailbox membership is natively many-to-many, which is why archive is a removal
        // rather than a move.
        location_cardinality: LocationCardinality::OneOrMore,
        tag_support: TagSupport::ReadWrite,
        tag_hierarchy: sift_provider::capability::TagHierarchy::Flat,
        // RFC 8621 §4.1.1: keywords are case-insensitive, and a server returns them in
        // lowercase whatever case they were set in (#476).
        tag_identity: sift_provider::capability::TagIdentity::CaseInsensitive,
        archive: ArchiveSemantics::RemoveFromInbox,
        trash: TrashSemantics::MoveToTrash,
        permanent_delete: true,
        thread_operations: ThreadOperations::Native,
        junk_reporting: JunkReporting::NativeReport,
        delta: DeltaMechanism::ChangesQuery,
        // The session's event stream, held by the application beside the poll (#176).
        push: PushMechanism::EventStream,
        id_stability: IdStability::StableGlobally,
        // The query's filter conditions cover every FR-20 operator, including a mailbox.
        server_search: sift_provider::capability::ServerSearch::ALL,
        // Q-9. Both declared unknown until the session is read; the adapter then plans
        // against the limits the server states — the per-call get limit for fetches, the
        // per-call set limit for mutations — which is what "fetched rather than assumed"
        // means.
        max_fetch_batch_size: Magnitude::Unknown,
        max_mutation_batch_size: Magnitude::Unknown,
        request_budget: Magnitude::Unknown,
        snippet_source: SnippetSource::ProviderSupplied,
        authentication_verdict: AuthenticationVerdict::WithEnvelope,
        // The protocol's own `hasAttachment`, asked with every envelope at no extra cost.
        attachment_presence: AttachmentPresence::WithEnvelope,
        unrecognised: Vec::new(),
    }
}

/// Whether several operations batch into a single request.
///
/// They do, which is the property that makes FR-17's bulk operations cheap here and
/// expensive elsewhere — and the reason a conservative batch size costs this provider more
/// than it costs the others.
#[must_use]
pub const fn batches_method_calls() -> bool {
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_declared_table_matches_the_provider_document() {
        let c = capabilities();
        assert_eq!(c.location_cardinality, LocationCardinality::OneOrMore);
        assert_eq!(c.archive, ArchiveSemantics::RemoveFromInbox);
        assert_eq!(c.delta, DeltaMechanism::ChangesQuery);
        assert_eq!(c.id_stability, IdStability::StableGlobally);
        // #476: a server returns `work` for the keyword set as `Work`.
        assert_eq!(c.tag_identity.same("Work", "work"), Some(true));
    }

    #[test]
    fn the_declared_push_is_the_event_stream_over_one_connection() {
        // #176: one stream watches the whole account, however many folders are watched.
        assert_eq!(capabilities().push, PushMechanism::EventStream);
        assert_eq!(capabilities().connections_for(20), 1);
    }

    #[test]
    fn the_table_agrees_with_the_document_that_owns_it() {
        const DOC: &str = include_str!("../../../../docs/mail/providers/jmap.md");
        assert!(
            DOC.contains("| Push mechanism | **event stream**"),
            "the document no longer declares the event stream the adapter holds"
        );
    }

    #[test]
    fn identifiers_survive_a_move_so_no_corroborated_join_is_needed() {
        assert!(capabilities().identifier_survives_a_move());
    }

    #[test]
    fn q9_is_declared_unknown_rather_than_left_absent() {
        // Absent would mean unsupported, and the planner would refuse to batch at all.
        let c = capabilities();
        assert_eq!(c.max_fetch_batch_size, Magnitude::Unknown);
        assert_eq!(c.max_mutation_batch_size, Magnitude::Unknown);
        assert_eq!(c.fetch_batch_size(), Capabilities::CONSERVATIVE_BATCH);
        assert_eq!(c.mutation_batch_size(), Capabilities::CONSERVATIVE_BATCH);
    }

    #[test]
    fn method_calls_batch() {
        assert!(batches_method_calls());
    }
}
