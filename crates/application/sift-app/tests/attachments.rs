//! FR-20's `has:attachment`, answered locally (#288): recorded at ingest on an account whose
//! envelope says it, and at open on every account, with the caveat only where presence is
//! unknown.

use sift_app::App;
use sift_foundation::identity::LocalId;

const NAME: &str = "mail";

/// An account over `corpus`, synced past the delta's arrival. `None` is the first kind
/// registered, whose envelope does not carry presence; the other declares it does.
fn synced(corpus: Option<&str>) -> App {
    let mut app = App::new();
    match corpus {
        Some(corpus) => {
            let adapter = sift_app::authorize::replayed_from(corpus).expect("a corpus");
            app.add_account_of_kind(NAME, adapter, sift_app::REPLAYED_KIND)
                .expect("added");
        }
        None => {
            app.add_replayed_account(NAME).expect("added");
        }
    }
    for _ in 0..3 {
        app.sync(NAME, 10).expect("sync");
    }
    app
}

/// A subject as listed, without the isolation NFR-54 wraps it in.
fn plain(subject: &str) -> String {
    subject.trim_matches(['\u{2068}', '\u{2069}']).to_owned()
}

fn subject_of(app: &mut App, id: LocalId) -> String {
    sift_app::list_messages(app.account(NAME).expect("open"))
        .expect("list")
        .into_iter()
        .find(|(held, _)| *held == id)
        .map(|(_, subject)| plain(&subject))
        .expect("held")
}

fn id_of(app: &mut App, subject: &str) -> LocalId {
    sift_app::list_messages(app.account(NAME).expect("open"))
        .expect("list")
        .into_iter()
        .find(|(_, held)| plain(held) == subject)
        .unwrap_or_else(|| panic!("no `{subject}`"))
        .0
}

fn mentions_attachments(caveats: &[String]) -> bool {
    caveats.iter().any(|c| c.contains("`has:attachment`"))
}

#[test]
fn presence_from_the_envelope_answers_offline_with_no_caveat() {
    let mut app = synced(Some("jmap"));
    app.set_network_tier(sift_net::tier::Tier::OfflineNoPath);

    let report = app.search("has:attachment", None, 20).expect("searched");
    let mut found: Vec<String> = report
        .hits
        .iter()
        .map(|h| subject_of(&mut app, h.row.id))
        .collect();
    found.sort();
    // The receipt carries a PDF; the reply, the newsletter and the arrival carry nothing.
    assert_eq!(found, ["A receipt"]);
    assert!(
        report.hits.iter().all(|h| h.row.has_attachments),
        "the list row's indicator is off"
    );
    assert!(
        !mentions_attachments(&report.caveats),
        "{:?}",
        report.caveats
    );
}

#[test]
fn a_skipped_server_withdraws_no_presence_the_account_recorded_at_ingest() {
    // The server half is held back offline, but this account answered `has:attachment` from
    // its own store, so the report may not say presence went unjudged.
    let mut app = synced(Some("jmap"));
    app.set_network_tier(sift_net::tier::Tier::OfflineNoPath);
    let report = app
        .search_with_server("has:attachment", None, 20)
        .expect("searched");
    assert_eq!(report.hits.len(), 1);
    assert!(
        report
            .caveats
            .iter()
            .any(|c| c.contains("no network connection")),
        "{:?}",
        report.caveats
    );
    assert!(
        !mentions_attachments(&report.caveats),
        "{:?}",
        report.caveats
    );
}

#[test]
fn a_failed_server_withdraws_no_presence_the_account_recorded_at_ingest() {
    // The corpus answers no search, so the server half fails — and costs the body caveat, but
    // not attachment coverage the account's own ingest already gave.
    let mut app = synced(Some("jmap"));
    let report = app
        .search_with_server("has:attachment", None, 20)
        .expect("searched");
    assert_eq!(report.failed_accounts, 1);
    assert_eq!(report.hits.len(), 1);
    assert!(
        report
            .hits
            .iter()
            .all(|h| h.source == sift_app::search::Source::Local)
    );
    assert!(
        !mentions_attachments(&report.caveats),
        "{:?}",
        report.caveats
    );
}

#[test]
fn mail_held_before_ingest_recorded_presence_keeps_the_caveat_until_it_is_asked_again() {
    // The account as a build before #288 left it: synced, every message at the column's
    // default, and the declaration it stored saying presence comes only with the body.
    let mut app = synced(Some("jmap"));
    {
        let account = app.account(NAME).expect("open");
        account
            .store
            .store
            .execute("UPDATE message SET has_attachments = 0", [])
            .expect("the old build's rows");
        account.capabilities.attachment_presence =
            sift_provider::capability::AttachmentPresence::WithBody;
    }
    let before = app.search("has:attachment", None, 20).expect("searched");
    assert!(before.hits.is_empty());
    assert!(
        mentions_attachments(&before.caveats),
        "{:?}",
        before.caveats
    );

    // This sync's adapter declares presence with the envelope, and the account adopts that as
    // it ends. Nothing it held was asked again, so the debt is what the search answers from.
    app.sync(NAME, 10).expect("sync");
    assert!(
        app.account(NAME)
            .expect("open")
            .capabilities
            .records_attachments_at_ingest()
    );
    let adopted = app.search("has:attachment", None, 20).expect("searched");
    assert!(adopted.hits.is_empty());
    assert!(
        mentions_attachments(&adopted.caveats),
        "an account that owes presence claimed to cover its mail: {:?}",
        adopted.caveats
    );

    // The next sync pays it, and the receipt is found with no caveat.
    app.sync(NAME, 10).expect("sync");
    let paid = app.search("has:attachment", None, 20).expect("searched");
    let found: Vec<String> = paid
        .hits
        .iter()
        .map(|h| subject_of(&mut app, h.row.id))
        .collect();
    assert_eq!(found, ["A receipt"]);
    assert!(!mentions_attachments(&paid.caveats), "{:?}", paid.caveats);
}

#[test]
fn opening_a_body_records_presence_where_the_envelope_cannot() {
    let mut app = synced(None);

    let before = app.search("has:attachment", None, 20).expect("searched");
    assert!(before.hits.is_empty());
    // Nothing opened, and this account's envelope does not say: presence is unknown.
    assert!(
        mentions_attachments(&before.caveats),
        "{:?}",
        before.caveats
    );

    // The newsletter's structure carries a statement; opening it is what records that.
    let opened = id_of(&mut app, "A newsletter");
    app.open_document(opened, false, false).expect("opened");

    let after = app.search("has:attachment", None, 20).expect("searched");
    let found: Vec<LocalId> = after.hits.iter().map(|h| h.row.id).collect();
    assert_eq!(
        found,
        [opened],
        "only the opened message is known to carry one"
    );
    assert!(after.hits[0].row.has_attachments);
    // The rest are still unknown, and the search still says so.
    assert!(mentions_attachments(&after.caveats), "{:?}", after.caveats);
}
