//! D-14, D-58 and FR-35 — the network-derived policy tier: what the shell reports the platform
//! observed, and the user's override for the network it observed.

use crate::App;

impl App {
    /// The network-derived policy tier, as detection or the user's per-network override
    /// resolved it — D-14, FR-35. Recorded rather than detected here: the platform monitor is
    /// the shell's, and the layer only plans against its answer.
    pub fn set_network_tier(&mut self, tier: sift_net::tier::Tier) {
        self.network = tier;
        self.resources_under_tier();
    }

    /// The tier last recorded by [`App::set_network_tier`].
    #[must_use]
    pub const fn network_tier(&self) -> sift_net::tier::Tier {
        self.network
    }

    /// Record what the platform's path monitor observed, and plan against the tier D-58's
    /// table resolves from it — or the user's override for this network, which wins (FR-35).
    pub fn observe_network(&mut self, conditions: sift_net::condition::Conditions) {
        self.observed = Some(conditions);
        self.resolve_network();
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
