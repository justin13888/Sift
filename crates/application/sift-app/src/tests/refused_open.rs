//! NFR-55 on a launch the container refused (#232): the log needs no key, so the refusal is
//! recorded by its class even when what refused was the credential store or a registry sealed
//! under a secret that is gone — and never by its text.

use super::*;
use container::{OpenRefusal, OpenRefused};
use sift_observe::log::{CURRENT, DIRECTORY, line_is_permitted};

/// A credential store that answers nothing — a locked or absent keychain.
struct Unavailable;

impl sift_credentials::store::CredentialStore for Unavailable {
    fn write(
        &self,
        _: AccountId,
        _: sift_credentials::store::Item,
        _: &str,
    ) -> Result<(), sift_credentials::store::StoreError> {
        Err(sift_credentials::store::StoreError::Unavailable(
            "locked".into(),
        ))
    }

    fn read(
        &self,
        _: AccountId,
        _: sift_credentials::store::Item,
    ) -> Result<String, sift_credentials::store::StoreError> {
        Err(sift_credentials::store::StoreError::Unavailable(
            "locked".into(),
        ))
    }

    fn delete(
        &self,
        _: AccountId,
        _: sift_credentials::store::Item,
    ) -> Result<(), sift_credentials::store::StoreError> {
        Err(sift_credentials::store::StoreError::Unavailable(
            "locked".into(),
        ))
    }
}

fn scratch(name: &str) -> Scratch {
    Scratch(std::env::temp_dir().join(format!("sift-app-refused-{name}-{}", std::process::id())))
}

/// The refused open, recorded the way a launch records it, and the log read back.
fn refused_and_logged(app: &mut App, root: &std::path::Path) -> (OpenRefused, String) {
    let refused = app.open_container(root).expect_err("the open is refused");
    app.diagnose_refused_open(root, true, refused.reason)
        .expect("the log opens with no container");
    let text = std::fs::read_to_string(root.join(DIRECTORY).join(CURRENT)).expect("the log");
    (refused, text)
}

fn assert_recorded(text: &str, refused: &OpenRefused, word: &str) {
    assert!(
        text.lines()
            .any(|l| l.ends_with(" runtime launch core_dumps=disabled")),
        "{text}"
    );
    let line = format!(" runtime container_refused reason={word}");
    assert!(text.lines().any(|l| l.ends_with(&line)), "{text}");
    for line in text.split_inclusive('\n') {
        assert!(line_is_permitted(line), "{line:?}");
    }
    // The text that says more stays with the caller.
    assert!(!refused.to_string().is_empty());
    assert!(!text.contains(&refused.to_string()), "{text}");
}

/// #231's launch: a registry left by an installation whose secret is no longer in the store.
#[test]
fn a_registry_under_a_lost_secret_is_logged_as_the_registry() {
    let scratch = scratch("registry");
    let mut first = App::new();
    first.credentials = Credentials(std::sync::Arc::new(Keys::default()));
    first.open_container(&scratch.0).expect("container");
    drop(first);

    let mut app = App::new();
    app.credentials = Credentials(std::sync::Arc::new(Keys::default()));
    let (refused, text) = refused_and_logged(&mut app, &scratch.0);
    assert_eq!(refused.reason, OpenRefusal::Registry);
    assert_recorded(&text, &refused, "registry");
    assert!(app.root.is_none(), "a refused open opens no container");
}

#[test]
fn a_credential_store_that_answers_nothing_is_logged_as_the_credential_store() {
    let scratch = scratch("store");
    let mut app = App::new();
    app.credentials = Credentials(std::sync::Arc::new(Unavailable));
    let (refused, text) = refused_and_logged(&mut app, &scratch.0);
    assert_eq!(refused.reason, OpenRefusal::CredentialStore);
    assert_recorded(&text, &refused, "credential_store");
}

/// A root that cannot be made refuses as the root, and has nowhere to hold a log: the record
/// is refused rather than written somewhere else.
#[test]
fn a_root_that_cannot_be_made_is_refused_as_the_root_and_logs_nowhere() {
    let scratch = scratch("root");
    std::fs::write(&scratch.0, b"a file where the root goes").expect("file");
    let mut app = App::new();
    app.credentials = Credentials(std::sync::Arc::new(Keys::default()));
    let root = scratch.0.join("container");
    let refused = app.open_container(&root).expect_err("refused");
    assert_eq!(refused.reason, OpenRefusal::Root);
    assert!(
        app.diagnose_refused_open(&root, true, refused.reason)
            .is_err()
    );
    let _ = std::fs::remove_file(&scratch.0);
}

#[test]
fn every_refusal_has_its_own_word() {
    let all = [
        OpenRefusal::Root,
        OpenRefusal::CredentialStore,
        OpenRefusal::Registry,
        OpenRefusal::AccountKey,
        OpenRefusal::AccountStore,
        OpenRefusal::Journal,
    ];
    let words: std::collections::BTreeSet<_> = all.iter().map(|r| r.word().as_str()).collect();
    assert_eq!(words.len(), all.len());
}
