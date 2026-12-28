use super::*;

use sift_foundation::condition::AttentionReason;
use sift_layer::model::Folder;
use sift_layer::{Account, AccountAnswer, Refused, Unreachable};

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
    // SAFETY: the caller's obligation.
    unsafe { layer(app) }.map_or(0, Layer::account_count)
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
    /// Why the account needs attention — one of the `SIFT_ACCOUNT_ATTENTION_*` values. It says
    /// so whatever the condition is: one that ranks above [`SiftCondition::ATTENTION`] does not
    /// hide it here, and where that is the condition this is never the `NONE` value.
    pub attention: u32,
    /// Whether the user paused this account (D-95), whatever the condition is: *needs
    /// authentication* and *storage unavailable* outrank a pause and do not lift it.
    pub paused: u8,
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

/// Nothing about the account needs attention.
pub const SIFT_ACCOUNT_ATTENTION_NONE: u32 = 0;
/// A change stopped being tried: quarantined under NFR-48, or expired under L-17.
pub const SIFT_ACCOUNT_ATTENTION_FAILED_CHANGE: u32 = 1;
/// D-110: changes are queued on an account Sift is only watching, so none is sent.
pub const SIFT_ACCOUNT_ATTENTION_HELD_WHILE_WATCHING: u32 = 2;
/// Both of the above. Neither is to be said in place of the other.
pub const SIFT_ACCOUNT_ATTENTION_BOTH: u32 = 3;

/// The wire value of why an account, or the accounts behind the badge, need attention.
pub(super) const fn attention_wire(why: Option<AttentionReason>) -> u32 {
    match why {
        None => SIFT_ACCOUNT_ATTENTION_NONE,
        Some(AttentionReason::FailedChange) => SIFT_ACCOUNT_ATTENTION_FAILED_CHANGE,
        Some(AttentionReason::HeldWhileWatching) => SIFT_ACCOUNT_ATTENTION_HELD_WHILE_WATCHING,
        Some(AttentionReason::Both) => SIFT_ACCOUNT_ATTENTION_BOTH,
    }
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
/// cause; that is [`SIFT_UNREACHABLE_CERTIFICATE_UNTRUSTED`] (#284).
pub const SIFT_UNREACHABLE_SECURE_CONNECTION_FAILED: u32 = 4;
/// The server closed or reset the connection without sending any answer (#284).
pub const SIFT_UNREACHABLE_CLOSED_WITHOUT_ANSWER: u32 = 5;
/// The request was sent and no answer began before the transport stopped waiting (#284).
pub const SIFT_UNREACHABLE_NO_ANSWER_IN_TIME: u32 = 6;
/// The certificate the server presented is not trusted by this machine, so nothing was sent
/// (#405). It may have expired, name another host, be private to the server, or belong to
/// something on the network that inspects secure connections; which is not known.
pub const SIFT_UNREACHABLE_CERTIFICATE_UNTRUSTED: u32 = 7;

/// The account's server has not refused it.
pub const SIFT_REFUSED_NONE: u32 = 0;
/// The provider's API is turned off for the application Sift signs in as — the application's
/// switch, not the person's.
pub const SIFT_REFUSED_SERVICE_DISABLED: u32 = 1;
/// Refused for another stated reason, such as a policy on the account.
pub const SIFT_REFUSED_OTHER: u32 = 2;

/// The wire value of an account's *access refused* reason. A grant that does not cover mail
/// is *needs authentication* rather than this, and carries none.
const fn refused_wire(why: Option<Refused>) -> u32 {
    match why {
        None => SIFT_REFUSED_NONE,
        Some(Refused::ServiceDisabled) => SIFT_REFUSED_SERVICE_DISABLED,
        Some(Refused::Other) => SIFT_REFUSED_OTHER,
    }
}

/// The wire value of an account's *server unreachable* reason.
///
/// A lost exchange is told apart by where it was lost wherever a person reads something
/// different into it (#284); the stages left on [`SIFT_UNREACHABLE_NO_ANSWER`] keep the value
/// every earlier shell already words.
const fn unreachable_wire(why: Option<Unreachable>) -> u32 {
    match why {
        None => SIFT_UNREACHABLE_NONE,
        Some(Unreachable::NameUnresolved) => SIFT_UNREACHABLE_NAME_UNRESOLVED,
        Some(Unreachable::NoAddressAnswered) => SIFT_UNREACHABLE_NO_ADDRESS_ANSWERED,
        Some(Unreachable::NoAnswer) => SIFT_UNREACHABLE_NO_ANSWER,
        Some(Unreachable::SecureConnectionFailed) => SIFT_UNREACHABLE_SECURE_CONNECTION_FAILED,
        Some(Unreachable::ClosedWithoutAnswer) => SIFT_UNREACHABLE_CLOSED_WITHOUT_ANSWER,
        Some(Unreachable::NoAnswerInTime) => SIFT_UNREACHABLE_NO_ANSWER_IN_TIME,
        Some(Unreachable::CertificateUntrusted) => SIFT_UNREACHABLE_CERTIFICATE_UNTRUSTED,
    }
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
            let handle = handle(app)?;
            handle
                .accounts
                .lend(handle.layer.accounts()?, SiftAccount::of)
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
/// them lives in the layer until the next call replaces it.
///
/// **As last read, by the refresh [`sift_request_counts`] asks for** (D-152): this reads no
/// store and waits for nothing. [`SiftStatus::Failed`] is an account whose folders have not been
/// read yet, or one this installation does not hold. **It is not an account with no folders**,
/// which is `Ok` and no rows: a shell keeps drawing what it last drew, and forgets nothing it
/// remembers about them.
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
            let handle = handle(app)?;
            handle.folders.lend(
                handle.layer.folders(account.account()).ok_or(Failed)?,
                SiftFolder::of,
            )
        })
    }
}

/// Read every account's folders, their unread counts and its tags again, off the shell's loop
/// — what [`sift_folders`], [`sift_account_tags`] and [`sift_account_tag_tree`] then answer with
/// (D-152).
///
/// **Returns at once.** The answer arrives through `callback` once, on the shell's main loop,
/// its account always zero: the moment to call those and draw what they say. `Ok` means
/// everything was read. `Failed` and `Panicked` mean something was not; that keeps the value it
/// had, and the rest is new, so a shell draws in every case.
///
/// **A shell asks when something may have changed them** — a list was delivered, a gesture was
/// made, an account's condition moved — and never on a timer of its own. Asks made while an
/// earlier one has not begun are answered together by one reading; one made while a reading is
/// running is answered by the next. `Failed` from this call itself means the layer is shutting
/// down, and the callback is never called.
///
/// # Safety
/// `app` and `ticket` must be valid; `context` must stay valid until the callback for this
/// ticket has returned.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_request_counts(
    app: *mut SiftApp,
    callback: SiftAnswerCallback,
    context: *mut c_void,
    ticket: *mut u64,
) -> SiftStatus {
    unsafe {
        guard_out(ticket, || {
            layer(app)?.request_counts(counted(callback, context))
        })
    }
}

/// A refresh's answer, as the callback carries it. It names no account.
pub(super) fn counted(
    callback: SiftAnswerCallback,
    context: *mut c_void,
) -> impl FnOnce(u64, sift_layer::CountAnswer) + Send + 'static {
    use sift_layer::CountAnswer;
    let answer = answered(callback, context);
    move |ticket, read| {
        answer(
            ticket,
            match read {
                CountAnswer::Read => AccountAnswer::Done(None),
                CountAnswer::Failed => AccountAnswer::Failed,
                CountAnswer::Panicked => AccountAnswer::Panicked,
            },
        );
    }
}

/// The answer to account work a shell asked for — [`sift_request_open`],
/// [`sift_request_authorization`], [`sift_request_forget_account`] and
/// [`sift_request_set_password`] — and to a refresh of the counts, [`sift_request_counts`] and
/// [`sift_request_saved_search_counts`]. Delivered on the shell's main loop (D-48), exactly once
/// for the ticket the call wrote (#271).
///
/// `status` is [`SiftStatus::Ok`] where the work was done, and otherwise
/// [`SiftStatus::Failed`] or [`SiftStatus::Panicked`]. `account` is the account the work
/// added or removed, and zero where it names none. D-48's rule holds inside: receive, record,
/// return.
pub type SiftAnswerCallback =
    extern "C" fn(context: *mut c_void, ticket: u64, status: SiftStatus, account: SiftId);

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
            layer(app)?.request_open(answered(callback, context))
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
/// identity and writes nothing but the answer to what it had already sent. The first held step
/// takes the account out of the list, re-arms the wheel without it and forgets what this
/// boundary remembered about it — the last condition told, new mail not yet announced. Then,
/// with the session let go of, its credentials and files are erased; then its registry rows
/// go, in one transaction, and the observations anchored on it are cancelled.
///
/// **A refusal is answered [`SiftStatus::Failed`] with the account listed again** (D-147): part of
/// it may already be erased, its observations are still live, and it may be asked for again.
/// Where its keys had begun to go, the next launch finishes the removal.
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
            layer(app)?.request_forget_account(account.account(), answered(callback, context))
        })
    }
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
            layer(app)?.request_discard_and_refill(answered(callback, context))
        })
    }
}

impl SiftAccount<'static> {
    fn of(a: &'static Account) -> Self {
        Self {
            id: SiftId::from_u128(a.id.as_u128()),
            name: SiftStr::new(&a.name),
            kind: SiftStr::new(&a.kind),
            condition: SiftCondition::of(a.condition),
            attention: attention_wire(a.attention),
            paused: u8::from(a.paused),
            writes_enabled: u8::from(a.writes_enabled),
            held: a.held,
            queued: a.queued,
            unreachable: unreachable_wire(a.unreachable),
            syncing: u8::from(a.syncing),
            network_offline: u8::from(a.network_offline),
            last_synced: a.last_synced,
            refused: refused_wire(a.refused),
        }
    }
}

impl SiftFolder<'static> {
    fn of(f: &'static Folder) -> Self {
        Self {
            id: f.id,
            name: SiftStr::new(&f.name),
            role: SiftStr::new(f.role.as_deref().unwrap_or_default()),
            watched: u8::from(f.watched),
            system: u8::from(f.system),
            depth: f.depth,
            parent: f.parent.unwrap_or(0),
            unread: f.unread,
        }
    }
}

/// The shell's callback, as the layer answers it.
pub(super) fn answered(
    callback: SiftAnswerCallback,
    context: *mut c_void,
) -> impl FnOnce(u64, AccountAnswer) + Send + 'static {
    let context = context as usize;
    move |ticket, answer| {
        let (status, account) = match answer {
            AccountAnswer::Done(account) => (SiftStatus::Ok, account.map_or(0, |a| a.as_u128())),
            AccountAnswer::Failed => (SiftStatus::Failed, 0),
            AccountAnswer::Panicked => (SiftStatus::Panicked, 0),
        };
        callback(
            context as *mut c_void,
            ticket,
            status,
            SiftId::from_u128(account),
        );
    }
}
