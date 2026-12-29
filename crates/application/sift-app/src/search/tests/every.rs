//! FR-17's bulk form over search results (#294): every hit of a query, past any page.

use super::*;
use sift_mutations::intent::Intent;

/// Thirty-seven messages over two accounts, every one from `someone`.
fn two_accounts() -> App {
    let mut app = one_account();
    app.add_account("home", "rich").unwrap();
    for n in 0..37u64 {
        let account = if n % 3 == 0 { "home" } else { "work" };
        put(
            &mut app,
            account,
            &Mail {
                // Some share a received time, so the order's last tiebreak decides a page edge.
                received: n / 2,
                subject: if n % 2 == 0 { "Newsletter" } else { "" },
                ..Mail::default()
            },
        );
    }
    app
}

/// Every hit, asking each account for `pass` matches at a time.
fn every_hit_by(app: &App, query: &str, shown: &[LocalId], pass: u32) -> Vec<LocalId> {
    let shown = Shown {
        local: shown.to_vec(),
        server: Vec::new(),
    };
    app.begin_every_hit_by(query, None, None, shown, app.arrived(), pass)
        .unwrap()
        .finish(app)
        .unwrap()
}

#[test]
fn every_hit_reaches_past_the_page_and_across_accounts() {
    let mut app = two_accounts();
    for query in ["from:someone", "newsletter"] {
        let whole = found(&mut app, query, 1_000);
        assert!(whole.len() > 4, "{query}: {whole:?}");
        for page in [1, 4, 7] {
            assert_eq!(
                every_hit_by(&app, query, &[], page),
                whole,
                "{query} by {page}"
            );
        }
        assert_eq!(
            app.every_hit(query, None, None, &Shown::default()).unwrap(),
            whole
        );
        // One account's scope is that account's hits and no other's.
        let work = app
            .every_hit(query, Some("work"), None, &Shown::default())
            .unwrap();
        assert!(!work.is_empty() && work.len() < whole.len(), "{query}");
        assert!(
            work.iter()
                .all(|id| app.owner_of_stored(*id).as_deref() == Some("work"))
        );
    }
}

#[test]
fn a_hit_the_overlay_hides_is_not_selected_again() {
    let mut app = two_accounts();
    let whole = found(&mut app, "from:someone", 1_000);
    let gone = whole[3];
    let owner = app.owner_of_stored(gone).unwrap();
    let group = app.next_intent_id();
    app.enqueue_intent(&owner, gone, &Intent::Archive, group, 1)
        .unwrap();

    // Neither the walk nor a shown row the user drew before archiving it brings it back.
    let every = every_hit_by(&app, "from:someone", &[gone], 4);
    assert_eq!(every.len(), whole.len() - 1);
    assert!(!every.contains(&gone));
}

#[test]
fn selecting_every_hit_marks_the_selection_as_made_over_search_results() {
    let mut app = two_accounts();
    app.selection = vec![LocalId::from_u128(7)];
    let count = app
        .select_every_hit("from:someone", None, None, &Shown::default())
        .unwrap();
    assert_eq!(count, 37);
    assert_eq!(app.selection.len(), 37);
    assert!(
        app.selection_from_search,
        "FR-17's exclusion would not hold"
    );

    // A search that cannot run leaves the selection the user had.
    let before = app.selection.clone();
    assert!(
        app.select_every_hit("x", Some("nobody"), None, &Shown::default())
            .is_err()
    );
    assert_eq!(app.selection, before);
}

#[test]
fn a_server_hit_is_selected_with_the_local_ones_and_archives_like_them() {
    // The replayed account's archived `m5` holds a word only in its unopened body: only the
    // server half finds it, and it was ingested as an envelope.
    let mut app = App::new();
    app.add_replayed_account("mail").unwrap();
    app.sync("mail", 10).unwrap();
    let report = app.search_with_server("quokka", None, 20).unwrap();
    let of = |source| -> Vec<LocalId> {
        let hits = report.hits.iter().filter(|h| h.source == source);
        hits.map(|h| h.row.id).collect()
    };
    let shown = Shown {
        local: of(Source::Local),
        server: of(Source::Server),
    };
    let drawn: Vec<LocalId> = report.hits.iter().map(|h| h.row.id).collect();
    assert!(
        report.hits.iter().any(|h| h.source == Source::Server),
        "no server hit to act on: {:?}",
        report.hits
    );
    assert!(
        app.every_hit("quokka", None, None, &Shown::default())
            .unwrap()
            .is_empty()
    );

    let count = app.select_every_hit("quokka", None, None, &shown).unwrap();
    assert_eq!(count, drawn.len());
    assert_eq!(app.selection, drawn);
    // A scope the search refuses is refused here too, rather than answered with the shown rows.
    assert!(
        app.every_hit("quokka", None, Some(i64::MAX), &shown)
            .is_err()
    );

    // Archived under one group, and sent: an envelope-only row carries what the request needs.
    let group = app.next_intent_id();
    for message in app.selection.clone() {
        app.enqueue_intent("mail", message, &Intent::Archive, group, 1)
            .unwrap();
    }
    assert!(
        app.every_hit("quokka", None, None, &shown)
            .unwrap()
            .is_empty()
    );
    app.set_writes_enabled("mail", true).unwrap();
    let flushed = app.flush("mail").unwrap();
    assert_eq!(flushed.error, None, "{flushed:?}");
    assert_eq!(flushed.report.issued, drawn.len(), "{flushed:?}");
    assert_eq!(flushed.report.applied, drawn.len(), "{flushed:?}");
}

/// Change one message where it is stored, as a sync would.
fn change(app: &mut App, id: LocalId, sql: &str) {
    let owner = app.owner_of_stored(id).unwrap();
    let store = &app.account(&owner).unwrap().store.store;
    store.execute(sql, [id.to_bytes().to_vec()]).unwrap();
}

#[test]
fn a_shown_local_hit_that_no_longer_answers_the_operators_is_not_selected() {
    // #484. Drawn, then changed by a sync the drawn results do not follow, in either account.
    for (query, sql) in [
        (
            "in:inbox",
            "DELETE FROM message_location WHERE message_id = ?1",
        ),
        (
            "newsletter in:inbox",
            "DELETE FROM message_location WHERE message_id = ?1",
        ),
        (
            "before:1970-01-02",
            "UPDATE message SET received_at_millis = 86400000 WHERE id = ?1",
        ),
    ] {
        let mut app = two_accounts();
        let drawn = found(&mut app, query, 1_000);
        let owned = |app: &App, by: &str| {
            let mut ids = drawn.iter().copied();
            ids.find(|id| app.owner_of_stored(*id).as_deref() == Some(by))
                .unwrap()
        };
        let left = [owned(&app, "work"), owned(&app, "home")];
        for id in left {
            change(&mut app, id, sql);
        }
        let still: Vec<LocalId> = drawn
            .iter()
            .copied()
            .filter(|id| !left.contains(id))
            .collect();
        assert_eq!(every_hit_by(&app, query, &drawn, 4), still, "{query}");

        // The same rows, had only the server found them: it may know what this store does not.
        let shown = Shown {
            local: still.clone(),
            server: left.to_vec(),
        };
        let every = app.every_hit(query, None, None, &shown).unwrap();
        assert_eq!(every, [&still[..], &left[..]].concat(), "{query}");
    }
}

#[test]
fn a_shown_local_hit_is_not_asked_its_text_again() {
    // Evicting a body takes its words from the index, and the message is still what was searched
    // for. Nor is one dropped for arriving after every hit was first asked for (#294).
    let mut app = two_accounts();
    let arrived = app.arrived();
    let drawn = put(
        &mut app,
        "work",
        &Mail {
            subject: "Newsletter",
            ..Mail::default()
        },
    );
    change(
        &mut app,
        drawn,
        "UPDATE message SET subject = '' WHERE id = ?1",
    );
    let shown = Shown {
        local: vec![drawn, drawn],
        server: vec![drawn],
    };
    let every = app
        .begin_every_hit("newsletter in:inbox", None, None, shown, arrived)
        .unwrap()
        .finish(&app)
        .unwrap();
    assert_eq!(every.iter().filter(|id| **id == drawn).count(), 1);
}
