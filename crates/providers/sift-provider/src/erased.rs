//! The adapter contract with its error type erased, so that nothing above the adapters has
//! to name one.
//!
//! [`Adapter`](crate::adapter::Adapter) is already object-safe — `classify` takes `&self`
//! for exactly that reason — but it carries an associated `Error`, and a
//! `Box<dyn Adapter<Error = E>>` still forces its holder to name `E`. Naming `E` means
//! naming the provider that defines it, which D-12 forbids in every layer above the
//! adapters and `cargo xtask invariants` enforces in `application`, `presentation` and
//! `abi`.
//!
//! That is why the assembled application could only ever live in a shell: the harness holds
//! `Box<dyn Adapter<Error = sift_gmail::GmailError>>`, and a shell is the one layer the rule
//! does not reach. Erasing the error is what lets the assembly move below the boundary.
//!
//! **The classification happens at the erasure point**, which is the last place the concrete
//! error is still in hand. D-87's split survives untouched: the adapter still says *what
//! kind* of failure it was, and the scheduler still says when to try again.

use core::fmt;

use crate::adapter::{
    Adapter, Cursor, Delta, Envelope, Failure, MutationOutcome, OpenedHeaders, PartDescriptor,
    Reason, RemoteFolder, RemoteFolderId, RemoteMessageId, SearchTerm, WireMutation,
};
use crate::capability::Capabilities;
use sift_mime::calendar::Invitation;

/// A failure from an adapter whose concrete error type is no longer visible.
///
/// It carries the classification rather than the error, because the classification is the
/// only thing any caller above the adapters was ever allowed to branch on.
///
/// `detail` is a **content value** under D-68 — it may quote what the provider said, and
/// what the provider said is attacker-influenced. It is never Sift's own prose, and nothing
/// may parse it to recover the kind: that is what `failure` is for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderError {
    pub failure: Failure,
    /// The kind, by name, for NFR-55's log — made where the concrete error still existed,
    /// as `failure` is.
    pub reason: Reason,
    pub detail: String,
}

impl fmt::Display for ProviderError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // The kind, then what the provider said. A reader needs both and only the first is
        // Sift's.
        write!(f, "{:?}: {}", self.failure, self.detail)
    }
}

impl core::error::Error for ProviderError {}

/// The six responsibilities, with the error type erased.
///
/// Deliberately **not** `classify`: there is nothing left to classify, because every method
/// already returns a [`ProviderError`] that carries its own classification.
///
/// **`Send`, because a sync runs on D-19's worker** while the adapter is owned by an account
/// the shell's loop also reaches — one at a time, under the session's lock. An adapter that
/// could not cross a thread would make that unsound, and the boundary's `unsafe impl` would
/// hide it; requiring it here makes a non-`Send` adapter a build failure instead.
pub trait ErasedAdapter: Send {
    fn capabilities(&self) -> &Capabilities;
    /// [`Adapter::capabilities_refined`]. Not fallible, so not erased.
    fn capabilities_refined(&self) -> bool {
        true
    }
    fn enumerate_folders(&self) -> Result<Vec<RemoteFolder>, ProviderError>;
    fn delta(
        &self,
        folder: &RemoteFolderId,
        cursor: Option<&Cursor>,
    ) -> Result<Delta, ProviderError>;
    fn fetch_envelopes(&self, ids: &[RemoteMessageId]) -> Result<Vec<Envelope>, ProviderError>;
    fn structure(&self, id: &RemoteMessageId) -> Result<Vec<PartDescriptor>, ProviderError>;
    fn fetch_part(&self, id: &RemoteMessageId, part: &str) -> Result<Vec<u8>, ProviderError>;
    /// D-126's one whole-message fetch, for FR-9's raw view only.
    fn fetch_source(&self, id: &RemoteMessageId) -> Result<Option<Vec<u8>>, ProviderError>;
    /// FR-28's verdict and FR-42's destination for one message, where the envelope fetch does
    /// not carry them.
    fn opened_headers(&self, id: &RemoteMessageId) -> Result<OpenedHeaders, ProviderError>;
    /// FR-45's event, where the provider keeps it on the message rather than in a part. By
    /// default it keeps none, as [`Adapter::invitation`] answers.
    fn invitation(&self, _id: &RemoteMessageId) -> Result<Option<Invitation>, ProviderError> {
        Ok(None)
    }
    fn apply(&self, batch: &[WireMutation]) -> Result<Vec<MutationOutcome>, ProviderError>;
    /// One blocking hold of the change stream, as [`Adapter::watch`] says — on an adapter lent
    /// to nothing else.
    fn watch(&self, folders: &[RemoteFolderId]) -> Result<(), ProviderError>;
    fn search(
        &self,
        terms: &[SearchTerm],
        limit: usize,
    ) -> Result<Vec<RemoteMessageId>, ProviderError>;

    /// NFR-23's one path by which a secret reaches an adapter. Not fallible, so not erased.
    fn present_credential(&self, secret: &str);

    /// D-89's corroborating address, read once at sign-in.
    fn mailbox_address(&self) -> Result<Option<String>, ProviderError>;

    /// FR-36's bytes on the wire. Not fallible, so not erased.
    fn wire_bytes(&self) -> (u64, u64);

    /// [`Adapter::answers`], and by default none, as it answers. Not fallible, so not erased.
    fn answers(&self) -> u64 {
        0
    }
}

/// Every adapter is an erased adapter, and the erasure is where `classify` is applied.
impl<A> ErasedAdapter for A
where
    A: Adapter + Send,
    A::Error: fmt::Display,
{
    fn capabilities(&self) -> &Capabilities {
        Adapter::capabilities(self)
    }

    fn capabilities_refined(&self) -> bool {
        Adapter::capabilities_refined(self)
    }

    fn enumerate_folders(&self) -> Result<Vec<RemoteFolder>, ProviderError> {
        round_trip();
        Adapter::enumerate_folders(self).map_err(|e| self.erase(&e))
    }

    fn delta(
        &self,
        folder: &RemoteFolderId,
        cursor: Option<&Cursor>,
    ) -> Result<Delta, ProviderError> {
        round_trip();
        Adapter::delta(self, folder, cursor).map_err(|e| self.erase(&e))
    }

    fn fetch_envelopes(&self, ids: &[RemoteMessageId]) -> Result<Vec<Envelope>, ProviderError> {
        round_trip();
        Adapter::fetch_envelopes(self, ids).map_err(|e| self.erase(&e))
    }

    fn structure(&self, id: &RemoteMessageId) -> Result<Vec<PartDescriptor>, ProviderError> {
        round_trip();
        Adapter::structure(self, id).map_err(|e| self.erase(&e))
    }

    fn fetch_part(&self, id: &RemoteMessageId, part: &str) -> Result<Vec<u8>, ProviderError> {
        round_trip();
        Adapter::fetch_part(self, id, part).map_err(|e| self.erase(&e))
    }

    fn fetch_source(&self, id: &RemoteMessageId) -> Result<Option<Vec<u8>>, ProviderError> {
        round_trip();
        Adapter::fetch_source(self, id).map_err(|e| self.erase(&e))
    }

    fn opened_headers(&self, id: &RemoteMessageId) -> Result<OpenedHeaders, ProviderError> {
        round_trip();
        Adapter::opened_headers(self, id).map_err(|e| self.erase(&e))
    }

    fn invitation(&self, id: &RemoteMessageId) -> Result<Option<Invitation>, ProviderError> {
        round_trip();
        Adapter::invitation(self, id).map_err(|e| self.erase(&e))
    }

    fn apply(&self, batch: &[WireMutation]) -> Result<Vec<MutationOutcome>, ProviderError> {
        round_trip();
        Adapter::apply(self, batch).map_err(|e| self.erase(&e))
    }

    fn watch(&self, folders: &[RemoteFolderId]) -> Result<(), ProviderError> {
        round_trip();
        Adapter::watch(self, folders).map_err(|e| self.erase(&e))
    }

    fn search(
        &self,
        terms: &[SearchTerm],
        limit: usize,
    ) -> Result<Vec<RemoteMessageId>, ProviderError> {
        round_trip();
        Adapter::search(self, terms, limit).map_err(|e| self.erase(&e))
    }

    fn present_credential(&self, secret: &str) {
        Adapter::present_credential(self, secret);
    }

    fn mailbox_address(&self) -> Result<Option<String>, ProviderError> {
        round_trip();
        Adapter::mailbox_address(self).map_err(|e| self.erase(&e))
    }

    fn wire_bytes(&self) -> (u64, u64) {
        Adapter::wire_bytes(self)
    }

    fn answers(&self) -> u64 {
        Adapter::answers(self)
    }
}

/// Every call that may reach the provider asks this first — #262's guard. A round trip on the
/// shell's loop is the freeze D-122 exists to prevent, and a debug build — every test — fails
/// where one is made there. A release build checks nothing.
#[track_caller]
fn round_trip() {
    sift_foundation::shell_loop::assert_off("a provider round trip");
}

/// The erasure itself, kept in one place so no method can forget to classify.
trait Erase: Adapter {
    fn erase(&self, error: &Self::Error) -> ProviderError;
}

impl<A> Erase for A
where
    A: Adapter,
    A::Error: fmt::Display,
{
    fn erase(&self, error: &Self::Error) -> ProviderError {
        ProviderError {
            failure: self.classify(error),
            reason: self.reason(error),
            detail: error.to_string(),
        }
    }
}

/// The erased trait object is itself an adapter, so every generic caller keeps working.
///
/// This is what lets `sift_sync::run` and `sift_mutations::flush` stay generic over
/// [`Adapter`] while the application holds an adapter whose provider it cannot name.
/// `classify` is total and allocation-free here because the classification was already made,
/// once, where the concrete error still existed.
impl Adapter for dyn ErasedAdapter + '_ {
    type Error = ProviderError;

    fn capabilities(&self) -> &Capabilities {
        ErasedAdapter::capabilities(self)
    }

    fn capabilities_refined(&self) -> bool {
        ErasedAdapter::capabilities_refined(self)
    }

    fn enumerate_folders(&self) -> Result<Vec<RemoteFolder>, Self::Error> {
        ErasedAdapter::enumerate_folders(self)
    }

    fn delta(
        &self,
        folder: &RemoteFolderId,
        cursor: Option<&Cursor>,
    ) -> Result<Delta, Self::Error> {
        ErasedAdapter::delta(self, folder, cursor)
    }

    fn fetch_envelopes(&self, ids: &[RemoteMessageId]) -> Result<Vec<Envelope>, Self::Error> {
        ErasedAdapter::fetch_envelopes(self, ids)
    }

    fn structure(&self, id: &RemoteMessageId) -> Result<Vec<PartDescriptor>, Self::Error> {
        ErasedAdapter::structure(self, id)
    }

    fn fetch_part(&self, id: &RemoteMessageId, part: &str) -> Result<Vec<u8>, Self::Error> {
        ErasedAdapter::fetch_part(self, id, part)
    }

    fn fetch_source(&self, id: &RemoteMessageId) -> Result<Option<Vec<u8>>, Self::Error> {
        ErasedAdapter::fetch_source(self, id)
    }

    fn opened_headers(&self, id: &RemoteMessageId) -> Result<OpenedHeaders, Self::Error> {
        ErasedAdapter::opened_headers(self, id)
    }

    fn invitation(&self, id: &RemoteMessageId) -> Result<Option<Invitation>, Self::Error> {
        ErasedAdapter::invitation(self, id)
    }

    fn apply(&self, batch: &[WireMutation]) -> Result<Vec<MutationOutcome>, Self::Error> {
        ErasedAdapter::apply(self, batch)
    }

    fn watch(&self, folders: &[RemoteFolderId]) -> Result<(), Self::Error> {
        ErasedAdapter::watch(self, folders)
    }

    fn search(
        &self,
        terms: &[SearchTerm],
        limit: usize,
    ) -> Result<Vec<RemoteMessageId>, Self::Error> {
        ErasedAdapter::search(self, terms, limit)
    }

    fn present_credential(&self, secret: &str) {
        ErasedAdapter::present_credential(self, secret);
    }

    fn mailbox_address(&self) -> Result<Option<String>, Self::Error> {
        ErasedAdapter::mailbox_address(self)
    }

    fn wire_bytes(&self) -> (u64, u64) {
        ErasedAdapter::wire_bytes(self)
    }

    fn answers(&self) -> u64 {
        ErasedAdapter::answers(self)
    }

    /// The identity over what the error already carries.
    ///
    /// Answering anything else here would discard the adapter's own verdict — a permanent
    /// failure retried until L-17 expired it, or a cursor invalidation degrading an account
    /// that only needed to recover.
    fn classify(&self, error: &Self::Error) -> Failure {
        error.failure
    }

    /// The identity, for the same reason `classify` is.
    fn reason(&self, error: &Self::Error) -> Reason {
        error.reason
    }
}

/// A box holding an adapter is an adapter, whether or not what it holds is sized.
///
/// Written once, generically, rather than for `Box<dyn ErasedAdapter>` alone: the callers
/// that hold an owned adapter and the callers that borrow one should not need to know which
/// they have.
impl<A: Adapter + ?Sized> Adapter for Box<A> {
    type Error = A::Error;

    fn capabilities(&self) -> &Capabilities {
        (**self).capabilities()
    }

    fn capabilities_refined(&self) -> bool {
        (**self).capabilities_refined()
    }

    fn enumerate_folders(&self) -> Result<Vec<RemoteFolder>, Self::Error> {
        (**self).enumerate_folders()
    }

    fn delta(
        &self,
        folder: &RemoteFolderId,
        cursor: Option<&Cursor>,
    ) -> Result<Delta, Self::Error> {
        (**self).delta(folder, cursor)
    }

    fn fetch_envelopes(&self, ids: &[RemoteMessageId]) -> Result<Vec<Envelope>, Self::Error> {
        (**self).fetch_envelopes(ids)
    }

    fn structure(&self, id: &RemoteMessageId) -> Result<Vec<PartDescriptor>, Self::Error> {
        (**self).structure(id)
    }

    fn fetch_part(&self, id: &RemoteMessageId, part: &str) -> Result<Vec<u8>, Self::Error> {
        (**self).fetch_part(id, part)
    }

    fn fetch_source(&self, id: &RemoteMessageId) -> Result<Option<Vec<u8>>, Self::Error> {
        (**self).fetch_source(id)
    }

    fn opened_headers(&self, id: &RemoteMessageId) -> Result<OpenedHeaders, Self::Error> {
        (**self).opened_headers(id)
    }

    fn invitation(&self, id: &RemoteMessageId) -> Result<Option<Invitation>, Self::Error> {
        (**self).invitation(id)
    }

    fn apply(&self, batch: &[WireMutation]) -> Result<Vec<MutationOutcome>, Self::Error> {
        (**self).apply(batch)
    }

    fn watch(&self, folders: &[RemoteFolderId]) -> Result<(), Self::Error> {
        (**self).watch(folders)
    }

    fn search(
        &self,
        terms: &[SearchTerm],
        limit: usize,
    ) -> Result<Vec<RemoteMessageId>, Self::Error> {
        (**self).search(terms, limit)
    }

    fn present_credential(&self, secret: &str) {
        (**self).present_credential(secret);
    }

    fn mailbox_address(&self) -> Result<Option<String>, Self::Error> {
        (**self).mailbox_address()
    }

    fn wire_bytes(&self) -> (u64, u64) {
        (**self).wire_bytes()
    }

    fn answers(&self) -> u64 {
        (**self).answers()
    }

    fn classify(&self, error: &Self::Error) -> Failure {
        (**self).classify(error)
    }

    fn reason(&self, error: &Self::Error) -> Reason {
        (**self).reason(error)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capability::{
        ArchiveSemantics, AuthenticationVerdict, Capabilities, DeltaMechanism, IdStability,
        JunkReporting, LocationCardinality, Magnitude, PushMechanism, ServerSearch, SnippetSource,
        TagSupport, ThreadOperations, TrashSemantics,
    };
    use core::cell::Cell;

    /// A capability set is required to build an adapter and is irrelevant to every test
    /// here — the erasure never reads one.
    fn any_capabilities() -> Capabilities {
        Capabilities {
            location_cardinality: LocationCardinality::OneOrMore,
            tag_support: TagSupport::ReadWrite,
            tag_hierarchy: crate::capability::TagHierarchy::Flat,
            tag_identity: crate::capability::TagIdentity::Exact,
            archive: ArchiveSemantics::RemoveFromInbox,
            trash: TrashSemantics::MoveToTrash,
            permanent_delete: false,
            thread_operations: ThreadOperations::Native,
            junk_reporting: JunkReporting::NativeReport,
            delta: DeltaMechanism::ChangesQuery,
            push: PushMechanism::EventStream,
            id_stability: IdStability::StableGlobally,
            server_search: ServerSearch::ALL,
            max_fetch_batch_size: Magnitude::Unknown,
            max_mutation_batch_size: Magnitude::Unknown,
            request_budget: Magnitude::Unknown,
            snippet_source: SnippetSource::ProviderSupplied,
            authentication_verdict: AuthenticationVerdict::WithEnvelope,
            attachment_presence: crate::capability::AttachmentPresence::WithEnvelope,
            unrecognised: Vec::new(),
        }
    }

    /// An adapter whose every call fails, with a classification the test chooses.
    struct Failing {
        capabilities: Capabilities,
        verdict: Failure,
        classified: Cell<usize>,
    }

    #[derive(Debug)]
    struct Wire(&'static str);

    impl fmt::Display for Wire {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str(self.0)
        }
    }

    impl Failing {
        fn new(verdict: Failure) -> Self {
            Self {
                capabilities: any_capabilities(),
                verdict,
                classified: Cell::new(0),
            }
        }
    }

    impl Adapter for Failing {
        type Error = Wire;

        fn capabilities(&self) -> &Capabilities {
            &self.capabilities
        }
        fn enumerate_folders(&self) -> Result<Vec<RemoteFolder>, Wire> {
            Err(Wire("the provider said no"))
        }
        fn delta(&self, _: &RemoteFolderId, _: Option<&Cursor>) -> Result<Delta, Wire> {
            Err(Wire("the provider said no"))
        }
        fn fetch_envelopes(&self, _: &[RemoteMessageId]) -> Result<Vec<Envelope>, Wire> {
            Err(Wire("the provider said no"))
        }
        fn structure(&self, _: &RemoteMessageId) -> Result<Vec<PartDescriptor>, Wire> {
            Err(Wire("the provider said no"))
        }
        fn fetch_part(&self, _: &RemoteMessageId, _: &str) -> Result<Vec<u8>, Wire> {
            Err(Wire("the provider said no"))
        }
        fn fetch_source(&self, _: &RemoteMessageId) -> Result<Option<Vec<u8>>, Wire> {
            Err(Wire("the provider said no"))
        }
        fn invitation(&self, _: &RemoteMessageId) -> Result<Option<Invitation>, Wire> {
            Err(Wire("the provider said no"))
        }
        fn apply(&self, _: &[WireMutation]) -> Result<Vec<MutationOutcome>, Wire> {
            Err(Wire("the provider said no"))
        }
        fn watch(&self, _: &[RemoteFolderId]) -> Result<(), Wire> {
            Err(Wire("the provider said no"))
        }
        fn search(&self, _: &[SearchTerm], _: usize) -> Result<Vec<RemoteMessageId>, Wire> {
            Err(Wire("the provider said no"))
        }
        fn classify(&self, _: &Wire) -> Failure {
            self.classified.set(self.classified.get() + 1);
            self.verdict
        }
        fn reason(&self, _: &Wire) -> Reason {
            Reason::Method(crate::adapter::MethodError::InvalidArguments)
        }
        fn answers(&self) -> u64 {
            7
        }
    }

    #[test]
    fn how_many_exchanges_were_answered_crosses_the_erasure_and_the_box() {
        // Lost on the way it reads as none, and no answer outside a sync would ever count (#404).
        let boxed: Box<dyn ErasedAdapter> = Box::new(Failing::new(Failure::Permanent));
        assert_eq!(ErasedAdapter::answers(boxed.as_ref()), 7);
        assert_eq!(Adapter::answers(&boxed), 7);
    }

    #[test]
    fn the_adapters_reason_crosses_the_erasure_and_the_box() {
        // NFR-55's reason class is named where the concrete error is still in hand, and
        // nothing above may recover it from the detail — so it has to travel as itself.
        let a = Failing::new(Failure::Permanent);
        let e = ErasedAdapter::delta(&a, &RemoteFolderId::default(), None).unwrap_err();
        assert_eq!(
            e.reason,
            Reason::Method(crate::adapter::MethodError::InvalidArguments)
        );
        let boxed: Box<dyn ErasedAdapter> = Box::new(Failing::new(Failure::Permanent));
        // Forwarded, and not answered by the default that keeps no event.
        assert!(Adapter::invitation(&boxed, &RemoteMessageId::default()).is_err());
        let again = Adapter::delta(&boxed, &RemoteFolderId::default(), None).unwrap_err();
        assert_eq!(
            Adapter::reason(&boxed, &again),
            Reason::Method(crate::adapter::MethodError::InvalidArguments)
        );
    }

    #[test]
    fn the_adapters_own_classification_is_what_crosses_the_erasure() {
        // D-87: the adapter says what kind. If the erasure invented a classification of its
        // own, a cursor invalidation would arrive above as a fault and NFR-18's silent
        // recovery would become a degraded account.
        let a = Failing::new(Failure::CursorInvalidated);
        let e = ErasedAdapter::enumerate_folders(&a).unwrap_err();
        assert_eq!(e.failure, Failure::CursorInvalidated);
        assert_eq!(
            a.classified.get(),
            1,
            "classify runs exactly once, at the erasure"
        );
    }

    #[test]
    fn every_method_classifies_rather_than_defaulting() {
        // A method that forgot to classify would answer `Transient` forever, which retries a
        // permanent failure until L-17 expires it. Assert each one individually.
        let a = Failing::new(Failure::Permanent);
        let folder = RemoteFolderId::default();
        let message = RemoteMessageId::default();

        let calls: Vec<Failure> = vec![
            ErasedAdapter::enumerate_folders(&a).unwrap_err().failure,
            ErasedAdapter::delta(&a, &folder, None).unwrap_err().failure,
            ErasedAdapter::fetch_envelopes(&a, &[]).unwrap_err().failure,
            ErasedAdapter::invitation(&a, &message).unwrap_err().failure,
            ErasedAdapter::structure(&a, &message).unwrap_err().failure,
            ErasedAdapter::fetch_part(&a, &message, "1")
                .unwrap_err()
                .failure,
            ErasedAdapter::fetch_source(&a, &message)
                .unwrap_err()
                .failure,
            ErasedAdapter::apply(&a, &[]).unwrap_err().failure,
            ErasedAdapter::watch(&a, &[]).unwrap_err().failure,
            ErasedAdapter::search(&a, &[], 1).unwrap_err().failure,
        ];

        assert_eq!(
            calls.len(),
            10,
            "the seven responsibilities, with structure, part, source and event counted apart"
        );
        assert!(calls.iter().all(|f| *f == Failure::Permanent));
        assert_eq!(a.classified.get(), 10);
    }

    #[test]
    fn what_the_provider_said_is_carried_but_is_not_the_classification() {
        // D-68: the detail is a content value. It may be quoted; it may not be parsed to
        // recover the kind, which is why both travel together rather than one being derived.
        let a = Failing::new(Failure::Throttled {
            retry_after_millis: 30_000,
        });
        let e = ErasedAdapter::watch(&a, &[]).unwrap_err();
        assert_eq!(e.detail, "the provider said no");
        assert_eq!(
            e.failure,
            Failure::Throttled {
                retry_after_millis: 30_000
            }
        );
    }

    #[test]
    fn a_boxed_erased_adapter_is_still_an_adapter() {
        // This is the property the whole module exists for: `sift_sync::run` and
        // `sift_mutations::flush` stay generic over `Adapter`, and the application holds a
        // box whose provider it cannot name.
        let boxed: Box<dyn ErasedAdapter> = Box::new(Failing::new(Failure::Unknown));
        let e = Adapter::apply(&boxed, &[]).unwrap_err();
        assert_eq!(Adapter::classify(&boxed, &e), Failure::Unknown);
    }

    #[test]
    fn an_adapter_that_cannot_say_whose_mailbox_it_is_answers_none_through_the_erasure() {
        // D-89's warning and FR-4's narrowed revocation both read `None` as "unknown", which
        // is the conservative answer. An adapter that has not been taught to ask must reach
        // them as exactly that, boxed or not, and never as a failure.
        let a = Failing::new(Failure::Permanent);
        assert_eq!(ErasedAdapter::mailbox_address(&a), Ok(None));
        let boxed: Box<dyn ErasedAdapter> = Box::new(Failing::new(Failure::Permanent));
        assert_eq!(Adapter::mailbox_address(&boxed), Ok(None));
    }

    #[test]
    fn reclassifying_an_already_erased_failure_does_not_lose_it() {
        // The boxed adapter's `classify` must be the identity over what it already carries.
        // Answering `Transient` here would silently retry a permanent failure forever.
        for verdict in [
            Failure::CursorInvalidated,
            Failure::CredentialRefused,
            Failure::Transient,
            Failure::Unknown,
            Failure::Permanent,
        ] {
            let boxed: Box<dyn ErasedAdapter> = Box::new(Failing::new(verdict));
            let e = Adapter::watch(&boxed, &[]).unwrap_err();
            assert_eq!(Adapter::classify(&boxed, &e), verdict);
        }
    }
}
