//! D-51 (#329): an intent the provider applied keeps overlaying its message from its flush until
//! a sync has walked the delta after it, on a replayed Gmail and a replayed JMAP account.
//!
//! Before, the settle retired the overlay and nothing wrote the base, so between the flush and
//! the next delta every read showed the server's old state: the message the user read was
//! unread again, and the archived row was back in the list. Each test reads the row after the
//! flush and **before any further sync**, which is the gap that showed it.

use core::time::Duration;
use sift_app::App;
use sift_app::attention::Signal;
use sift_foundation::identity::LocalId;
use sift_foundation::limits::{L21_READ_DWELL, L31_WHEEL_SLACK};
use sift_mutations::intent::Intent;
use sift_provider::adapter::{
    AuthenticationReport, Cursor, Delta, Envelope, Failure, MutationOutcome, PartDescriptor,
    Reason, RemoteFolder, RemoteFolderId, RemoteMessageId, SearchTerm, WireMutation,
};
use sift_provider::capability::Capabilities;
use sift_provider::erased::{ErasedAdapter, ProviderError};
use sift_scheduler::clock::{Clock, Monotonic};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

/// A clock the test advances itself: monotonic nanoseconds and wall milliseconds.
#[derive(Debug, Default)]
struct Hand(Mutex<(u64, u64)>);

#[derive(Debug)]
struct Shared(Arc<Hand>);

impl Clock for Shared {
    fn monotonic(&self) -> Monotonic {
        Monotonic(self.0.0.lock().expect("clock").0)
    }

    fn wall_millis(&self) -> u64 {
        self.0.0.lock().expect("clock").1
    }
}

impl Hand {
    fn advance(&self, by: Duration) {
        let mut state = self.0.lock().expect("clock");
        state.0 += u64::try_from(by.as_nanos()).expect("fits");
        state.1 += u64::try_from(by.as_millis()).expect("fits");
    }

    fn wall(&self) -> u64 {
        self.0.lock().expect("clock").1
    }
}

/// The two alpha providers' corpora. `None` is the first kind registered, which is Gmail's.
const CORPORA: [Option<&str>; 2] = [None, Some("jmap")];

/// The message both corpora answer writes for: the delta's one arrival.
const ARRIVAL: &str = "Something new";

const NAME: &str = "mail";

/// An account over `corpus`, synced until the arrival is held, writes allowed, on a clock the
/// test drives. Returns the arrival, and the switch that takes the provider down.
fn account(corpus: Option<&str>, prefix: &str) -> (App, Arc<Hand>, LocalId, Arc<AtomicBool>) {
    let hand = Arc::new(Hand::default());
    hand.advance(Duration::from_secs(1_000_000_000));
    let mut app = App::with_clock(Box::new(Shared(Arc::clone(&hand))));
    app.open_scratch(prefix).expect("scratch");
    let inner = match corpus {
        Some(corpus) => sift_app::authorize::replayed_from(corpus).expect("a corpus"),
        None => sift_app::authorize::replayed(),
    };
    let down = Arc::new(AtomicBool::new(false));
    let adapter = Switched {
        inner,
        down: Arc::clone(&down),
    };
    app.add_account_of_kind(NAME, Box::new(adapter), sift_app::REPLAYED_KIND)
        .expect("added");
    // The walk, then the delta that brings the arrival; a third is quiet.
    for _ in 0..3 {
        app.sync(NAME, 10).expect("sync");
    }
    app.set_writes_enabled(NAME, true).expect("authorized");
    let message = listed(&mut app)
        .into_iter()
        .find(|(_, subject)| subject.contains(ARRIVAL))
        .unwrap_or_else(|| panic!("{corpus:?}: the arrival was never synced"))
        .0;
    (app, hand, message, down)
}

fn listed(app: &mut App) -> Vec<(LocalId, String)> {
    sift_app::list_messages(app.account(NAME).expect("open")).expect("list")
}

/// The list as a shell draws it, through the overlay.
fn in_list(app: &mut App, message: LocalId) -> bool {
    sift_app::rows::message_rows(app.account(NAME).expect("open"), 500)
        .expect("rows")
        .iter()
        .any(|row| row.id == message)
}

fn confirming(app: &mut App) -> usize {
    app.account(NAME).expect("open").queue.confirming().len()
}

#[test]
fn a_dwell_read_message_stays_read_between_its_flush_and_the_next_delta() {
    for corpus in CORPORA {
        let (mut app, hand, message, _) = account(corpus, "sift-applied-read");
        let unread = |app: &App| app.message_row(message).expect("row").expect("held").unread;
        assert!(unread(&app), "{corpus:?}: the arrival is not unread");

        app.reader_attention(message, Signal::Rendered);
        hand.advance(L21_READ_DWELL + L31_WHEEL_SLACK);
        let _ = app.begin_fire();
        let flushed = app.flush(NAME).expect("flushed");
        assert_eq!(
            (flushed.report.issued, flushed.report.applied),
            (1, 1),
            "{corpus:?}: the mark-read did not settle: {flushed:?}"
        );
        assert_eq!(flushed.queued, 0, "{corpus:?}: an applied intent is queued");

        // The read before any further sync: the base still says unread, and the row must not.
        assert!(
            !unread(&app),
            "{corpus:?}: the message read as unread again before its delta"
        );
        let row = app.message_row(message).expect("row").expect("held");
        assert!(row.pending.is_empty(), "{corpus:?}: {:?}", row.pending);
        assert_eq!(confirming(&mut app), 1, "{corpus:?}");

        // A sync walked after the apply retires the overlay; the row is the base from here.
        app.sync(NAME, 10).expect("sync");
        assert_eq!(confirming(&mut app), 0, "{corpus:?}: the delta left it");
    }
}

#[test]
fn an_archived_message_stays_out_of_the_list_between_its_flush_and_the_next_delta() {
    for corpus in CORPORA {
        let (mut app, hand, message, _) = account(corpus, "sift-applied-archive");
        assert!(in_list(&mut app, message), "{corpus:?}");

        let group = app.next_intent_id();
        app.enqueue_intent(NAME, message, &Intent::Archive, group, hand.wall())
            .expect("queued");
        assert!(
            !in_list(&mut app, message),
            "{corpus:?}: the archive did not hide it"
        );
        let flushed = app.flush(NAME).expect("flushed");
        assert_eq!(
            (flushed.report.issued, flushed.report.applied),
            (1, 1),
            "{corpus:?}: the archive did not settle: {flushed:?}"
        );

        assert!(
            !in_list(&mut app, message),
            "{corpus:?}: the archived row came back before its delta"
        );
        assert!(
            app.message_row(message).expect("row").is_none(),
            "{corpus:?}: the row read back before its delta"
        );

        app.sync(NAME, 10).expect("sync");
        assert_eq!(confirming(&mut app), 0, "{corpus:?}: the delta left it");
    }
}

/// A sync that fails may not have read the delta that reports the apply, so it keeps the
/// overlay; only the next sync that walks its delta retires it.
#[test]
fn a_failed_sync_keeps_an_applied_intent_overlaying_its_row() {
    for corpus in CORPORA {
        let (mut app, hand, message, down) = account(corpus, "sift-applied-failed");
        let unread = |app: &App| app.message_row(message).expect("row").expect("held").unread;

        app.reader_attention(message, Signal::Rendered);
        hand.advance(L21_READ_DWELL + L31_WHEEL_SLACK);
        let _ = app.begin_fire();
        let flushed = app.flush(NAME).expect("flushed");
        assert_eq!(flushed.report.applied, 1, "{corpus:?}: {flushed:?}");
        assert_eq!(confirming(&mut app), 1, "{corpus:?}");

        down.store(true, Ordering::Relaxed);
        app.sync(NAME, 10).expect_err("the provider is down");
        assert_eq!(
            confirming(&mut app),
            1,
            "{corpus:?}: a failed sync retired the overlay"
        );
        assert!(
            !unread(&app),
            "{corpus:?}: the message read as unread again after a failed sync"
        );

        down.store(false, Ordering::Relaxed);
        app.sync(NAME, 10).expect("sync");
        assert_eq!(confirming(&mut app), 0, "{corpus:?}: the delta left it");
    }
}

/// A replayed adapter whose every exchange fails while `down` is set.
struct Switched {
    inner: sift_app::authorize::Live,
    down: Arc<AtomicBool>,
}

impl Switched {
    fn up(&self) -> Result<(), ProviderError> {
        if self.down.load(Ordering::Relaxed) {
            Err(ProviderError {
                failure: Failure::Transient,
                reason: Reason::Unstated,
                detail: "down".to_owned(),
            })
        } else {
            Ok(())
        }
    }
}

impl ErasedAdapter for Switched {
    fn capabilities(&self) -> &Capabilities {
        self.inner.capabilities()
    }
    fn enumerate_folders(&self) -> Result<Vec<RemoteFolder>, ProviderError> {
        self.up()?;
        self.inner.enumerate_folders()
    }
    fn delta(
        &self,
        folder: &RemoteFolderId,
        cursor: Option<&Cursor>,
    ) -> Result<Delta, ProviderError> {
        self.up()?;
        self.inner.delta(folder, cursor)
    }
    fn fetch_envelopes(&self, ids: &[RemoteMessageId]) -> Result<Vec<Envelope>, ProviderError> {
        self.up()?;
        self.inner.fetch_envelopes(ids)
    }
    fn structure(&self, id: &RemoteMessageId) -> Result<Vec<PartDescriptor>, ProviderError> {
        self.up()?;
        self.inner.structure(id)
    }
    fn fetch_part(&self, id: &RemoteMessageId, part: &str) -> Result<Vec<u8>, ProviderError> {
        self.up()?;
        self.inner.fetch_part(id, part)
    }
    fn fetch_source(&self, id: &RemoteMessageId) -> Result<Option<Vec<u8>>, ProviderError> {
        self.up()?;
        self.inner.fetch_source(id)
    }
    fn authentication(&self, id: &RemoteMessageId) -> Result<AuthenticationReport, ProviderError> {
        self.up()?;
        self.inner.authentication(id)
    }
    fn apply(&self, batch: &[WireMutation]) -> Result<Vec<MutationOutcome>, ProviderError> {
        self.up()?;
        self.inner.apply(batch)
    }
    fn watch(&self, folders: &[RemoteFolderId]) -> Result<(), ProviderError> {
        self.up()?;
        self.inner.watch(folders)
    }
    fn search(
        &self,
        terms: &[SearchTerm],
        limit: usize,
    ) -> Result<Vec<RemoteMessageId>, ProviderError> {
        self.up()?;
        self.inner.search(terms, limit)
    }
    fn present_credential(&self, secret: &str) {
        self.inner.present_credential(secret);
    }
    fn mailbox_address(&self) -> Result<Option<String>, ProviderError> {
        self.up()?;
        self.inner.mailbox_address()
    }
    fn wire_bytes(&self) -> (u64, u64) {
        self.inner.wire_bytes()
    }
}
