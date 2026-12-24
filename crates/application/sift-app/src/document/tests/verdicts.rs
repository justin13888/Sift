use super::*;

/// #198: the origin a document renders under is derived from FR-28's stored row, and
/// only an attested one offers FR-8's durable control — on the document and on the
/// action register's context bit alike.
#[test]
fn a_stored_authentication_result_attests_the_sender() {
    use sift_block::origin::{Confidence, Origin};
    let mut app = App::new();
    app.add_replayed_account("mail").expect("added");
    app.sync("mail", 5).expect("sync");
    let listed = crate::list_messages(app.account("mail").expect("open")).expect("list");
    let id = listed
        .iter()
        .map(|(m, _)| *m)
        .find(|m| app.open_document(*m, false, false).is_ok())
        .expect("the corpus has a message that opens");
    let record = |app: &mut App, signing: Option<&str>, policy: i64, aligned: i64| {
        app.account("mail")
            .expect("open")
            .store
            .store
            .execute(
                "INSERT OR REPLACE INTO authentication_result
                         (message_id, signing_domain, sender_policy_pass, alignment_pass)
                     VALUES (?1, ?2, ?3, ?4)",
                rusqlite::params![id.to_bytes().to_vec(), signing, policy, aligned],
            )
            .expect("recorded");
    };
    app.open_message = Some(id);

    // Nothing stored: null, and neither control is offered.
    assert_eq!(app.origin_of_stored(id), Origin::Null);
    assert!(
        !app.open_document(id, false, false)
            .unwrap()
            .may_always_allow
    );
    assert!(!app.open_sender_attested());

    // A sender-policy pass that did not align names no domain this row can hold.
    record(&mut app, None, 1, 0);
    assert_eq!(app.origin_of_stored(id), Origin::Null);
    assert!(!app.open_sender_attested());

    // An aligned pass attests the `From` domain, by policy.
    record(&mut app, None, 1, 1);
    assert!(matches!(
        app.origin_of_stored(id),
        Origin::Synthetic {
            confidence: Confidence::AttestedByPolicy,
            ..
        }
    ));
    assert!(app.open_sender_attested());

    // A passing signature attests its own domain, and the control is offered.
    record(&mut app, Some(" Signer.TEST. "), 0, 0);
    assert_eq!(
        app.origin_of_stored(id),
        Origin::Synthetic {
            domain: "signer.test".to_owned(),
            confidence: Confidence::Attested,
        }
    );
    let document = app.open_document(id, false, false).expect("opened");
    assert!(document.may_always_allow);
    assert!(app.open_sender_attested());
    // The broker keys the durable allowance on the same origin the document rendered under.
    let origin = app.resources.origin_of(&document.token).expect("live");
    assert!(app.resources.allow_origin("mail", &origin));

    // Closing the message closes the menu item with it.
    app.open_message = None;
    assert!(!app.open_sender_attested());
}

/// An adapter that offers FR-28's per-message read, around the recorded one, and counts
/// how often it was asked.
struct Offering {
    inner: crate::Live,
    /// What it declares: the wrapped adapter's, unless a test declares otherwise.
    capabilities: sift_provider::capability::Capabilities,
    report: Result<sift_provider::adapter::AuthenticationReport, ()>,
    asked: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    /// The read panics rather than answering.
    panics: bool,
}

impl sift_provider::adapter::Adapter for Offering {
    type Error = sift_provider::erased::ProviderError;

    fn capabilities(&self) -> &sift_provider::capability::Capabilities {
        &self.capabilities
    }
    fn enumerate_folders(&self) -> Result<Vec<sift_provider::adapter::RemoteFolder>, Self::Error> {
        self.inner.enumerate_folders()
    }
    fn delta(
        &self,
        folder: &sift_provider::adapter::RemoteFolderId,
        cursor: Option<&sift_provider::adapter::Cursor>,
    ) -> Result<sift_provider::adapter::Delta, Self::Error> {
        self.inner.delta(folder, cursor)
    }
    fn fetch_envelopes(
        &self,
        ids: &[sift_provider::adapter::RemoteMessageId],
    ) -> Result<Vec<sift_provider::adapter::Envelope>, Self::Error> {
        self.inner.fetch_envelopes(ids)
    }
    fn structure(
        &self,
        id: &sift_provider::adapter::RemoteMessageId,
    ) -> Result<Vec<PartDescriptor>, Self::Error> {
        self.inner.structure(id)
    }
    fn fetch_part(
        &self,
        id: &sift_provider::adapter::RemoteMessageId,
        part: &str,
    ) -> Result<Vec<u8>, Self::Error> {
        self.inner.fetch_part(id, part)
    }
    fn authentication(
        &self,
        _: &sift_provider::adapter::RemoteMessageId,
    ) -> Result<sift_provider::adapter::AuthenticationReport, Self::Error> {
        self.asked
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        assert!(!self.panics, "the read this test makes panic");
        self.report
            .clone()
            .map_err(|()| sift_provider::erased::ProviderError {
                failure: sift_provider::adapter::Failure::Transient,
                reason: sift_provider::adapter::Reason::Unreachable,
                detail: "unreachable".to_owned(),
            })
    }
    fn apply(
        &self,
        batch: &[sift_provider::adapter::WireMutation],
    ) -> Result<Vec<sift_provider::adapter::MutationOutcome>, Self::Error> {
        self.inner.apply(batch)
    }
    fn watch(&self, folders: &[sift_provider::adapter::RemoteFolderId]) -> Result<(), Self::Error> {
        self.inner.watch(folders)
    }
    fn search(
        &self,
        terms: &[sift_provider::adapter::SearchTerm],
        limit: usize,
    ) -> Result<Vec<sift_provider::adapter::RemoteMessageId>, Self::Error> {
        self.inner.search(terms, limit)
    }
    fn classify(&self, error: &Self::Error) -> sift_provider::adapter::Failure {
        error.failure
    }
}

/// A message that opens, its account's adapter replaced by one offering `report`, and no
/// FR-28 row stored for it — so what the open path stores is what the read said.
fn offering(
    report: Result<sift_provider::adapter::AuthenticationReport, ()>,
) -> (App, LocalId, std::sync::Arc<std::sync::atomic::AtomicUsize>) {
    let mut app = App::new();
    let id = a_synced_message(&mut app);
    let asked = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let account = app.account("mail").expect("open");
    let inner = account.adapter.take().expect("a synced account has one");
    // It offers the read, so it declares it.
    let mut capabilities = inner.capabilities().clone();
    capabilities.authentication_verdict =
        sift_provider::capability::AuthenticationVerdict::PerMessage;
    account.capabilities = capabilities.clone();
    account.adapter = Some(Box::new(Offering {
        capabilities,
        inner,
        report,
        asked: asked.clone(),
        panics: false,
    }));
    account
        .store
        .store
        .execute("DELETE FROM authentication_result", [])
        .expect("cleared");
    (app, id, asked)
}

fn asked(counter: &std::sync::atomic::AtomicUsize) -> usize {
    counter.load(std::sync::atomic::Ordering::Relaxed)
}

/// #225: on an adapter that offers the per-message read, the open path asks it once for a
/// message with no stored verdict, stores what it said, and renders under it.
#[test]
fn the_open_path_reads_the_verdict_once_where_the_adapter_offers_it() {
    use sift_block::origin::{Confidence, Origin};
    let (mut app, id, counter) =
        offering(Ok(sift_provider::adapter::AuthenticationReport::Reported(
            Some(sift_provider::authres::Verdict {
                signing_domain: Some("signer.test".into()),
                sender_policy_pass: Some(false),
                alignment_pass: Some(false),
            }),
        )));
    let document = app.open_document(id, false, false).expect("opened");
    assert_eq!(asked(&counter), 1);
    assert!(
        document.may_always_allow,
        "the read verdict was not rendered under"
    );
    assert_eq!(
        app.origin_of_stored(id),
        Origin::Synthetic {
            domain: "signer.test".to_owned(),
            confidence: Confidence::Attested,
        }
    );
    // Held now, so a second open asks nothing.
    app.open_document(id, false, false).expect("opened again");
    assert_eq!(asked(&counter), 1);
}

/// A read that found nothing is stored as a row attesting nothing — null, and not asked
/// again; one that failed stores nothing, so the open still succeeds and the next one asks.
#[test]
fn a_read_that_found_nothing_is_held_and_one_that_failed_is_asked_again() {
    let (mut app, id, counter) = offering(Ok(
        sift_provider::adapter::AuthenticationReport::Reported(None),
    ));
    app.open_document(id, false, false).expect("opened");
    app.open_document(id, false, false).expect("opened again");
    assert_eq!(asked(&counter), 1);
    assert_eq!(app.origin_of_stored(id), sift_block::origin::Origin::Null);

    let (mut app, id, counter) = offering(Err(()));
    let document = app
        .open_document(id, false, false)
        .expect("a failed read withholds nothing");
    assert!(!document.may_always_allow);
    app.open_document(id, false, false).expect("opened again");
    assert_eq!(asked(&counter), 2);
}

/// An adapter that does not offer the read keeps the trait's default, which answers
/// `Unasked`; the open path still asks it, and stores nothing for that answer — so the
/// message's origin stays null and nothing marks it as read.
///
/// Through the recorded adapter itself, unwrapped, because it does not override the read:
/// what is exercised is the default method, not a stand-in answering as it would.
#[test]
fn an_adapter_that_does_not_offer_the_read_stores_nothing_at_open() {
    let mut app = App::new();
    let id = a_synced_message(&mut app);
    let account = app.account("mail").expect("open");
    account
        .store
        .store
        .execute("DELETE FROM authentication_result", [])
        .expect("cleared");
    let remote: String = account
        .store
        .store
        .query_row(
            "SELECT remote_id FROM message WHERE id = ?1",
            rusqlite::params![id.to_bytes().to_vec()],
            |r| r.get(0),
        )
        .expect("synced");
    let adapter = account.adapter.as_ref().expect("a synced account has one");
    assert_eq!(
        adapter
            .authentication(&sift_provider::adapter::RemoteMessageId(remote))
            .expect("the default does not fail"),
        sift_provider::adapter::AuthenticationReport::Unasked
    );

    app.open_document(id, false, false).expect("opened");
    app.open_document(id, false, false).expect("opened again");
    let account = app.account("mail").expect("open");
    assert!(!sift_sync::ingest::holds_authentication(&account.store.store, id).unwrap());
    assert_eq!(app.origin_of_stored(id), sift_block::origin::Origin::Null);
}

/// The verdict [`offering`] answers with: a passing signature by `signer.test`.
fn signed() -> sift_provider::adapter::AuthenticationReport {
    sift_provider::adapter::AuthenticationReport::Reported(Some(sift_provider::authres::Verdict {
        signing_domain: Some("signer.test".into()),
        sender_policy_pass: Some(false),
        alignment_pass: Some(false),
    }))
}

fn signer() -> sift_block::origin::Origin {
    sift_block::origin::Origin::Synthetic {
        domain: "signer.test".to_owned(),
        confidence: sift_block::origin::Confidence::Attested,
    }
}

/// [`offering`]'s message with a body in NFR-14's cache carrying one remote image and no
/// verdict stored — the state a prefetch before #269, or an ingest that did not ask, left —
/// with the filter engine loaded so the image is withheld by the sender rule alone.
fn cached_unverified() -> (App, LocalId, std::sync::Arc<std::sync::atomic::AtomicUsize>) {
    let (mut app, id, counter) = offering(Ok(signed()));
    app.set_window_present(true);
    app.build_filter_engine();
    app.set_network_tier(sift_net::tier::Tier::Unrestricted);
    let html = br#"<p>Hello</p><img src="https://images.elsewhere.test/photo.png" width="600" height="400" alt="a photo">"#;
    let structure = vec![PartDescriptor {
        id: "1".to_owned(),
        media_type: "text/html".to_owned(),
        filename: None,
        size: html.len() as u64,
    }];
    let now = app.clock.wall_millis();
    let store = &app.account("mail").expect("open").store.store;
    crate::body_cache::put(
        store,
        id,
        &crate::body_cache::Body {
            structure,
            parts: vec![("1".to_owned(), html.to_vec())],
            invitation: None,
        },
        now,
    )
    .expect("cached");
    (app, id, counter)
}

fn document_request(ticket: u64, message: LocalId) -> crate::body::Request {
    crate::body::Request {
        ticket,
        message,
        kind: crate::body::Kind::Document {
            dark: false,
            increased_contrast: false,
        },
    }
}

fn verdict_reads(app: &App, message: LocalId) -> Vec<u64> {
    app.bodies
        .pending()
        .filter(|r| r.kind == crate::body::Kind::Verdict && r.message == message)
        .map(|r| r.ticket)
        .collect()
}

fn drawn(app: &mut App) -> Document {
    let mut answered = app.take_answered();
    assert_eq!(answered.len(), 1, "{answered:?}");
    match answered.remove(0).result {
        Ok(crate::body::Answer::Document(document)) => *document,
        other => panic!("not a document: {other:?}"),
    }
}

/// #269 — a cache hit with no verdict stored is drawn at once, under null, with nothing
/// asked of anyone; **exactly one** read is queued however often it is opened, and the
/// reader's request to hear the answer takes that read over rather than adding one.
#[test]
fn a_cached_open_without_a_verdict_queues_exactly_one_read() {
    use crate::body::{Kind, Request, UNASKED};
    let (mut app, id, counter) = cached_unverified();

    assert!(
        app.request_body(document_request(1, id)),
        "no read was queued"
    );
    let first = drawn(&mut app);
    assert!(first.verifying && !first.may_always_allow, "{first:?}");
    assert_eq!(first.blocked, 1);
    assert_eq!(asked(&counter), 0, "a cache hit asked the provider");
    assert_eq!(verdict_reads(&app, id), vec![UNASKED]);

    // Opened again — a toggle re-renders — and still one read.
    assert!(app.request_body(document_request(2, id)));
    assert!(drawn(&mut app).verifying);
    assert_eq!(verdict_reads(&app, id), vec![UNASKED]);

    // The reader asks to hear it: its ticket takes the read over.
    assert!(app.request_body(Request {
        ticket: 3,
        message: id,
        kind: Kind::Verdict,
    }));
    assert_eq!(verdict_reads(&app, id), vec![3]);

    assert_eq!(App::serve_bodies_held(&mut app, None), 1);
    assert_eq!(asked(&counter), 1, "the read was made other than once");
    assert!(!app.bodies_pending());
    assert_eq!(
        app.origin_of_stored(id),
        signer(),
        "the read was not stored"
    );
}

/// #269 — the reader is told what the verdict changes. With no allowance for the sender,
/// *always allow* becomes available and the body stays as it is; the document on screen is
/// judged by the verdict, so the bar's button acts on it. With one, the verdict permits the
/// withheld image, and the reader is told to open the body again — which is then verified.
#[test]
fn the_reader_is_told_what_the_verdict_changes() {
    use crate::body::{Answer, Kind, Reconsidered, Request};
    for allowed in [false, true] {
        let (mut app, id, counter) = cached_unverified();
        if allowed {
            assert!(app.resources.allow_origin("mail", &signer()));
        }
        assert!(app.request_body(document_request(1, id)));
        let first = drawn(&mut app);
        assert!(app.request_body(Request {
            ticket: 2,
            message: id,
            kind: Kind::Verdict,
        }));
        App::serve_bodies_held(&mut app, None);
        let answered = app.take_answered();
        assert_eq!(answered.len(), 1, "{answered:?}");
        assert_eq!(answered[0].ticket, 2);
        let Ok(Answer::Reconsidered(reconsidered)) = answered[0].result else {
            panic!("{:?}", answered[0].result);
        };
        assert_eq!(
            reconsidered,
            Reconsidered {
                may_always_allow: true,
                permits_more: allowed,
            }
        );
        assert_eq!(app.resources.origin_of(&first.token), Some(signer()));
        assert!(app.allow_sender_durably(id, &first.token).is_ok());

        // Opened again — the reload a reader makes where content became permitted — it is
        // drawn under the verdict, and nothing more is read.
        assert!(!app.request_body(document_request(3, id)));
        let again = drawn(&mut app);
        assert!(!again.verifying && again.may_always_allow);
        assert_eq!(again.blocked, 0, "allowed: {allowed}");
        assert_eq!(asked(&counter), 1);
    }
}

/// #269 — an account that does not declare the per-message read is never asked for one:
/// its cached open is final — not verifying, nothing queued, nothing lent — whether its
/// adapter is in hand or out with a job, and a reader's request is answered at once.
#[test]
fn an_adapter_without_the_per_message_read_queues_nothing() {
    use crate::body::{Answer, Kind, Reconsidered, Request};
    use sift_provider::capability::AuthenticationVerdict;
    for declared in [
        AuthenticationVerdict::WithEnvelope,
        AuthenticationVerdict::None,
    ] {
        let (mut app, id, counter) = cached_unverified();
        let account = app.account("mail").expect("open");
        let inner = account.adapter.take().expect("connected");
        let mut capabilities = inner.capabilities().clone();
        capabilities.authentication_verdict = declared;
        account.capabilities = capabilities.clone();
        account.adapter = Some(Box::new(Offering {
            inner,
            capabilities,
            report: Ok(signed()),
            asked: counter.clone(),
            panics: false,
        }));

        assert!(!app.request_body(document_request(1, id)), "{declared:?}");
        let opened = drawn(&mut app);
        assert!(!opened.verifying, "{declared:?}");
        assert!(verdict_reads(&app, id).is_empty());
        assert!(!app.request_body(Request {
            ticket: 2,
            message: id,
            kind: Kind::Verdict,
        }));
        assert!(matches!(
            app.take_answered()[0].result,
            Ok(Answer::Reconsidered(Reconsidered {
                may_always_allow: false,
                permits_more: false,
            }))
        ));

        // And with the adapter out with a job, as a sync leaves it.
        let account = app.account("mail").expect("open");
        account.lent = true;
        let adapter = account.adapter.take();
        assert!(!app.request_body(document_request(3, id)), "{declared:?}");
        assert!(!drawn(&mut app).verifying);
        assert!(!app.bodies_pending());
        let account = app.account("mail").expect("open");
        account.adapter = adapter;
        account.lent = false;

        assert_eq!(asked(&counter), 0, "{declared:?} was asked");
    }
}

/// #269 — where the verdict is stored, a cache hit queues no read and a reader's request is
/// answered at once from it; and a read nobody asked to hear is answered to nobody.
#[test]
fn no_read_is_queued_where_the_verdict_is_stored() {
    use crate::body::{Answer, Kind, Reconsidered, Request, UNASKED};
    let (mut app, id, counter) = cached_unverified();
    let store = &app.account("mail").expect("open").store.store;
    sift_sync::ingest::store_opened_authentication(store, id, &signed()).expect("stored");

    assert!(
        !app.request_body(document_request(1, id)),
        "a read was queued"
    );
    let opened = drawn(&mut app);
    assert!(!opened.verifying && opened.may_always_allow);
    assert!(!app.request_body(Request {
        ticket: 2,
        message: id,
        kind: Kind::Verdict,
    }));
    assert!(matches!(
        app.take_answered()[0].result,
        Ok(Answer::Reconsidered(Reconsidered {
            may_always_allow: true,
            permits_more: false,
        }))
    ));
    assert!(!app.bodies_pending());
    assert_eq!(asked(&counter), 0);

    // And unasked: the cached open's own read, served with no reader waiting, stores the
    // verdict and answers a ticket no reader holds.
    let (mut app, id, counter) = cached_unverified();
    assert!(app.request_body(document_request(1, id)));
    drop(drawn(&mut app));
    App::serve_bodies_held(&mut app, None);
    let answered = app.take_answered();
    assert_eq!(answered.len(), 1);
    assert_eq!(answered[0].ticket, UNASKED);
    assert_eq!(asked(&counter), 1);
    assert_eq!(app.origin_of_stored(id), signer());
}

mod engine_build;
