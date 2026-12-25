//! The commands' tests.

use super::account::{client_variable, credentials_left, refresh_client, requested_kind};
use super::search::SEARCH_SHOWN;
use super::*;

/// A session over the replayed account, synced. Identities are minted per run, so a test
/// that names one by its identity has to read it off this session's own output.
fn synced() -> Session {
    let mut session = Session::new(App::new());
    run(&mut session, "account add-replayed mail").unwrap();
    run(&mut session, "sync mail").unwrap();
    session
}

/// A temporary directory, removed when dropped — on success and on panic alike (#137).
struct Scratch(std::path::PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

impl std::ops::Deref for Scratch {
    type Target = std::path::Path;
    fn deref(&self) -> &std::path::Path {
        &self.0
    }
}

fn scratch(tag: &str) -> Scratch {
    let dir = std::env::temp_dir().join(format!(
        "sift-harness-relevance-{tag}-{}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    Scratch(dir)
}

/// A credential store that answers every read the same way, and holds nothing.
struct Answering(sift_credentials::store::StoreError);

impl sift_credentials::store::CredentialStore for Answering {
    fn write(
        &self,
        _: sift_foundation::identity::AccountId,
        _: sift_credentials::store::Item,
        _: &str,
    ) -> Result<(), sift_credentials::store::StoreError> {
        Ok(())
    }
    fn read(
        &self,
        _: sift_foundation::identity::AccountId,
        _: sift_credentials::store::Item,
    ) -> Result<String, sift_credentials::store::StoreError> {
        Err(self.0.clone())
    }
    fn delete(
        &self,
        _: sift_foundation::identity::AccountId,
        _: sift_credentials::store::Item,
    ) -> Result<(), sift_credentials::store::StoreError> {
        Ok(())
    }
}

/// FR-4: `account forget` counts what is left only where the store answered. One that refuses
/// is an error, not a count of zero.
#[test]
fn forgetting_an_account_reports_a_store_that_cannot_be_read_instead_of_a_count() {
    use sift_credentials::store::StoreError;
    let id = sift_foundation::identity::AccountId::from_u128(1);
    assert_eq!(
        credentials_left("mail", &Answering(StoreError::NotFound), id),
        Ok(vec!["mail: 0 credential item(s) remain".to_owned()])
    );
    let why = credentials_left(
        "mail",
        &Answering(StoreError::Unavailable("locked".into())),
        id,
    )
    .unwrap_err();
    assert!(
        why.starts_with("mail: the erasure is not confirmed: ") && why.contains("locked"),
        "{why}"
    );
}

/// #24: the protocol's failed search — the sought message found some other way and named by
/// the identity `search` printed for it, not by a position in the failed query's results.
#[test]
fn a_judgement_can_name_the_sought_message_by_its_identity() {
    let mut session = synced();
    let hits = run(&mut session, "search receipt").unwrap();
    let line = hits
        .iter()
        .find(|l| l.trim_start().starts_with("#1 "))
        .unwrap_or_else(|| panic!("{hits:?}"));
    let id = line.split_whitespace().nth(2).unwrap().to_owned();

    let dir = scratch("id");
    let file = dir.join("corpus.tsv");
    // A query that does not return the message: exactly the judgement that path is for.
    let out = run(
        &mut session,
        &format!(
            "relevance record {} {id} where is that thing",
            file.display()
        ),
    )
    .unwrap();
    assert_eq!(
        out,
        vec![format!(
            "recorded: `where is that thing` sought {id} in mail"
        )]
    );

    let written = std::fs::read_to_string(&file).unwrap();
    let recorded = sift_app::relevance::parse(&written).unwrap();
    assert_eq!(recorded.len(), 1, "{written}");
    assert_eq!(recorded[0].query, "where is that thing");
    assert!(recorded[0].remote_id.is_some(), "{written}");
}

#[test]
fn result_zero_and_a_result_past_the_end_are_refused_and_nothing_is_written() {
    let mut session = synced();
    let dir = scratch("range");
    let file = dir.join("corpus.tsv");

    let zero = run(
        &mut session,
        &format!("relevance record {} #0 receipt", file.display()),
    )
    .unwrap_err();
    assert_eq!(zero, "results are numbered from 1");

    let past = run(
        &mut session,
        &format!("relevance record {} #999 receipt", file.display()),
    )
    .unwrap_err();
    assert!(past.starts_with("`receipt` has no result 999;"), "{past}");

    let word = run(
        &mut session,
        &format!("relevance record {} #one receipt", file.display()),
    )
    .unwrap_err();
    assert!(word.contains("is not a result number"), "{word}");

    assert!(!file.exists(), "a refused judgement was written");
}

/// `account authorize`'s optional kind: an invented one is refused, naming the kinds there
/// are; none given is the first one registered; each registered one is itself.
#[test]
fn authorize_resolves_the_named_kind_defaults_to_the_first_and_refuses_an_invented_one() {
    let refused = requested_kind(Some("no-such-kind")).unwrap_err();
    assert!(
        refused.contains("no such provider kind `no-such-kind`"),
        "{refused}"
    );
    for d in sift_registry::KINDS {
        assert!(refused.contains(d.kind.as_str()), "{refused}");
        assert_eq!(requested_kind(Some(d.kind.as_str())), Ok(d.kind));
    }
    assert_eq!(requested_kind(None), Ok(sift_registry::KINDS[0].kind));

    // Through the command, too: the refusal comes before any flow begins.
    let mut session = Session::new(App::new());
    let out = run(
        &mut session,
        "account authorize mail some-client no-such-kind",
    )
    .unwrap_err();
    assert!(out.contains("no such provider kind"), "{out}");
}

/// D1: a refresh uses the client of the account's own kind — the pending flow's only if it
/// was begun for that kind, else `SIFT_OAUTH_CLIENT_ID_<KIND>`; the unsuffixed variable
/// configures the first kind alone.
#[test]
fn a_refresh_uses_the_client_of_the_accounts_own_kind() {
    let [first, second, ..] = sift_registry::KINDS else {
        panic!("this test needs two kinds");
    };
    let (first, second) = (first.kind, second.kind);
    let env = |vars: &[(String, &str)]| {
        let vars: std::collections::BTreeMap<String, String> = vars
            .iter()
            .map(|(k, v)| (k.clone(), (*v).to_owned()))
            .collect();
        move |name: &str| vars.get(name).cloned()
    };
    let legacy = "SIFT_OAUTH_CLIENT_ID".to_owned();
    let first_var = client_variable(first);
    let second_var = client_variable(second);
    assert_eq!(
        second_var,
        format!(
            "SIFT_OAUTH_CLIENT_ID_{}",
            second.as_str().to_ascii_uppercase()
        )
    );

    // A flow begun for this kind supplies its client.
    let pending = (second, "pending-client".to_owned());
    assert_eq!(
        refresh_client(Some(&pending), second, env(&[])).as_deref(),
        Some("pending-client")
    );
    // A flow begun for another kind does not, and neither does the unsuffixed variable.
    let other = (first, "first-client".to_owned());
    assert_eq!(
        refresh_client(Some(&other), second, env(&[(legacy.clone(), "legacy")])),
        None
    );
    // The second kind's own variable does.
    let vars = [
        (legacy.clone(), "legacy"),
        (second_var.clone(), "second-client"),
    ];
    assert_eq!(
        refresh_client(Some(&other), second, env(&vars)).as_deref(),
        Some("second-client")
    );
    // The first kind still reads the unsuffixed variable, after its own.
    assert_eq!(
        refresh_client(None, first, env(&vars)).as_deref(),
        Some("legacy")
    );
    let both = [(legacy.clone(), "legacy"), (first_var, "first-own")];
    assert_eq!(
        refresh_client(None, first, env(&both)).as_deref(),
        Some("first-own")
    );
    // An empty variable is not a client.
    assert_eq!(
        refresh_client(None, second, env(&[(second_var, "  ")])),
        None
    );
}

/// D-51 (#329): a harness flush hands the applied archive to the confirming set, and the
/// harness's own sync, which walks the delta after it, retires the set as `App::sync` does.
#[test]
fn a_harness_sync_retires_what_a_harness_flush_applied() {
    let mut session = synced();
    let confirming = |session: &mut Session| {
        session
            .app_mut()
            .account("mail")
            .unwrap()
            .queue
            .confirming()
            .len()
    };
    run(&mut session, "window open").unwrap();
    run(&mut session, "account writes mail on").unwrap();
    run(&mut session, "select #1").unwrap();
    run(&mut session, "do message.archive").unwrap();
    let flushed = run(&mut session, "flush mail").unwrap();
    assert!(
        flushed.iter().any(|l| l.contains("1 issued: 1 applied")),
        "{flushed:?}"
    );
    assert_eq!(confirming(&mut session), 1, "the flush retired it");

    run(&mut session, "sync mail").unwrap();
    assert_eq!(confirming(&mut session), 0, "the harness sync left it");
}

/// `search` reads the whole mailbox, not the newest [`SEARCH_SHOWN`] messages, so a message
/// older than that is still found — and so still recordable.
#[test]
fn search_finds_a_message_older_than_the_shown_results() {
    let mut session = Session::new(App::new());
    run(&mut session, "account add work rich").unwrap();
    run(&mut session, "ingest work Needle in the stack").unwrap();
    for _ in 0..SEARCH_SHOWN + 10 {
        run(&mut session, "ingest work Hay").unwrap();
    }

    let needle = run(&mut session, "search needle").unwrap();
    assert!(
        needle.iter().any(|l| l.starts_with("1 result(s)")),
        "{needle:?}"
    );
    assert!(
        needle
            .iter()
            .any(|l| l.starts_with("  #1 ") && l.contains("Needle in the stack")),
        "{needle:?}"
    );

    let hay = run(&mut session, "search hay").unwrap();
    let total = SEARCH_SHOWN + 10;
    assert!(
        hay.iter()
            .any(|l| l.starts_with(&format!("{total} result(s)"))
                && l.ends_with(&format!("the newest {SEARCH_SHOWN} shown"))),
        "{hay:?}"
    );
    let numbered = hay
        .iter()
        .filter(|l| l.trim_start().starts_with('#'))
        .count();
    assert_eq!(numbered, SEARCH_SHOWN);

    // A position past the numbered results names nothing the person saw.
    let past = run(
        &mut session,
        &format!(
            "relevance record /nonexistent/corpus.tsv #{} hay",
            SEARCH_SHOWN + 1
        ),
    )
    .unwrap_err();
    assert!(
        past.contains(&format!("numbers at most {SEARCH_SHOWN}")),
        "{past}"
    );
}
