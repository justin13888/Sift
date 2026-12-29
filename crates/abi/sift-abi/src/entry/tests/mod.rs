mod accounts;
mod body_view;
mod conditions;
mod discard;
mod documents;
mod engine;
mod gesture;
mod image_proxy;
mod lending;
mod lifecycle;
mod network;
mod notices;
mod on_the_hop;
mod pressure;
mod reader;
mod rendering;
mod saved;
mod scale_corpus;
mod search;
mod set_aside;
mod sign_in;
mod stopped;
mod surface;
mod tags;
mod timer;
mod unsubscribe;

use super::*;
use documents::*;
use lending::*;
use lifecycle::*;
use reader::*;
use search::*;
use sign_in::*;
use timer::*;

/// The layer behind a handle, as these tests look at it: past its surface, at what a call left
/// underneath. Named as the entry points' own accessor is, which it shadows here.
///
/// # Safety
/// As the entry points' own.
unsafe fn layer<'a>(app: *mut SiftApp) -> Option<sift_layer::testing::Testing<'a>> {
    // SAFETY: the caller's obligation.
    unsafe { super::layer(app) }.ok().map(Layer::testing)
}

/// Quit, and wait until the layer has been dropped.
///
/// The entry point waits for no job (D-70), so one still running can be the last to hold the
/// layer, and a test process that ended first would leave the layer's scratch directory behind
/// (#472). Named as the entry point is, which it shadows here, so that no test can forget. A test
/// of the quit itself, with a job held, calls `crate::entry::sift_shutdown`.
///
/// # Safety
/// As the entry point's own.
unsafe fn sift_shutdown(app: *mut SiftApp) -> SiftStatus {
    let watched = (!app.is_null()).then(|| watch(app));
    // SAFETY: the caller's obligation.
    let status = unsafe { super::sift_shutdown(app) };
    if let Some(watched) = watched {
        freed(&watched);
    }
    status
}

extern "C" fn noop(_: *mut c_void) {}
extern "C" fn noop_account(_: *mut c_void, _: SiftId) {}
extern "C" fn noop_notification(_: *mut c_void, _: SiftId, _: SiftId) {}
extern "C" fn noop_condition(_: *mut c_void, _: SiftId, _: u32) {}
extern "C" fn noop_url(_: *mut c_void, _: SiftStr<'_>) {}
extern "C" fn noop_notice(_: *mut c_void, _: SiftId, _: SiftStr<'_>, _: u32) {}
extern "C" fn noop_gesture(_: *mut c_void, _: SiftGestureProgress<'_>) {}
extern "C" fn noop_new_mail(
    _: *mut c_void,
    _: SiftId,
    _: u32,
    _: SiftRows<'_, SiftMessageRow<'_>>,
) {
}
extern "C" fn noop_rows(
    _: *mut c_void,
    _: SiftObservation,
    _: Generation,
    _: SiftRows<'_, SiftMessageRow<'_>>,
) {
}

fn callbacks() -> SiftHostCallbacks {
    SiftHostCallbacks {
        context: core::ptr::null_mut(),
        destroy_every_window: noop,
        reauthentication_needed: noop_account,
        bundle_replaced: noop,
        notification_activated: noop_notification,
        account_condition_changed: noop_condition,
        authorization_callback: noop_url,
        new_mail: noop_new_mail,
        account_returned: noop_account,
        reconciliation_notice: noop_notice,
        destroy_every_body_view: noop,
        gesture_progressed: noop_gesture,
    }
}

/// A schedule that runs the ticket immediately.
///
/// **Only a test may do this.** A shell that ran a delivery inline would hand a callback
/// back from inside the call that caused it, which is the reentrancy D-48 forbids. A test
/// has no loop to post to, and running it inline is what makes the delivery observable.
extern "C" fn run_inline(_: *mut c_void, run: crate::layer::SiftRun, ticket: u64) {
    run(ticket);
}

/// Wait for the layer's worker to finish what it was handed.
///
/// A sync returns before it runs now — #49 — so a test that reads what a sync brought in
/// has to wait for it, the way a shell waits for the delivery rather than for the call.
/// Bounded, so a worker that never finishes fails the test instead of hanging it.
fn settle(app: *mut SiftApp) {
    let layer = unsafe { layer(app) }.expect("a live layer");
    assert!(
        layer.settle(std::time::Duration::from_secs(30)),
        "the worker did not finish its work"
    );
}

/// Read the folders, the tags and the saved searches' counts again, as a shell asks for it
/// (D-152), and wait until the calls that list them answer with what was read.
fn refresh_counts(app: *mut SiftApp) {
    let answers: &'static AccountAnswers = Box::leak(Box::default());
    for ask in [sift_request_counts, sift_request_saved_search_counts] {
        let mut ticket = 0;
        assert_eq!(
            unsafe { ask(app, heard_answer, answers.context(), &raw mut ticket) },
            SiftStatus::Ok
        );
    }
    settle(app);
}

/// What one piece of account work was answered with (#271).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct AccountAnswer {
    ticket: u64,
    status: SiftStatus,
    account: u128,
}

#[derive(Default)]
struct AccountAnswers(std::sync::Mutex<Vec<AccountAnswer>>);

extern "C" fn heard_answer(context: *mut c_void, ticket: u64, status: SiftStatus, id: SiftId) {
    // SAFETY: the context is a test's leaked `AccountAnswers`.
    let answers = unsafe { &*context.cast::<AccountAnswers>() };
    answers.0.lock().expect("answers").push(AccountAnswer {
        ticket,
        status,
        account: id.to_u128(),
    });
}

impl AccountAnswers {
    fn context(&'static self) -> *mut c_void {
        core::ptr::from_ref(self).cast_mut().cast()
    }

    fn take(&self, ticket: u64) -> Option<AccountAnswer> {
        let mut heard = self.0.lock().expect("answers");
        let at = heard.iter().position(|a| a.ticket == ticket)?;
        Some(heard.remove(at))
    }

    /// Wait for the answer to `ticket`, without waiting for the other lane — which may be
    /// held inside a round trip on purpose. Bounded, so a lost answer fails the test.
    fn wait(&self, ticket: u64) -> AccountAnswer {
        let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            if let Some(answered) = self.take(ticket) {
                return answered;
            }
            assert!(
                std::time::Instant::now() < until,
                "ticket {ticket} was never answered"
            );
            std::thread::yield_now();
        }
    }
}

/// Ask for an account's removal, and the ticket it will be answered under.
fn ask_forget(app: *mut SiftApp, account: u128, answers: &'static AccountAnswers) -> u64 {
    let mut ticket = 0;
    assert_eq!(
        unsafe {
            sift_request_forget_account(
                app,
                SiftId::from_u128(account),
                heard_answer,
                answers.context(),
                &raw mut ticket,
            )
        },
        SiftStatus::Ok
    );
    assert_ne!(ticket, 0);
    ticket
}

/// Remove an account and wait for the answer — what a confirmation that blocks nothing
/// comes to, once the hop has run.
fn forget(app: *mut SiftApp, account: u128) -> SiftStatus {
    let answers: &'static AccountAnswers = Box::leak(Box::default());
    let ticket = ask_forget(app, account, answers);
    answers.wait(ticket).status
}

/// Sync one account and wait for it, as the tests that read its mail need.
fn sync_and_settle(app: *mut SiftApp, name: &str) {
    assert_eq!(
        unsafe { sift_sync_account(app, name.as_ptr(), name.len()) },
        SiftStatus::Ok
    );
    settle(app);
}

/// A timer arming that never fires, which is what the tests want: the wheel is driven
/// deterministically by `sift-app`'s own tests, and a real deadline here would make every
/// ABI test wait a minute or race one.
extern "C" fn never_fires(_: *mut c_void, _: crate::layer::SiftRun, _: u64, _: u64, _: u64) {}

/// Counts arm requests, so a test can assert the layer asked for a timer at all.
static TIMERS_ARMED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// The delay of the last arm request, in milliseconds.
static LAST_DELAY: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// The leeway of the last arm request, in milliseconds.
static LAST_LEEWAY: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

extern "C" fn record_arm(
    _: *mut c_void,
    _: crate::layer::SiftRun,
    _: u64,
    delay: u64,
    leeway: u64,
) {
    use std::sync::atomic::Ordering;
    TIMERS_ARMED.fetch_add(1, Ordering::SeqCst);
    LAST_DELAY.store(delay, Ordering::SeqCst);
    LAST_LEEWAY.store(leeway, Ordering::SeqCst);
}

/// Counts L3's window destruction. **One counter per test**, because the tests run in
/// parallel and a shared one makes each of them fail depending on the other's timing —
/// which reads as a defect in the code under test and is not one.
static DESTROYED_BY_CRITICAL: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static DESTROYED_BY_UNKNOWN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

extern "C" fn count_destroy_critical(_: *mut c_void) {
    DESTROYED_BY_CRITICAL.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
}

extern "C" fn count_destroy_unknown(_: *mut c_void) {
    DESTROYED_BY_UNKNOWN.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
}

/// A schedule that drops the ticket on the floor, as a shell whose window closed does.
extern "C" fn drop_it(_: *mut c_void, _: crate::layer::SiftRun, _: u64) {}

/// The container root every test hands [`sift_initialize`].
///
/// **Never created, and never read.** Every test runs ephemeral, and an ephemeral session
/// ignores the root it is given and makes a scratch directory of its own, which the `App`
/// owns and removes. This used to create a real directory for each call — one nothing
/// used and nothing removed, which is half of #137. It only has to be non-empty, because
/// an empty root is refused.
fn ignored_root() -> &'static str {
    "/nonexistent/sift-abi-ignored-container"
}

/// The tests drive the boundary without a credential store: opening a real container
/// would reach the login keychain and prompt. A shell never sets this.
fn ephemeral() {
    // SAFETY: single-threaded at this point in every test, and the value is only ever set.
    unsafe { std::env::set_var("SIFT_EPHEMERAL", "1") };
}

/// A temporary directory removed when dropped, on success and on panic alike — #137.
struct Scratch(std::path::PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

impl std::ops::Deref for Scratch {
    type Target = std::path::Path;
    fn deref(&self) -> &std::path::Path {
        &self.0
    }
}

fn scratch() -> Scratch {
    // A clock is **not** a unique identifier. `as_nanos` reports at whatever resolution the
    // platform has, and two of these tests running in parallel on the same machine can and
    // do read the same value — which gives two layers one container, two accounts one set
    // of files, and a failure that appears about once in five runs. The counter is what
    // makes it unique; the clock is only there to keep the names readable.
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let unique = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    let d = std::env::temp_dir().join(format!("sift-abi-{}-{unique}-{n}", std::process::id()));
    std::fs::create_dir_all(&d).expect("scratch");
    Scratch(d)
}

fn start(schedule: crate::layer::SiftSchedule, root: &'static str) -> *mut SiftApp {
    ephemeral();
    let mut app: *mut SiftApp = core::ptr::null_mut();
    let init = SiftInit {
        container_root: SiftStr::new(root),
        schedule,
        schedule_context: core::ptr::null_mut(),
        arm_timer: never_fires,
        oauth_clients: SiftStr::new(""),
        registered_schemes: SiftStr::new(""),
        core_dumps_disabled: 1,
    };
    let status = unsafe { sift_initialize(callbacks(), init, &raw mut app) };
    assert_eq!(status, SiftStatus::Ok);
    assert!(!app.is_null(), "initialization handed back no layer");
    app
}

/// Invoke by identifier, with no parameter and no confirmation — what a menu item does.
fn do_action(app: *mut SiftApp, id: &str) -> SiftStatus {
    let mut gesture = SiftGesture {
        mutated: 0,
        enqueued: 0,
        skipped: 0,
        optimistic: 0,
        running: 0,
        total: 0,
    };
    unsafe {
        sift_invoke_action(
            app,
            id.as_ptr(),
            id.len(),
            core::ptr::null(),
            0,
            0,
            &raw mut gesture,
        )
    }
}

/// Every kind the register offers, as the opaque strings a shell is handed. Read from the
/// register rather than spelled, because D-12 keeps the names out of this layer — its
/// tests included.
fn kinds() -> Vec<&'static str> {
    sift_app::authorize::offered(|_| true)
        .map(|d| d.kind.as_str())
        .collect()
}

/// A layer configured the way a bundle configures one: its clients, one `kind=client` per
/// line, and the schemes that bundle claims.
fn start_configured(clients: &str, schemes: &str) -> *mut SiftApp {
    ephemeral();
    let clients: &'static str = Box::leak(clients.to_owned().into_boxed_str());
    let schemes: &'static str = Box::leak(schemes.to_owned().into_boxed_str());
    let mut app: *mut SiftApp = core::ptr::null_mut();
    let init = SiftInit {
        container_root: SiftStr::new(ignored_root()),
        schedule: drop_it,
        schedule_context: core::ptr::null_mut(),
        arm_timer: never_fires,
        oauth_clients: SiftStr::new(clients),
        registered_schemes: SiftStr::new(schemes),
        core_dumps_disabled: 1,
    };
    let status = unsafe { sift_initialize(callbacks(), init, &raw mut app) };
    assert_eq!(status, SiftStatus::Ok);
    app
}

fn scheme_of(app: *mut SiftApp, kind: &str) -> String {
    let mut out = SiftStr::new("");
    assert_eq!(
        unsafe { sift_callback_scheme(app, kind.as_ptr(), kind.len(), &raw mut out) },
        SiftStatus::Ok
    );
    // SAFETY: the layer holds the string until the next call that asks for one, and this
    // test makes no such call before reading it.
    unsafe { out.as_str() }
        .expect("the scheme is UTF-8")
        .to_owned()
}

fn begin(app: *mut SiftApp, kind: &str) -> Result<String, SiftStatus> {
    let mut url = SiftStr::new("");
    let status = unsafe { sift_begin_authorization(app, kind.as_ptr(), kind.len(), &raw mut url) };
    if status != SiftStatus::Ok {
        return Err(status);
    }
    // SAFETY: the layer holds the URL until the flow ends or another begins.
    Ok(unsafe { url.as_str() }
        .expect("the URL is UTF-8")
        .to_owned())
}

/// The browser sign-in choices, as `(kind, display_key, scheme_registered)`.
fn providers(app: *mut SiftApp) -> Vec<(String, String, bool)> {
    let mut out = SiftRows::new(&[]);
    assert_eq!(unsafe { sift_providers(app, &raw mut out) }, SiftStatus::Ok);
    // SAFETY: the rows are held by the layer until the next call.
    unsafe { out.as_slice() }
        .iter()
        .filter(|row| row.takes_password == 0)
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

const DERIVED_CLIENT: &str = "123456-abcdef.apps.googleusercontent.com";
const DERIVED_SCHEME: &str = "com.googleusercontent.apps.123456-abcdef";
const OWN_CLIENT: &str = "a-client-that-names-its-own-redirect";
