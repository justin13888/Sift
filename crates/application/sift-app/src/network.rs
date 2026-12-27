//! D-14, D-58 and FR-35 — the network-derived policy tier: what the shell reports the platform
//! observed, and the user's override for the network it observed.

use crate::App;

impl App {
    /// The network-derived policy tier, as detection or the user's per-network override
    /// resolved it — D-14, FR-35. Recorded rather than detected here: the platform monitor is
    /// the shell's, and the layer only plans against its answer.
    ///
    /// A tier that no longer prefers push hangs up every held change stream (#327), and one
    /// that polls at another interval re-arms what the wheel holds (#169) — only what it
    /// holds: nothing is scheduled by a network report alone.
    pub fn set_network_tier(&mut self, tier: sift_net::tier::Tier) {
        let moved = tier.polls_inbox_only() != self.network.polls_inbox_only();
        self.network = tier;
        if moved && !self.armed.is_empty() {
            self.arm_periodic();
        }
        self.resources_under_tier();
        self.hang_up_streams(false);
    }

    /// The tier last recorded by [`App::set_network_tier`].
    #[must_use]
    pub const fn network_tier(&self) -> sift_net::tier::Tier {
        self.network
    }

    /// Record what the platform's path monitor observed, and plan against the tier D-58's
    /// table resolves from it — or the user's override for this network, which wins (FR-35).
    ///
    /// **A path change hangs up every held change stream** (NFR-33, #327): its socket was
    /// dialled over the path before, and the next fire on a usable path opens it again. A
    /// change of path is one of reachability, link or network identity; a report that changes
    /// only how the same path is metered or constrained is a change of tier, not of path.
    ///
    /// **It also ends every account's waits after failed attempts** (D-137), so each account whose
    /// last poll failed is polled at the wheel's next fire, in Minimal too: a server out of
    /// reach over the last path may answer over this one.
    pub fn observe_network(&mut self, conditions: sift_net::condition::Conditions) {
        let moved = self.observed.as_ref().is_none_or(|before| {
            before.reachability != conditions.reachability
                || before.link != conditions.link
                || before.network_identity != conditions.network_identity
        });
        self.observed = Some(conditions);
        self.resolve_network();
        if moved {
            self.hang_up_streams(true);
            self.end_all_waits();
        }
    }

    /// Whether the network last reported has an identity FR-35's override can be keyed on.
    ///
    /// Where it has none there is nothing to remember an answer against, so a shell offers
    /// no override rather than one that would be forgotten at the next path change.
    #[must_use]
    pub fn network_identified(&self) -> bool {
        self.network_identity().is_some()
    }

    /// The user's override for the network last reported, if they gave one.
    #[must_use]
    pub fn network_override(&self) -> Option<sift_net::tier::Tier> {
        self.network_identity()
            .and_then(|identity| self.overrides.get(identity))
    }

    /// FR-35 — give the network last reported a tier of the user's choosing, or hand it back
    /// to detection where `tier` is `None`.
    ///
    /// **Persisted before it is applied** (NFR-35): an answer the registry refused is not
    /// planned against, because one the next launch forgets is an override that silently
    /// stops winning.
    ///
    /// # Errors
    /// The network has no identity, the tier is not one a network can be given, or the
    /// registry refused.
    pub fn set_network_override(
        &mut self,
        tier: Option<sift_net::tier::Tier>,
    ) -> Result<(), String> {
        let identity = self
            .network_identity()
            .ok_or("this network has no identity to remember an answer by")?
            .to_owned();
        if let Some(tier) = tier
            && !tier.is_overridable()
        {
            return Err(format!("{tier:?} is not a tier a network can be given"));
        }
        if let Some(container) = self.container.as_mut() {
            container.set_network_override(&identity, tier)?;
        }
        match tier {
            Some(tier) => {
                let _ = self.overrides.set(&identity, tier);
            }
            None => self.overrides.clear(&identity),
        }
        self.resolve_network();
        Ok(())
    }

    fn network_identity(&self) -> Option<&str> {
        self.observed
            .as_ref()
            .and_then(|c| c.network_identity.as_deref())
    }

    /// The tier from the last report and the overrides. Pause and FR-36's cap are not read
    /// here: D-95 makes both the account's, consulted where each applies.
    pub(crate) fn resolve_network(&mut self) {
        let Some(observed) = self.observed.as_ref() else {
            return;
        };
        let detected = sift_net::tier::Tier::resolve(observed, false, false);
        let tier = self.overrides.apply(observed, detected);
        self.set_network_tier(tier);
    }
}
