use super::*;

use sift_layer::model::{
    AccountCondition, Conditions, LinkClass, Metered, Reachability, Scope, Setting, Tier, Value,
};
use sift_layer::{NetworkOverride, Queued};

/// D-14's report: what the platform's path monitor observed, as the shell read it.
///
/// **Facts, not a tier.** The shell reports what its monitor says and the layer resolves the
/// tier, so the six rows of D-58's table are decided once for both shells rather than twice.
/// An ordinal the layer does not know is refused, never read as a permissive default.
#[derive(Debug, Clone, Copy)]
#[repr(C)]
pub struct SiftNetworkConditions<'a> {
    /// One of the `SIFT_REACH_*` values.
    pub reachability: u32,
    /// One of the `SIFT_LINK_*` values.
    pub link: u32,
    /// One of the `SIFT_METERED_*` values. Unknown is the answer wherever the platform did not
    /// resolve one — D-14 forbids guessing *not metered*.
    pub metered: u32,
    /// The platform's own low-data or constrained mode.
    pub constrained: u8,
    /// A stable identity for this network, for FR-35's override; empty where the platform
    /// offers none.
    pub network_identity: SiftStr<'a>,
}

/// A usable path.
pub const SIFT_REACH_ONLINE: u32 = 0;
/// A path that carries packets but not to the provider — D-96.
pub const SIFT_REACH_PORTAL: u32 = 1;
/// A path that is up but restricted — one that needs a connection brought up first, say.
pub const SIFT_REACH_LIMITED: u32 = 2;
/// No path at all.
pub const SIFT_REACH_OFFLINE: u32 = 3;

pub const SIFT_LINK_WIRED: u32 = 0;
pub const SIFT_LINK_WIFI: u32 = 1;
pub const SIFT_LINK_CELLULAR: u32 = 2;
pub const SIFT_LINK_TETHERED: u32 = 3;
pub const SIFT_LINK_VPN: u32 = 4;
/// A report, not a failure: D-14's *when nothing resolves, report unknown*.
pub const SIFT_LINK_UNKNOWN: u32 = 5;

pub const SIFT_METERED_YES: u32 = 0;
pub const SIFT_METERED_NO: u32 = 1;
pub const SIFT_METERED_UNKNOWN: u32 = 2;

/// D-58's tiers, as [`sift_network_tier`] reports them.
pub const SIFT_TIER_UNRESTRICTED: u32 = 0;
pub const SIFT_TIER_CONSERVATIVE: u32 = 1;
pub const SIFT_TIER_MINIMAL: u32 = 2;
pub const SIFT_TIER_OFFLINE_PORTAL: u32 = 3;
pub const SIFT_TIER_OFFLINE_NO_PATH: u32 = 4;
pub const SIFT_TIER_PAUSED: u32 = 5;

impl SiftNetworkConditions<'_> {
    /// The application's reading of the report, or nothing where an ordinal is unknown.
    ///
    /// # Safety
    /// The identity must point to its length in UTF-8.
    unsafe fn conditions(&self) -> Option<Conditions> {
        // SAFETY: the caller's obligation.
        let identity = unsafe { self.network_identity.as_str() };
        Some(Conditions {
            reachability: match self.reachability {
                SIFT_REACH_ONLINE => Reachability::Online,
                SIFT_REACH_PORTAL => Reachability::CaptivePortal,
                SIFT_REACH_LIMITED => Reachability::Limited,
                SIFT_REACH_OFFLINE => Reachability::Offline,
                _ => return None,
            },
            link: match self.link {
                SIFT_LINK_WIRED => LinkClass::Wired,
                SIFT_LINK_WIFI => LinkClass::Wifi,
                SIFT_LINK_CELLULAR => LinkClass::Cellular,
                SIFT_LINK_TETHERED => LinkClass::Tethered,
                SIFT_LINK_VPN => LinkClass::Vpn,
                SIFT_LINK_UNKNOWN => LinkClass::Unknown,
                _ => return None,
            },
            metered: match self.metered {
                SIFT_METERED_YES => Metered::Yes,
                SIFT_METERED_NO => Metered::No,
                SIFT_METERED_UNKNOWN => Metered::Unknown,
                _ => return None,
            },
            constrained: self.constrained != 0,
            network_identity: identity.filter(|id| !id.is_empty()).map(str::to_owned),
        })
    }
}

const fn network_tier_ordinal(tier: Tier) -> u32 {
    match tier {
        Tier::Unrestricted => SIFT_TIER_UNRESTRICTED,
        Tier::Conservative => SIFT_TIER_CONSERVATIVE,
        Tier::Minimal => SIFT_TIER_MINIMAL,
        Tier::OfflinePortal => SIFT_TIER_OFFLINE_PORTAL,
        Tier::OfflineNoPath => SIFT_TIER_OFFLINE_NO_PATH,
        Tier::Paused => SIFT_TIER_PAUSED,
    }
}

/// Record what the platform's path monitor observed — D-14, NFR-30.
///
/// **The only way the network reaches the application.** Until a shell calls this the layer
/// plans against Conservative, NFR-30's rule for an unknown metered state; after it, against
/// the tier D-58's table resolves from the report — or, where the report carries a network
/// identity the user gave a tier, against that ([`sift_set_network_override`], FR-35). A shell
/// calls it once at launch with the
/// monitor's first answer and again on every change. Pause is not read from here: D-95 makes
/// it per account, and each account's own pause is consulted where it applies. Nor is FR-36's
/// cap: it is per account too (`PausedByDataCap` is an account condition), its default is no
/// cap, and nothing yet evaluates one, so the installation's tier is resolved as never over it.
///
/// **It takes the session**, so a report made while the worker runs a server search
/// ([`sift_search_server`]) waits on the shell's loop until that round trip ends.
///
/// What changes with it: FR-21's server half is skipped, with a caveat, wherever the tier
/// forbids it — with no path, behind a portal — instead of being attempted and failing; and
/// the resource broker follows the same tier.
///
/// # Safety
/// `app` must be valid; the identity must point to its length in UTF-8.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_set_network_conditions(
    app: *mut SiftApp,
    conditions: SiftNetworkConditions<'_>,
) -> SiftStatus {
    guard(|| {
        // SAFETY: the caller's obligation.
        let observed = unsafe { conditions.conditions() }.ok_or(Failed)?;
        // SAFETY: as above.
        unsafe { layer(app) }?.set_network_conditions(observed)
    })
}

/// [`sift_network_override`]'s answer where the user has given this network no tier, and
/// [`sift_set_network_override`]'s argument for handing it back to detection.
pub const SIFT_OVERRIDE_NONE: u32 = 100;
/// [`sift_network_override`]'s answer where the network last reported has no identity, so no
/// answer could be remembered for it — a shell offers no override there.
pub const SIFT_OVERRIDE_UNAVAILABLE: u32 = 101;

/// FR-35 — give the network last reported a tier of the user's choosing, which wins over
/// detection there every time (NFR-35), or hand it back to detection.
///
/// `tier` is [`SIFT_TIER_UNRESTRICTED`], [`SIFT_TIER_CONSERVATIVE`], [`SIFT_TIER_MINIMAL`] or
/// [`SIFT_OVERRIDE_NONE`]. The override corrects detection's guess about cost, never
/// reachability: with no path or behind a portal the tier stays offline, and pause is the
/// account's (D-95). **Persisted by network identity before it is applied**, so it is planned
/// against at once and again whenever that network returns, across restarts.
///
/// Fails, and changes nothing, for any other ordinal, where the network has no identity, or
/// where the registry refused the answer.
///
/// # Safety
/// `app` must be valid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_set_network_override(app: *mut SiftApp, tier: u32) -> SiftStatus {
    guard(|| {
        let tier = match tier {
            SIFT_TIER_UNRESTRICTED => Some(Tier::Unrestricted),
            SIFT_TIER_CONSERVATIVE => Some(Tier::Conservative),
            SIFT_TIER_MINIMAL => Some(Tier::Minimal),
            SIFT_OVERRIDE_NONE => None,
            _ => return Err(Failed),
        };
        // SAFETY: the caller's obligation.
        unsafe { layer(app) }?.set_network_override(tier)
    })
}

/// FR-35's override for the network last reported: one of the `SIFT_TIER_*` values it can
/// hold, [`SIFT_OVERRIDE_NONE`] where detection decides, or [`SIFT_OVERRIDE_UNAVAILABLE`]
/// where the network has no identity to key one on.
///
/// # Safety
/// `app` and `out` must be valid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_network_override(app: *mut SiftApp, out: *mut u32) -> SiftStatus {
    unsafe {
        guard_out(out, || {
            Ok(match layer(app)?.network_override()? {
                NetworkOverride::Unavailable => SIFT_OVERRIDE_UNAVAILABLE,
                NetworkOverride::None => SIFT_OVERRIDE_NONE,
                NetworkOverride::Tier(tier) => network_tier_ordinal(tier),
            })
        })
    }
}

/// The tier the application is planning against — one of the `SIFT_TIER_*` values.
///
/// # Safety
/// `app` and `out` must be valid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_network_tier(app: *mut SiftApp, out: *mut u32) -> SiftStatus {
    unsafe {
        guard_out(out, || {
            Ok(network_tier_ordinal(layer(app)?.network_tier()?))
        })
    }
}

/// D-101's settings: every one, with its scope, its default and what it currently holds.
///
/// **Enumerated across the boundary rather than known by each shell.** The surface is written
/// twice, in Swift and in GTK, and a default chosen independently by two shells is two
/// products — the ones that matter most being the ones that look least like decisions: the
/// dark transform is off, the debug surfaces are off, and there is no data cap.
///
/// # Safety
/// `app` and `out` must be valid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_settings(
    app: *mut SiftApp,
    out: *mut SiftRows<'static, SiftSetting<'static>>,
) -> SiftStatus {
    unsafe {
        guard_out(out, || {
            let handle = handle(app)?;
            let settings = handle
                .layer
                .settings()?
                .into_iter()
                .map(|(setting, value)| (setting, value.as_text()))
                .collect();
            handle.settings.lend(settings, SiftSetting::of)
        })
    }
}

/// Record a setting.
///
/// # Safety
/// `app` must be valid; both strings must point to their lengths in UTF-8.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_set_setting(
    app: *mut SiftApp,
    key: *const u8,
    key_len: usize,
    value: *const u8,
    value_len: usize,
) -> SiftStatus {
    // SAFETY: the caller's obligation.
    guard(|| unsafe {
        layer(app)?.set_setting(borrowed(key, key_len)?, borrowed(value, value_len)?)
    })
}

/// Record an account setting — D-101's other table.
///
/// **Separate from [`sift_set_setting`] because the scope split is the storage split.** An
/// account setting goes with the account when it is removed and an installation setting does
/// not, and a single entry point taking a key would have to guess which table a key belongs to
/// from the key itself — which is exactly the ambiguity the two tables exist to remove.
///
/// The two security-state rows are refused here as they are there: the per-sender lists are
/// records of decisions the user made in context, shown and revoked where the decision was
/// made rather than bulk-edited in a screen away from any message.
///
/// # Safety
/// `app` must be valid; every string must point to its length in UTF-8.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_set_account_setting(
    app: *mut SiftApp,
    label: *const u8,
    label_len: usize,
    key: *const u8,
    key_len: usize,
    value: *const u8,
    value_len: usize,
) -> SiftStatus {
    // SAFETY: the caller's obligation.
    guard(|| unsafe {
        layer(app)?.set_account_setting(
            borrowed(label, label_len)?,
            borrowed(key, key_len)?,
            borrowed(value, value_len)?,
        )
    })
}

/// What an account setting currently holds.
///
/// The text lives in the layer until the next call replaces it, like every other borrowed
/// string here.
///
/// # Safety
/// `app` and `out` must be valid; both strings must point to their lengths in UTF-8.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_account_setting(
    app: *mut SiftApp,
    label: *const u8,
    label_len: usize,
    key: *const u8,
    key_len: usize,
    out: *mut SiftStr<'static>,
) -> SiftStatus {
    unsafe {
        guard_out(out, || {
            let handle = handle(app)?;
            let value = handle
                .layer
                .account_setting(borrowed(label, label_len)?, borrowed(key, key_len)?)?;
            handle.account_setting.lend(value.as_text())
        })
    }
}

/// A boolean.
pub const SIFT_SETTING_FLAG: u32 = 0;
/// A count, a byte budget, or a duration in milliseconds. The unit is the setting's.
pub const SIFT_SETTING_NUMBER: u32 = 1;
pub const SIFT_SETTING_TEXT: u32 = 2;

/// One setting, as D-101 enumerates it.
#[derive(Debug)]
#[repr(C)]
pub struct SiftSetting<'a> {
    /// Stable, and never renumbered.
    pub key: SiftStr<'a>,
    /// Which requirement or decision owns it, so a reviewer can find the argument rather than
    /// the value. For the specification only: D-101 keeps identifiers out of the settings window.
    pub owner: SiftStr<'a>,
    /// The shipped default, for flags. Empty for the other kinds, whose defaults are numbers
    /// and lists a screen shows differently anyway.
    pub default: SiftStr<'a>,
    /// What it currently holds.
    pub value: SiftStr<'a>,
    pub kind: u32,
    /// Whether it goes with the account under FR-4, rather than surviving every removal.
    pub account_scoped: u8,
    /// **Security state rather than a preference.** A record of decisions the user made in
    /// context. A shell shows these and revokes from them; it does not offer bulk editing of
    /// them in a screen away from any message.
    pub security_state: u8,
}

/// FR-34's queue: what is durably enqueued, per account, by state.
///
/// **This is the surface a person uses to check that nothing was sent.** An account that is
/// watched but not written to accumulates intents here, and being able to look at them — and
/// see that every one is `Pending` — is what makes the read-only posture something a user can
/// verify rather than something they are told.
///
/// The rows borrow from the layer and are replaced by the next call.
///
/// # Safety
/// `app` and `out` must be valid; `account` must point to `account_len` bytes of UTF-8.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_queue(
    app: *mut SiftApp,
    account: *const u8,
    account_len: usize,
    out: *mut SiftRows<'static, SiftQueued<'static>>,
) -> SiftStatus {
    unsafe {
        guard_out(out, || {
            let handle = handle(app)?;
            let queued = handle.layer.queue(borrowed(account, account_len)?)?;
            handle.queue.lend(queued, SiftQueued::of)
        })
    }
}

/// One durably enqueued intent, as FR-34 shows it.
#[derive(Debug)]
#[repr(C)]
pub struct SiftQueued<'a> {
    /// The change's own identifier: what [`sift_retry_intent`] and [`sift_dismiss_intent`]
    /// take. Not a message's.
    pub id: SiftId,
    pub message: SiftId,
    /// FR-13's closed set, by name; or `unrecognised`, for one a later build queued and this
    /// one cannot read (NFR-48).
    pub intent: SiftStr<'a>,
    /// D-85's six states. `Pending` for everything on an account that is watched and not
    /// written to — which is the whole point of being able to read this.
    pub state: SiftStr<'a>,
    pub attempts: u32,
    /// Intents against one message apply strictly in this order. Always, including through
    /// batching, retry and a restart.
    pub sequence: u64,
    /// Whether [`sift_retry_intent`] would take it: it has stopped, this build knows what it
    /// is, and its account can carry it now. A stopped change this is zero for can still be
    /// dismissed.
    pub can_retry: u8,
}

/// FR-34's per-subsystem live bytes, and the residual nothing claimed.
///
/// The residual is reported rather than distributed. D-24's attribution is a tagging
/// allocator, and a number that added up perfectly would mean the tagging was being papered
/// over — an unattributed remainder is what an honest measurement of it looks like.
///
/// # Safety
/// `app` and `out` must be valid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_memory(
    app: *mut SiftApp,
    out: *mut SiftRows<'static, SiftSubsystemBytes<'static>>,
) -> SiftStatus {
    unsafe {
        guard_out(out, || {
            handle(app)?
                .memory
                .lend(sift_layer::memory(), SiftSubsystemBytes::of)
        })
    }
}

/// D-35's per-subsystem counters, as text, for a fatal-signal handler to copy into its report.
///
/// Writes `name live_bytes` lines into `out` — every subsystem in FR-34's order, then the
/// attributed total — and returns how many bytes it wrote. A line that does not fit whole is
/// left out with everything after it. A null `out` writes nothing and returns zero.
///
/// **The one entry point a signal handler may call.** It takes no `SiftApp`, because the
/// counters are the allocator's and outlive the layer, and a handler cannot know whether the
/// layer it would name is mid-teardown. It allocates nothing, takes no lock, touches no
/// thread-local and has no reachable panic, so it is safe to call from a handler on any thread
/// at any moment — including one that interrupted the allocator itself, where a torn reading
/// is the worst it can return.
///
/// # Safety
/// `out` must be null or valid for `capacity` bytes of writes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_crash_counters(out: *mut u8, capacity: usize) -> usize {
    if out.is_null() {
        return 0;
    }
    // SAFETY: the caller's obligation — `out` is valid for `capacity` bytes of writes.
    let buffer = unsafe { core::slice::from_raw_parts_mut(out, capacity) };
    sift_alloc::write_counters(buffer)
}

/// One subsystem's live bytes.
#[derive(Debug)]
#[repr(C)]
pub struct SiftSubsystemBytes<'a> {
    pub name: SiftStr<'a>,
    /// **Signed.** A subsystem that frees in one task what another allocated reads negative,
    /// and clamping that to zero would hide the one number that says the tagging is wrong.
    pub live_bytes: i64,
}

/// FR-33's debug view: which stages ran, over a document already open.
///
/// Available in release builds behind a preference, per FR-33 — the gating is the shell's,
/// because the preference is the shell's.
///
/// # Safety
/// `app` and `out` must be valid; `token` must point to `token_len` bytes of UTF-8.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_document_stages(
    app: *mut SiftApp,
    token: *const u8,
    token_len: usize,
    out: *mut SiftRows<'static, SiftStr<'static>>,
) -> SiftStatus {
    unsafe {
        guard_out(out, || {
            let handle = handle(app)?;
            let open = handle.layer.document(borrowed(token, token_len)?)?;
            handle
                .stages
                .lend(open.document.stages.clone(), |s| SiftStr::new(s))
        })
    }
}

/// D-49's annunciator: the one condition worth drawing, across every account.
///
/// **One badge, not a list.** `AccountCondition`'s ordering is the precedence, so this is a
/// `min` over what applies — and `Healthy` renders nothing at all, because a badge that is
/// always present is a badge nobody reads.
///
/// This is a poll rather than a push on purpose. The push exists too: D-67's
/// `account_condition_changed` host callback is what wakes a shell with no window, because
/// `NeedsAuthentication` is the one condition that MUST reach the user with nothing on screen.
/// A shell that had only the callback could not draw the badge when a window opens.
///
/// # Safety
/// `app` and `out` must be valid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_annunciator(
    app: *mut SiftApp,
    out: *mut SiftAnnunciator,
) -> SiftStatus {
    unsafe {
        guard_out(out, || {
            let shown = layer(app)?.annunciator()?;
            Ok(SiftAnnunciator {
                condition: SiftCondition::of(shown.condition),
                accounts: shown.accounts,
                asks_something_of_the_user: u8::from(shown.condition.asks_something_of_the_user()),
                reaches_the_user_without_a_window: u8::from(
                    shown.condition.reaches_the_user_without_a_window(),
                ),
                attention: accounts::attention_wire(shown.attention),
                offers_pause: u8::from(shown.offers_pause),
                offers_resume: u8::from(shown.offers_resume),
            })
        })
    }
}

/// D-49's ten conditions, in precedence order. Lower is worse.
///
/// A `#[repr(transparent)]` newtype with constants rather than a C enum, because cbindgen
/// emits an enum as both a tagged type and a typedef and Swift then sees the name twice.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(transparent)]
pub struct SiftCondition(pub u32);

impl SiftCondition {
    /// FR-2. **The one condition that must reach the user with no window open.**
    pub const NEEDS_AUTHENTICATION: Self = Self(0);
    /// Also what a full disk produces: mutations stop rather than being applied optimistically
    /// to a store Sift cannot write.
    pub const STORAGE_UNAVAILABLE: Self = Self(1);
    /// FR-22. Never resumes on its own, which is why it is not the same as the next one.
    pub const PAUSED_BY_USER: Self = Self(2);
    /// FR-36. Resumes when the accounting period rolls over.
    pub const PAUSED_BY_DATA_CAP: Self = Self(3);
    /// The account's server could not be reached on L-37 consecutive syncs while the network
    /// was up (#250). [`SiftAccount::unreachable`] says how.
    pub const SERVER_UNREACHABLE: Self = Self(4);
    /// The account's server answered and refused it access for a reason that holds for the
    /// whole account. [`SiftAccount::refused`] says which.
    pub const ACCESS_REFUSED: Self = Self(5);
    /// **Progress, not a fault.** The user action is nothing, and presenting it as a fault
    /// would be dishonest.
    pub const RECOVERING: Self = Self(6);
    /// NFR-29. A capability went away, or resynchronization has no efficient path.
    pub const DEGRADED: Self = Self(7);
    /// A quarantined intent, or triage held on an account that is watched but not written to.
    pub const ATTENTION: Self = Self(8);
    /// Draws nothing.
    pub const HEALTHY: Self = Self(9);

    pub(crate) const fn of(condition: AccountCondition) -> Self {
        use AccountCondition as C;
        match condition {
            C::NeedsAuthentication => Self::NEEDS_AUTHENTICATION,
            C::StorageUnavailable => Self::STORAGE_UNAVAILABLE,
            C::PausedByUser => Self::PAUSED_BY_USER,
            C::PausedByDataCap => Self::PAUSED_BY_DATA_CAP,
            C::ServerUnreachable => Self::SERVER_UNREACHABLE,
            C::AccessRefused => Self::ACCESS_REFUSED,
            C::Recovering => Self::RECOVERING,
            C::Degraded => Self::DEGRADED,
            C::Attention => Self::ATTENTION,
            C::Healthy => Self::HEALTHY,
        }
    }
}

/// What the badge draws.
#[derive(Debug)]
#[repr(C)]
pub struct SiftAnnunciator {
    pub condition: SiftCondition,
    /// How many accounts are in it. One account in trouble and five is a different sentence.
    pub accounts: u32,
    /// Whether the user has something to do. `RECOVERING` is the interesting zero.
    pub asks_something_of_the_user: u8,
    pub reaches_the_user_without_a_window: u8,
    /// Where the condition is [`SiftCondition::ATTENTION`], every reason the accounts in it have,
    /// as one of the `SIFT_ACCOUNT_ATTENTION_*` values; the `NONE` value otherwise.
    pub attention: u32,
    /// Whether `app.pause-sync` would change something. Also one with no account, because
    /// FR-22's surface always holds one of the two verbs.
    pub offers_pause: u8,
    /// Whether `app.resume-sync` would change something. **Both are one where only some accounts
    /// are paused** (D-95), and a shell then offers both.
    pub offers_resume: u8,
}

impl SiftSetting<'static> {
    fn of((s, value): &'static (&'static Setting, String)) -> Self {
        Self {
            key: SiftStr::new(s.key),
            owner: SiftStr::new(s.owner),
            default: SiftStr::new(match &s.default {
                Value::Flag(true) => "true",
                Value::Flag(false) => "false",
                _ => "",
            }),
            value: SiftStr::new(value),
            kind: match s.default {
                Value::Flag(_) => SIFT_SETTING_FLAG,
                Value::Number(_) => SIFT_SETTING_NUMBER,
                Value::Text(_) => SIFT_SETTING_TEXT,
            },
            account_scoped: u8::from(s.scope == Scope::Account),
            security_state: u8::from(s.is_security_state),
        }
    }
}

impl SiftQueued<'static> {
    fn of(q: &'static Queued) -> Self {
        Self {
            id: SiftId::from_u128(q.id),
            message: SiftId::from_u128(q.message.as_u128()),
            intent: SiftStr::new(q.intent),
            state: SiftStr::new(q.state),
            attempts: q.attempts,
            sequence: q.sequence,
            can_retry: u8::from(q.can_retry),
        }
    }
}

impl SiftSubsystemBytes<'static> {
    const fn of((name, live_bytes): &'static (&'static str, i64)) -> Self {
        Self {
            name: SiftStr::new(name),
            live_bytes: *live_bytes,
        }
    }
}
