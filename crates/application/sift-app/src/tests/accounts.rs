//! Server accounts and their credentials, and the capabilities a restored account plans
//! against.

use super::*;

#[test]
fn a_revocation_never_prints_the_token_it_carries() {
    // NFR-23: never in a log. A `{:?}` is how a credential gets into one.
    let kind = sift_registry::KINDS.first().expect("a provider").kind;
    let revocation = Revocation {
        kind,
        client_id: "client".to_owned(),
        token: "1//refresh-token-secret".to_owned(),
    };
    let printed = format!("{revocation:?}");
    assert!(!printed.contains("refresh-token-secret"), "{printed}");
}

#[test]
fn a_server_account_whose_password_the_store_refuses_is_not_left_behind() {
    // #190: the account is registered, its key minted and its files made before the
    // password is written, so a refusal there has to undo all three. Left behind, it would
    // be an account with no password that every launch reopens, under a name the person
    // can no longer add again.
    let scratch = Scratch(
        std::env::temp_dir().join(format!("sift-app-password-refused-{}", std::process::id())),
    );
    let root = &scratch.0;
    let _ = std::fs::remove_dir_all(root);
    let keys = std::sync::Arc::new(Keys::default());
    let refusing = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
    let mut app = App::new();
    app.credentials = Credentials(std::sync::Arc::new(RefusesPasswords {
        keys: keys.clone(),
        refusing: refusing.clone(),
    }));
    app.open_container(root).expect("container");
    // FR-1's check is answered by the recorded server rather than the network.
    app.connect_servers_with(std::sync::Arc::new(|d, _, _, _| Ok(d.replayed())));
    let held = |keys: &Keys| -> Vec<(u128, &'static str)> {
        keys.0.lock().expect("keys").keys().copied().collect()
    };
    let before = held(&keys);
    let kind = crate::authorize::password_kinds()
        .next()
        .expect("the register has a kind added by password")
        .kind;

    let why = app
        .add_password_account("home", kind, "mail.example.test", "someone", "a-password")
        .expect_err("the store refused the password");
    assert!(why.contains("refused"), "{why}");
    assert!(app.account("home").is_err(), "the account is still open");
    let container = app.container.as_ref().expect("container");
    assert!(
        container.accounts().expect("registry").is_empty(),
        "the account is still registered"
    );
    assert!(
        container.orphans().expect("orphans").is_empty(),
        "the account's files were left on disk"
    );
    assert_eq!(
        held(&keys),
        before,
        "the account's key was left in the store"
    );

    // The name is free again: the same sign-in succeeds once the store takes the password.
    refusing.store(false, std::sync::atomic::Ordering::Relaxed);
    let id = app
        .add_password_account("home", kind, "mail.example.test", "someone", "a-password")
        .expect("added");
    assert_eq!(
        keys.read(id, sift_credentials::store::Item::Password)
            .as_deref(),
        Ok("a-password")
    );
    assert_eq!(
        app.container
            .as_ref()
            .expect("container")
            .accounts()
            .expect("registry")
            .len(),
        1
    );
}

#[test]
fn a_server_account_with_no_stored_password_needs_authentication() {
    // #191, FR-2: reconnecting a password account whose password the store does not hold
    // latches *needs authentication* and asks for the password, rather than leaving an
    // account that could only be removed. A new password ends it.
    let scratch = Scratch(
        std::env::temp_dir().join(format!("sift-app-password-missing-{}", std::process::id())),
    );
    let root = &scratch.0;
    let _ = std::fs::remove_dir_all(root);
    let keys = std::sync::Arc::new(Keys::default());
    let mut app = App::new();
    app.credentials = Credentials(std::sync::Arc::new(RefusesPasswords {
        keys: keys.clone(),
        refusing: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
    }));
    app.open_container(root).expect("container");
    // FR-1's check is answered by the recorded server rather than the network.
    app.connect_servers_with(std::sync::Arc::new(|d, _, _, _| Ok(d.replayed())));
    let kind = crate::authorize::password_kinds()
        .next()
        .expect("the register has a kind added by password")
        .kind;
    let id = app
        .add_password_account("home", kind, "mail.example.test", "someone", "a-password")
        .expect("added");
    keys.delete(id, sift_credentials::store::Item::Password)
        .expect("forgotten");
    assert!(!app.account("home").expect("open").needs_authentication);

    let why = app.reconnect("home").expect_err("no password is stored");
    assert!(why.ends_with("Enter its password again."), "{why}");
    assert!(
        app.account("home").expect("open").needs_authentication,
        "a missing password did not latch needs authentication"
    );

    app.set_password("home", "a-new-password")
        .expect("password");
    assert!(!app.account("home").expect("open").needs_authentication);
    app.reconnect("home")
        .expect("reconnected with the new password");
}

/// An account with a provider behind it, added the way a person adds one.
fn add_server_account(app: &mut App) -> sift_registry::ProviderKind {
    let kind = crate::authorize::password_kinds()
        .next()
        .expect("the register has a kind added by password")
        .kind;
    app.add_password_account("home", kind, "mail.example.test", "someone", "a-password")
        .expect("added");
    kind
}

/// What the account's adapter declares right now.
fn declared_by_adapter(app: &mut App) -> Capabilities {
    app.account("home")
        .expect("open")
        .adapter
        .as_ref()
        .expect("connected")
        .capabilities()
        .clone()
}

#[test]
fn a_restored_account_plans_against_what_its_adapter_declared_and_keeps_it() {
    // #275: the set an account was added with is stored, so a relaunch plans against it
    // before any reconnect, and a reconnect plans against what the adapter says then.
    let scratch =
        Scratch(std::env::temp_dir().join(format!("sift-app-declared-{}", std::process::id())));
    let root = &scratch.0;
    let _ = std::fs::remove_dir_all(root);
    let keys = std::sync::Arc::new(Keys::default());

    let mut app = launch(root, &keys);
    add_server_account(&mut app);
    let added = declared_by_adapter(&mut app);
    assert_ne!(
        added,
        Capabilities::undeclared(),
        "the fixture declares nothing"
    );
    assert_eq!(app.account("home").expect("open").capabilities, added);
    drop(app);

    let mut app = launch(root, &keys);
    let restored = app.account("home").expect("restored");
    assert!(restored.adapter.is_none(), "not a restart");
    assert_eq!(
        restored.capabilities, added,
        "a relaunch forgot what the account declared"
    );

    app.reconnect("home").expect("reconnected");
    let now = declared_by_adapter(&mut app);
    assert_eq!(app.account("home").expect("open").capabilities, now);
    drop(app);

    let mut app = launch(root, &keys);
    assert_eq!(
        app.account("home").expect("restored").capabilities,
        now,
        "what the reconnect declared was not kept"
    );
}

#[test]
fn an_account_added_before_its_declaration_was_stored_is_repaired_by_its_first_reconnect() {
    // #275: 0.1.0 to 0.1.2 stored the account's kind where its set belongs, and every
    // launch read that back as the test shape `rich`. Such an account plans against the
    // undeclared set until it reconnects, then against its adapter's, from then on.
    let scratch = Scratch(
        std::env::temp_dir().join(format!("sift-app-legacy-declared-{}", std::process::id())),
    );
    let root = &scratch.0;
    let _ = std::fs::remove_dir_all(root);
    let keys = std::sync::Arc::new(Keys::default());

    let mut app = launch(root, &keys);
    let kind = add_server_account(&mut app);
    // Exactly what an earlier build left in the account's store.
    app.account("home")
        .expect("open")
        .store
        .store
        .execute(
            "UPDATE account SET capabilities = ?1",
            rusqlite::params![kind.as_str().as_bytes().to_vec()],
        )
        .expect("written as 0.1.2 wrote it");
    drop(app);

    let mut app = launch(root, &keys);
    let restored = app.account("home").expect("restored");
    assert_ne!(
        restored.capabilities,
        shape_named("rich").expect("a shape"),
        "a real account was planned against a test shape"
    );
    assert_eq!(restored.capabilities, Capabilities::undeclared());

    app.reconnect("home").expect("reconnected");
    let declared = declared_by_adapter(&mut app);
    assert_ne!(declared, Capabilities::undeclared());
    assert_eq!(
        app.account("home").expect("open").capabilities,
        declared,
        "the reconnect did not replace what the account was restored with"
    );
    drop(app);

    // Repaired for good: the next launch reads the adapter's set with no reconnect at all.
    let mut app = launch(root, &keys);
    let restored = app.account("home").expect("restored");
    assert!(restored.adapter.is_none());
    assert_eq!(restored.capabilities, declared);
}

#[test]
fn a_capability_shape_written_before_sets_were_stored_is_still_that_shape() {
    // The other thing an earlier build left in the column: a shape account's own name.
    let mut app = App::new();
    app.add_account("planner", "unstable-ids").expect("added");
    let account = app.account("planner").expect("open");
    account
        .store
        .store
        .execute(
            "UPDATE account SET capabilities = ?1",
            rusqlite::params![b"unstable-ids".to_vec()],
        )
        .expect("written as before");
    assert_eq!(
        stored_capabilities(&account.store, "unstable-ids"),
        shape_named("unstable-ids").expect("a shape")
    );
    // And a kind that is not a shape is never read as one.
    assert_eq!(
        stored_capabilities(&account.store, "some-provider-kind"),
        Capabilities::undeclared()
    );
}
