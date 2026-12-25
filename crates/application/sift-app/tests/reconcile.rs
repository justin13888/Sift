//! #335: a batch the provider failed is resolved while the process runs, and nothing for its
//! message overtakes it.
//!
//! Before, a transient failure left the batch `Issued` and an unanswered one left it
//! `Reconciling`, and nothing at runtime moved either: the batch was never sent again, and a
//! later intent for the same message went out ahead of it. The journal never learnt a settle
//! either, so every write ever issued stayed `Issued` there.

use sift_app::App;
use sift_foundation::identity::LocalId;
use sift_mutations::intent::{Intent, State};
use sift_provider::adapter::{
    AuthenticationReport, Cursor, Delta, Envelope, Failure, MutationOutcome, PartDescriptor,
    Reason, RemoteFolder, RemoteFolderId, RemoteMessageId, SearchTerm, WireMutation,
};
use sift_provider::capability::Capabilities;
use sift_provider::erased::{ErasedAdapter, ProviderError};
use std::sync::{Arc, Mutex};

/// When a gesture made now is enqueued: a flush expires one enqueued L-17 ago (#374).
fn now() -> u64 {
    use sift_scheduler::clock::Clock;
    sift_scheduler::clock::SystemClock.wall_millis()
}

const NAME: &str = "mail";

/// What the provider answers the next write with, and every write it was sent.
#[derive(Default)]
struct Script {
    fail: Option<Failure>,
    sent: Vec<Vec<WireMutation>>,
}

/// The recorded corpus for everything but writes, which the test scripts.
struct Scripted {
    inner: sift_app::authorize::Live,
    script: Arc<Mutex<Script>>,
}

fn account(prefix: &str) -> (App, LocalId, Arc<Mutex<Script>>) {
    let mut app = App::new();
    app.open_scratch(prefix).expect("scratch");
    let script = Arc::new(Mutex::new(Script::default()));
    let adapter = Scripted {
        inner: sift_app::authorize::replayed(),
        script: Arc::clone(&script),
    };
    app.add_account_of_kind(NAME, Box::new(adapter), sift_app::REPLAYED_KIND)
        .expect("added");
    for _ in 0..3 {
        app.sync(NAME, 10).expect("sync");
    }
    app.set_writes_enabled(NAME, true).expect("authorized");
    let message = sift_app::list_messages(app.account(NAME).expect("open"))
        .expect("list")
        .first()
        .expect("the corpus holds mail")
        .0;
    (app, message, script)
}

fn enqueue(app: &mut App, message: LocalId, intent: &Intent) {
    app.enqueue_intent(NAME, message, intent, 1, now())
        .expect("enqueued");
}

fn states(app: &mut App) -> Vec<State> {
    let account = app.account(NAME).expect("open");
    account.queue.entries().iter().map(|q| q.state).collect()
}

/// The intent rows the journal holds, by state.
fn journalled(app: &mut App) -> Vec<String> {
    let account = app.account(NAME).expect("open");
    let mut statement = account
        .store
        .journal
        .prepare("SELECT state FROM intent ORDER BY message_id, per_message_seq")
        .expect("prepare");
    statement
        .query_map([], |r| r.get(0))
        .expect("query")
        .collect::<Result<_, _>>()
        .expect("rows")
}

#[test]
fn a_transient_failure_is_sent_again_by_the_next_flush() {
    let (mut app, message, script) = account("sift-reconcile-transient");
    enqueue(&mut app, message, &Intent::Flag);
    script.lock().expect("script").fail = Some(Failure::Transient);
    let flushed = app.flush(NAME).expect("flushed");
    assert!(flushed.error.is_some(), "{flushed:?}");
    assert_eq!(states(&mut app), vec![State::Pending]);
    assert_eq!(journalled(&mut app), vec!["Pending"]);

    script.lock().expect("script").fail = None;
    let flushed = app.flush(NAME).expect("flushed");
    assert_eq!(flushed.report.applied, 1, "{flushed:?}");
    assert_eq!(script.lock().expect("script").sent.len(), 2);
    // Settled, so the journal no longer holds it and no restart can send it again.
    assert!(
        journalled(&mut app).is_empty(),
        "the settle was not journalled"
    );
}

#[test]
fn an_unanswered_write_holds_its_message_until_a_sync_reconciles_it() {
    let (mut app, message, script) = account("sift-reconcile-unknown");
    enqueue(&mut app, message, &Intent::Flag);
    script.lock().expect("script").fail = Some(Failure::Unknown);
    app.flush(NAME).expect("flushed");
    assert_eq!(states(&mut app), vec![State::Reconciling]);
    assert_eq!(journalled(&mut app), vec!["Reconciling"]);

    // A later intent for the same message waits behind the one whose outcome is unknown.
    script.lock().expect("script").fail = None;
    enqueue(&mut app, message, &Intent::MarkRead);
    let flushed = app.flush(NAME).expect("flushed");
    assert_eq!(flushed.report.issued, 0, "the later intent overtook it");

    // A completed sync establishes server state, and the earlier intent goes out first.
    app.sync(NAME, 10).expect("sync");
    let flushed = app.flush(NAME).expect("flushed");
    assert_eq!(flushed.report.applied, 1, "{flushed:?}");
    let sent = script.lock().expect("script").sent.clone();
    assert_eq!(sent.len(), 2);
    assert_eq!(
        sent[0], sent[1],
        "the reconciled intent was not the one re-issued"
    );
    assert_eq!(states(&mut app), vec![State::Pending]);
    assert_eq!(journalled(&mut app), vec!["Pending"]);
}

#[test]
fn a_reconciled_intent_is_not_cancelled_by_a_later_opposite_one() {
    // The read may have applied before its answer was lost, so an unread enqueued after the
    // sync must still go out: coalescing the pair away would leave the message read.
    let (mut app, message, script) = account("sift-reconcile-opposite");
    enqueue(&mut app, message, &Intent::MarkRead);
    script.lock().expect("script").fail = Some(Failure::Unknown);
    app.flush(NAME).expect("flushed");
    script.lock().expect("script").fail = None;
    app.sync(NAME, 10).expect("sync");
    assert_eq!(states(&mut app), vec![State::Pending]);

    enqueue(&mut app, message, &Intent::MarkUnread);
    assert_eq!(states(&mut app), vec![State::Pending, State::Pending]);
    let first = app.flush(NAME).expect("flushed");
    let second = app.flush(NAME).expect("flushed");
    assert_eq!(first.report.applied + second.report.applied, 2);
    let sent = script.lock().expect("script").sent.clone();
    assert_eq!(
        sent.len(),
        3,
        "the read was not re-issued and the unread sent after it"
    );
    assert_eq!(sent[0], sent[1], "the reconciled read did not go out first");
    assert_ne!(sent[1], sent[2]);
}

#[test]
fn a_settle_the_journal_refuses_is_the_flushs_error() {
    let (mut app, message, script) = account("sift-reconcile-refused");
    enqueue(&mut app, message, &Intent::Flag);
    app.account(NAME)
        .expect("open")
        .store
        .journal
        .execute_batch(
            "CREATE TEMP TRIGGER refuse BEFORE DELETE ON intent
             BEGIN SELECT RAISE(ABORT, 'scripted refusal'); END;",
        )
        .expect("trigger");
    let flushed = app.flush(NAME).expect("flushed");
    assert_eq!(flushed.report.applied, 1, "{flushed:?}");
    let error = flushed.error.expect("the refusal was not reported");
    assert!(
        error.contains("the journal refused the settled batch") && error.contains("scripted"),
        "{error}"
    );
    assert_eq!(script.lock().expect("script").sent.len(), 1);
    // The queue in memory is right; the row left behind is answered at the next open.
    assert!(states(&mut app).is_empty());
    assert_eq!(journalled(&mut app), vec!["Issued"]);
}

impl ErasedAdapter for Scripted {
    fn capabilities(&self) -> &Capabilities {
        self.inner.capabilities()
    }
    fn enumerate_folders(&self) -> Result<Vec<RemoteFolder>, ProviderError> {
        self.inner.enumerate_folders()
    }
    fn delta(
        &self,
        folder: &RemoteFolderId,
        cursor: Option<&Cursor>,
    ) -> Result<Delta, ProviderError> {
        self.inner.delta(folder, cursor)
    }
    fn fetch_envelopes(&self, ids: &[RemoteMessageId]) -> Result<Vec<Envelope>, ProviderError> {
        self.inner.fetch_envelopes(ids)
    }
    fn structure(&self, id: &RemoteMessageId) -> Result<Vec<PartDescriptor>, ProviderError> {
        self.inner.structure(id)
    }
    fn fetch_part(&self, id: &RemoteMessageId, part: &str) -> Result<Vec<u8>, ProviderError> {
        self.inner.fetch_part(id, part)
    }
    fn fetch_source(&self, id: &RemoteMessageId) -> Result<Option<Vec<u8>>, ProviderError> {
        self.inner.fetch_source(id)
    }
    fn authentication(&self, id: &RemoteMessageId) -> Result<AuthenticationReport, ProviderError> {
        self.inner.authentication(id)
    }
    fn apply(&self, batch: &[WireMutation]) -> Result<Vec<MutationOutcome>, ProviderError> {
        let mut script = self.script.lock().expect("script");
        script.sent.push(batch.to_vec());
        match script.fail {
            Some(failure) => Err(ProviderError {
                failure,
                reason: Reason::Unstated,
                detail: "scripted".to_owned(),
            }),
            None => Ok(vec![MutationOutcome::Applied; batch.len()]),
        }
    }
    fn watch(&self, folders: &[RemoteFolderId]) -> Result<(), ProviderError> {
        self.inner.watch(folders)
    }
    fn search(
        &self,
        terms: &[SearchTerm],
        limit: usize,
    ) -> Result<Vec<RemoteMessageId>, ProviderError> {
        self.inner.search(terms, limit)
    }
    fn present_credential(&self, secret: &str) {
        self.inner.present_credential(secret);
    }
    fn mailbox_address(&self) -> Result<Option<String>, ProviderError> {
        self.inner.mailbox_address()
    }
    fn wire_bytes(&self) -> (u64, u64) {
        self.inner.wire_bytes()
    }
}
