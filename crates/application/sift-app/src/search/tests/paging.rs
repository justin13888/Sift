//! #293 — paging on from a first page the server half answered.
//!
//! The server half's answer is the first page again, merged, and its `next` is what the shell
//! pages from. Its server rows are injected here exactly as the server half's labelling step
//! hands them to the merge — `Source::Server` candidates for messages the store holds and the
//! local index does not match — so the cursor `assemble` takes from a mixed page is the one
//! under test, with no provider in the way.

use super::*;

/// The local matches of `from:someone`, newest first: received at 10, 12, … 28.
const LOCAL: u64 = 10;
/// What only a server found: newer than every local match, and one between two of them.
const SERVER: [u64; 3] = [100, 99, 21];

fn corpus() -> (App, Vec<LocalId>, Vec<LocalId>) {
    let mut app = one_account();
    let local = (0..10)
        .map(|n| {
            put(
                &mut app,
                "work",
                &Mail {
                    received: LOCAL + 2 * n,
                    ..Mail::default()
                },
            )
        })
        .collect();
    // A sender the query does not match: the local index cannot find these, only a server can.
    let server = SERVER
        .iter()
        .map(|&received| {
            put(
                &mut app,
                "work",
                &Mail {
                    sender: "elsewhere@example.test",
                    received,
                    ..Mail::default()
                },
            )
        })
        .collect();
    (app, local, server)
}

/// The first page as the server half assembles it: the local candidates, the server's own
/// rows beside them, and D-79's order across both.
fn answered(app: &App, query: &str, limit: u32, server: &[LocalId]) -> Report {
    let query = Query::parse(query);
    let work = app.scope(Some("work")).unwrap()[0].0;
    let mut gathered = gathered(app, &query, limit + 1);
    for (&id, &received) in server.iter().zip(SERVER.iter()) {
        gathered.owner.insert(id.as_u128(), work);
        gathered.candidates.push(Result_ {
            message: id.as_u128(),
            source: merge::Source::Server,
            features: Features {
                received_millis: received,
                ..Features::default()
            },
            local_score: None,
        });
    }
    let mut assembling = Assembling::new(&query, gathered, None, Some(limit as usize));
    loop {
        if let Some(ended) = assembling.step(app, &query, 3).unwrap() {
            return assembling.into_report(&query, &ended);
        }
    }
}

#[test]
fn a_page_the_server_answered_pages_on_to_every_local_match_once() {
    let (mut app, mut local, server) = corpus();
    local.reverse();
    let query = "from:someone";
    assert_eq!(found(&mut app, query, 1_000), local, "the local order");

    for limit in 1..=12 {
        let first = answered(&app, query, limit, &server);
        assert_eq!(first.hits.len(), limit as usize, "by {limit}");
        let mut shown: Vec<(LocalId, Source)> =
            first.hits.iter().map(|h| (h.row.id, h.source)).collect();
        let mut next = first.next;
        while let Some(cursor) = next {
            let page = app.search_after(query, None, None, cursor, limit).unwrap();
            assert!(
                !page.hits.is_empty(),
                "by {limit}: more was said, none found"
            );
            assert!(
                page.hits.iter().all(|h| h.source == Source::Local),
                "by {limit}: a continuation is local only"
            );
            // Which would otherwise be followed for ever.
            assert!(
                page.hits
                    .iter()
                    .all(|h| !shown.contains(&(h.row.id, h.source))),
                "by {limit}: a page repeated what an earlier one showed"
            );
            shown.extend(page.hits.iter().map(|h| (h.row.id, h.source)));
            next = page.next;
        }
        // Every local match, once, in the local order: no gap and no repeat across pages.
        let locals: Vec<LocalId> = shown
            .iter()
            .filter(|(_, s)| *s == Source::Local)
            .map(|(id, _)| *id)
            .collect();
        assert_eq!(locals, local, "by {limit}");
        // A server row is shown at most once, and only on the page it answered.
        let servers: Vec<LocalId> = shown
            .iter()
            .filter(|(_, s)| *s == Source::Server)
            .map(|(id, _)| *id)
            .collect();
        let on_first: Vec<LocalId> = first
            .hits
            .iter()
            .filter(|h| h.source == Source::Server)
            .map(|h| h.row.id)
            .collect();
        assert_eq!(servers, on_first, "by {limit}");
    }
}

#[test]
fn the_cursor_is_the_last_local_row_and_server_rows_past_the_limit_are_skipped() {
    let (app, mut local, server) = corpus();
    local.reverse();
    let query = "from:someone";
    let position = |id: LocalId, received: u64| Position {
        weight: 0,
        received_millis: received,
        message: id,
    };

    // Only the server's rows on the page: the local matches start from the top.
    let only_server = answered(&app, query, 2, &server);
    let ids: Vec<LocalId> = only_server.hits.iter().map(|h| h.row.id).collect();
    assert_eq!(ids, server[..2]);
    assert_eq!(only_server.next, Some(Cursor { after: None }));

    // Mixed: the cursor is the last local row, not a server row beside it. At 4 the page is
    // the two newest server rows and the two newest local matches (28, 26); at 7 the third
    // server row (21), between local 22 and 20, is the page's last row.
    let mixed = answered(&app, query, 4, &server);
    assert_eq!(
        mixed.next,
        Some(Cursor {
            after: Some(position(local[1], 26))
        })
    );
    let ends_on_server = answered(&app, query, 7, &server);
    assert_eq!(
        ends_on_server.hits.last().map(|h| (h.row.id, h.source)),
        Some((server[2], Source::Server))
    );
    assert_eq!(
        ends_on_server.next,
        Some(Cursor {
            after: Some(position(local[3], 22))
        })
    );

    // A server row past the limit is not shown, and does not stop the walk from finding the
    // local row that says more exist: at 6 the page ends on local 22, and the next row in the
    // order is the server's 21, skipped, before local 20.
    let skipped = answered(&app, query, 6, &server);
    assert!(skipped.hits.iter().all(|h| h.row.id != server[2]));
    assert_eq!(
        skipped.next,
        Some(Cursor {
            after: Some(position(local[3], 22))
        })
    );

    // A page that holds everything says nothing more exists.
    assert_eq!(answered(&app, query, 13, &server).next, None);
}
