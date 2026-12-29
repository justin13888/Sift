use super::*;
use sift_provider::capability::{
    ArchiveSemantics, AuthenticationVerdict, Capabilities, DeltaMechanism, IdStability,
    JunkReporting, LocationCardinality, Magnitude, MagnitudeSource, PushMechanism, SnippetSource,
    TagSupport, ThreadOperations, TrashSemantics,
};
use std::cell::RefCell;

struct Map;

impl Resolve for Map {
    fn message(&self, local: LocalId) -> Located {
        // One message is deliberately unknown, so the not-yet-synced path is exercised, and
        // one has been deleted.
        match local.as_u128() {
            999 => Located::Unidentified,
            998 => Located::Gone,
            n => Located::Known(RemoteMessageId(format!("r{n}"))),
        }
    }
    fn folder(&self, local: i64) -> Option<RemoteFolderId> {
        Some(RemoteFolderId(format!("f{local}")))
    }
}

struct Fake {
    capabilities: Capabilities,
    outcomes: RefCell<Vec<Vec<MutationOutcome>>>,
    error: Option<&'static str>,
    seen: RefCell<Vec<WireMutation>>,
}

fn capabilities() -> Capabilities {
    Capabilities {
        location_cardinality: LocationCardinality::OneOrMore,
        tag_support: TagSupport::ReadWrite,
        tag_hierarchy: sift_provider::capability::TagHierarchy::Flat,
        tag_identity: sift_provider::capability::TagIdentity::Exact,
        archive: ArchiveSemantics::RemoveFromInbox,
        trash: TrashSemantics::MoveToTrash,
        permanent_delete: false,
        thread_operations: ThreadOperations::Native,
        junk_reporting: JunkReporting::NativeReport,
        delta: DeltaMechanism::HistoryCursor,
        push: PushMechanism::PollOnly,
        id_stability: IdStability::StableGlobally,
        server_search: sift_provider::capability::ServerSearch::ALL,
        max_fetch_batch_size: Magnitude::Unknown,
        max_mutation_batch_size: Magnitude::Unknown,
        request_budget: Magnitude::Unknown,
        snippet_source: SnippetSource::ProviderSupplied,
        authentication_verdict: AuthenticationVerdict::WithEnvelope,
        ..Capabilities::undeclared()
    }
}

impl Fake {
    fn applying(n: usize) -> Self {
        Self {
            capabilities: capabilities(),
            outcomes: RefCell::new(vec![vec![MutationOutcome::Applied; n]]),
            error: None,
            seen: RefCell::new(Vec::new()),
        }
    }
    fn answering(outcomes: Vec<MutationOutcome>) -> Self {
        Self {
            capabilities: capabilities(),
            outcomes: RefCell::new(vec![outcomes]),
            error: None,
            seen: RefCell::new(Vec::new()),
        }
    }
    fn failing(error: &'static str) -> Self {
        Self {
            capabilities: capabilities(),
            outcomes: RefCell::new(Vec::new()),
            error: Some(error),
            seen: RefCell::new(Vec::new()),
        }
    }
}

impl Adapter for Fake {
    type Error = &'static str;
    fn capabilities(&self) -> &Capabilities {
        &self.capabilities
    }
    fn enumerate_folders(&self) -> Result<Vec<sift_provider::adapter::RemoteFolder>, Self::Error> {
        Ok(Vec::new())
    }
    fn delta(
        &self,
        _: &RemoteFolderId,
        _: Option<&sift_provider::adapter::Cursor>,
    ) -> Result<sift_provider::adapter::Delta, Self::Error> {
        Err("not used")
    }
    fn fetch_envelopes(
        &self,
        _: &[RemoteMessageId],
    ) -> Result<Vec<sift_provider::adapter::Envelope>, Self::Error> {
        Ok(Vec::new())
    }
    fn structure(
        &self,
        _: &RemoteMessageId,
    ) -> Result<Vec<sift_provider::adapter::PartDescriptor>, Self::Error> {
        Ok(Vec::new())
    }
    fn fetch_part(&self, _: &RemoteMessageId, _: &str) -> Result<Vec<u8>, Self::Error> {
        Ok(Vec::new())
    }
    fn apply(&self, batch: &[WireMutation]) -> Result<Vec<MutationOutcome>, Self::Error> {
        self.seen.borrow_mut().extend_from_slice(batch);
        if let Some(e) = self.error {
            return Err(e);
        }
        let mut outcomes = self.outcomes.borrow_mut();
        Ok(if outcomes.is_empty() {
            Vec::new()
        } else {
            outcomes.remove(0)
        })
    }
    fn watch(&self, _: &[RemoteFolderId]) -> Result<(), Self::Error> {
        Ok(())
    }
    fn search(
        &self,
        _: &[sift_provider::adapter::SearchTerm],
        _: usize,
    ) -> Result<Vec<RemoteMessageId>, Self::Error> {
        Ok(Vec::new())
    }
    fn classify(&self, error: &Self::Error) -> Failure {
        match *error {
            "unknown" => Failure::Unknown,
            "permanent" => Failure::Permanent,
            "credential" => Failure::CredentialRefused,
            "throttled" => Failure::Throttled {
                retry_after_millis: 5_000,
            },
            _ => Failure::Transient,
        }
    }
}

fn message(n: u128) -> LocalId {
    LocalId::from_u128(n)
}

fn queue_with(intents: &[(u128, LocalId, Intent)]) -> Queue {
    let mut q = Queue::new();
    for (id, m, intent) in intents {
        q.enqueue(*id, *m, intent.clone(), 0);
    }
    q
}

#[test]
fn the_issued_marker_is_written_before_the_request_leaves() {
    // D-85's own weakest point, and what it buys: a crash in the window is recoverable,
    // where inferring sent-versus-unsent at startup is not.
    let adapter = Fake::applying(1);
    let mut queue = queue_with(&[(1, message(1), Intent::Archive)]);
    let order = RefCell::new(Vec::<&'static str>::new());
    let mut mark = |_: &[u128]| {
        order.borrow_mut().push("marked");
        Ok(())
    };
    let report = flush_once(&adapter, &mut queue, &Map, &mut mark).unwrap();
    order.borrow_mut().push("sent");
    assert_eq!(report.issued, 1);
    assert_eq!(report.applied, 1);
    assert_eq!(*order.borrow(), vec!["marked", "sent"]);
    assert!(!adapter.seen.borrow().is_empty());
}

#[test]
fn an_intent_made_during_the_round_trip_waits_behind_the_one_in_flight() {
    // D-122: the queue is let go of between issue and settle, so a person can triage the
    // same message meanwhile. The later intent must not coalesce with the issued archive,
    // which would rewrite an archive the server is already applying.
    let adapter = Fake::applying(1);
    let mut queue = queue_with(&[(1, message(1), Intent::Archive)]);
    let mut mark = |_: &[u128]| Ok(());
    let issued = issue(adapter.capabilities(), &mut queue, &Map, &mut mark).unwrap();
    assert!(!issued.is_empty());

    queue.enqueue(2, message(1), Intent::MoveTo { folder: 1 }, 0);
    assert_eq!(
        queue.len(),
        2,
        "the new intent coalesced with one in flight"
    );
    // Nothing here stops a second flush choosing it before this one settles: what does
    // is that one account has one flush at a time, because its adapter is lent to it.

    let answer = send(&adapter, &issued);
    let report = settle(&mut queue, issued, answer).unwrap();
    assert_eq!(report.applied, 1);
    let left: Vec<(u128, State)> = queue.entries().iter().map(|q| (q.id, q.state)).collect();
    assert_eq!(left, vec![(2, State::Pending)]);
    assert_eq!(queue.next_batch(10)[0].id, 2, "the later intent is next");
}

#[test]
fn a_batch_is_sized_by_the_mutation_row_not_the_fetch_row() {
    // The two rows differ, and neither is the conservative default, so a flush that
    // planned against the fetch row, or the smaller of the two, would issue another count.
    let known = |value| Magnitude::Known {
        value,
        source: MagnitudeSource::Published,
    };
    let mut capabilities = capabilities();
    capabilities.max_fetch_batch_size = known(2);
    capabilities.max_mutation_batch_size = known(3);
    let mut queue = queue_with(&[
        (1, message(1), Intent::Archive),
        (2, message(2), Intent::Archive),
        (3, message(3), Intent::Archive),
        (4, message(4), Intent::Archive),
        (5, message(5), Intent::Archive),
    ]);
    let mut mark = |_: &[u128]| Ok(());
    let issued = issue(&capabilities, &mut queue, &Map, &mut mark).unwrap();
    assert_eq!(issued.ids, vec![1, 2, 3]);
}

#[test]
fn an_intent_gone_from_the_queue_by_the_answer_is_not_resurrected() {
    let adapter = Fake::applying(1);
    let mut queue = queue_with(&[(1, message(1), Intent::Archive)]);
    let mut mark = |_: &[u128]| Ok(());
    let issued = issue(adapter.capabilities(), &mut queue, &Map, &mut mark).unwrap();
    let answer = send(&adapter, &issued);
    let mut emptied = Queue::new();
    let report = settle(&mut emptied, issued, answer).unwrap();
    assert_eq!(report.applied, 1);
    assert!(emptied.is_empty());
}

#[test]
fn a_marker_that_cannot_be_written_stops_the_request() {
    // If the durable write fails, sending anyway would produce exactly the state the
    // marker exists to prevent: a request out with nothing recording that it left.
    let adapter = Fake::applying(1);
    let mut queue = queue_with(&[(1, message(1), Intent::Archive)]);
    let mut mark = |_: &[u128]| Err("the journal is unwritable".to_owned());
    assert!(flush_once(&adapter, &mut queue, &Map, &mut mark).is_err());
    assert!(
        adapter.seen.borrow().is_empty(),
        "a request left without a durable marker"
    );
    assert_eq!(queue.entries()[0].state, State::Pending);
}

#[test]
fn the_intent_identifier_is_what_goes_out_as_the_idempotency_key() {
    let adapter = Fake::applying(1);
    let mut queue = queue_with(&[(4242, message(1), Intent::Archive)]);
    let mut mark = |_: &[u128]| Ok(());
    flush_once(&adapter, &mut queue, &Map, &mut mark).unwrap();
    assert_eq!(adapter.seen.borrow()[0].intent_id, 4242);
}

#[test]
fn a_batch_never_carries_two_intents_for_one_message() {
    // Two in one batch would apply in whatever order the provider chose, and intents
    // against one message apply in the order they were issued. Always.
    let adapter = Fake::applying(2);
    let mut queue = queue_with(&[
        (1, message(1), Intent::MarkRead),
        (2, message(1), Intent::Flag),
        (3, message(2), Intent::Archive),
    ]);
    let mut mark = |_: &[u128]| Ok(());
    flush_once(&adapter, &mut queue, &Map, &mut mark).unwrap();
    let seen = adapter.seen.borrow();
    let mut targets: Vec<&str> = seen.iter().map(|m| m.message.0.as_str()).collect();
    targets.sort_unstable();
    let before = targets.len();
    targets.dedup();
    assert_eq!(before, targets.len());
}

#[test]
fn an_intent_the_account_can_no_longer_do_is_quarantined_rather_than_dropped() {
    // Held, shown in the queue under FR-34, and executable by a later build or a
    // restored capability. Never executed and never discarded.
    let adapter = Fake::applying(0);
    let mut queue = queue_with(&[(1, message(1), Intent::PermanentlyDelete)]);
    let mut mark = |_: &[u128]| Ok(());
    let report = flush_once(&adapter, &mut queue, &Map, &mut mark).unwrap();
    assert_eq!(report.quarantined, 1);
    assert_eq!(report.withdrawn, [1], "the caller cannot journal it");
    assert_eq!(queue.entries()[0].state, State::Quarantined);
    assert!(
        adapter.seen.borrow().is_empty(),
        "a request left for something the account cannot do"
    );
}

#[test]
fn a_mutation_against_a_message_that_has_not_synced_yet_waits_rather_than_failing() {
    let adapter = Fake::applying(0);
    let mut queue = queue_with(&[(1, message(999), Intent::Archive)]);
    let mut mark = |_: &[u128]| Ok(());
    let report = flush_once(&adapter, &mut queue, &Map, &mut mark).unwrap();
    assert_eq!(report.deferred, 1);
    assert_eq!(queue.entries()[0].state, State::Pending);
}

#[test]
fn an_unanswered_request_reconciles_rather_than_replaying() {
    // NFR-17's exactly-once *observable*: the adapter establishes server state before
    // trying again.
    let adapter = Fake::failing("unknown");
    let mut queue = queue_with(&[(1, message(1), Intent::Archive)]);
    let mut mark = |_: &[u128]| Ok(());
    let Err(failure) = flush_once(&adapter, &mut queue, &Map, &mut mark) else {
        panic!("the flush did not fail");
    };
    assert_eq!(queue.entries()[0].state, State::Reconciling);
    assert_eq!(failure.report.reconciling, 1);
    assert_eq!(
        failure.report.issued, 1,
        "the report lost what had happened"
    );
}

#[test]
fn a_throttle_comes_back_as_a_number_for_the_wheel() {
    // D-87. Nothing here waits.
    let adapter = Fake::failing("throttled");
    let mut queue = queue_with(&[(1, message(1), Intent::Archive)]);
    let mut mark = |_: &[u128]| Ok(());
    let Err(failure) = flush_once(&adapter, &mut queue, &Map, &mut mark) else {
        panic!("the flush did not fail");
    };
    assert_eq!(
        failure.error,
        FlushError::Provider {
            failure: Failure::Throttled {
                retry_after_millis: 5_000
            },
            reason: Reason::Unstated,
            said: "throttled".to_owned(),
        }
    );
    // The number the wheel needs survives the error rather than being thrown away at
    // the one moment it matters.
    assert_eq!(failure.report.retry_after_millis, Some(5_000));
    assert_eq!(queue.entries()[0].state, State::Pending);
    assert_eq!(failure.report.deferred, 1);
    // And the next flush, once the wheel honours the delay, sends it again.
    assert_eq!(queue.next_batch(10)[0].id, 1);
}

#[test]
fn an_answered_failure_puts_the_batch_back_to_pending() {
    // #335: a batch left `Issued` by a network blip was never sent again while the process
    // ran, because nothing at runtime resolves that state.
    for said in ["transient", "credential"] {
        let adapter = Fake::failing(said);
        let mut queue = queue_with(&[
            (1, message(1), Intent::Archive),
            (2, message(2), Intent::Flag),
        ]);
        let mut mark = |_: &[u128]| Ok(());
        let Err(failure) = flush_once(&adapter, &mut queue, &Map, &mut mark) else {
            panic!("the flush did not fail");
        };
        assert_eq!(failure.report.deferred, 2, "{said}");
        assert_eq!(failure.report.retry_after_millis, None, "{said}");
        assert!(
            queue.entries().iter().all(|q| q.state == State::Pending),
            "{said}"
        );
        assert_eq!(queue.next_batch(10).len(), 2, "{said}: not sent again");
    }
}

#[test]
fn a_permanent_failure_settles_the_batch_as_refused() {
    // `Failure::Permanent` is settled — retrying changes nothing — so each intent is refused,
    // named in D-38's notice, and gone from the queue rather than held `Issued` for ever.
    let adapter = Fake::failing("permanent");
    let mut queue = queue_with(&[
        (1, message(1), Intent::Archive),
        (2, message(2), Intent::Flag),
    ]);
    let mut mark = |_: &[u128]| Ok(());
    let Err(failure) = flush_once(&adapter, &mut queue, &Map, &mut mark) else {
        panic!("the flush did not fail");
    };
    assert_eq!(failure.report.refused, 2);
    assert_eq!(
        failure.report.refusals,
        vec![(message(1), Intent::Archive), (message(2), Intent::Flag)]
    );
    assert!(queue.is_empty(), "a refused intent stayed in the queue");
}

#[test]
fn a_refusal_settles_and_a_transient_answer_does_not() {
    let adapter = Fake::answering(vec![MutationOutcome::Refused, MutationOutcome::Transient]);
    let mut queue = queue_with(&[
        (1, message(1), Intent::Archive),
        (2, message(2), Intent::Archive),
    ]);
    let mut mark = |_: &[u128]| Ok(());
    let report = flush_once(&adapter, &mut queue, &Map, &mut mark).unwrap();
    assert_eq!(report.refused, 1);
    assert_eq!(report.refusals, vec![(message(1), Intent::Archive)]);
    assert_eq!(report.deferred, 1);
    assert_eq!(queue.len(), 1, "the refused intent stayed in the queue");
    assert_eq!(queue.entries()[0].state, State::Pending);
}

#[test]
fn a_short_answer_leaves_its_tail_unknown_rather_than_applied() {
    // A provider that answered a batch of two with one outcome has told us nothing about
    // the second, and assuming success there is how a mutation is silently lost.
    let adapter = Fake::answering(vec![MutationOutcome::Applied]);
    let mut queue = queue_with(&[
        (1, message(1), Intent::Archive),
        (2, message(2), Intent::Archive),
    ]);
    let mut mark = |_: &[u128]| Ok(());
    let report = flush_once(&adapter, &mut queue, &Map, &mut mark).unwrap();
    assert_eq!(report.applied, 1);
    assert_eq!(report.reconciling, 1);
}

#[test]
fn every_intent_maps_to_an_operation() {
    // The intent set and the operation set are the same set, which is what makes the
    // translation exhaustive rather than a lookup that can miss.
    for intent in [
        Intent::Archive,
        Intent::DeleteToTrash,
        Intent::PermanentlyDelete,
        Intent::MoveTo { folder: 1 },
        Intent::MarkRead,
        Intent::MarkUnread,
        Intent::Flag,
        Intent::Unflag,
        Intent::AddTag { name: "t".into() },
        Intent::RemoveTag { name: "t".into() },
        Intent::ReportJunk,
        Intent::ReportNotJunk,
    ] {
        assert!(operation_for(&intent, &Map).is_ok(), "{intent:?}");
    }
}

#[test]
fn marking_read_and_marking_unread_are_opposite_operations() {
    assert_eq!(
        operation_for(&Intent::MarkRead, &Map).unwrap(),
        Operation::SetRead(true)
    );
    assert_eq!(
        operation_for(&Intent::MarkUnread, &Map).unwrap(),
        Operation::SetRead(false)
    );
}

#[test]
fn an_intent_whose_message_is_gone_is_settled_and_the_rest_of_the_batch_is_sent() {
    // FR-16: deleted elsewhere is unambiguous, so it is resolved with no refusal to announce.
    let adapter = Fake::applying(1);
    let mut queue = queue_with(&[
        (1, message(998), Intent::Archive),
        (2, message(998), Intent::Flag),
        (3, message(1), Intent::Archive),
    ]);
    let mut mark = |_: &[u128]| Ok(());
    let report = flush_once(&adapter, &mut queue, &Map, &mut mark).unwrap();
    assert_eq!(report.gone, vec![1]);
    assert_eq!((report.issued, report.applied), (1, 1));
    assert_eq!((report.deferred, report.refused), (0, 0));
    assert!(report.refusals.is_empty());
    let left: Vec<u128> = queue.entries().iter().map(|q| q.id).collect();
    assert_eq!(left, vec![2], "the next batch settles the message's second");
}

#[test]
fn an_intent_whose_message_has_no_identifier_yet_is_still_queued() {
    let adapter = Fake::applying(0);
    let mut queue = queue_with(&[(1, message(999), Intent::Archive)]);
    let mut mark = |_: &[u128]| Ok(());
    let report = flush_once(&adapter, &mut queue, &Map, &mut mark).unwrap();
    assert_eq!(report.deferred, 1);
    assert!(report.gone.is_empty());
    assert_eq!(queue.entries()[0].state, State::Pending);
}
