use super::*;

#[test]
fn the_callback_scheme_a_shell_is_given_is_the_one_the_flow_declares() {
    // D-17: one derivation. A shell that computed this itself would be a second answer to
    // the question of which scheme a provider accepts, and the two would drift the first
    // time a provider changed its mind — silently, because the symptom is a browser page
    // the user reaches *after* granting consent.
    let kind = kinds()[0];
    for client in [DERIVED_CLIENT, OWN_CLIENT] {
        let app = start_configured(&format!("{kind}={client}"), "");
        let scheme = scheme_of(app, kind);
        assert_eq!(
            scheme,
            sift_foundation::identifiers::callback_scheme_for(client)
        );
        // And it is the prefix of the redirect the authorization URL actually carries, so
        // a shell registering this scheme registers the address the provider will use.
        assert!(
            sift_app::authorize::redirect_uri(client).starts_with(&format!("{scheme}:")),
            "{scheme} is not what the redirect is built from"
        );
        assert_eq!(unsafe { sift_shutdown(app) }, SiftStatus::Ok);
    }
}

#[test]
fn a_bundle_that_does_not_claim_the_scheme_cannot_begin_an_authorization() {
    // **This is the bug.** The shell used to pass a hardcoded `true` here, so a bundle
    // shipped without the derived scheme still opened a browser, and the user granted
    // consent and came back to a page saying no application would open the address.
    let kind = kinds()[0];
    let app = start_configured(&format!("{kind}={DERIVED_CLIENT}"), "net.justinchung.sift");
    assert_eq!(
        begin(app, kind),
        Err(SiftStatus::Failed),
        "an authorization began against a scheme the bundle does not claim"
    );
    assert_eq!(unsafe { sift_shutdown(app) }, SiftStatus::Ok);
}

#[test]
fn the_same_bundle_claiming_the_derived_scheme_may_begin_one() {
    // The other half, so the refusal above is the check working rather than the flow
    // being broken for some unrelated reason.
    let kind = kinds()[0];
    let app = start_configured(
        &format!("{kind}={DERIVED_CLIENT}"),
        &format!("net.justinchung.sift\n{DERIVED_SCHEME}"),
    );
    let url = begin(app, kind).expect("it begins");
    assert!(
        url.contains("code_challenge") && !url.contains("client_secret"),
        "{url}"
    );
    assert_eq!(unsafe { sift_shutdown(app) }, SiftStatus::Ok);
}

#[test]
fn a_build_with_no_client_configured_refuses_rather_than_asking_for_nothing() {
    // A build with no client runs against the recorded corpus and says so. Beginning an
    // authorization with an empty client identifier would produce an authorization URL a
    // provider rejects, which is a worse way to say the same thing.
    let app = start_configured("", "net.justinchung.sift");
    assert!(
        providers(app).is_empty(),
        "a kind with no client was offered"
    );
    for kind in kinds() {
        assert_eq!(scheme_of(app, kind), "");
        assert_eq!(begin(app, kind), Err(SiftStatus::Failed));
    }
    assert_eq!(unsafe { sift_shutdown(app) }, SiftStatus::Ok);
}

#[test]
fn two_kinds_with_two_clients_resolve_independently() {
    // #57's acceptance, at the boundary: each kind begins against its own client, its own
    // authorization endpoint and its own callback scheme, and neither borrows the other's.
    let all = kinds();
    assert!(all.len() >= 2, "this needs two kinds: {all:?}");
    let (a, b) = (all[0], all[1]);
    let app = start_configured(
        &format!("{a}={DERIVED_CLIENT}\n{b}={OWN_CLIENT}\nnot-a-kind=ignored"),
        &format!("net.justinchung.sift\n{DERIVED_SCHEME}"),
    );

    let offered = providers(app);
    let offered_kinds: Vec<&str> = offered.iter().map(|(k, _, _)| k.as_str()).collect();
    assert_eq!(
        offered_kinds,
        vec![a, b],
        "the register's order, and nothing else"
    );
    assert!(offered.iter().all(|(_, _, registered)| *registered));
    assert_ne!(offered[0].1, offered[1].1, "one display key per kind");

    assert_eq!(scheme_of(app, a), DERIVED_SCHEME);
    assert_eq!(scheme_of(app, b), "net.justinchung.sift");

    let url_a = begin(app, a).expect("the first kind begins");
    let url_b = begin(app, b).expect("the second kind begins");
    let host = |url: &str| url.split('/').nth(2).unwrap_or_default().to_owned();
    assert_ne!(host(&url_a), host(&url_b), "{url_a}\n{url_b}");
    assert!(
        url_a.contains(&format!("client_id={DERIVED_CLIENT}")),
        "{url_a}"
    );
    assert!(
        url_b.contains(&format!("client_id={OWN_CLIENT}")),
        "{url_b}"
    );
    assert!(!url_b.contains(DERIVED_CLIENT), "{url_b}");
    // Each redirect is the one its own client requires.
    assert!(url_a.contains(DERIVED_SCHEME), "{url_a}");
    assert!(!url_b.contains(DERIVED_SCHEME), "{url_b}");

    // The flow remembers the kind it was begun for, which is what the callback is
    // completed against.
    // SAFETY: `app` is live until the shutdown below.
    let kind = unsafe { layer(app) }
        .expect("live")
        .flows
        .lock()
        .expect("unpoisoned")
        .kind
        .map(|k| k.as_str());
    assert_eq!(kind, Some(b));
    assert_eq!(unsafe { sift_shutdown(app) }, SiftStatus::Ok);
}

#[test]
fn a_kind_the_shell_invented_does_not_begin() {
    let a = kinds()[0];
    let app = start_configured(&format!("{a}={OWN_CLIENT}"), "net.justinchung.sift");
    assert_eq!(begin(app, "not-a-kind"), Err(SiftStatus::Failed));
    assert_eq!(begin(app, ""), Err(SiftStatus::Failed));
    // A registered kind with no client is refused as well, not begun with another's.
    let b = kinds()[1];
    assert_eq!(begin(app, b), Err(SiftStatus::Failed));
    assert_eq!(unsafe { sift_shutdown(app) }, SiftStatus::Ok);
}

#[test]
fn a_choice_whose_scheme_is_not_claimed_is_listed_and_says_so() {
    let a = kinds()[0];
    let app = start_configured(&format!("{a}={DERIVED_CLIENT}"), "net.justinchung.sift");
    assert_eq!(
        providers(app)
            .iter()
            .map(|(k, _, r)| (k.as_str(), *r))
            .collect::<Vec<_>>(),
        vec![(a, false)]
    );
    assert_eq!(unsafe { sift_shutdown(app) }, SiftStatus::Ok);
}

/// The choices added by password, as `(kind, display_key, scheme_registered)`.
fn password_providers(app: *mut SiftApp) -> Vec<(String, String, bool)> {
    let mut out = SiftRows::new(&[]);
    assert_eq!(unsafe { sift_providers(app, &raw mut out) }, SiftStatus::Ok);
    // SAFETY: the rows are held by the layer until the next call.
    unsafe { out.as_slice() }
        .iter()
        .filter(|row| row.takes_password != 0)
        .map(|row| {
            (
                unsafe { row.kind.as_str() }.expect("utf-8").to_owned(),
                unsafe { row.display_key.as_str() }
                    .expect("utf-8")
                    .to_owned(),
                row.scheme_registered != 0,
            )
        })
        .collect()
}

/// Sign-in answers, copied out of the callback the way a shell copies them.
pub(super) type SignIns = std::sync::Mutex<Vec<(u32, u128, String)>>;

extern "C" fn record_sign_in(
    context: *mut c_void,
    outcome: u32,
    account: SiftId,
    address: SiftStr<'_>,
) {
    // SAFETY: every test hands a leaked `SignIns` as the context.
    let answers = unsafe { &*(context as *const SignIns) };
    answers
        .lock()
        .expect("answers")
        .push((outcome, account.to_u128(), text(address)));
}

/// Begin a password sign-in, answering into `answers`.
pub(super) fn begin_password_account(
    app: *mut SiftApp,
    kind: &str,
    server: &str,
    username: &str,
    password: &str,
    label: &str,
    answers: &'static SignIns,
) -> SiftStatus {
    unsafe {
        sift_add_password_account(
            app,
            kind.as_ptr(),
            kind.len(),
            server.as_ptr(),
            server.len(),
            username.as_ptr(),
            username.len(),
            password.as_ptr(),
            password.len(),
            label.as_ptr(),
            label.len(),
            record_sign_in,
            core::ptr::from_ref(answers).cast_mut().cast(),
        )
    }
}

/// Sign in, wait for the worker, and return the one answer — or the refusal of what was
/// typed, where nothing was asked.
pub(super) fn add_password_account(
    app: *mut SiftApp,
    kind: &str,
    server: &str,
    username: &str,
    password: &str,
    label: &str,
) -> Result<(u32, u128, String), SiftStatus> {
    let answers: &'static SignIns = Box::leak(Box::default());
    let status = begin_password_account(app, kind, server, username, password, label, answers);
    if status != SiftStatus::Ok {
        return Err(status);
    }
    settle(app);
    let mut answers = answers.lock().expect("answers");
    assert_eq!(answers.len(), 1, "{answers:?}");
    Ok(answers.remove(0))
}

/// Put `connect` behind every server sign-in, where a test cannot reach a server.
fn connect_servers_with(app: *mut SiftApp, connect: sift_app::signin::ServerConnect) {
    unsafe { layer(app) }
        .expect("a live layer")
        .session
        .lock()
        .expect("session")
        .app_mut()
        .connect_servers_with(connect);
}

/// A server that answers its session: the register's recorded one.
pub(super) fn replayed_servers(app: *mut SiftApp) {
    connect_servers_with(
        app,
        std::sync::Arc::new(|descriptor, _, _, _| Ok(descriptor.replayed())),
    );
}

#[test]
fn a_kind_added_by_password_is_offered_with_no_client_and_no_callback() {
    // FR-1: such a kind needs no OAuth client to be offered, so a build with none still
    // lists it — after the browser sign-ins, in the register's order.
    let app = start_configured("", "net.justinchung.sift");
    let offered = password_providers(app);
    let expected: Vec<&str> = sift_app::authorize::password_kinds()
        .map(|d| d.kind.as_str())
        .collect();
    assert!(!expected.is_empty());
    assert_eq!(
        offered
            .iter()
            .map(|(k, _, _)| k.as_str())
            .collect::<Vec<_>>(),
        expected
    );
    assert!(offered.iter().all(|(_, _, registered)| !registered));
    // It is not a browser sign-in, and one is not begun for it.
    for kind in &expected {
        assert_eq!(begin(app, kind), Err(SiftStatus::Failed));
    }
    assert_eq!(unsafe { sift_shutdown(app) }, SiftStatus::Ok);
}

#[test]
fn an_account_added_by_password_is_listed_read_only_and_takes_a_new_password() {
    let app = start(run_inline, ignored_root());
    replayed_servers(app);
    let kind = password_providers(app)[0].0.clone();

    // HTTPS only, and a browser kind or an invented one is not added this way. Refused at
    // once, with nothing asked and no answer to come.
    for (kind, server) in [
        (kind.as_str(), "http://mail.example.com"),
        (kind.as_str(), ""),
        ("not-a-kind", "mail.example.com"),
    ] {
        assert_eq!(
            add_password_account(app, kind, server, "someone", "a-password", "home"),
            Err(SiftStatus::Failed),
            "{kind} {server}"
        );
    }
    if let Some(browser) = kinds().first() {
        assert_eq!(
            add_password_account(app, browser, "mail.example.com", "u", "p", "home"),
            Err(SiftStatus::Failed)
        );
    }
    assert!(
        accounts(app).is_empty(),
        "a refused sign-in added an account"
    );

    let (outcome, id, address) = add_password_account(
        app,
        &kind,
        "mail.example.com",
        "someone",
        "a-password",
        "home",
    )
    .expect("asked");
    assert_eq!(outcome, SIFT_SIGN_IN_ADDED);
    assert_ne!(id, 0);
    assert_eq!(address, "", "the recorded session states no address");
    let listed = accounts(app);
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].0, "home");
    assert_eq!(listed[0].1, kind);
    assert!(!listed[0].2, "D-110: it starts read-only");

    // The label is taken now, so a second sign-in under it is refused before asking.
    assert_eq!(
        add_password_account(app, &kind, "mail.example.com", "u", "p", "home"),
        Err(SiftStatus::Failed)
    );

    // #271: asked, not made — the write to the credential store is the worker's, and the
    // answer arrives through the callback.
    let password = "another-password";
    let answers: &'static AccountAnswers = Box::leak(Box::default());
    let set = |label: &str| {
        let mut ticket = 0;
        assert_eq!(
            unsafe {
                sift_request_set_password(
                    app,
                    label.as_ptr(),
                    label.len(),
                    password.as_ptr(),
                    password.len(),
                    heard_answer,
                    answers.context(),
                    &raw mut ticket,
                )
            },
            SiftStatus::Ok,
            "the call itself refused {label}"
        );
        answers.wait(ticket).status
    };
    assert_eq!(set("home"), SiftStatus::Ok);
    assert_eq!(set("nobody"), SiftStatus::Failed);
    assert_eq!(unsafe { sift_shutdown(app) }, SiftStatus::Ok);
}

/// A server whose every exchange fails as `reason` — classified as a throttle with
/// [`THROTTLED_FOR`]'s delay where the reason is one, and as transient otherwise.
pub(super) struct Failing(pub(super) sift_provider::adapter::Reason);

/// The delay [`Failing`] asks for when it throttles.
pub(super) const THROTTLED_FOR: u64 = 1_500;

#[derive(Debug)]
pub(super) struct Fault;

impl core::fmt::Display for Fault {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("fault")
    }
}

impl sift_provider::adapter::Adapter for Failing {
    type Error = Fault;
    fn capabilities(&self) -> &sift_provider::capability::Capabilities {
        static TABLE: std::sync::OnceLock<sift_provider::capability::Capabilities> =
            std::sync::OnceLock::new();
        TABLE.get_or_init(|| {
            sift_app::authorize::password_kinds()
                .next()
                .expect("a password kind")
                .replayed()
                .capabilities()
                .clone()
        })
    }
    fn enumerate_folders(&self) -> Result<Vec<sift_provider::adapter::RemoteFolder>, Fault> {
        Err(Fault)
    }
    fn delta(
        &self,
        _: &sift_provider::adapter::RemoteFolderId,
        _: Option<&sift_provider::adapter::Cursor>,
    ) -> Result<sift_provider::adapter::Delta, Fault> {
        Err(Fault)
    }
    fn fetch_envelopes(
        &self,
        _: &[sift_provider::adapter::RemoteMessageId],
    ) -> Result<Vec<sift_provider::adapter::Envelope>, Fault> {
        Err(Fault)
    }
    fn structure(
        &self,
        _: &sift_provider::adapter::RemoteMessageId,
    ) -> Result<Vec<sift_provider::adapter::PartDescriptor>, Fault> {
        Err(Fault)
    }
    fn fetch_part(
        &self,
        _: &sift_provider::adapter::RemoteMessageId,
        _: &str,
    ) -> Result<Vec<u8>, Fault> {
        Err(Fault)
    }
    fn fetch_source(
        &self,
        _: &sift_provider::adapter::RemoteMessageId,
    ) -> Result<Option<Vec<u8>>, Fault> {
        Err(Fault)
    }
    fn apply(
        &self,
        _: &[sift_provider::adapter::WireMutation],
    ) -> Result<Vec<sift_provider::adapter::MutationOutcome>, Fault> {
        Err(Fault)
    }
    fn watch(&self, _: &[sift_provider::adapter::RemoteFolderId]) -> Result<(), Fault> {
        Err(Fault)
    }
    fn search(
        &self,
        _: &[sift_provider::adapter::SearchTerm],
        _: usize,
    ) -> Result<Vec<sift_provider::adapter::RemoteMessageId>, Fault> {
        Err(Fault)
    }
    fn classify(&self, _: &Fault) -> sift_provider::adapter::Failure {
        if self.0 == sift_provider::adapter::Reason::Throttled {
            sift_provider::adapter::Failure::Throttled {
                retry_after_millis: THROTTLED_FOR,
            }
        } else {
            sift_provider::adapter::Failure::Transient
        }
    }
    fn reason(&self, _: &Fault) -> sift_provider::adapter::Reason {
        self.0
    }
    fn mailbox_address(&self) -> Result<Option<String>, Fault> {
        Err(Fault)
    }
}

/// #248: every way a server can fail a sign-in comes back through the callback as the
/// outcome the add window words, the account is not added, and no password is stored —
/// there is no account to store it under.
#[test]
fn a_sign_in_the_server_does_not_accept_answers_why_and_adds_nothing() {
    use sift_provider::{adapter::Reason, transport::Stage};
    let app = start(run_inline, ignored_root());
    let kind = password_providers(app)[0].0.clone();
    for (reason, outcome) in [
        (Reason::NameUnresolved, SIFT_SIGN_IN_NAME_UNRESOLVED),
        (Reason::Unreachable, SIFT_SIGN_IN_UNREACHABLE),
        (Reason::NoAnswer(Stage::Reset), SIFT_SIGN_IN_UNREACHABLE),
        (
            Reason::CertificateUntrusted,
            SIFT_SIGN_IN_CERTIFICATE_UNTRUSTED,
        ),
        (Reason::Status(404), SIFT_SIGN_IN_NOT_A_SERVER),
        (Reason::Malformed, SIFT_SIGN_IN_NOT_A_SERVER),
        (Reason::CredentialRejected, SIFT_SIGN_IN_PASSWORD_REFUSED),
        (Reason::Status(502), SIFT_SIGN_IN_SERVER_TROUBLE),
        (Reason::Unstated, SIFT_SIGN_IN_FAILED),
    ] {
        connect_servers_with(
            app,
            std::sync::Arc::new(move |_, _, _, _| Ok(Box::new(Failing(reason)))),
        );
        let answer = add_password_account(
            app,
            &kind,
            "mail.example.com",
            "someone",
            "a-password",
            "home",
        )
        .expect("what was typed is usable");
        assert_eq!(answer, (outcome, 0, String::new()), "{reason:?}");
        assert!(accounts(app).is_empty(), "{reason:?}: an account was added");
    }
    assert_eq!(unsafe { sift_shutdown(app) }, SiftStatus::Ok);
}

/// A sign-in cancelled while its server is being asked neither answers nor adds — the
/// person closed the window that asked.
#[test]
fn a_cancelled_sign_in_neither_answers_nor_adds() {
    let app = start(run_inline, ignored_root());
    let kind = password_providers(app)[0].0.clone();
    // The server answers only once the test says so, so the cancel lands while it is
    // being asked.
    let (go, wait) = std::sync::mpsc::channel::<()>();
    let wait = std::sync::Mutex::new(wait);
    connect_servers_with(
        app,
        std::sync::Arc::new(move |descriptor, _, _, _| {
            let _ = wait.lock().expect("wait").recv();
            Ok(descriptor.replayed())
        }),
    );
    let answers: &'static SignIns = Box::leak(Box::default());
    let status = begin_password_account(
        app,
        &kind,
        "mail.example.com",
        "someone",
        "a-password",
        "home",
        answers,
    );
    assert_eq!(status, SiftStatus::Ok);
    assert_eq!(unsafe { sift_cancel_sign_in(app) }, SiftStatus::Ok);
    go.send(()).expect("the worker is asking");
    settle(app);

    assert!(
        answers.lock().expect("answers").is_empty(),
        "a cancelled sign-in answered"
    );
    assert!(
        accounts(app).is_empty(),
        "a cancelled sign-in added its account"
    );
    assert_eq!(unsafe { sift_shutdown(app) }, SiftStatus::Ok);
}
