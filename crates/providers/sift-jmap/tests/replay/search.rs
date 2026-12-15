//! Search.

use super::*;

// ---------------------------------------------------------------------------
// 7. Search.
// ---------------------------------------------------------------------------

#[test]
fn a_location_resolves_by_role_and_the_search_is_one_query_for_identifiers() {
    let j = jmap(account(&[SEARCH_LOCATION]));
    let hits = j
        .search(
            &[
                SearchTerm::Location("archive".into()),
                SearchTerm::Unread(false),
            ],
            50,
        )
        .unwrap();
    assert_eq!(hits, ids_of(&["eaaaaac"]));
}

#[test]
fn a_word_search_asks_the_server_and_takes_no_more_than_it_asked_for() {
    // The recorded server's full-text index was not populated, so its answer is empty —
    // replayed as recorded. The hits below are constructed on the same request.
    let j = jmap(account(&[SEARCH]));
    assert!(
        j.search(&[SearchTerm::Word("numbat".into())], 50)
            .unwrap()
            .is_empty()
    );

    let filter = wire::search_filter(&[SearchTerm::Word("numbat".into())], &[]).unwrap();
    let mut r = account(&[]);
    let hits: Vec<String> = (0..60).map(|n| format!("m{n}")).collect();
    constructed(
        &mut r,
        &[wire::search_call(ACCOUNT, filter, 50)],
        json!({ "methodResponses": [["Email/query", { "accountId": ACCOUNT, "ids": hits }, "q"]] }),
    );
    let j = jmap(r);
    let got = j
        .search(&[SearchTerm::Word("numbat".into())], 1_000)
        .unwrap();
    assert_eq!(got.len(), 50, "the answer was believed past the bound");
}

#[test]
fn a_location_that_names_no_mailbox_matches_nothing_without_asking() {
    let j = jmap(account(&[]));
    assert!(
        j.search(&[SearchTerm::Location("nowhere".into())], 50)
            .unwrap()
            .is_empty()
    );
    assert!(
        asked(&j)
            .iter()
            .all(|(_, _, body)| !methods(body).contains(&"Email/query".to_owned()))
    );
}

#[test]
fn nothing_typed_becomes_part_of_the_query_structure() {
    let filter = wire::search_filter(&[SearchTerm::Sender(r#"a" OR "b"#.into())], &[]).unwrap();
    assert_eq!(filter["conditions"][0], json!({ "from": r#"a" OR "b"# }));
}
