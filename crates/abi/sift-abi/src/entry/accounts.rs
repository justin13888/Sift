use super::*;

/// How many accounts this installation has — including the ones a previous run added.
///
/// **A shell asks rather than counting what it has seen.** The macOS shell kept a counter that
/// began at zero every launch, so every launch took the account-less branch and offered to add
/// an account the user had already added: the container had the mail, sealed, with its queue
/// rebuilt from its journal, and the first-run screen was drawn over it.
///
/// Zero is the genuine account-less state, and it is what makes the add-account flow the right
/// thing to show rather than an empty inbox.
///
/// # Safety
/// `app` must be valid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_account_count(app: *mut SiftApp) -> u32 {
    unsafe {
        let Some(layer) = layer(app) else { return 0 };
        let Ok(session) = layer.session.lock() else {
            return 0;
        };
        u32::try_from(session.app().accounts().count()).unwrap_or(u32::MAX)
    }
}

/// One account, as a shell needs to see it.
///
/// **The label is the handle.** Every account-taking entry point across this boundary names an
/// account by the label it was added under, and until this existed nothing said what those
/// labels were — so a shell could add an account and then never reach it again, and the
/// runtime panel had to ask the user to type one. D-89 makes the identity Sift's own; the
/// label is what a person calls it and what the container recorded.
#[derive(Debug)]
#[repr(C)]
pub struct SiftAccount<'a> {
    /// D-89's Sift-assigned identity — the anchor a message-list observation takes.
    pub id: SiftId,
    /// What the account was added as, and what every other entry point takes.
    pub name: SiftStr<'a>,
    /// What the container recorded so a later run knows how to reconnect it. **Not something
    /// to branch on**: the provider model plans against declared capabilities, and this is a
    /// name for a reconnection route rather than a provider a shell may reason about.
    pub kind: SiftStr<'a>,
    /// D-49's single condition for this account.
    pub condition: SiftCondition,
    /// Whether Sift may change this mailbox. An account is added watching and nothing else,
    /// and this is the flag that says so.
    pub writes_enabled: u8,
    /// Intents recorded and held because writes are not authorized. Zero once they are.
    pub held: u32,
    /// Every intent not yet settled with the provider, held or not — what
    /// [`sift_request_forget_account`] would discard.
    ///
    /// FR-4's confirmation states it **before** removal: D-32 notes a queued mutation is the
    /// one thing a resync cannot restore, so removing an account with triage still pending is
    /// the one removal that loses something the provider does not also hold.
    pub queued: u32,
    /// Why the server is unreachable, where the condition is [`SiftCondition::SERVER_UNREACHABLE`]
    /// — one of the `SIFT_UNREACHABLE_*` values; [`SIFT_UNREACHABLE_NONE`] otherwise (#250).
    pub unreachable: u32,
    /// Whether a job has the account's adapter out right now — a sync or a flush talking to
    /// its server (D-122).
    pub syncing: u8,
    /// Whether the network path was last reported as no path at all. The network's, not the
    /// account's (D-49), so every row carries the same value; it is here so a shell draws one
    /// status per account from one read.
    pub network_offline: u8,
    /// When the account last synced successfully, in seconds since the Unix epoch by the wall
    /// clock — zero where it has not since launch.
    pub last_synced: i64,
    /// Why the server refused the account, where the condition is
    /// [`SiftCondition::ACCESS_REFUSED`] — one of the `SIFT_REFUSED_*` values;
    /// [`SIFT_REFUSED_NONE`] otherwise.
    pub refused: u32,
}

/// The account's server is not unreachable.
pub const SIFT_UNREACHABLE_NONE: u32 = 0;
/// The server's host name did not resolve — a mistyped address, or a name only a VPN or
/// another network resolves.
pub const SIFT_UNREACHABLE_NAME_UNRESOLVED: u32 = 1;
/// The name resolved and no address it named accepted a connection: refused, or timed out.
pub const SIFT_UNREACHABLE_NO_ADDRESS_ANSWERED: u32 = 2;
/// A connection was made and dropped before the server answered, at a point none of the
/// values below names: the request could not be written, reading the answer failed, or an
/// answer began and broke off.
pub const SIFT_UNREACHABLE_NO_ANSWER: u32 = 3;
/// A connection was made and the secure connection over it could not be set up — a protocol
/// the server would not agree to, or a close during the handshake. The certificate was not the
/// cause; an untrusted one is told apart before this (#284).
pub const SIFT_UNREACHABLE_SECURE_CONNECTION_FAILED: u32 = 4;
/// The server closed or reset the connection without sending any answer (#284).
pub const SIFT_UNREACHABLE_CLOSED_WITHOUT_ANSWER: u32 = 5;
/// The request was sent and no answer began before the transport stopped waiting (#284).
pub const SIFT_UNREACHABLE_NO_ANSWER_IN_TIME: u32 = 6;

/// The account's server has not refused it.
pub const SIFT_REFUSED_NONE: u32 = 0;
/// The provider's API is turned off for the application Sift signs in as — the application's
/// switch, not the person's.
pub const SIFT_REFUSED_SERVICE_DISABLED: u32 = 1;
/// Refused for another stated reason, such as a policy on the account.
pub const SIFT_REFUSED_OTHER: u32 = 2;

/// The wire value of an account's *access refused* reason. A grant that does not cover mail
/// is *needs authentication* rather than this, and carries none.
pub(super) const fn refused_wire(why: Option<sift_app::AccessRefusal>) -> u32 {
    match why {
        None | Some(sift_app::AccessRefusal::NotGranted) => SIFT_REFUSED_NONE,
        Some(sift_app::AccessRefusal::ServiceDisabled) => SIFT_REFUSED_SERVICE_DISABLED,
        Some(sift_app::AccessRefusal::Other) => SIFT_REFUSED_OTHER,
    }
}

/// The wire value of an account's *server unreachable* reason.
///
/// A lost exchange is told apart by where it was lost wherever a person reads something
/// different into it (#284); the stages left on [`SIFT_UNREACHABLE_NO_ANSWER`] keep the value
/// every earlier shell already words.
pub(super) const fn unreachable_wire(why: Option<sift_app::OutOfReach>) -> u32 {
    use sift_app::{OutOfReach, Stage};
    match why {
        None => SIFT_UNREACHABLE_NONE,
        Some(OutOfReach::NameUnresolved) => SIFT_UNREACHABLE_NAME_UNRESOLVED,
        Some(OutOfReach::NoAddressAnswered) => SIFT_UNREACHABLE_NO_ADDRESS_ANSWERED,
        Some(OutOfReach::NoAnswer(Stage::Tls)) => SIFT_UNREACHABLE_SECURE_CONNECTION_FAILED,
        Some(OutOfReach::NoAnswer(Stage::Reset)) => SIFT_UNREACHABLE_CLOSED_WITHOUT_ANSWER,
        Some(OutOfReach::NoAnswer(Stage::FirstByte)) => SIFT_UNREACHABLE_NO_ANSWER_IN_TIME,
        Some(OutOfReach::NoAnswer(Stage::Write | Stage::Answer)) => SIFT_UNREACHABLE_NO_ANSWER,
    }
}

/// When an account last synced, as a row carries it: Unix seconds, or zero.
pub(super) fn synced_secs(account: &sift_app::OpenAccount) -> i64 {
    account
        .last_synced
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
}

/// Every account the container holds.
///
/// The rows are borrowed for the duration of the call, like every other row array here, and
/// the text behind them lives in the layer until the next call replaces it.
///
/// # Safety
/// `app` and `out` must be valid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_accounts(
    app: *mut SiftApp,
    out: *mut SiftRows<'static, SiftAccount<'static>>,
) -> SiftStatus {
    unsafe {
        guard_out(out, || {
            let layer = layer(app).ok_or(())?;
            let mut session = layer.session.lock().map_err(|_| ())?;

            let names: Vec<String> = session
                .app()
                .accounts()
                .map(|(name, _)| name.clone())
                .collect();
            // One pass, and the condition first, because computing it needs the application
            // mutably and a borrow of the account cannot be alive across that call.
            let mut gathered: Vec<Gathered> = Vec::with_capacity(names.len());
            for name in &names {
                let condition = session
                    .app_mut()
                    .condition_of(name)
                    .map_or(SiftCondition::HEALTHY, SiftCondition::of);
                let app = session.app();
                let held = u32::try_from(app.held(name)).unwrap_or(u32::MAX);
                let offline = app.network_offline();
                let Some((_, account)) = app.accounts().find(|(n, _)| *n == name) else {
                    continue;
                };
                gathered.push(Gathered {
                    unreachable: unreachable_wire(account.server_unreachable),
                    refused: refused_wire(account.access_refused),
                    syncing: account.lent,
                    offline,
                    last_synced: synced_secs(account),
                    id: account.id.as_u128(),
                    name: name.clone(),
                    kind: account.kind.clone(),
                    writes_enabled: account.writes_enabled,
                    held,
                    queued: u32::try_from(account.queue.len()).unwrap_or(u32::MAX),
                    condition,
                });
            }
            drop(session);

            // The names and the kinds, in one vector the layer owns, because a `repr(C)` row
            // cannot own a `String` and the temporaries above die at the end of this call.
            //
            // **Pairs rather than two runs in one vector.** The kind of row *i* lived at
            // `names.len() + i` and was read at `gathered.len() + i`; the two agree only while
            // no account is skipped above, and a skip would have been silent — every index
            // stays in bounds, so each row would have been handed a name and a kind belonging
            // to different accounts. A pair cannot be indexed apart.
            let mut stored = layer.account_names.lock().map_err(|_| ())?;
            *stored = gathered
                .iter()
                .map(|g| (g.name.clone(), g.kind.clone()))
                .collect();
            let mut table = layer.account_rows.lock().map_err(|_| ())?;
            *table = gathered
                .iter()
                .zip(stored.iter())
                .map(|(g, (name, kind))| SiftAccount {
                    id: SiftId::from_u128(g.id),
                    name: SiftStr::new(extend(name)),
                    kind: SiftStr::new(extend(kind)),
                    condition: g.condition,
                    writes_enabled: u8::from(g.writes_enabled),
                    held: g.held,
                    queued: g.queued,
                    unreachable: g.unreachable,
                    syncing: u8::from(g.syncing),
                    network_offline: u8::from(g.offline),
                    last_synced: g.last_synced,
                    refused: g.refused,
                })
                .collect();
            Ok(SiftRows::new(extend_rows(&table)))
        })
    }
}

/// One folder of one account, as a shell lists it — #196.
///
/// **Sync discovered these and nothing listed them back**, so no shell could draw a folder,
/// offer one as a move's destination, step between them, or narrow a search to one. The
/// identity is D-83's local one: it is what `message.move-to-folder` takes as its parameter,
/// what [`sift_observe_messages`] and [`sift_search`] take as their `folder`, and it means
/// something only within the account it was listed for.
#[derive(Debug)]
#[repr(C)]
pub struct SiftFolder<'a> {
    /// D-83's local identity. Never zero, so zero can mean *no folder* wherever one is taken.
    pub id: i64,
    /// What the provider calls it, normalized under NFR-54 when it was discovered.
    pub name: SiftStr<'a>,
    /// FR-5's semantic role — `Inbox`, `Archive`, `Sent`, `Trash`, `Spam` or `Drafts` — or
    /// empty where the provider declared none. **A shell chooses an icon by this, never by the
    /// name**: an inbox called `Posteingang` is still the inbox.
    pub role: SiftStr<'a>,
    /// Whether FR-43's watched set includes it — whether Sift holds its mail to list. A move
    /// may go to any folder; a list is worth drawing only for a watched one.
    pub watched: u8,
    /// Whether the provider declares it one of its own standard folders, whether or not it has
    /// a `role` (#285): a mail category tab, or a server role FR-5 has no word for.
    pub system: u8,
    /// How deep it sits in the tree: zero at the top (#285).
    pub depth: u32,
    /// The `id` of the folder it sits beneath, always one listed before it, or zero at the top.
    pub parent: i64,
    /// How many of the messages Sift holds in it are unread, counting a message marked read
    /// as read from the moment it is marked.
    pub unread: u32,
}

/// Every folder of one account that the provider still enumerates — #196.
///
/// The rows are the tree walked depth first (#285): each folder is followed by everything
/// beneath it, and carries its `depth` and `parent`. Within a level, folders with a role come
/// first in a fixed order, then the provider's other standard folders, then the rest by name
/// regardless of case. A retired folder (D-83) is not listed, because it is not somewhere a
/// message can go. The rows are borrowed like every other row array here, and the text behind
/// them lives in the layer until the next call replaces it. An account this installation does
/// not hold is an error.
///
/// # Safety
/// `app` and `out` must be valid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_folders(
    app: *mut SiftApp,
    account: SiftId,
    out: *mut SiftRows<'static, SiftFolder<'static>>,
) -> SiftStatus {
    unsafe {
        guard_out(out, || {
            let layer = layer(app).ok_or(())?;
            let folders = {
                let session = layer.session.lock().map_err(|_| ())?;
                let (_, open) = session
                    .app()
                    .accounts()
                    .find(|(_, a)| a.id.as_u128() == account.to_u128())
                    .ok_or(())?;
                sift_app::folder::folders(open).map_err(|_| ())?
            };
            let mut stored = layer.folder_names.lock().map_err(|_| ())?;
            *stored = folders
                .iter()
                .map(|f| (f.name.clone(), f.role.clone().unwrap_or_default()))
                .collect();
            let mut table = layer.folder_rows.lock().map_err(|_| ())?;
            *table = folders
                .iter()
                .zip(stored.iter())
                .map(|(f, (name, role))| SiftFolder {
                    id: f.id,
                    name: SiftStr::new(extend(name)),
                    role: SiftStr::new(extend(role)),
                    watched: u8::from(f.watched),
                    system: u8::from(f.system),
                    depth: f.depth,
                    parent: f.parent.unwrap_or(0),
                    unread: f.unread,
                })
                .collect();
            Ok(SiftRows::new(extend_rows(&table)))
        })
    }
}

/// The folder scope a search or an observation was handed: zero is none, and a folder means
/// nothing without the account it belongs to.
pub(super) fn folder_scope(account: SiftId, folder: i64) -> Result<Option<i64>, ()> {
    match folder {
        0 => Ok(None),
        _ if account == SiftId::from_u128(0) => Err(()),
        folder => Ok(Some(folder)),
    }
}

/// One account's facts, read while the session is held and used after it is released.
struct Gathered {
    id: u128,
    name: String,
    kind: String,
    writes_enabled: bool,
    held: u32,
    queued: u32,
    condition: SiftCondition,
    unreachable: u32,
    refused: u32,
    syncing: bool,
    offline: bool,
    last_synced: i64,
}

/// The answer to account work a shell asked for — [`sift_request_open`],
/// [`sift_request_authorization`], [`sift_request_forget_account`] and
/// [`sift_request_set_password`] — delivered on the shell's main loop (D-48), exactly once for
/// the ticket the call wrote (#271).
///
/// `status` is [`SiftStatus::Ok`] where the work was done, and otherwise
/// [`SiftStatus::Failed`] or [`SiftStatus::Panicked`]. `account` is the account the work
/// added or removed, and zero where it names none. D-48's rule holds inside: receive, record,
/// return.
pub type SiftAnswerCallback =
    extern "C" fn(context: *mut c_void, ticket: u64, status: SiftStatus, account: SiftId);

/// Queue one piece of account work for the worker, and hand back its ticket.
pub(super) fn ask_worker(
    layer: &Layer,
    request: crate::layer::AccountRequest,
    callback: SiftAnswerCallback,
    context: *mut c_void,
) -> Result<u64, ()> {
    let issued = {
        let mut accounts = layer.accounts.lock().map_err(|_| ())?;
        accounts.next += 1;
        let issued = accounts.next;
        accounts.waiting.push_back((
            issued,
            request,
            crate::layer::AnswerSink {
                callback,
                context: context as usize,
            },
        ));
        issued
    };
    if layer.dispatch(crate::layer::Job::Accounts) {
        Ok(issued)
    } else {
        // Nothing will run it, which happens only once the layer is shutting down.
        if let Ok(mut accounts) = layer.accounts.lock() {
            accounts.waiting.retain(|(t, _, _)| *t != issued);
        }
        Err(())
    }
}

/// Open the container the launch named, and everything the last run left in it — on the
/// layer's worker (#271).
///
/// **Returns at once.** The accounts are read from the registry, each one's key from the
/// credential store, and each one's files opened sealed with its queue rebuilt from its journal
/// — none of it on the shell's loop, which draws its starting state meanwhile. The answer
/// arrives through `callback` once, on the shell's main loop: `Ok` once the accounts are there
/// to list and the wheel is armed for them, `Failed` for a **refused launch**.
///
/// A refused launch rather than a degraded one, as it always was: an empty application over a
/// container that is there would look like the person's mail had gone, and a scratch root
/// beside it would quietly start a second installation. D-71's rule is the same shape — a
/// security guarantee that is absent refuses.
///
/// Asked once per layer. `Failed` from this call itself means it was already asked, or the
/// layer is shutting down.
///
/// # Safety
/// `app` and `ticket` must be valid; `context` must stay valid until the callback for this
/// ticket has returned.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_request_open(
    app: *mut SiftApp,
    callback: SiftAnswerCallback,
    context: *mut c_void,
    ticket: *mut u64,
) -> SiftStatus {
    unsafe {
        guard_out(ticket, || {
            let layer = layer(app).ok_or(())?;
            {
                let mut accounts = layer.accounts.lock().map_err(|_| ())?;
                if accounts.open_asked {
                    return Err(());
                }
                accounts.open_asked = true;
            }
            ask_worker(layer, crate::layer::AccountRequest::Open, callback, context)
        })
    }
}

/// FR-4 — remove an account, by D-89's identity: its files, its credentials, its per-account
/// settings, and everything in this process that still names it — on the layer's worker
/// (#271).
///
/// **By identity rather than by label**, unlike every other account-taking entry point here.
/// A confirmation is on screen for as long as the person reading it likes, and a label can come
/// to mean a different account in the meantime — a re-authentication that adds the same
/// mailbox again is exactly that. The one call that cannot be undone takes the one handle that
/// cannot be reused.
///
/// **Returns at once**, and the answer arrives through `callback` on the shell's main loop.
/// Erasing reaches the credential store and the disk, so none of it is made on the loop.
///
/// # The teardown, in order
///
/// A job already running for this account is not waited for: a sync or a flush holds the
/// session only across its store steps (D-122), so its next one finds no account with this
/// identity, writes nothing, and drops the adapter it was lent. The first held step closes the
/// account, re-arms the wheel without it, cancels the observations anchored on it and forgets
/// what this boundary remembered about it — the last condition told, new mail not yet
/// announced — so no callback names it again. Then, with the session let go of, its
/// credentials and files are erased; then its registry rows go, in one transaction.
///
/// **This is the confirmed call.** It removes; asking is the shell's, through D-98's
/// `app.remove-account`, and the confirmation states what is lost from [`SiftAccount`]'s
/// `queued` before this is reached.
///
/// # Revocation
///
/// Where it is possible and safe, the account's grant is then revoked at the provider — on the
/// worker, after the erasure, and never in its way. The answer does not wait for it and does
/// not report on it: the account is gone whether or not the provider answers.
///
/// # Safety
/// `app` and `ticket` must be valid; `context` must stay valid until the callback for this
/// ticket has returned.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_request_forget_account(
    app: *mut SiftApp,
    account: SiftId,
    callback: SiftAnswerCallback,
    context: *mut c_void,
    ticket: *mut u64,
) -> SiftStatus {
    unsafe {
        guard_out(ticket, || {
            let layer = layer(app).ok_or(())?;
            ask_worker(
                layer,
                crate::layer::AccountRequest::Forget(account.to_u128()),
                callback,
                context,
            )
        })
    }
}

/// FR-4's removal, on the worker: three steps, and the session let go of for the middle one.
fn forget_now(layer: &Layer, wanted: u128) -> Result<u128, ()> {
    let (forgetting, cancelled) = {
        let mut session = layer.session.lock().map_err(|_| ())?;
        let name = session
            .app()
            .accounts()
            .find(|(_, a)| a.id.as_u128() == wanted)
            .map(|(name, _)| name.clone())
            .ok_or(())?;
        session.begin_forget(&name).map_err(|_| ())?
    };
    {
        let mut sinks = layer.sinks.lock().map_err(|_| ())?;
        for observation in &cancelled {
            sinks.remove(&observation.0);
        }
    }
    // Forgotten rather than left to go stale. A condition remembered for an identity that
    // no longer exists is harmless until a comparison reads it; new mail held for one is an
    // announcement that would open nothing.
    layer.conditions.lock().map_err(|_| ())?.remove(&wanted);
    layer.new_mail.lock().map_err(|_| ())?.remove(&wanted);
    // The wheel is armed through the shell, so only while it is here.
    layer.while_live(|| rearm_accounts(layer));

    // With the session let go of: the credential store and the disk.
    let revocation = forgetting.erase().map_err(|_| ())?;

    let forgotten = {
        let mut session = layer.session.lock().map_err(|_| ())?;
        session
            .app_mut()
            .finish_forget(forgetting, revocation)
            .map_err(|_| ())?
    };
    if let Some(revocation) = forgotten.revocation {
        // `false` is a layer shutting down, and a revocation nobody sends is a grant the
        // person can still revoke from the provider's own console.
        let _ = layer.dispatch(crate::layer::Job::Revoke(revocation));
    }
    Ok(wanted)
}

/// Replace the installation's own secret — D-43's discard-and-refill (#154).
///
/// The secret addresses and seals the shared store of downloaded message files, so replacing
/// it **discards that store** and the provider refills it as messages are opened. The record
/// of accounts, their write authorisations and every setting are under the same secret and are
/// kept: they are sealed again under the new one before the old one is destroyed.
///
/// **A shell MUST word it as a discard and a refill, never as a rotation** (D-76), and MUST
/// confirm it first; this is the confirmed call.
///
/// **Returns at once**, and the answer arrives through `callback` on the shell's main loop, its
/// account always zero. `Failed` means it was not finished and nothing recorded was lost; where
/// it had begun, the next launch finishes it.
///
/// # Safety
/// `app` and `ticket` must be valid; `context` must stay valid until the callback for this
/// ticket has returned.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_request_discard_and_refill(
    app: *mut SiftApp,
    callback: SiftAnswerCallback,
    context: *mut c_void,
    ticket: *mut u64,
) -> SiftStatus {
    unsafe {
        guard_out(ticket, || {
            let layer = layer(app).ok_or(())?;
            ask_worker(
                layer,
                crate::layer::AccountRequest::DiscardAndRefill,
                callback,
                context,
            )
        })
    }
}

/// The account work the shell asked for, on the worker, in the order asked — each answered
/// through the hop as it is done, so a slow one does not hold back the answer to the one
/// before it.
pub(super) fn accounts_now(layer: &Layer) {
    loop {
        let Some((ticket, request, sink)) = layer
            .accounts
            .lock()
            .ok()
            .and_then(|mut accounts| accounts.waiting.pop_front())
        else {
            return;
        };
        let answered = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| match request {
            crate::layer::AccountRequest::Open => open_now(layer).map(|()| 0),
            crate::layer::AccountRequest::Authorize {
                callback,
                display_name,
                kind,
                client_id,
            } => authorize_now(layer, &callback, &display_name, kind, &client_id),
            crate::layer::AccountRequest::Forget(account) => forget_now(layer, account),
            crate::layer::AccountRequest::SetPassword { label, password } => {
                sift_app::App::set_password_held(
                    &mut crate::layer::Held::new(layer),
                    &label,
                    &password,
                )
                .map(|()| 0)
                .map_err(|_| ())
            }
            crate::layer::AccountRequest::SetAsideRegistry => set_aside_now(layer).map(|()| 0),
            crate::layer::AccountRequest::DiscardAndRefill => {
                sift_app::App::discard_and_refill_held(&mut crate::layer::Held::new(layer))
                    .map(|()| 0)
                    .map_err(|_| ())
            }
            crate::layer::AccountRequest::SetImageProxyLogin { user, password } => {
                sift_app::App::set_image_proxy_login_held(
                    &mut crate::layer::Held::new(layer),
                    &user,
                    &password,
                )
                .map(|()| 0)
                .map_err(|_| ())
            }
        }));
        let (status, account) = match answered {
            Ok(Ok(account)) => (SiftStatus::Ok, account),
            Ok(Err(())) => (SiftStatus::Failed, 0),
            Err(_) => (SiftStatus::Panicked, 0),
        };
        if let Ok(mut accounts) = layer.accounts.lock() {
            accounts.done.push((ticket, sink, status, account));
        }
        layer.while_live(|| {
            crate::layer::post(
                layer,
                Task::Accounted {
                    layer: core::ptr::from_ref(layer) as usize,
                },
            );
        });
    }
}

/// The launch's open, on the worker (#271): the container opened into an application of its
/// own, with the session let go of, then put in place of the one the layer started with.
pub(super) fn open_now(layer: &Layer) -> Result<(), ()> {
    let launch = layer.launch.lock().map_err(|_| ())?.take().ok_or(())?;
    if !launch.ephemeral {
        let mut app = sift_app::App::new();
        app.configure_oauth_clients(&launch.oauth_clients);
        // Cloned rather than moved: a refused open keeps the launch for a set-aside's (#231).
        app.registered_schemes
            .clone_from(&launch.registered_schemes);
        // The container, and everything the last run left in it: the accounts, sealed under
        // their own keys, with each queue rebuilt from its journal.
        let root = std::path::Path::new(&launch.root);
        if let Err(refused) = app.open_container(root) {
            // **The launch that most needs a diagnostic** (#232): the log needs no key, so a
            // refusal by the credential store or a registry sealed under a lost secret is
            // still recorded — by its class, never its text, which names paths.
            let _ = app.diagnose_refused_open(root, launch.core_dumps_disabled, refused.reason);
            // #231: what refused, for the alert to name, and the launch kept for the open a
            // set-aside asks for. Whether the registry can be set aside is read here, off the
            // shell's loop, because it lists the container.
            let can = refused.reason == sift_app::container::OpenRefusal::Registry
                && sift_app::container::registry_can_be_set_aside(root);
            if let Ok(mut accounts) = layer.accounts.lock() {
                accounts.refused = Some((refused.reason, can));
            }
            if let Ok(mut kept) = layer.launch.lock() {
                *kept = Some(launch);
            }
            return Err(());
        }
        // NFR-55's log, under `<root>/Diagnostics` beside D-35's crash report, with the launch
        // and the core-dump readback the shell measured. **Never a refused launch:** a log
        // Sift cannot write is a missing diagnostic, not a missing application.
        let _ = app.open_diagnostic_log(launch.core_dumps_disabled);
        let mut session = layer.session.lock().map_err(|_| ())?;
        *session.app_mut() = app;
    }
    // The wheel learns the accounts the container held. Through the shell, so only while it is
    // here.
    layer.while_live(|| rearm_accounts(layer));
    Ok(())
}

/// Hand every finished piece of account work to whoever asked — on the shell's loop, every
/// lock let go of first, for the reason [`deliver`] gives.
pub(super) fn deliver_accounts(layer: &Layer) {
    let done = match layer.accounts.lock() {
        Ok(mut accounts) => core::mem::take(&mut accounts.done),
        Err(_) => return,
    };
    for (ticket, sink, status, account) in done {
        (sink.callback)(
            sink.context as *mut c_void,
            ticket,
            status,
            SiftId::from_u128(account),
        );
    }
}
