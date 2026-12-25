//! #437 — a token pair granted for an account whose removal is under way, or over.

use super::*;
use sift_credentials::store::Item;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};

/// The application as two lanes share it.
struct Shared(Arc<Mutex<App>>);

impl Locked for Shared {
    fn with<R>(&mut self, step: impl FnOnce(&mut App) -> R) -> Option<R> {
        Some(step(&mut self.0.lock().expect("app")))
    }
}

/// The removal's hold: `midway` runs between erasing the sign-in and recording the removal,
/// and where `refused`, the recording is what refuses.
struct Removing<F> {
    app: Shared,
    midway: Option<F>,
    refused: bool,
}

impl<F: FnOnce()> Locked for Removing<F> {
    fn with<R>(&mut self, step: impl FnOnce(&mut App) -> R) -> Option<R> {
        if let Some(midway) = self.midway.take() {
            midway();
            if self.refused {
                return None;
            }
        }
        self.app.with(step)
    }
}

/// A token endpoint that says it was asked, and grants a rotated pair once told to.
struct Grants {
    asked: Sender<()>,
    grant: Receiver<()>,
}

impl sift_provider::transport::Transport for Grants {
    fn exchange(
        &mut self,
        _: &sift_provider::transport::Request<'_>,
    ) -> Result<sift_provider::transport::Response, sift_provider::transport::TransportError> {
        self.asked.send(()).expect("the test is listening");
        self.grant.recv().expect("the test grants");
        Ok(sift_provider::transport::Response::ok(
            br#"{"access_token":"rotated-at","refresh_token":"rotated-rt"}"#,
        ))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Arrives {
    /// The removal has begun, and has erased nothing.
    BeforeTheErasure,
    /// The sign-in is erased, and the removal is not over.
    DuringIt,
    /// The removal is over, or was refused and the account is listed again.
    AfterIt,
}

/// What asks for a new pair.
#[derive(Debug, Clone, Copy)]
enum Asks {
    Reconnect,
    MidRunRefresh,
}

/// Removes an account whose request for a new pair is out, and hands back what the credential
/// store holds of its sign-in, with the application.
fn remove_while_asking(
    asks: Asks,
    arrives: Arrives,
    refused: bool,
) -> (Vec<(Item, String)>, Installation, Arc<Mutex<App>>) {
    let i = Installation::new(&format!("grant-{asks:?}-{arrives:?}-{refused}"));
    let id = i.sign_in();
    let mut app = i.launch(&i.configured(), 200, "");
    let ((asked, was_asked), (grant, granted)) = (channel(), channel());
    let endpoint = Mutex::new(Some(Grants {
        asked,
        grant: granted,
    }));
    app.token_transport = Arc::new(move |_| {
        let once = endpoint.lock().expect("endpoint").take();
        Ok(Box::new(once.expect("asked for one pair"))
            as Box<dyn sift_provider::transport::Transport + Send>)
    });
    let app = Arc::new(Mutex::new(app));

    let mut lane = Shared(app.clone());
    let job = std::thread::spawn(move || match asks {
        // Whether it reached the account is the removal's to decide, and asserted below.
        Asks::Reconnect => drop(App::reconnect_held(&mut lane, "Work").expect("shared")),
        Asks::MidRunRefresh => drop(App::refresh_held(&mut lane, id)),
    });
    was_asked.recv().expect("asked");
    let forgetting = app
        .lock()
        .expect("app")
        .begin_forget("Work")
        .expect("begun");

    let mut answer = Some(move || {
        grant.send(()).expect("still asking");
        job.join().expect("the job ended");
    });
    if arrives == Arrives::BeforeTheErasure {
        answer.take().expect("once")();
    }
    let during = (arrives == Arrives::DuringIt).then(|| answer.take().expect("once"));
    let mut removing = Removing {
        app: Shared(app.clone()),
        midway: Some(|| {
            if let Some(answer) = during {
                answer();
            }
        }),
        refused,
    };
    let removed = App::complete_forget_held(&mut removing, forgetting);
    assert_eq!(removed.is_err(), refused);
    if let Some(answer) = answer {
        answer();
    }

    let held = Item::ALL
        .iter()
        .filter_map(|item| Some((*item, i.keys.read(id, *item).ok()?)))
        .collect();
    (held, i, app)
}

const EVERY: [Arrives; 3] = [
    Arrives::BeforeTheErasure,
    Arrives::DuringIt,
    Arrives::AfterIt,
];

#[test]
fn a_pair_granted_for_a_removed_account_is_not_left_in_the_credential_store() {
    for asks in [Asks::Reconnect, Asks::MidRunRefresh] {
        for arrives in EVERY {
            let (held, _i, app) = remove_while_asking(asks, arrives, false);
            assert_eq!(held, [], "{asks:?} {arrives:?}");
            assert!(app.lock().expect("app").account_names().is_empty());
        }
    }
}

#[test]
fn an_account_that_comes_back_can_sign_in_with_the_pair_granted_meanwhile() {
    // The provider rotated the grant, so the pair it superseded signs in to nothing.
    for asks in [Asks::Reconnect, Asks::MidRunRefresh] {
        for arrives in EVERY {
            // Before the erasure the pair was the account's, and went with the sign-in.
            if arrives == Arrives::BeforeTheErasure {
                continue;
            }
            let (held, i, app) = remove_while_asking(asks, arrives, true);
            let pair = |item| {
                held.iter()
                    .find(|(i, _)| *i == item)
                    .map(|(_, v)| v.as_str())
            };
            assert_eq!(
                pair(Item::Refresh),
                Some("rotated-rt"),
                "{asks:?} {arrives:?}"
            );
            assert_eq!(
                pair(Item::Access),
                Some("rotated-at"),
                "{asks:?} {arrives:?}"
            );
            {
                let mut app = app.lock().expect("app");
                assert!(!app.account("Work").expect("listed").lent);
                assert_eq!(
                    app.condition_of("Work").expect("listed"),
                    AccountCondition::Healthy
                );
            }
            drop(app);
            // And the next launch signs in with it.
            let mut app = i.launch(&i.configured(), 200, r#"{"access_token":"fresh-at"}"#);
            app.reconnect("Work").expect("signed in");
        }
    }
}
