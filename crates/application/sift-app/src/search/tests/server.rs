use super::*;
use crate::search::server::delegated;

// -----------------------------------------------------------------------
// FR-21 — the server half, over D-65's recorded corpus.
// -----------------------------------------------------------------------

/// A replayed account after its first sync: envelopes for what the folders list, no
/// bodies, and an archived message (`m5`) whose body holds a word nothing local does.
fn synced() -> App {
    let mut app = App::new();
    app.add_replayed_account("mail").unwrap();
    app.sync("mail", 10).unwrap();
    app
}

fn held(app: &mut App) -> i64 {
    app.account("mail")
        .unwrap()
        .store
        .store
        .query_row("SELECT count(*) FROM message", [], |r| r.get(0))
        .unwrap()
}

fn remote_of(app: &mut App, id: LocalId) -> String {
    app.account("mail")
        .unwrap()
        .store
        .store
        .query_row(
            "SELECT remote_id FROM message WHERE id = ?1",
            [id.to_bytes().to_vec()],
            |r| r.get(0),
        )
        .unwrap()
}

#[test]
fn a_word_only_in_an_unopened_body_is_found_by_the_server_and_opens() {
    // The issue's acceptance, end to end: never fetched, found by the server, labelled as
    // such, opened, and then held by the local index after that first fetch.
    let mut app = synced();

    let local = app.search("quokka", None, 20).unwrap();
    assert!(
        local.hits.is_empty(),
        "the local index knew a body it never saw"
    );
    assert_eq!(local.delegable_accounts, 1, "the shell was not told to ask");
    assert!(
        local.caveats[0].contains("only for messages you have opened"),
        "{:?}",
        local.caveats
    );

    let before = held(&mut app);
    let report = app.search_with_server("quokka", None, 20).unwrap();
    assert_eq!(report.delegable_accounts, 0);
    let found: Vec<(String, Source)> = report
        .hits
        .iter()
        .map(|h| (remote_of(&mut app, h.row.id), h.source))
        .collect();
    assert!(
        found.contains(&("m5".to_owned(), Source::Server)),
        "the archived message was not a server result: {found:?}"
    );
    assert!(found.iter().all(|(_, source)| *source == Source::Server));
    // One row per message: what was already held was not inserted again, and what was not
    // was inserted once.
    let now = held(&mut app);
    assert!(now > before && now <= before + 2, "{before} -> {now}");
    let again = app.search_with_server("quokka", None, 20).unwrap();
    assert_eq!(
        held(&mut app),
        now,
        "a second search inserted a second copy"
    );
    assert_eq!(again.hits.len(), report.hits.len());
    // Every account's server searched the text, so the body caveat is no longer true.
    assert!(
        report
            .caveats
            .iter()
            .all(|c| !c.contains("only for messages you have opened")),
        "{:?}",
        report.caveats
    );

    // It opens — and its body is then in the local index, by D-81's first-fetch rule.
    let m5 = report
        .hits
        .iter()
        .map(|h| h.row.id)
        .find(|id| remote_of(&mut app, *id) == "m5")
        .unwrap();
    app.open_document(m5, false, false).unwrap();
    let after = app.search("quokka", None, 20).unwrap();
    assert!(
        after
            .hits
            .iter()
            .any(|h| h.row.id == m5 && h.source == Source::Local),
        "the opened body did not reach the local index"
    );
}

#[test]
fn offline_the_server_half_is_skipped_and_said_to_be() {
    // FR-21 under the policy tier: no attempt of any kind with no path (NFR-38), and a
    // report that names the skipped half rather than a silently smaller set.
    let mut app = synced();
    app.set_network_tier(sift_net::tier::Tier::OfflineNoPath);
    let before = held(&mut app);

    let local = app.search("quokka", None, 20).unwrap();
    assert_eq!(
        local.delegable_accounts, 0,
        "the shell was sent to ask offline"
    );
    assert!(
        local
            .caveats
            .iter()
            .any(|c| c.contains("`mail` was not searched on its server")
                && c.contains("no network connection")),
        "{:?}",
        local.caveats
    );

    let report = app.search_with_server("quokka", None, 20).unwrap();
    assert!(report.hits.is_empty());
    assert_eq!(held(&mut app), before, "something was fetched with no path");
    assert!(
        report
            .caveats
            .iter()
            .any(|c| c.contains("no network connection")),
        "{:?}",
        report.caveats
    );
    // And the body caveat stands, because no server reached the bodies.
    assert!(report.caveats[0].contains("only for messages you have opened"));
}

#[test]
fn an_account_that_needs_signing_in_again_is_not_asked_and_says_so() {
    // A refused credential holds the server half back before any request, and the report
    // names why rather than returning a silently smaller set.
    let mut app = synced();
    app.account("mail").unwrap().needs_authentication = true;
    let before = held(&mut app);

    let local = app.search("quokka", None, 20).unwrap();
    assert_eq!(local.delegable_accounts, 0);
    assert!(
        local
            .caveats
            .iter()
            .any(|c| c.contains("`mail` was not searched on its server")
                && c.contains("sign in again")),
        "{:?}",
        local.caveats
    );

    let report = app.search_with_server("quokka", None, 20).unwrap();
    assert!(report.hits.is_empty());
    assert_eq!(held(&mut app), before, "a held-back account was asked");
    assert!(
        report.caveats.iter().any(|c| c.contains("sign in again")),
        "{:?}",
        report.caveats
    );
    assert!(report.caveats[0].contains("only for messages you have opened"));
}

#[test]
fn an_account_whose_adapter_is_lent_is_not_reconnected_around_and_says_so() {
    // D-122: a job has the adapter out. The server half is skipped as busy rather than
    // opening a second conversation by reconnecting, and the report names why.
    let mut app = synced();
    let account = app.account("mail").unwrap();
    let adapter = account
        .adapter
        .take()
        .expect("a synced account has its adapter");
    account.lent = true;
    let before = held(&mut app);

    let report = app.search_with_server("quokka", None, 20).unwrap();
    assert!(report.hits.is_empty());
    assert_eq!(held(&mut app), before, "a lent account was asked");
    assert!(
        report
            .caveats
            .iter()
            .any(|c| c.contains("already talking to its provider")),
        "{:?}",
        report.caveats
    );
    let account = app.account("mail").unwrap();
    assert!(
        account.adapter.is_none() && account.lent,
        "a lent adapter was reconnected around"
    );

    // And once it is back, the same search reaches the server.
    account.adapter = Some(adapter);
    account.lent = false;
    let report = app.search_with_server("quokka", None, 20).unwrap();
    assert!(
        report.hits.iter().any(|h| h.source == Source::Server),
        "{:?}",
        report.caveats
    );
}

/// A hold that records, at each of its steps, whether the account's adapter was out.
struct Steps<'a> {
    app: &'a mut App,
    lent: Vec<bool>,
}

impl crate::Locked for Steps<'_> {
    fn with<R>(&mut self, step: impl FnOnce(&mut App) -> R) -> Option<R> {
        self.lent.push(self.app.account("mail").unwrap().lent);
        Some(step(self.app))
    }
}

#[test]
fn the_server_half_holds_the_application_only_between_round_trips() {
    // D-122 (#182): the adapter is lent for the conversation, so the steps taken while it
    // is out — the store read between the search and the envelope fetch, and the ingest
    // after it — are separate holds, and the round trips are made with none taken.
    let mut app = synced();
    let mut steps = Steps {
        app: &mut app,
        lent: Vec::new(),
    };
    let report = App::search_with_server_held(&mut steps, "quokka", None, None, 20).unwrap();
    assert!(
        report.hits.iter().any(|h| h.source == Source::Server),
        "{:?}",
        report.caveats
    );
    let lent_steps = steps.lent.iter().filter(|lent| **lent).count();
    assert!(
        lent_steps >= 2,
        "the store steps were not taken while the adapter was out: {:?}",
        steps.lent
    );
    assert!(
        !steps.lent.first().unwrap() && !steps.lent.last().unwrap(),
        "the search began or ended with the adapter out: {:?}",
        steps.lent
    );
    let account = app.account("mail").unwrap();
    assert!(
        account.adapter.is_some() && !account.lent,
        "the adapter was not given back"
    );
}

/// A hold that removes the account just before its `at`th step.
struct RemoveAt<'a> {
    app: &'a mut App,
    step: usize,
    at: usize,
}

impl crate::Locked for RemoveAt<'_> {
    fn with<R>(&mut self, step: impl FnOnce(&mut App) -> R) -> Option<R> {
        self.step += 1;
        if self.step == self.at {
            self.app.forget_account("mail").unwrap();
        }
        Some(step(self.app))
    }
}

#[test]
fn an_account_removed_between_its_plan_and_its_request_skips_its_half() {
    // The steps are: scope, each of the local reads', plan, then the request's first hold. An
    // account removed just before any of them is no failure of the search, and one removed just
    // before that hold is a skipped half with a note.
    let mut noted = 0;
    for at in 1.. {
        let mut app = synced();
        let mut steps = RemoveAt {
            app: &mut app,
            step: 0,
            at,
        };
        let report = App::search_with_server_held(&mut steps, "quokka", None, None, 20).unwrap();
        assert!(steps.step >= at, "no removal was met before the request");
        assert!(
            report.hits.iter().all(|h| h.source != Source::Server),
            "removed at step {at}"
        );
        if report
            .caveats
            .iter()
            .any(|c| c.contains("the account was removed"))
        {
            noted = at;
            break;
        }
    }
    assert!(noted > 3, "noted at step {noted}");
}

#[test]
fn attachment_presence_is_asked_of_the_server_and_its_hits_are_the_servers() {
    // This account's sync does not record attachment presence and nothing has been opened,
    // so locally `has:attachment` matches nothing
    // and says so. A server that evaluates it answers for the whole mailbox: its hits are
    // labelled Server, the archived one is inserted, and the caveat is no longer true.
    let mut app = synced();
    let local = app.search("has:attachment", None, 20).unwrap();
    assert!(local.hits.is_empty());
    assert_eq!(local.delegable_accounts, 1);
    assert!(
        local.caveats.iter().any(|c| c.contains("`has:attachment`")),
        "{:?}",
        local.caveats
    );

    let report = app.search_with_server("has:attachment", None, 20).unwrap();
    let mut found: Vec<(String, Source)> = report
        .hits
        .iter()
        .map(|h| (remote_of(&mut app, h.row.id), h.source))
        .collect();
    found.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(
        found,
        vec![
            ("m1".to_owned(), Source::Server),
            ("m5".to_owned(), Source::Server)
        ]
    );
    assert!(
        report
            .caveats
            .iter()
            .all(|c| !c.contains("`has:attachment`")),
        "{:?}",
        report.caveats
    );
}

#[test]
fn presence_is_known_from_ingest_or_from_a_server_that_evaluated_it() {
    use crate::search::presence_known;
    // Recorded at ingest: known whatever the server did.
    assert!(presence_known(true, None));
    assert!(presence_known(true, Some(false)));
    assert!(presence_known(true, Some(true)));
    // Not recorded: known only where a server answered and evaluated it.
    assert!(!presence_known(false, None));
    assert!(!presence_known(false, Some(false)));
    assert!(presence_known(false, Some(true)));
}

#[test]
fn a_body_term_that_was_not_sent_keeps_the_body_caveat() {
    // An operator this build does not know is applied locally, never sent. The server
    // searched bodies for `quokka`, but nobody searched unopened bodies for the other term,
    // so the report may not claim they were.
    let mut app = synced();
    let report = app
        .search_with_server("quokka ticket:12345", None, 20)
        .unwrap();
    assert!(
        report
            .caveats
            .iter()
            .any(|c| c.contains("only for messages you have opened")),
        "{:?}",
        report.caveats
    );
    // Whereas every body-scoped term sent keeps it dropped.
    let sent = app.search_with_server("quokka", None, 20).unwrap();
    assert!(
        sent.caveats
            .iter()
            .all(|c| !c.contains("only for messages you have opened")),
        "{:?}",
        sent.caveats
    );
}

#[test]
fn a_failing_provider_costs_its_own_half_and_nothing_else() {
    // The recorded corpus has no answer for this query, which the replay harness reports as
    // a settled failure. The local half is still the answer, and the report says why it is
    // the only one.
    let mut app = synced();
    let local = app.search("receipt", None, 20).unwrap();
    assert!(!local.hits.is_empty());
    let report = app.search_with_server("receipt", None, 20).unwrap();
    assert_eq!(
        report.hits.iter().map(|h| h.row.id).collect::<Vec<_>>(),
        local.hits.iter().map(|h| h.row.id).collect::<Vec<_>>()
    );
    assert!(report.hits.iter().all(|h| h.source == Source::Local));
    assert!(
        report
            .caveats
            .iter()
            .any(|c| c.contains("server search did not complete")),
        "{:?}",
        report.caveats
    );
    // Counted, so a shell can offer to ask again rather than parse the sentence.
    assert_eq!(report.failed_accounts, 1);
    assert_eq!(local.failed_accounts, 0);
}

#[test]
fn an_operator_the_server_cannot_evaluate_is_applied_to_what_it_returned() {
    // This account's capability does not cover a location, so the server is asked for the
    // word alone and `in:inbox` is applied locally: the archived message is in no folder
    // and does not survive it. The term is never dropped, and the report says where it ran.
    let mut app = synced();
    let report = app.search_with_server("quokka in:inbox", None, 20).unwrap();
    let remotes: Vec<String> = report
        .hits
        .iter()
        .map(|h| remote_of(&mut app, h.row.id))
        .collect();
    assert!(!remotes.contains(&"m5".to_owned()), "{remotes:?}");
    assert!(
        report
            .caveats
            .iter()
            .any(|c| c.contains("cannot evaluate in: inbox")),
        "{:?}",
        report.caveats
    );
}

#[test]
fn an_account_with_no_provider_is_never_asked_and_never_blamed() {
    // A capability shape declares every operator and has nothing behind it. It is not
    // delegable, and its silence is covered by the local caveats rather than a failure.
    let mut app = one_account();
    put(
        &mut app,
        "work",
        &Mail {
            subject: "Invoice",
            ..Mail::default()
        },
    );
    let local = app.search("invoice", None, 10).unwrap();
    assert_eq!(local.delegable_accounts, 0);
    let report = app.search_with_server("invoice", None, 10).unwrap();
    assert_eq!(report.hits.len(), 1);
    assert_eq!(report.hits[0].source, Source::Local);
    assert!(
        report.caveats.iter().all(|c| !c.contains("server")),
        "{:?}",
        report.caveats
    );
}

#[test]
fn a_list_query_is_answered_locally_and_the_server_is_not_asked() {
    // Flags, folders and dates are a list, and the list is local: a server asked for them
    // could only repeat it.
    let mut app = synced();
    let local = app.search("is:unread in:inbox", None, 20).unwrap();
    assert_eq!(local.delegable_accounts, 0);
}

#[test]
fn every_term_but_an_unknown_operator_is_offered_to_a_provider() {
    for input in [
        "w",
        "\"p q\"",
        "from:s",
        "to:r",
        "subject:t",
        "has:attachment",
        "is:unread",
        "in:inbox",
        "before:2026-01-01",
        "after:2026-01-01",
    ] {
        let q = Query::parse(input);
        assert!(delegated(&q.terms[0]).is_some(), "{input}");
    }
    assert!(delegated(&Query::parse("ticket:12345").terms[0]).is_none());
}

#[test]
fn a_server_search_over_the_budget_runs_the_pass_and_spares_its_own_hits() {
    // NFR-52 after a write (D-102, #290): what a search takes in is held to the budget at
    // once, not at the next sync — and the hits it is about to show are not what it evicts.
    let mut app = synced();
    let before = held(&mut app);
    app.envelope_budget_for_test = Some(1);

    let report = app.search_with_server("quokka", None, 20).unwrap();
    let hits: Vec<LocalId> = report.hits.iter().map(|h| h.row.id).collect();
    assert!(
        hits.iter().any(|id| remote_of(&mut app, *id) == "m5"),
        "the archived message was not a result"
    );
    let evicted = app.envelope_report("mail").unwrap().evictions;
    assert!(evicted > 0, "the search's ingest ran no pass");
    // Everything held went but the hits, each of which is still a row to open.
    assert_eq!(held(&mut app), i64::try_from(hits.len()).unwrap());
    assert!(evicted >= before.unsigned_abs() - hits.len() as u64);
}
