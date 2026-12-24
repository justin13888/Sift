use super::*;

/// The URI scheme this client's authorization callback comes back on — D-36 and D-109.
///
/// # Why a shell asks rather than derives
///
/// It is one rule, and it is not the obvious one: a provider that lets an application name its
/// own redirect gets Sift's scheme, and one that does not — Google's iOS/macOS client type is
/// the case that forced this — accepts exactly one, the client identifier reversed. D-17 exists
/// to stop two shells growing two answers to a question like that, so the derivation stays in
/// `sift-foundation` and this is how a shell reaches it.
///
/// It is derived from the client this installation was configured with **for `kind`**, which
/// the layer was given at initialization — so a shell that asks this and a flow that declares
/// a redirect cannot answer differently. Two kinds can require two different schemes.
///
/// A shell needs it to tell the platform which scheme a callback will arrive on. It is empty
/// where no client is configured for the kind, and a shell must not begin an authorization in
/// that case.
///
/// The string lives in the layer until the next call that asks for one.
///
/// # Safety
/// `app` and `out` must be valid; `kind` must point to `kind_len` bytes of UTF-8.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_callback_scheme(
    app: *mut SiftApp,
    kind: *const u8,
    kind_len: usize,
    out: *mut SiftStr<'static>,
) -> SiftStatus {
    unsafe {
        guard_out(out, || {
            let kind = borrowed(kind, kind_len)?;
            let layer = layer(app).ok_or(())?;
            let client_id = {
                let session = layer.session.lock().map_err(|_| ())?;
                session
                    .app()
                    .oauth_client(kind)
                    .map(str::to_owned)
                    .unwrap_or_default()
            };
            let mut flows = layer.flows.lock().map_err(|_| ())?;
            flows.scheme = if client_id.is_empty() {
                String::new()
            } else {
                sift_foundation::identifiers::callback_scheme_for(&client_id)
            };
            Ok(SiftStr::new(extend(&flows.scheme)))
        })
    }
}

/// One choice in the add-account surface.
///
/// **A shell renders it and hands the kind back; it never reads either.** `kind` is the
/// register's opaque string and `display_key` is a state identifier the shell translates —
/// D-56 and D-68 keep Sift's own prose, a provider's display name included, out of every layer
/// below the shell. So no shell names a provider in logic: it looks up a label by key and
/// passes the kind to [`sift_begin_authorization`].
#[derive(Debug, Clone, Copy)]
#[repr(C)]
pub struct SiftProvider<'a> {
    pub kind: SiftStr<'a>,
    pub display_key: SiftStr<'a>,
    /// D-71 — whether this bundle claims the scheme this kind's client returns on. A choice
    /// that cannot receive its callback is still listed, so the shell can say *why* it cannot
    /// begin; beginning it is refused either way.
    pub scheme_registered: u8,
    /// FR-1 — whether this kind is added by server address, user name and password through
    /// [`sift_add_password_account`] rather than by a browser sign-in. Such a kind has no
    /// callback, so `scheme_registered` is zero for it and means nothing.
    pub takes_password: u8,
}

/// Every provider this installation can add an account of, in the register's order: the
/// browser sign-ins first, then the kinds added by password.
///
/// A browser kind with no client configured is **absent**, not offered and broken — the rule
/// the capability model applies to every other affordance. A kind added by password has no
/// client to be missing, so it is always listed.
///
/// The rows are borrowed until the next call; the text they point at is the register's and
/// lives for the process.
///
/// # Safety
/// `app` and `out` must be valid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_providers(
    app: *mut SiftApp,
    out: *mut SiftRows<'static, SiftProvider<'static>>,
) -> SiftStatus {
    unsafe {
        guard_out(out, || {
            let layer = layer(app).ok_or(())?;
            let rows: Vec<SiftProvider<'static>> = {
                let session = layer.session.lock().map_err(|_| ())?;
                let app = session.app();
                sift_app::authorize::offered(|kind| app.oauth_client(kind).is_some())
                    .map(|d| SiftProvider {
                        kind: SiftStr::new(d.kind.as_str()),
                        display_key: SiftStr::new(d.display_key),
                        scheme_registered: u8::from(
                            app.oauth_client(d.kind.as_str())
                                .is_some_and(|client| app.scheme_is_registered(client)),
                        ),
                        takes_password: 0,
                    })
                    .chain(sift_app::authorize::password_kinds().map(|d| SiftProvider {
                        kind: SiftStr::new(d.kind.as_str()),
                        display_key: SiftStr::new(d.display_key),
                        scheme_registered: 0,
                        takes_password: 1,
                    }))
                    .collect()
            };
            let mut table = layer.provider_rows.lock().map_err(|_| ())?;
            *table = rows;
            Ok(SiftRows::new(extend_rows(&table)))
        })
    }
}

/// D-36 — begin an authorization, and hand back the address to open in a browser.
///
/// **The scheme registration is checked before the user goes anywhere.** Discovering it
/// afterwards means they have already granted consent and returned to nothing, and the
/// resulting page is a browser error rather than anything Sift can explain.
///
/// The address is held by the layer until the flow completes or another begins, because the
/// verifier behind it is: PKCE binds the exchange to the process that started it, and a shell
/// holding the state would be a shell that could be asked to complete a flow it did not begin.
///
/// `kind` is one a [`sift_providers`] row handed out. The client is the one this installation
/// was configured with for it, stated at initialization. It is not a parameter because it
/// was one: a shell repeating it at every call is a shell that can disagree with the bundle it
/// is running out of. A kind this build does not have, or has no client for, is refused.
///
/// # Safety
/// `app` and `out` must be valid; `kind` must point to `kind_len` bytes of UTF-8.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_begin_authorization(
    app: *mut SiftApp,
    kind: *const u8,
    kind_len: usize,
    out: *mut SiftStr<'static>,
) -> SiftStatus {
    unsafe {
        guard_out(out, || {
            let kind = borrowed(kind, kind_len)?;
            let kind = sift_app::authorize::kind(kind).ok_or(())?;
            let layer = layer(app).ok_or(())?;
            let (client_id, url) = {
                let mut session = layer.session.lock().map_err(|_| ())?;
                let app = session.app_mut();
                let client_id = app.oauth_client(kind.as_str()).ok_or(())?.to_owned();
                let registered = app.scheme_is_registered(&client_id);
                let url = sift_app::authorize::begin(
                    &mut app.broker,
                    kind,
                    &client_id,
                    registered,
                    now_millis(),
                )
                .map_err(|_| ())?;
                (client_id, url)
            };
            let mut flows = layer.flows.lock().map_err(|_| ())?;
            flows.kind = Some(kind);
            flows.client_id = client_id;
            flows.url = url;
            Ok(SiftStr::new(extend(&flows.url)))
        })
    }
}

/// Finish an authorization from the address the system handed back, and add the account —
/// on the layer's worker (#271).
///
/// The callback arrives through the registered URI scheme — **not a socket**, because NFR-24
/// admits none for any purpose. It is also one of only two local attack surfaces Sift has, so
/// a callback whose state matches no flow in progress is answered as failed and nothing else:
/// D-88's state parameter is doing real work here rather than being ceremony.
///
/// **Returns at once.** The code is redeemed at the token endpoint, the pair stored in the
/// credential store and the mailbox's address asked for with the session let go of; only the
/// account's creation is held. The answer arrives through `callback` on the shell's main loop,
/// with the account added. `Failed` from this call itself means a string is not UTF-8, no
/// browser sign-in was begun, or the layer is shutting down.
///
/// # Safety
/// `app` and `ticket` must be valid; both strings must point to their lengths in UTF-8;
/// `context` must stay valid until the callback for this ticket has returned.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_request_authorization(
    app: *mut SiftApp,
    callback_url: *const u8,
    callback_url_len: usize,
    display_name: *const u8,
    display_name_len: usize,
    callback: SiftAnswerCallback,
    context: *mut c_void,
    ticket: *mut u64,
) -> SiftStatus {
    unsafe {
        guard_out(ticket, || {
            let url = borrowed(callback_url, callback_url_len)?.to_owned();
            let display_name = borrowed(display_name, display_name_len)?.to_owned();
            let layer = layer(app).ok_or(())?;
            // The kind and client the flow was **begun** with. The broker matches the callback
            // to its flow by state; these say which provider's token endpoint that flow's code
            // is redeemed at, and which kind the account is recorded as.
            let (kind, client_id) = {
                let flows = layer.flows.lock().map_err(|_| ())?;
                let kind = flows.kind.ok_or(())?;
                if flows.client_id.is_empty() {
                    return Err(());
                }
                (kind, flows.client_id.clone())
            };
            ask_worker(
                layer,
                crate::layer::AccountRequest::Authorize {
                    callback: url,
                    display_name,
                    kind,
                    client_id,
                },
                callback,
                context,
            )
        })
    }
}

/// A browser sign-in's completion, on the worker.
pub(super) fn authorize_now(
    layer: &Layer,
    callback: &str,
    display_name: &str,
    kind: sift_app::authorize::ProviderKind,
    client_id: &str,
) -> Result<u128, ()> {
    // One call, so the token pair is stored under the identity the account is recorded under.
    // Held for its two store steps, and let go of across the exchange (#271).
    let id = sift_app::App::complete_authorization_held(
        &mut crate::layer::Held::new(layer),
        display_name,
        kind,
        client_id,
        callback,
        now_millis(),
    )
    .map_err(|_| ())?;
    // The flow is spent. A verifier that outlived its exchange would be one a second callback
    // could be replayed against.
    if let Ok(mut flows) = layer.flows.lock() {
        flows.kind = None;
        flows.client_id.clear();
        flows.url.clear();
    }
    // A real account is the one that most needs polling, and it is added here rather than
    // through the replayed path — so without this the first account a person ever connects
    // would be the one the wheel never learned about.
    layer.while_live(|| rearm_accounts(layer));
    Ok(id.as_u128())
}

/// FR-1 — add an account of a kind reached at a server the person names, as a user name with a
/// password, **once the server has accepted them** (#248).
///
/// `kind` is one a [`sift_providers`] row handed out with `takes_password` set. The server
/// address is what the person typed: an HTTPS address with a host and at most a port, which
/// the layer normalises — a plain `http` address is refused.
///
/// **Two answers.** The return is about what was typed: `Ok` means it was usable and the
/// server is being asked; `Failed` means the kind is not added by password, the address, user
/// name or password is unusable, or the label is taken — nothing is sent and nothing is
/// stored. The server's answer arrives later through `callback`, on the shell's main loop
/// (D-48), with one of the `SIFT_SIGN_IN_*` outcomes: the main loop never waits on the
/// network for it.
///
/// **On the worker, the server is asked first** — its session discovered as this user, with
/// the application released (D-122) — and only once it has accepted the sign-in is the
/// account created and the password written to the credential store (D-88, NFR-23). A sign-in
/// the server did not accept adds nothing and stores nothing. The account starts read-only
/// (D-110); ask for its first sync with [`sift_sync_account`] once the answer says it was
/// added.
///
/// One sign-in at a time: a newer call, or [`sift_cancel_sign_in`], supersedes one still being
/// checked, and a superseded sign-in neither answers nor adds its account.
///
/// # Safety
/// `app` must be valid; every string must point to its length in UTF-8. `context` must stay
/// valid until the answer arrives or [`sift_cancel_sign_in`] returns.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_add_password_account(
    app: *mut SiftApp,
    kind: *const u8,
    kind_len: usize,
    server: *const u8,
    server_len: usize,
    username: *const u8,
    username_len: usize,
    password: *const u8,
    password_len: usize,
    display_name: *const u8,
    display_name_len: usize,
    callback: SiftSignInCallback,
    context: *mut c_void,
) -> SiftStatus {
    guard(|| {
        // SAFETY: the caller's obligation, for every string here.
        let (kind, server, username, password, display_name) = unsafe {
            (
                sift_app::authorize::kind(borrowed(kind, kind_len)?).ok_or(())?,
                borrowed(server, server_len)?,
                borrowed(username, username_len)?,
                borrowed(password, password_len)?,
                borrowed(display_name, display_name_len)?,
            )
        };
        // SAFETY: as above.
        let layer = (unsafe { layer(app) }).ok_or(())?;
        // Read and refused under the session, which is store work and no round trip.
        let sign_in = {
            let session = layer.session.lock().map_err(|_| ())?;
            session
                .app()
                .prepare_password_account(display_name, kind, server, username, password)
                .map_err(|_| ())?
        };
        {
            let mut pending = layer.sign_in.lock().map_err(|_| ())?;
            pending.generation += 1;
            let generation = pending.generation;
            pending.request = Some((generation, sign_in));
            pending.sink = Some(crate::layer::SignInSink {
                generation,
                callback,
                context: context as usize,
            });
            pending.done = None;
        }
        if layer.dispatch(crate::layer::Job::SignIn) {
            Ok(())
        } else {
            Err(())
        }
    })
}

/// Stop waiting for a password sign-in — the add window closed, or the person went back.
///
/// After this returns no answer is delivered, so a shell may free the context it handed
/// [`sift_add_password_account`]; and a sign-in whose server has not yet answered **adds no
/// account** when it does. A sign-in already added before this call stays added — the
/// account list says so. Synchronous for the reason [`sift_cancel_search`] is.
///
/// # Safety
/// `app` must be valid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_cancel_sign_in(app: *mut SiftApp) -> SiftStatus {
    guard(|| {
        // SAFETY: the caller's obligation.
        let layer = (unsafe { layer(app) }).ok_or(())?;
        let mut pending = layer.sign_in.lock().map_err(|_| ())?;
        pending.generation += 1;
        pending.request = None;
        pending.sink = None;
        pending.done = None;
        Ok(())
    })
}

/// The answer to [`sift_add_password_account`], delivered on the shell's main loop.
///
/// `outcome` is one of the `SIFT_SIGN_IN_*` values. `account` is the account added, zero
/// unless the outcome is [`SIFT_SIGN_IN_ADDED`]. `address` is the mailbox address the server
/// stated — empty where it stated none, which is not a failure. Valid for the callback only
/// (D-66). D-48's rule holds inside: receive, record, return.
pub type SiftSignInCallback =
    extern "C" fn(context: *mut c_void, outcome: u32, account: SiftId, address: SiftStr<'_>);

/// The server accepted the sign-in, and the account was added.
pub const SIFT_SIGN_IN_ADDED: u32 = 0;
/// The server's host name did not resolve — a typing mistake, or a name only a VPN or another
/// network resolves.
pub const SIFT_SIGN_IN_NAME_UNRESOLVED: u32 = 1;
/// The name resolved and no connection could be made, or it ended before an answer.
pub const SIFT_SIGN_IN_UNREACHABLE: u32 = 2;
/// The server's certificate is not trusted by the platform (D-30).
pub const SIFT_SIGN_IN_CERTIFICATE_UNTRUSTED: u32 = 3;
/// Something answered, but not as a mail server of the kind chosen.
pub const SIFT_SIGN_IN_NOT_A_SERVER: u32 = 4;
/// The server refused the user name and password.
pub const SIFT_SIGN_IN_PASSWORD_REFUSED: u32 = 5;
/// The server answered with trouble of its own, or asked for time.
pub const SIFT_SIGN_IN_SERVER_TROUBLE: u32 = 6;
/// The server accepted the sign-in, and the account or its password could not be stored.
pub const SIFT_SIGN_IN_NOT_STORED: u32 = 7;
/// Anything else.
pub const SIFT_SIGN_IN_FAILED: u32 = 8;

/// The wire value of a failed check.
const fn sign_in_outcome(check: sift_app::signin::ServerCheck) -> u32 {
    use sift_app::signin::ServerCheck;
    match check {
        ServerCheck::NameUnresolved => SIFT_SIGN_IN_NAME_UNRESOLVED,
        ServerCheck::Unreachable => SIFT_SIGN_IN_UNREACHABLE,
        ServerCheck::CertificateUntrusted => SIFT_SIGN_IN_CERTIFICATE_UNTRUSTED,
        ServerCheck::NotAServer => SIFT_SIGN_IN_NOT_A_SERVER,
        ServerCheck::PasswordRefused => SIFT_SIGN_IN_PASSWORD_REFUSED,
        ServerCheck::ServerTrouble => SIFT_SIGN_IN_SERVER_TROUBLE,
        ServerCheck::Other => SIFT_SIGN_IN_FAILED,
    }
}

/// FR-2 for an account added by password — enter a new one, for an account whose password its
/// server refused, or that was changed there — on the layer's worker (#271).
///
/// It replaces the stored password and ends *needs authentication*. **Returns at once**: the
/// write to the credential store is made with the session let go of, and the answer arrives
/// through `callback` on the shell's main loop. Nothing is sent to the server: the next sync,
/// on the worker, is what learns whether it accepts the password. The answer is `Failed`
/// where there is no such account, it does not sign in with a password, the password is
/// empty, or the credential store refused. `Failed` from this call itself means a string is
/// not UTF-8 or the layer is shutting down.
///
/// # Safety
/// `app` and `ticket` must be valid; `label` and `password` must point to their lengths in
/// UTF-8; `context` must stay valid until the callback for this ticket has returned.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_request_set_password(
    app: *mut SiftApp,
    label: *const u8,
    label_len: usize,
    password: *const u8,
    password_len: usize,
    callback: SiftAnswerCallback,
    context: *mut c_void,
    ticket: *mut u64,
) -> SiftStatus {
    unsafe {
        guard_out(ticket, || {
            let label = borrowed(label, label_len)?.to_owned();
            let password = borrowed(password, password_len)?.to_owned();
            let layer = layer(app).ok_or(())?;
            ask_worker(
                layer,
                crate::layer::AccountRequest::SetPassword { label, password },
                callback,
                context,
            )
        })
    }
}

/// D-89 — the label of another account that appears to be the same mailbox as this one, or
/// empty where none does.
///
/// Asked by a shell at the end of a sign-in, so it can say *this mailbox appears to be already
/// configured* and let the person keep both or remove the other. **A warning, never a
/// refusal**: the account has already been added, and an address match is corroboration
/// rather than proof (D-44). Where several match, the first by label is named — the warning
/// is that one exists, and removing it raises FR-4's own confirmation.
///
/// The text lives in the layer until the next call replaces it.
///
/// # Safety
/// `app` and `out` must be valid; `label` must point to `label_len` bytes of UTF-8.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_same_mailbox(
    app: *mut SiftApp,
    label: *const u8,
    label_len: usize,
    out: *mut SiftStr<'static>,
) -> SiftStatus {
    unsafe {
        guard_out(out, || {
            let name = borrowed(label, label_len)?;
            let layer = layer(app).ok_or(())?;
            let other = {
                let session = layer.session.lock().map_err(|_| ())?;
                let app = session.app();
                if !app.accounts().any(|(n, _)| n == name) {
                    return Err(());
                }
                app.same_mailbox(name)
                    .into_iter()
                    .next()
                    .unwrap_or_default()
            };
            let mut held = layer.same_mailbox.lock().map_err(|_| ())?;
            *held = other;
            Ok(SiftStr::new(extend(&held)))
        })
    }
}

/// FR-1's sign-in, on the worker: ask the server, add the account it accepted, and hop the
/// answer to the shell's loop (#248).
///
/// **The round trip is made with the application released** — D-122 — so a gesture on the
/// shell's loop meanwhile waits for nothing. The add that follows is store work, taken under
/// the session and under the sign-in's own lock, so a cancellation either comes first and
/// nothing is added, or comes after and finds the account already there.
pub(super) fn sign_in_now(layer: &Layer) {
    let Some((generation, sign_in)) = layer
        .sign_in
        .lock()
        .ok()
        .and_then(|mut pending| pending.request.take())
    else {
        return;
    };
    let answer = match sign_in.check() {
        Err(check) => crate::layer::SignInAnswer {
            outcome: sign_in_outcome(check),
            ..crate::layer::SignInAnswer::default()
        },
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
                    crate::layer::SignInAnswer {
                        outcome: SIFT_SIGN_IN_ADDED,
                        account: id.as_u128(),
                        address,
                    }
                }
                None => crate::layer::SignInAnswer {
                    outcome: SIFT_SIGN_IN_NOT_STORED,
                    ..crate::layer::SignInAnswer::default()
                },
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
        crate::layer::post(
            layer,
            Task::SignedIn {
                layer: core::ptr::from_ref(layer) as usize,
            },
        );
    });
}

/// Hand a sign-in's answer to the shell that asked, if it is still the current one. Taken
/// whole and the lock released before the callback, for the reason [`deliver`] gives.
pub(super) fn deliver_sign_in(layer: &Layer) {
    let (answer, sink) = {
        let Ok(mut pending) = layer.sign_in.lock() else {
            return;
        };
        let Some((generation, answer)) = pending.done.take() else {
            return;
        };
        let Some(sink) = pending.sink.filter(|s| s.generation == generation) else {
            return;
        };
        pending.sink = None;
        (answer, sink)
    };
    (sink.callback)(
        sink.context as *mut c_void,
        answer.outcome,
        SiftId::from_u128(answer.account),
        SiftStr::new(&answer.address),
    );
}
