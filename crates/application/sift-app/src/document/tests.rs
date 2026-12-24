use super::*;
use sift_block::heuristic::{Finding, Reason as Sign};

/// No reader-facing reason may leak a layer verdict, a limits identifier, or `Debug`
/// output — the failure model's "names its cause in the user's terms".
fn in_the_readers_terms(text: &str) {
    for leak in ["authority", "backstop", "L-1", "{", "(", "Finding", "Block"] {
        assert!(!text.contains(leak), "{leak:?} leaked into {text:?}");
    }
}

/// C1's defect: the tier said "fetch" and nothing asked whether the account was paused.
/// `is_paused` reads the container, which a test cannot open without the platform's
/// credential store, so the pause is handed to the hold directly — the mapping from token
/// to account, the refusal, and the pruning are what this proves.
#[test]
fn a_paused_accounts_document_fetches_nothing_and_says_why() {
    use sift_broker::broker::Request;
    let mut app = App::new();
    app.set_window_present(true);
    app.build_filter_engine();
    app.add_replayed_account("mail").expect("added");
    app.sync("mail", 5).expect("sync");
    let listed = crate::list_messages(app.account("mail").expect("open")).expect("list");
    let id = listed
        .iter()
        .map(|(m, _)| *m)
        .find(|m| {
            app.open_document(*m, false, false)
                .is_ok_and(|d| d.fetching_positions > 0)
        })
        .expect("the corpus has a message with remote content");
    app.allow_remote_content_once(id);
    let document = app.open_document(id, false, false).expect("opened");
    let infrastructure = sift_block::origin::Infrastructure::default();
    let request = |i: usize| Request {
        url: format!(
            "{}://{}/{i}",
            sift_foundation::identifiers::INTERNAL_SCHEME,
            document.token
        ),
        transferred_length: None,
    };
    let allowed = (0..document.fetching_positions)
        .find(|&i| {
            app.resources
                .grant(&request(i), &app.filter, &infrastructure)
                .is_ok()
        })
        .expect("consent was given and something is allowed");
    assert_eq!(
        app.document_owners.len(),
        app.resources.live_documents(),
        "one owner per live document, and no more"
    );

    app.hold_paused_documents(|owner| owner == "mail");
    assert_eq!(
        app.resources
            .grant(&request(allowed), &app.filter, &infrastructure)
            .unwrap_err(),
        Answer::Blocked(Reason::Paused)
    );
    assert!(
        app.resources
            .withheld(&document.token, &app.filter, &infrastructure)
            .expect("live")
            .iter()
            .all(Option::is_some),
        "the reader's count must say every position is withheld while paused"
    );

    app.hold_paused_documents(|_| false);
    assert!(
        app.resources
            .grant(&request(allowed), &app.filter, &infrastructure)
            .is_ok()
    );

    assert!(app.close_document(&document.token));
    assert!(!app.document_owners.contains_key(&document.token));
    app.resources.shed();
    app.resources_under_tier();
    assert!(app.document_owners.is_empty(), "a shed's tokens were kept");
}

/// A synced message from the recorded corpus.
fn a_synced_message(app: &mut App) -> LocalId {
    app.add_replayed_account("mail").expect("added");
    app.sync("mail", 5).expect("sync");
    let listed = crate::list_messages(app.account("mail").expect("open")).expect("list");
    listed.first().expect("the corpus has a message").0
}

/// FR-9 and D-126: the raw view is the provider's own source, verbatim — headers, markup
/// and script included, because it is inert text and a source with parts taken out would
/// not be the source — and asking again fetches again rather than reading a kept copy.
#[test]
fn the_raw_source_is_the_messages_whole_source_verbatim() {
    let mut app = App::new();
    let id = a_synced_message(&mut app);
    let source = app.raw_source(id).expect("fetched");
    assert!(source.contains("Message-ID: <"), "{source}");
    assert!(source.contains("From: Fixture Sender"), "{source}");
    assert!(source.contains("Content-Type: text/html"), "{source}");
    assert!(source.contains("<p>"), "the markup is the source: {source}");
    assert_eq!(app.raw_source(id).expect("fetched again"), source);
    // Nothing of it was kept for the body: opening the message still renders the part.
    assert!(app.open_document(id, false, false).is_ok());
}

/// L-36, before the request: a size the provider stated past the bound is refused in the
/// reader's terms, and the message stays readable otherwise.
#[test]
fn a_raw_source_the_store_says_is_past_l36_is_refused_without_a_fetch() {
    let mut app = App::new();
    let id = a_synced_message(&mut app);
    let past = i64::try_from(sift_foundation::limits::L36_RAW_SOURCE_BYTES).unwrap() + 1;
    app.account("mail")
        .expect("open")
        .store
        .store
        .execute(
            "UPDATE message SET size_bytes = ?1 WHERE id = ?2",
            rusqlite::params![past, id.to_bytes().to_vec()],
        )
        .expect("stored");
    let refused = app.raw_source(id).expect_err("past the bound");
    assert!(refused.contains("8 MB"), "{refused}");
    in_the_readers_terms(&refused);
    assert!(app.open_document(id, false, false).is_ok());
}

#[test]
fn a_message_no_account_holds_has_no_raw_source() {
    let mut app = App::new();
    let _ = a_synced_message(&mut app);
    assert!(app.raw_source(LocalId::from_u128(7)).is_err());
}

mod fetches;
mod proxied;
mod refusals;
mod sealed;
mod verdicts;
