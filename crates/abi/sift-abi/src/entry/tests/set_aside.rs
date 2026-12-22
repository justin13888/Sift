//! #231 across the boundary: the open's refusal is readable, and the set-aside is asked for
//! only where the registry refused with nothing beside it to lose.

use super::*;
use sift_app::container::OpenRefusal;

fn refusal(app: *mut SiftApp) -> SiftOpenRefused {
    let mut out = SiftOpenRefused {
        reason: SiftOpenRefusal(99),
        can_set_aside: 9,
    };
    assert_eq!(
        unsafe { sift_open_refusal(app, &raw mut out) },
        SiftStatus::Ok
    );
    out
}

fn ask(app: *mut SiftApp, answers: &'static AccountAnswers) -> (SiftStatus, u64) {
    let mut ticket = 0;
    let status = unsafe {
        sift_request_set_aside_registry(app, heard_answer, answers.context(), &raw mut ticket)
    };
    (status, ticket)
}

/// A launch whose open has been refused at `reason`, the launch kept for the set-aside's open
/// and pointed at `root` — what the worker leaves after a refusal. Ephemeral, so the open that
/// follows reaches no credential store.
fn refused_at(app: *mut SiftApp, root: &std::path::Path, reason: OpenRefusal, can: bool) {
    let layer = unsafe { layer(app) }.expect("a live layer");
    layer
        .launch
        .lock()
        .expect("launch")
        .as_mut()
        .expect("not yet opened")
        .root = root.to_str().expect("text").to_owned();
    let mut accounts = layer.accounts.lock().expect("accounts");
    accounts.open_asked = true;
    accounts.refused = Some((reason, can));
}

#[test]
fn an_open_not_refused_reads_as_none_and_sets_nothing_aside() {
    let posted: &'static Posted = Box::leak(Box::default());
    let app = start_holding(posted);
    let answers: &'static AccountAnswers = Box::leak(Box::default());
    assert_eq!(
        refusal(app),
        SiftOpenRefused {
            reason: SiftOpenRefusal::NONE,
            can_set_aside: 0
        }
    );
    assert_eq!(ask(app, answers).0, SiftStatus::Failed);
    assert_eq!(unsafe { sift_shutdown(app) }, SiftStatus::Ok);
}

/// A refusal anywhere but the registry, or at a registry with an account beside it, is named
/// and is not set aside.
#[test]
fn only_a_registry_with_nothing_to_lose_is_set_aside() {
    for (reason, can, wire) in [
        (OpenRefusal::Registry, false, SiftOpenRefusal::REGISTRY),
        (
            OpenRefusal::AccountStore,
            false,
            SiftOpenRefusal::ACCOUNT_STORE,
        ),
        (
            OpenRefusal::CredentialStore,
            false,
            SiftOpenRefusal::CREDENTIAL_STORE,
        ),
    ] {
        let posted: &'static Posted = Box::leak(Box::default());
        let app = start_holding(posted);
        let answers: &'static AccountAnswers = Box::leak(Box::default());
        let root = scratch();
        std::fs::write(root.join("installation.registry"), b"not a registry").expect("file");
        refused_at(app, &root, reason, can);
        assert_eq!(
            refusal(app),
            SiftOpenRefused {
                reason: wire,
                can_set_aside: 0
            }
        );
        assert_eq!(ask(app, answers).0, SiftStatus::Failed, "{reason:?}");
        assert!(root.join("installation.registry").is_file(), "{reason:?}");
        assert_eq!(unsafe { sift_shutdown(app) }, SiftStatus::Ok);
    }
}

/// The set-aside renames the registry on the worker, keeps it, opens again, and is answered
/// on the hop; it is asked once per refusal.
#[test]
fn a_registry_set_aside_is_kept_and_the_launch_opens() {
    let posted: &'static Posted = Box::leak(Box::default());
    let app = start_holding(posted);
    let answers: &'static AccountAnswers = Box::leak(Box::default());
    let root = scratch();
    std::fs::write(root.join("installation.registry"), b"not a registry").expect("file");
    refused_at(app, &root, OpenRefusal::Registry, true);
    assert_eq!(
        refusal(app),
        SiftOpenRefused {
            reason: SiftOpenRefusal::REGISTRY,
            can_set_aside: 1
        }
    );

    let (status, ticket) = ask(app, answers);
    assert_eq!(status, SiftStatus::Ok);
    assert_eq!(ask(app, answers).0, SiftStatus::Failed, "asked twice");
    settle(app);
    run_posted(posted);
    assert_eq!(answers.wait(ticket).status, SiftStatus::Ok);

    assert!(!root.join("installation.registry").exists());
    let kept: Vec<_> = std::fs::read_dir(&*root)
        .expect("listed")
        .map(|e| e.expect("entry").file_name().into_string().expect("text"))
        .filter(|n| n.starts_with("installation.registry.unreadable-"))
        .collect();
    assert_eq!(kept.len(), 1, "{kept:?}");
    assert_eq!(
        std::fs::read(root.join(&kept[0])).expect("kept"),
        b"not a registry"
    );
    assert_eq!(refusal(app).reason, SiftOpenRefusal::NONE);
    assert_eq!(unsafe { sift_shutdown(app) }, SiftStatus::Ok);
}
