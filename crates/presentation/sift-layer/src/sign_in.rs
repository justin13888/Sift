//! Adding an account: the providers on offer, the browser's authorization (D-36) and the
//! sign-in by password (FR-1).

use sift_app::signin::ServerCheck;
use sift_foundation::identity::AccountId;

use crate::accounts::AccountAnswer;
use crate::jobs::rearm_accounts;
use crate::layer::{Held, Layer};
use crate::post::{Task, post};
use crate::work::{AccountRequest, Job};
use crate::{Failed, now_millis};

/// One way of adding an account.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Provider {
    /// The register's opaque kind, to hand back. **Never drawn and never branched on** (D-12).
    pub kind: &'static str,
    /// What to look the drawn name up by.
    pub display_key: &'static str,
    /// Whether the scheme this provider's callback arrives on is one the shell's bundle claims
    /// — D-71. A kind it is not cannot be completed.
    pub scheme_registered: bool,
    /// Whether it is added with a server, a user name and a password rather than in a browser.
    pub takes_password: bool,
}

/// How a sign-in by password ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SignedIn {
    /// The server accepted it and the account is added, under the address the server gave.
    Added { account: AccountId, address: String },
    /// What the server said, or why it could not be asked.
    Refused(ServerCheck),
    /// The server accepted it and it could not be kept.
    NotStored,
}

impl Layer {
    /// The URI scheme `kind`'s authorization callback comes back on — D-36 and D-109. Empty
    /// where no client is configured for it.
    ///
    /// # Errors
    /// The session is poisoned.
    pub fn callback_scheme(&self, kind: &str) -> Result<String, Failed> {
        Ok(self
            .locked()?
            .app()
            .oauth_client(kind)
            .filter(|client| !client.is_empty())
            .map(sift_foundation::identifiers::callback_scheme_for)
            .unwrap_or_default())
    }

    /// Every kind of account a shell may offer to add: the ones authorized in a browser that a
    /// client is configured for, then the ones added with a password.
    ///
    /// # Errors
    /// The session is poisoned.
    pub fn providers(&self) -> Result<Vec<Provider>, Failed> {
        let session = self.locked()?;
        let app = session.app();
        Ok(
            sift_app::authorize::offered(|kind| app.oauth_client(kind).is_some())
                .map(|d| Provider {
                    kind: d.kind.as_str(),
                    display_key: d.display_key,
                    scheme_registered: app
                        .oauth_client(d.kind.as_str())
                        .is_some_and(|client| app.scheme_is_registered(client)),
                    takes_password: false,
                })
                .chain(sift_app::authorize::password_kinds().map(|d| Provider {
                    kind: d.kind.as_str(),
                    display_key: d.display_key,
                    scheme_registered: false,
                    takes_password: true,
                }))
                .collect(),
        )
    }

    /// Begin a browser's authorization, and answer the address to open.
    ///
    /// # Errors
    /// The kind is not one this build knows, no client is configured for it, or its scheme is
    /// not one the shell claims.
    pub fn begin_authorization(&self, kind: &str) -> Result<String, Failed> {
        let kind = sift_app::authorize::kind(kind).ok_or(Failed)?;
        let (client_id, url) = {
            let mut session = self.locked()?;
            let app = session.app_mut();
            let client_id = app.oauth_client(kind.as_str()).ok_or(Failed)?.to_owned();
            let registered = app.scheme_is_registered(&client_id);
            let url = sift_app::authorize::begin(
                &mut app.broker,
                kind,
                &client_id,
                registered,
                now_millis(),
            )
            .map_err(|_| Failed)?;
            (client_id, url)
        };
        let mut flows = self.flows.lock()?;
        flows.kind = Some(kind);
        flows.client_id = client_id;
        Ok(url)
    }

    /// Complete the authorization in progress with the callback the registered scheme
    /// delivered.
    ///
    /// # Errors
    /// No authorization is in progress, or the layer is shutting down.
    pub fn request_authorization(
        &self,
        callback: String,
        display_name: String,
        answer: impl FnOnce(u64, AccountAnswer) + Send + 'static,
    ) -> Result<u64, Failed> {
        // The kind and client the flow was **begun** with. The broker matches the callback
        // to its flow by state; these say which provider's token endpoint that flow's code
        // is redeemed at, and which kind the account is recorded as.
        let (kind, client_id) = {
            let flows = self.flows.lock()?;
            let kind = flows.kind.ok_or(Failed)?;
            if flows.client_id.is_empty() {
                return Err(Failed);
            }
            (kind, flows.client_id.clone())
        };
        self.ask_worker(
            AccountRequest::Authorize {
                callback,
                display_name,
                kind,
                client_id,
            },
            answer,
        )
    }

    /// Ask a server whether it accepts a password, and add the account it does (#248).
    ///
    /// A newer sign-in or [`Layer::cancel_sign_in`] withdraws `answer`, which is then never
    /// called, and adds nothing.
    ///
    /// # Errors
    /// The kind is not one added with a password, the server address or the name is not
    /// usable, or the layer is shutting down.
    pub fn add_password_account(
        &self,
        kind: &str,
        server: &str,
        username: &str,
        password: &str,
        display_name: &str,
        answer: impl FnOnce(SignedIn) + Send + 'static,
    ) -> Result<(), Failed> {
        let kind = sift_app::authorize::kind(kind).ok_or(Failed)?;
        // Read and refused under the session, which is store work and no round trip.
        let sign_in = self.locked()?.app().prepare_password_account(
            display_name,
            kind,
            server,
            username,
            password,
        )?;
        {
            let mut pending = self.sign_in.lock()?;
            pending.generation += 1;
            let generation = pending.generation;
            pending.request = Some((generation, sign_in));
            pending.sink = Some((generation, Box::new(answer)));
            pending.done = None;
        }
        self.dispatch(Job::SignIn).then_some(()).ok_or(Failed)
    }

    /// Withdraw the sign-in in progress: nothing is added, and nothing is answered.
    ///
    /// # Errors
    /// The sign-in is poisoned.
    pub fn cancel_sign_in(&self) -> Result<(), Failed> {
        let mut pending = self.sign_in.lock()?;
        pending.generation += 1;
        pending.request = None;
        pending.sink = None;
        pending.done = None;
        Ok(())
    }

    /// Another account that is the same mailbox as `label`'s, by label — empty where there is
    /// none.
    ///
    /// # Errors
    /// No account is under that label.
    pub fn same_mailbox(&self, label: &str) -> Result<String, Failed> {
        let session = self.locked()?;
        let app = session.app();
        if !app.accounts().any(|(n, _)| n == label) {
            return Err(Failed);
        }
        Ok(app
            .same_mailbox(label)
            .into_iter()
            .next()
            .unwrap_or_default())
    }
}

/// A browser sign-in's completion, on the worker.
pub(crate) fn authorize_now(
    layer: &Layer,
    callback: &str,
    display_name: &str,
    kind: sift_app::authorize::ProviderKind,
    client_id: &str,
) -> Result<AccountId, Failed> {
    // One call, so the token pair is stored under the identity the account is recorded under.
    // Held for its two store steps, and let go of across the exchange (#271).
    let id = sift_app::App::complete_authorization_held(
        &mut Held::new(layer),
        display_name,
        kind,
        client_id,
        callback,
        now_millis(),
    )
    .map_err(|_| Failed)?;
    // The flow is spent. A verifier that outlived its exchange would be one a second callback
    // could be replayed against.
    if let Ok(mut flows) = layer.flows.lock() {
        flows.kind = None;
        flows.client_id.clear();
    }
    // A real account is the one that most needs polling, and it is added here rather than
    // through the replayed path — so without this the first account a person ever connects
    // would be the one the wheel never learned about.
    layer.while_live(|| rearm_accounts(layer));
    Ok(id)
}

/// FR-1's sign-in, on the worker: ask the server, add the account it accepted, and hop the
/// answer to the shell's loop (#248).
///
/// **The round trip is made with the application released** — D-122 — so a gesture on the
/// shell's loop meanwhile waits for nothing. The add that follows is store work, taken under
/// the session and under the sign-in's own lock, so a cancellation either comes first and
/// nothing is added, or comes after and finds the account already there.
pub(crate) fn sign_in_now(layer: &Layer) {
    let Some((generation, sign_in)) = layer
        .sign_in
        .lock()
        .ok()
        .and_then(|mut pending| pending.request.take())
    else {
        return;
    };
    let answer = match sign_in.check() {
        Err(check) => SignedIn::Refused(check),
        Ok(checked) => {
            let address = checked.address().unwrap_or_default().to_owned();
            let added = {
                let Ok(pending) = layer.sign_in.lock() else {
                    return;
                };
                // Superseded or cancelled while the server was asked: the person has moved
                // on, so nothing is added and nothing is stored.
                if pending.generation != generation {
                    return;
                }
                layer.session.lock().ok().and_then(|mut session| {
                    session.app_mut().add_checked_password_account(checked).ok()
                })
            };
            match added {
                Some(id) => {
                    // A real account is the one that most needs polling (see the sign-in by
                    // browser). The wheel is armed through the shell, so only while it is here.
                    layer.while_live(|| rearm_accounts(layer));
                    SignedIn::Added {
                        account: id,
                        address,
                    }
                }
                None => SignedIn::NotStored,
            }
        }
    };
    if let Ok(mut pending) = layer.sign_in.lock() {
        if pending.generation != generation {
            return;
        }
        pending.done = Some((generation, answer));
    }
    layer.while_live(|| {
        post(layer, Task::SignedIn);
    });
}

/// Hand a sign-in's answer to the shell that asked, if it is still the current one. Taken
/// whole and the lock released before the callback, for the reason
/// [`deliver`](crate::announce::deliver) gives.
pub(crate) fn deliver_sign_in(layer: &Layer) {
    let (answer, sink) = {
        let Ok(mut pending) = layer.sign_in.lock() else {
            return;
        };
        let Some((generation, answer)) = pending.done.take() else {
            return;
        };
        let Some((_, sink)) = pending.sink.take_if(|(g, _)| *g == generation) else {
            return;
        };
        (answer, sink)
    };
    sink(answer);
}
