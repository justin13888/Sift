//! What the platform reports — the network and memory pressure — with the settings, the queue
//! FR-34's panel draws, and D-49's annunciator.

use sift_app::settings::{SETTINGS, Setting, Value};
use sift_foundation::condition::{AccountCondition, AttentionReason};
use sift_foundation::identity::LocalId;
use sift_governor::{Pressure, Tier as PressureTier};
use sift_net::condition::Conditions;
use sift_net::tier::Tier;
use sift_observe::cache::Report as CacheReport;
use sift_subsystem::Subsystem;

use crate::jobs::ask_filter_build;
use crate::layer::Layer;
use crate::post::{Task, ensure_timer, post};
use crate::work::Job;
use crate::{Failed, count};

/// FR-35's override of the network tier, for the network in use.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NetworkOverride {
    /// The platform gives this network no stable identity, so there is nothing to key one on.
    Unavailable,
    /// None was chosen.
    None,
    Tier(Tier),
}

/// One queued change, as FR-34's panel draws it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Queued {
    /// What [`Layer::retry_intent`] and [`Layer::dismiss_intent`] name it by.
    pub id: u128,
    pub message: LocalId,
    /// FR-13's name for it, or `unrecognised` where a later build wrote it.
    pub intent: &'static str,
    pub state: &'static str,
    pub attempts: u32,
    pub sequence: u64,
    /// Whether it has stopped and a person may ask for it to be tried again.
    pub can_retry: bool,
}

/// D-49's one always-visible condition, over every account.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Annunciator {
    pub condition: AccountCondition,
    /// How many accounts are in it.
    pub accounts: u32,
    /// Every reason those accounts need attention, where that is the condition.
    pub attention: Option<AttentionReason>,
    /// Whether pausing everything would change something (D-95). True with no account.
    pub offers_pause: bool,
    /// Whether resuming everything would. Both are true where only some accounts are paused.
    pub offers_resume: bool,
}

/// D-24's live bytes per subsystem, and what is attributed in all, for FR-34's panel.
///
/// Signed, because it is signed underneath: a subsystem that frees in one task what another
/// allocated reads negative, and clamping it to zero would hide the one number that says the
/// tagging is wrong.
#[must_use]
pub fn memory() -> Vec<(&'static str, i64)> {
    Subsystem::ALL
        .iter()
        .map(|s| (s.name(), sift_alloc::live_bytes(*s)))
        .chain([("attributed", sift_alloc::total_attributed())])
        .collect()
}

impl Layer {
    /// FR-34's *every cache's statistics*: each cache held in memory, with the budget it declared.
    ///
    /// # Errors
    /// The session is poisoned.
    pub fn caches(&self) -> Result<Vec<CacheReport>, Failed> {
        Ok(self.locked()?.app().declared_caches().reports().to_vec())
    }

    /// D-14's report of what the platform's path monitor observed. **Facts, not a tier**: the
    /// layer resolves D-58's.
    ///
    /// # Errors
    /// The session is poisoned.
    pub fn set_network_conditions(&self, observed: Conditions) -> Result<(), Failed> {
        self.locked()?.app_mut().observe_network(observed);
        Ok(())
    }

    /// FR-35's override for the network in use, or `None` to clear it.
    ///
    /// # Errors
    /// The network has no identity to key it on, the tier is not one a person chooses, or it
    /// could not be recorded.
    pub fn set_network_override(&self, tier: Option<Tier>) -> Result<(), Failed> {
        self.locked()?
            .app_mut()
            .set_network_override(tier)
            .map_err(|_| Failed)
    }

    /// The override in force for the network in use.
    ///
    /// # Errors
    /// The session is poisoned.
    pub fn network_override(&self) -> Result<NetworkOverride, Failed> {
        let session = self.locked()?;
        let app = session.app();
        Ok(if app.network_identified() {
            app.network_override()
                .map_or(NetworkOverride::None, NetworkOverride::Tier)
        } else {
            NetworkOverride::Unavailable
        })
    }

    /// D-58's tier, as the layer resolved it.
    ///
    /// # Errors
    /// The session is poisoned.
    pub fn network_tier(&self) -> Result<Tier, Failed> {
        Ok(self.locked()?.app().network_tier())
    }

    /// D-101's register, each setting with its value here.
    ///
    /// # Errors
    /// The session is poisoned.
    pub fn settings(&self) -> Result<Vec<(&'static Setting, Value)>, Failed> {
        let session = self.locked()?;
        Ok(SETTINGS
            .iter()
            .map(|s| {
                let value = session
                    .app()
                    .setting(s.key)
                    .unwrap_or_else(|_| s.default.clone());
                (s, value)
            })
            .collect())
    }

    /// Change an installation's setting. The value is read as the setting's own kind.
    ///
    /// # Errors
    /// There is no such setting, the value is not one it takes, or it could not be recorded.
    pub fn set_setting(&self, key: &str, value: &str) -> Result<(), Failed> {
        self.locked()?
            .app_mut()
            .set_setting(key, value)
            .map_err(|_| Failed)
    }

    /// Change one account's setting, by label.
    ///
    /// A pause among them is part of what a shell draws about the account, so it is told on the
    /// next hop, as it is of a pause over every account.
    ///
    /// # Errors
    /// As [`Layer::set_setting`], or no account is under that label.
    pub fn set_account_setting(&self, label: &str, key: &str, value: &str) -> Result<(), Failed> {
        self.locked()?
            .app_mut()
            .set_account_setting(label, key, value)
            .map_err(|_| Failed)?;
        post(self, Task::Deliver);
        Ok(())
    }

    /// One account's setting, by label.
    ///
    /// # Errors
    /// As [`Layer::set_account_setting`].
    pub fn account_setting(&self, label: &str, key: &str) -> Result<Value, Failed> {
        self.locked()?
            .app()
            .account_setting(label, key)
            .map_err(|_| Failed)
    }

    /// What one account has queued, by label — FR-34.
    ///
    /// # Errors
    /// No account is under that label.
    pub fn queue(&self, label: &str) -> Result<Vec<Queued>, Failed> {
        let mut session = self.locked()?;
        let account = session.app_mut().account(label).map_err(|_| Failed)?;
        Ok(account
            .queue
            .entries()
            .iter()
            .map(|e| Queued {
                id: e.id,
                message: e.message,
                intent: e.operation(),
                state: e.state.name(),
                attempts: e.attempts,
                sequence: e.sequence,
                can_retry: e.retryable(&account.capabilities),
            })
            .collect())
    }

    /// D-49's annunciator, over every account.
    ///
    /// # Errors
    /// The session is poisoned.
    pub fn annunciator(&self) -> Result<Annunciator, Failed> {
        let shown = self.locked()?.app_mut().annunciator();
        Ok(Annunciator {
            condition: shown.condition,
            accounts: count(shown.accounts),
            attention: shown.attention,
            offers_pause: shown.offers_pause,
            offers_resume: shown.offers_resume,
        })
    }

    /// The platform's report of memory pressure — D-93 — and the tier it led to.
    ///
    /// **The one call that calls the host back**, from inside itself: a climb into L3 destroys
    /// every window and one into L2 every body view, both issued and never awaited.
    ///
    /// # Errors
    /// The session is poisoned.
    pub fn memory_pressure(&self, pressure: Pressure) -> Result<PressureTier, Failed> {
        let (transition, tier, engine, answered, renders) = {
            let mut session = self.locked()?;
            let app = session.app_mut();
            let transition = app.memory_pressure(pressure);
            // **Arm the wheel here, or a held tier has no clock.** The governor's hysteresis
            // is advanced by wheel fires, and on an installation with no accounts nothing else
            // ever arms one — so pressure would raise the tier and it would stay raised for
            // the life of the process, every window destroyed and nothing to bring it back.
            // This is the only path that can put the application into a tier, so it is the
            // path that has to give it a clock.
            app.arm_periodic();
            let engine = app.start_filter_build();
            (
                transition,
                app.tier(),
                engine,
                app.bodies_answered(),
                app.renders_pending(),
            )
        };
        if engine {
            ask_filter_build(self);
        }
        // A document given up with its body already here leaves the body to be written, which is
        // the render lane's and not this loop's (#492).
        if renders {
            let _ = self.dispatch(Job::Render);
        }
        ensure_timer(self);

        // Outside the session lock, because it calls into the shell and a shell destroying its
        // windows will call back — which is the self-deadlock the sink lock had.
        if let Some(transition) = transition {
            if transition.sheds.contains(&Subsystem::Shell) {
                // L3 destroys every window and every window shell's view hierarchy, and leaves
                // the application shell that owns the always-on surface. Removing that too
                // would make a resident process the user can only kill.
                self.host.destroy_every_window();
            } else if transition.sheds.contains(&Subsystem::Bodyview) {
                // L2 keeps the windows and destroys the body views in them (#359). Keyed on
                // the governor's own list, so only a climb issues it: a step down sheds
                // nothing, and a climb into L3 takes the body views with their windows.
                self.host.destroy_every_body_view();
            }
        }
        // The documents the climb gave up are answered after the views they were for are gone,
        // so a reader hears that its body went before it hears that its request came to nothing.
        if answered {
            post(self, Task::Answered);
        }
        Ok(tier)
    }
}
