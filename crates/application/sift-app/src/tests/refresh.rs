//! A token account's refresh, its polling across launches, and the conditions a poll that
//! cannot begin leaves behind.

use super::*;

mod credential_store;
mod sign_in_server;

/// An adapter whose provider honours exactly one access token, the way a provider honours
/// the one it issued last: any other is refused as expired.
struct Bearer {
    capabilities: Capabilities,
    presented: std::sync::Mutex<String>,
    honoured: &'static str,
    /// What the provider says of any other.
    refusal: sift_provider::adapter::Reason,
    asked: std::sync::Arc<std::sync::atomic::AtomicUsize>,
}

#[derive(Debug)]
struct Expired;

impl core::fmt::Display for Expired {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("the access token has expired")
    }
}

impl Bearer {
    fn answer<T>(&self, then: T) -> Result<T, Expired> {
        self.asked
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        if *self.presented.lock().expect("presented") == self.honoured {
            Ok(then)
        } else {
            Err(Expired)
        }
    }
}

impl sift_provider::adapter::Adapter for Bearer {
    type Error = Expired;
    fn capabilities(&self) -> &Capabilities {
        &self.capabilities
    }
    fn enumerate_folders(&self) -> Result<Vec<sift_provider::adapter::RemoteFolder>, Expired> {
        self.answer(Vec::new())
    }
    fn delta(
        &self,
        _: &sift_provider::adapter::RemoteFolderId,
        _: Option<&sift_provider::adapter::Cursor>,
    ) -> Result<sift_provider::adapter::Delta, Expired> {
        Err(Expired)
    }
    fn fetch_envelopes(
        &self,
        _: &[sift_provider::adapter::RemoteMessageId],
    ) -> Result<Vec<sift_provider::adapter::Envelope>, Expired> {
        Err(Expired)
    }
    fn structure(
        &self,
        _: &sift_provider::adapter::RemoteMessageId,
    ) -> Result<Vec<sift_provider::adapter::PartDescriptor>, Expired> {
        Err(Expired)
    }
    fn fetch_part(
        &self,
        _: &sift_provider::adapter::RemoteMessageId,
        _: &str,
    ) -> Result<Vec<u8>, Expired> {
        Err(Expired)
    }
    fn apply(
        &self,
        _: &[sift_provider::adapter::WireMutation],
    ) -> Result<Vec<sift_provider::adapter::MutationOutcome>, Expired> {
        Err(Expired)
    }
    fn watch(&self, _: &[sift_provider::adapter::RemoteFolderId]) -> Result<(), Expired> {
        Ok(())
    }
    fn search(
        &self,
        _: &[sift_provider::adapter::SearchTerm],
        _: usize,
    ) -> Result<Vec<sift_provider::adapter::RemoteMessageId>, Expired> {
        Err(Expired)
    }
    fn classify(&self, _: &Expired) -> sift_provider::adapter::Failure {
        sift_provider::adapter::Failure::CredentialRefused
    }
    fn reason(&self, _: &Expired) -> sift_provider::adapter::Reason {
        self.refusal
    }
    fn present_credential(&self, secret: &str) {
        secret.clone_into(&mut self.presented.lock().expect("presented"));
    }
}

struct Expiry {
    app: App,
    polls: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    refreshes: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    id: AccountId,
}

/// A token account, signed in an hour ago: the keychain holds the pair it was given then,
/// the adapter still presents that access token, and the provider no longer honours it.
/// The token endpoint answers a refresh with `status` and `body`.
fn an_hour_after_sign_in(status: u16, body: &'static str) -> Expiry {
    let expired = sift_provider::adapter::Reason::CredentialRejected;
    refused_an_hour_after_sign_in(expired, status, body)
}

/// The same, where the provider gives `refusal` as its reason.
fn refused_an_hour_after_sign_in(
    refusal: sift_provider::adapter::Reason,
    status: u16,
    body: &'static str,
) -> Expiry {
    let kind = authorize::offered(|_| true)
        .next()
        .expect("the register has a kind added through a browser")
        .kind;
    let mut app = App::new();
    app.broker =
        sift_credentials::oauth::Broker::new(Credentials(std::sync::Arc::new(Keys::default())));
    app.configure_oauth_clients(&format!("{kind}=a-client"));
    let refreshes = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counted = refreshes.clone();
    app.token_transport = std::sync::Arc::new(move |_| {
        Ok(Box::new(TokenEndpoint {
            status,
            body,
            asked: counted.clone(),
        })
            as Box<dyn sift_provider::transport::Transport + Send>)
    });
    let polls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let adapter = Bearer {
        capabilities: authorize::replayed().capabilities().clone(),
        presented: std::sync::Mutex::new("expired-at".to_owned()),
        honoured: "fresh-at",
        refusal,
        asked: polls.clone(),
    };
    let id = app
        .add_account_of_kind("work", Box::new(adapter), kind.as_str())
        .expect("added");
    app.broker
        .store_pair(
            id,
            &sift_credentials::refresh::Pair {
                access: "expired-at".into(),
                refresh: "the-refresh-token".into(),
            },
        )
        .expect("stored");
    Expiry {
        app,
        polls,
        refreshes,
        id,
    }
}

fn count(n: &std::sync::Arc<std::sync::atomic::AtomicUsize>) -> usize {
    n.load(std::sync::atomic::Ordering::Relaxed)
}

#[test]
fn a_poll_with_an_expired_token_refreshes_once_and_syncs() {
    // #240: the access token expires about an hour after sign-in, and the app used to
    // refresh only on reconnect — so every poll after that failed until a restart.
    let mut e = an_hour_after_sign_in(200, r#"{"access_token":"fresh-at"}"#);
    let mut report = TickReport::default();
    App::perform_held(&mut e.app, &Due::Sync(e.id), &mut report);

    assert_eq!(report.failures, Vec::new(), "the poll failed");
    assert_eq!(report.synced, vec!["work".to_owned()]);
    assert_eq!(count(&e.refreshes), 1, "not exactly one refresh");
    assert_eq!(count(&e.polls), 2, "the refused walk and exactly one retry");
    assert_eq!(
        e.app.condition_of("work").expect("open"),
        AccountCondition::Healthy
    );
    // D-88: the new pair is the keychain's, the refresh token kept where the provider
    // did not rotate it, and the superseded pair gone once the new one has worked.
    use sift_credentials::store::{CredentialStore as _, Item};
    let keys = e.app.broker.store();
    assert_eq!(keys.read(e.id, Item::Access).expect("access"), "fresh-at");
    assert_eq!(
        keys.read(e.id, Item::Refresh).expect("refresh"),
        "the-refresh-token"
    );
    assert!(keys.read(e.id, Item::SupersededAccess).is_err());

    // And the next poll presents the renewed token without asking again.
    App::perform_held(&mut e.app, &Due::Sync(e.id), &mut report);
    assert_eq!(
        count(&e.refreshes),
        1,
        "refreshed a token that was still good"
    );
    assert_eq!(count(&e.polls), 3);
}

#[test]
fn a_refresh_the_provider_denies_needs_authentication_and_is_not_asked_again() {
    // FR-2: a grant the provider says is gone is a prompt, not a silent stall.
    let mut e = an_hour_after_sign_in(
        400,
        r#"{"error":"invalid_grant","error_description":"Token has been revoked."}"#,
    );
    let why = e
        .app
        .sync("work", 1)
        .expect_err("synced on a revoked grant");
    assert!(why.contains("could not be renewed"), "{why}");
    assert_eq!(count(&e.refreshes), 1);
    assert_eq!(count(&e.polls), 1, "retried without a new credential");
    assert_eq!(
        e.app.condition_of("work").expect("open"),
        AccountCondition::NeedsAuthentication
    );
    // A denied grant is denied again on every try; a minute later nothing is sent to the
    // token endpoint.
    let _ = e.app.sync("work", 1);
    assert_eq!(count(&e.refreshes), 1, "a denied grant was presented again");
}

#[test]
fn a_refresh_that_fails_for_the_network_latches_nothing_and_is_tried_next_poll() {
    // D-88: a captive portal's page is not a denial, and NFR-34's cascade is what a
    // lenient reading of it would start.
    let mut e = an_hour_after_sign_in(200, "<html>Sign in to the hotel wifi</html>");
    assert!(e.app.sync("work", 1).is_err());
    assert_eq!(
        e.app.condition_of("work").expect("open"),
        AccountCondition::Healthy,
        "a transient refresh failure latched the account"
    );
    let _ = e.app.sync("work", 1);
    assert_eq!(count(&e.refreshes), 2, "the next poll did not try again");
}

#[test]
fn a_signed_in_account_is_polled_and_synced_on_every_launch_after_the_first() {
    // The session that signed in synced, and every launch after it wrote nothing at
    // all for the account. The pair was stored under a sequential identity and the account
    // registered under a random one, so no later launch could find it.
    let i = Installation::new("synced");
    let id = i.sign_in();
    use sift_credentials::store::{CredentialStore as _, Item};
    assert_eq!(
        i.keys
            .read(id, Item::Refresh)
            .expect("the pair is the account's"),
        "the-refresh-token"
    );

    // The sign-in's own code exchange went to the same endpoint.
    i.refreshes.store(0, std::sync::atomic::Ordering::Relaxed);
    let mut app = i.launch(&i.configured(), 200, r#"{"access_token":"fresh-at"}"#);
    let before = i.log().len();
    let report = i.poll(&mut app);

    assert_eq!(report.failures, Vec::new(), "the scheduled poll failed");
    assert_eq!(report.synced, vec!["Work".to_owned()]);
    assert_eq!(count(&i.refreshes), 1, "reconnecting did not refresh");
    assert_eq!(
        i.connected
            .lock()
            .expect("connected")
            .last()
            .map(String::as_str),
        Some("fresh-at"),
        "the adapter was not given the refreshed token"
    );
    let lines = i.sync_lines(id, before);
    assert!(
        lines.iter().any(|l| l.contains(" outcome=ok ")),
        "no sync line for the restored account: {lines:?}"
    );
    assert_eq!(
        app.condition_of("Work").expect("open"),
        AccountCondition::Healthy
    );
}

/// Every way a restored account's poll can stop before it walks anything writes a sync
/// line with a fixed reason, and leaves the account in the condition that says so.
#[test]
fn a_poll_that_cannot_begin_says_why_and_what_the_account_needs() {
    struct Case {
        tag: &'static str,
        /// The bundle's clients, or `None` for the configured one.
        clients: Option<&'static str>,
        status: u16,
        body: &'static str,
        /// Applied to the launch and its keychain before the poll.
        before: fn(&Installation, &mut App, AccountId),
        line: &'static str,
        condition: AccountCondition,
    }
    fn nothing(_: &Installation, _: &mut App, _: AccountId) {}
    let granted = r#"{"access_token":"fresh-at"}"#;
    let cases = [
        Case {
            tag: "no-client",
            clients: Some(""),
            status: 200,
            body: granted,
            before: nothing,
            line: " outcome=non_transient reason=no_client ",
            condition: AccountCondition::Degraded,
        },
        Case {
            tag: "no-credentials",
            clients: None,
            status: 200,
            body: granted,
            before: |i, _, id| {
                use sift_credentials::store::CredentialStore as _;
                i.keys.erase(id).expect("erased");
            },
            line: " outcome=non_transient reason=no_credentials ",
            condition: AccountCondition::NeedsAuthentication,
        },
        Case {
            tag: "store-refused",
            clients: None,
            status: 200,
            body: granted,
            before: |i, _, _| {
                i.keys
                    .refusing
                    .store(true, std::sync::atomic::Ordering::Relaxed);
            },
            line: " outcome=transient reason=credential_store ",
            condition: AccountCondition::StorageUnavailable,
        },
        Case {
            tag: "refresh-denied",
            clients: None,
            status: 400,
            body: r#"{"error":"invalid_grant"}"#,
            before: nothing,
            line: " outcome=non_transient reason=refresh_failed ",
            condition: AccountCondition::NeedsAuthentication,
        },
        Case {
            tag: "refresh-transient",
            clients: None,
            status: 200,
            body: "<html>Sign in to the hotel wifi</html>",
            before: nothing,
            line: " outcome=transient reason=refresh_failed ",
            // D-88: nothing but a well-formed denial latches.
            condition: AccountCondition::Healthy,
        },
        Case {
            tag: "token-transport",
            clients: None,
            status: 200,
            body: granted,
            before: |_, app, _| {
                app.token_transport = std::sync::Arc::new(|_| Err("no trust store".to_owned()));
            },
            line: " outcome=transient reason=token_transport ",
            condition: AccountCondition::Healthy,
        },
        Case {
            tag: "connect",
            clients: None,
            status: 200,
            body: granted,
            before: |_, app, _| {
                app.bearer = std::sync::Arc::new(|_, _| Err("no trust store".to_owned()));
            },
            line: " outcome=transient reason=connect_failed ",
            condition: AccountCondition::Healthy,
        },
        Case {
            tag: "paused",
            clients: None,
            status: 200,
            body: granted,
            before: |_, app, _| {
                app.set_account_setting("Work", "sync.paused", "true")
                    .expect("paused");
            },
            line: " outcome=skipped reason=paused ",
            condition: AccountCondition::PausedByUser,
        },
        Case {
            tag: "busy",
            clients: None,
            status: 200,
            body: granted,
            before: |_, app, _| app.account("Work").expect("open").lent = true,
            line: " outcome=skipped reason=busy ",
            condition: AccountCondition::Healthy,
        },
    ];
    for case in cases {
        let i = Installation::new(case.tag);
        let id = i.sign_in();
        let clients = case.clients.map_or_else(|| i.configured(), str::to_owned);
        let mut app = i.launch(&clients, case.status, case.body);
        (case.before)(&i, &mut app, id);
        let before = i.log().len();
        let report = i.poll(&mut app);

        assert!(report.synced.is_empty(), "{}: synced", case.tag);
        let lines = i.sync_lines(id, before);
        assert!(
            lines.iter().any(|l| l.contains(case.line)),
            "{}: expected `{}` in {lines:?}",
            case.tag,
            case.line
        );
        // NFR-55: a class and a name — never the sentence, which names the account.
        assert!(
            lines
                .iter()
                .all(|l| !l.contains("Work")
                    && sift_observe::log::line_is_permitted(&format!("{l}\n"))),
            "{}: {lines:?}",
            case.tag
        );
        assert_eq!(
            app.condition_of("Work").expect("open"),
            case.condition,
            "{}",
            case.tag
        );
    }
}

#[test]
fn an_account_this_build_has_no_adapter_for_is_degraded_and_says_so() {
    let i = Installation::new("unknown-kind");
    let id = {
        let mut app = i.launch(&i.configured(), 200, "");
        app.add_account_of_kind("Later", authorize::replayed(), "some-future-provider")
            .expect("added")
    };
    let mut app = i.launch(&i.configured(), 200, "");
    let before = i.log().len();
    let _ = i.poll(&mut app);
    let lines = i.sync_lines(id, before);
    assert!(
        lines
            .iter()
            .any(|l| l.contains(" outcome=non_transient reason=unknown_kind ")),
        "{lines:?}"
    );
    assert_eq!(
        app.condition_of("Later").expect("open"),
        AccountCondition::Degraded
    );
}

#[test]
fn a_condition_set_by_a_poll_that_could_not_begin_clears_when_one_does() {
    let i = Installation::new("clears");
    let id = i.sign_in();
    i.keys
        .refusing
        .store(true, std::sync::atomic::Ordering::Relaxed);
    let mut app = i.launch(&i.configured(), 200, r#"{"access_token":"fresh-at"}"#);
    let _ = i.poll(&mut app);
    assert_eq!(
        app.condition_of("Work").expect("open"),
        AccountCondition::StorageUnavailable
    );

    // The keychain unlocks; the next fire reaches the account and it is healthy again.
    i.keys
        .refusing
        .store(false, std::sync::atomic::Ordering::Relaxed);
    let before = i.log().len();
    let report = i.poll(&mut app);
    assert_eq!(report.synced, vec!["Work".to_owned()]);
    assert!(
        i.sync_lines(id, before)
            .iter()
            .any(|l| l.contains(" outcome=ok "))
    );
    assert_eq!(
        app.condition_of("Work").expect("open"),
        AccountCondition::Healthy
    );
}

#[test]
fn a_sign_in_whose_account_cannot_be_created_leaves_no_pair_behind() {
    let i = Installation::new("no-orphan");
    let mut app = i.launch(
        &i.configured(),
        200,
        r#"{"access_token":"at","refresh_token":"rt"}"#,
    );
    app.add_account_of_kind("Work", authorize::replayed(), REPLAYED_KIND)
        .expect("the label is taken");
    let held = i.keys.keys.0.lock().expect("keys").len();
    let url = authorize::begin(&mut app.broker, i.kind, CLIENT, true, 0).expect("began");
    let state = sift_provider::oauth::callback_parameter(&url, "state").expect("state");
    let callback = format!("{}?state={state}&code=c", authorize::redirect_uri(CLIENT));
    assert!(
        app.complete_authorization("Work", i.kind, CLIENT, &callback, 0)
            .is_err()
    );
    assert_eq!(
        i.keys.keys.0.lock().expect("keys").len(),
        held,
        "a pair was stored for an account that was never created"
    );
}
