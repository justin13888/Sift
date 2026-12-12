//! D-89 — adding a mailbox that is already configured is warned about, not refused.
//!
//! The address is read by the adapter at sign-in and held with the account. These drive the
//! sign-in path the shells take (`add_provider_account`) over the recorded corpus, whose
//! profile names the mailbox, rather than setting the address by hand — the claim is that a
//! sign-in reads it, not that a field can hold it.

use sift_app::App;

fn first_kind() -> sift_registry::ProviderKind {
    sift_registry::KINDS[0].kind
}

fn signed_in(app: &mut App, name: &str) {
    app.add_provider_account(name, first_kind(), sift_app::authorize::replayed())
        .expect("added");
}

#[test]
fn a_sign_in_reads_whose_mailbox_it_reached() {
    let mut app = App::new();
    signed_in(&mut app, "work");
    assert_eq!(
        app.account("work").expect("open").address.as_deref(),
        Some("someone@example.test")
    );
}

#[test]
fn a_second_sign_in_to_one_mailbox_names_the_first_and_both_are_kept() {
    let mut app = App::new();
    signed_in(&mut app, "work");
    signed_in(&mut app, "work again");
    // Warned, not refused: both accounts exist, and each names the other.
    assert_eq!(app.same_mailbox("work again"), ["work"]);
    assert_eq!(app.same_mailbox("work"), ["work again"]);
}

#[test]
fn a_different_mailbox_or_an_unknown_one_raises_no_warning() {
    let mut app = App::new();
    signed_in(&mut app, "work");
    signed_in(&mut app, "personal");
    app.account("personal").expect("open").address = Some("someone-else@example.test".into());
    assert!(app.same_mailbox("personal").is_empty());

    // The recorded corpus is not a sign-in, so it says nothing about whose mailbox it is —
    // and a warning on no evidence is one a person learns to dismiss.
    app.add_replayed_account("fixtures").expect("added");
    assert_eq!(app.account("fixtures").expect("open").address, None);
    assert!(app.same_mailbox("fixtures").is_empty());
    assert_eq!(app.same_mailbox("work"), Vec::<String>::new());
}

#[test]
fn one_mailbox_reached_through_two_provider_kinds_is_still_warned_about() {
    // An address names a mailbox whichever protocol reaches it, so the warning compares
    // across kinds; only revocation, which protects one client's grant, stays within a kind.
    let [first, second, ..] = sift_registry::KINDS else {
        panic!("two kinds");
    };
    let mut app = App::new();
    app.add_provider_account("one", first.kind, sift_app::authorize::replayed())
        .expect("added");
    app.add_provider_account("other", second.kind, sift_app::authorize::replayed())
        .expect("added");
    assert_eq!(app.same_mailbox("other"), ["one"]);
    assert_eq!(app.same_mailbox("one"), ["other"]);
}

#[test]
fn the_comparison_ignores_case_because_the_provider_may_not_preserve_it() {
    let mut app = App::new();
    signed_in(&mut app, "work");
    signed_in(&mut app, "again");
    app.account("again").expect("open").address = Some("Someone@Example.TEST".into());
    assert_eq!(app.same_mailbox("again"), ["work"]);
}
