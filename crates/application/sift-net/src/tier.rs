//! D-58, D-95 — the policy tiers.

use crate::condition::{Conditions, LinkClass, Metered, Reachability};

/// The six tiers.
///
/// D-58 makes pause the **sixth row** rather than a second mechanism beside them, which
/// resolves a contradiction the documents carried: FR-22's pause and FR-36's cap were
/// specified separately and would have been implemented twice.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Tier {
    /// Wired or wifi, definitely unmetered.
    Unrestricted,
    /// Metered unknown or guessed, or cellular.
    Conservative,
    /// Metered, or the platform's constrained mode.
    Minimal,
    /// A captive portal. **One bounded reattempt per L-28**, of the account's own next
    /// operation — D-96, never a probe to a detection host.
    OfflinePortal,
    /// No path. **Zero connection attempts of any kind**, including the reattempt above,
    /// until the path returns — NFR-38.
    OfflineNoPath,
    /// The user paused, or the FR-36 cap was reached.
    Paused,
}

impl Tier {
    /// Resolve a tier from the network and from state Sift holds.
    ///
    /// D-58 records that this is a wider input than the table implies: the tier comes from
    /// the network's answer **and** from whether the user paused or the cap fired.
    #[must_use]
    pub fn resolve(conditions: &Conditions, paused: bool, over_cap: bool) -> Self {
        if paused || over_cap {
            return Self::Paused;
        }
        match conditions.reachability {
            // Offline is **two states**, and collapsing them contradicts NFR-38: a portal is
            // a usable path that lies, and airplane mode is the absence of a path where a
            // probe can only fail.
            Reachability::Offline => return Self::OfflineNoPath,
            Reachability::CaptivePortal => return Self::OfflinePortal,
            Reachability::Limited | Reachability::Online => {}
        }
        if conditions.constrained || conditions.metered == Metered::Yes {
            return Self::Minimal;
        }
        // NFR-30: **unknown metered maps to Conservative, never Unrestricted.**
        if conditions.metered == Metered::Unknown
            || matches!(conditions.link, LinkClass::Cellular | LinkClass::Unknown)
        {
            return Self::Conservative;
        }
        Self::Unrestricted
    }

    /// Whether the mutation queue flushes.
    ///
    /// **True in every tier above offline, including Paused.** This is the contradiction
    /// D-58 resolves: what pause stops is *fetching*. A pause that also held mutations would
    /// mean a user who archived something and then paused had an archive that never
    /// happened, which is not what the affordance says.
    #[must_use]
    pub const fn mutations_flush(self) -> bool {
        !matches!(self, Self::OfflinePortal | Self::OfflineNoPath)
    }

    /// The steady-state byte budget this tier must stay inside, per account per hour.
    ///
    /// **NFR-31**'s 10 KB/hour for Minimal was restated from 50 KB for internal coherence
    /// rather than measurement: NFR-15's 1 KB per minute is 60 KB an hour, so the old figure
    /// asked the second-most-restricted tier to save seventeen per cent.
    #[must_use]
    pub const fn steady_state_bytes_per_hour(self) -> Option<u64> {
        match self {
            Self::Minimal => Some(10 * 1024),
            Self::OfflinePortal | Self::OfflineNoPath | Self::Paused => Some(0),
            Self::Unrestricted | Self::Conservative => None,
        }
    }

    /// Whether any speculative prefetch is permitted — NFR-32.
    #[must_use]
    pub const fn prefetch(self) -> bool {
        matches!(self, Self::Unrestricted)
    }

    /// Whether bodies are fetched ahead of being asked for.
    #[must_use]
    pub const fn prefetch_bodies(self) -> bool {
        matches!(self, Self::Unrestricted)
    }

    /// Whether the periodic poll reads the inbox's envelopes and nothing else, at L-46 rather
    /// than L-30 — Minimal's row of D-58's table (#169).
    #[must_use]
    pub const fn polls_inbox_only(self) -> bool {
        matches!(self, Self::Minimal)
    }

    /// Whether work a sync finds owed, and nobody asked for, may be fetched for: D-129's
    /// re-check, attachment presence for held mail, and history the envelope budget passed
    /// over.
    ///
    /// Not in Minimal, whose row defers everything but the inbox's envelopes; nor wherever a
    /// fetch a person asks for is refused. It stays owed, so the first sync on a better
    /// network pays it.
    #[must_use]
    pub const fn permits_catch_up(self) -> bool {
        matches!(self, Self::Unrestricted | Self::Conservative)
    }

    /// Whether push is preferred over polling.
    ///
    /// **Inverted on cellular, and only on cellular.** A keepalive is cheap in bytes and
    /// each one promotes the radio to a high-power state through the tail timer, which is
    /// what NFR-37 bounds at six radio-waking events per hour.
    #[must_use]
    pub const fn prefer_push(self, link: LinkClass) -> bool {
        !matches!(link, LinkClass::Cellular)
            && matches!(self, Self::Unrestricted | Self::Conservative)
    }

    /// Whether a server-side search may be sent — FR-21, which puts it under this table.
    ///
    /// **Yes wherever a person may fetch on demand**: it is one bounded request they asked for
    /// (L-32), which NFR-31 excludes from Minimal's steady-state figure as it excludes opening
    /// a message. No while paused, because pause stops fetching and a search is a fetch; no
    /// behind a captive portal, where D-96's one reattempt belongs to the account's own next
    /// operation rather than to a search; and no with no path, which NFR-38 makes zero
    /// attempts of any kind. A search refused here says so rather than returning a silently
    /// smaller set.
    #[must_use]
    pub const fn permits_server_search(self) -> bool {
        matches!(
            self,
            Self::Unrestricted | Self::Conservative | Self::Minimal
        )
    }

    /// Whether FR-35's per-network override may choose this tier, and replace it.
    ///
    /// The three rows a working path resolves to. The offline rows are facts about the path
    /// and Paused is the account's (D-95), so neither is the user's to pick per network.
    #[must_use]
    pub const fn is_overridable(self) -> bool {
        matches!(
            self,
            Self::Unrestricted | Self::Conservative | Self::Minimal
        )
    }

    /// The stable name an override is persisted under — `None` for a tier that cannot be one.
    ///
    /// Spelled out rather than an ordinal, so a stored answer reads the same after the enum
    /// is reordered.
    #[must_use]
    pub const fn override_name(self) -> Option<&'static str> {
        match self {
            Self::Unrestricted => Some("unrestricted"),
            Self::Conservative => Some("conservative"),
            Self::Minimal => Some("minimal"),
            Self::OfflinePortal | Self::OfflineNoPath | Self::Paused => None,
        }
    }

    /// The tier a persisted override names, or `None` for a name no override has.
    #[must_use]
    pub fn from_override_name(name: &str) -> Option<Self> {
        [Self::Unrestricted, Self::Conservative, Self::Minimal]
            .into_iter()
            .find(|t| t.override_name() == Some(name))
    }

    /// Whether any connection may be attempted.
    #[must_use]
    pub const fn may_connect(self) -> bool {
        !matches!(self, Self::OfflineNoPath)
    }
}

/// How long a path change may take to be handled — **NFR-33**.
///
/// Connections torn down within five seconds of the change, and re-established within five
/// seconds of a usable path. Where the new path is offline, **teardown is the whole
/// requirement**: there is nothing to re-establish, and attempting it would be NFR-38's
/// forbidden connection attempt.
pub const PATH_CHANGE_BUDGET: core::time::Duration = core::time::Duration::from_secs(5);

/// FR-35 — a per-network user override, which always wins.
///
/// **NFR-35** is the testable half: the override is persisted **by network identity** and
/// takes precedence over detection every time. Keyed on identity rather than on session,
/// because the network detection is wrong about is one the user returns to.
///
/// "Detection will be wrong sometimes" — tethered Ethernet, a corporate VPN over cellular, a
/// hotspot presenting as wifi. D-14 requires this be **designed in from the start rather
/// than bolted on when detection is found wanting**, because bolting it on means every
/// decision site has to remember to consult it.
///
/// **What it overrides is detection's guess about cost, never reachability.** Only the three
/// rows a working path resolves to can be chosen, and only those three are replaced: no path
/// stays no path, because NFR-38's zero attempts is a fact about the network rather than a
/// judgement about it, and a portal stays a portal under D-96. Pause is not a network row at
/// all — D-95 makes it the account's.
#[derive(Debug, Clone, Default)]
pub struct Overrides {
    entries: Vec<(String, Tier)>,
}

impl Overrides {
    /// Record the user's tier for one network, replacing any it had.
    ///
    /// Refused — `false`, and nothing recorded — for a tier that is not
    /// [`Tier::is_overridable`].
    #[must_use]
    pub fn set(&mut self, network_identity: &str, tier: Tier) -> bool {
        if !tier.is_overridable() {
            return false;
        }
        self.clear(network_identity);
        self.entries.push((network_identity.to_owned(), tier));
        true
    }

    /// Forget one network's override, so detection decides there again.
    pub fn clear(&mut self, network_identity: &str) {
        self.entries.retain(|(id, _)| id != network_identity);
    }

    /// The override recorded for one network, if any.
    #[must_use]
    pub fn get(&self, network_identity: &str) -> Option<Tier> {
        self.entries
            .iter()
            .find(|(id, _)| id == network_identity)
            .map(|(_, t)| *t)
    }

    /// The tier to use: the override where there is one and detection resolved a working
    /// path, detection otherwise.
    #[must_use]
    pub fn apply(&self, conditions: &Conditions, detected: Tier) -> Tier {
        if !detected.is_overridable() {
            return detected;
        }
        conditions
            .network_identity
            .as_deref()
            .and_then(|id| self.get(id))
            .unwrap_or(detected)
    }
}

/// FR-36 — data accounting.
///
/// **Bytes on the wire** — transport framing, encryption overhead and retransmissions
/// included — taken from the platform's per-connection accounting where offered, never
/// application-layer payload sizes. Changing what it counts later silently changes when a
/// cap fires, which is why the definition is here rather than at each call site.
#[derive(Debug, Clone, Default)]
pub struct Accounting {
    /// Per account per link class.
    per_account: Vec<(u128, LinkClass, u64)>,
    /// Traffic belonging to no account.
    ///
    /// FR-3's autoconfiguration discovery, which happens *before the account exists*, so
    /// charging it to one is impossible as well as wrong. Lists are not fetched at all —
    /// D-111 ships them in the binary. **Charged to the installation, and counting toward
    /// no account's cap.**
    installation: u64,
}

impl Accounting {
    pub fn record(&mut self, account: u128, link: LinkClass, bytes_on_the_wire: u64) {
        if let Some(e) = self
            .per_account
            .iter_mut()
            .find(|(a, l, _)| *a == account && *l == link)
        {
            e.2 += bytes_on_the_wire;
        } else {
            self.per_account.push((account, link, bytes_on_the_wire));
        }
    }

    pub const fn record_installation(&mut self, bytes_on_the_wire: u64) {
        self.installation += bytes_on_the_wire;
    }

    #[must_use]
    pub fn total_for(&self, account: u128) -> u64 {
        self.per_account
            .iter()
            .filter(|(a, _, _)| *a == account)
            .map(|(_, _, b)| b)
            .sum()
    }

    #[must_use]
    pub const fn installation_total(&self) -> u64 {
        self.installation
    }

    /// Whether an account has reached its cap.
    ///
    /// The installation's own traffic is **excluded**, which is what stops traffic the user
    /// cannot connect to an account — adding another account, say — pausing this one's mail.
    #[must_use]
    pub fn over_cap(&self, account: u128, cap: Option<u64>) -> bool {
        cap.is_some_and(|c| self.total_for(account) >= c)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn online(link: LinkClass, metered: Metered) -> Conditions {
        Conditions {
            reachability: Reachability::Online,
            link,
            metered,
            constrained: false,
            network_identity: Some("net-1".into()),
        }
    }

    #[test]
    fn unknown_metered_maps_to_conservative_never_unrestricted() {
        // NFR-30, and the failure it prevents: guessing "not metered" on somebody's phone
        // hotspot spends their data allowance on a backfill.
        assert_eq!(
            Tier::resolve(&online(LinkClass::Wifi, Metered::Unknown), false, false),
            Tier::Conservative
        );
    }

    #[test]
    fn definitely_unmetered_wifi_is_unrestricted() {
        assert_eq!(
            Tier::resolve(&online(LinkClass::Wifi, Metered::No), false, false),
            Tier::Unrestricted
        );
    }

    #[test]
    fn cellular_is_conservative_even_when_it_says_it_is_not_metered() {
        assert_eq!(
            Tier::resolve(&online(LinkClass::Cellular, Metered::No), false, false),
            Tier::Conservative
        );
    }

    #[test]
    fn offline_is_two_states() {
        // Collapsing them contradicts NFR-38: a portal is a usable path that lies, and
        // airplane mode is the absence of a path where a probe can only fail.
        let portal = Conditions {
            reachability: Reachability::CaptivePortal,
            ..Conditions::default()
        };
        let none = Conditions {
            reachability: Reachability::Offline,
            ..Conditions::default()
        };
        assert_eq!(Tier::resolve(&portal, false, false), Tier::OfflinePortal);
        assert_eq!(Tier::resolve(&none, false, false), Tier::OfflineNoPath);
        assert!(Tier::OfflinePortal.may_connect());
        assert!(
            !Tier::OfflineNoPath.may_connect(),
            "airplane mode attempted a connection"
        );
    }

    #[test]
    fn mutations_flush_while_paused() {
        // The contradiction D-58 resolves. A pause that held mutations would mean a user who
        // archived something and then paused had an archive that never happened.
        assert!(Tier::Paused.mutations_flush());
        assert!(Tier::Minimal.mutations_flush());
        assert!(!Tier::OfflineNoPath.mutations_flush());
    }

    #[test]
    fn pausing_and_the_cap_resolve_to_one_tier() {
        // D-58: everything that pauses sync resolves to the same row, rather than two
        // mechanisms implemented separately.
        let c = online(LinkClass::Wifi, Metered::No);
        assert_eq!(Tier::resolve(&c, true, false), Tier::Paused);
        assert_eq!(Tier::resolve(&c, false, true), Tier::Paused);
    }

    #[test]
    fn no_speculative_prefetch_below_unrestricted() {
        // NFR-32, and the broker enforces the same thing from the other side: a prefetch
        // **is** the tracking event.
        for t in [
            Tier::Conservative,
            Tier::Minimal,
            Tier::Paused,
            Tier::OfflinePortal,
        ] {
            assert!(!t.prefetch(), "{t:?} prefetched");
        }
        assert!(Tier::Unrestricted.prefetch());
    }

    #[test]
    fn minimal_polls_the_inbox_alone_and_defers_what_is_merely_owed() {
        // #169, NFR-31: the one row whose poll narrows, and the first whose catch-up stops.
        for tier in [Tier::Unrestricted, Tier::Conservative] {
            assert!(!tier.polls_inbox_only() && tier.permits_catch_up());
        }
        assert!(Tier::Minimal.polls_inbox_only() && !Tier::Minimal.permits_catch_up());
        for tier in [Tier::OfflinePortal, Tier::OfflineNoPath, Tier::Paused] {
            assert!(!tier.permits_catch_up(), "{tier:?}");
        }
    }

    #[test]
    fn push_is_dropped_on_cellular_and_only_on_cellular() {
        // A keepalive is cheap in bytes; each one promotes the radio through the tail timer,
        // which NFR-37 bounds at six wakes per hour.
        assert!(!Tier::Unrestricted.prefer_push(LinkClass::Cellular));
        assert!(Tier::Unrestricted.prefer_push(LinkClass::Wifi));
        assert!(Tier::Conservative.prefer_push(LinkClass::Wired));
    }

    #[test]
    fn the_restricted_tiers_have_a_stated_byte_budget() {
        // NFR-31's 10 KB/hour, restated from 50 KB for coherence with NFR-15's 1 KB/minute
        // rather than because anything was measured.
        assert_eq!(Tier::Minimal.steady_state_bytes_per_hour(), Some(10 * 1024));
        assert_eq!(Tier::OfflineNoPath.steady_state_bytes_per_hour(), Some(0));
        assert_eq!(Tier::Unrestricted.steady_state_bytes_per_hour(), None);
    }

    #[test]
    fn a_path_change_is_handled_inside_nfr33s_budget() {
        // Where the new path is offline, teardown is the whole requirement — attempting to
        // re-establish would be NFR-38's forbidden connection attempt.
        assert_eq!(PATH_CHANGE_BUDGET, core::time::Duration::from_secs(5));
        assert!(!Tier::OfflineNoPath.may_connect());
    }

    #[test]
    fn a_per_network_override_always_wins() {
        // FR-35. Detection will be wrong sometimes, and the network it is wrong about is one
        // the user returns to — which is why the override is keyed on network identity.
        let mut o = Overrides::default();
        assert!(o.set("net-1", Tier::Unrestricted));
        let detected = Tier::Conservative;
        assert_eq!(
            o.apply(&online(LinkClass::Cellular, Metered::Yes), detected),
            Tier::Unrestricted
        );
    }

    #[test]
    fn an_override_for_another_network_does_not_apply() {
        let mut o = Overrides::default();
        assert!(o.set("net-2", Tier::Unrestricted));
        assert_eq!(
            o.apply(
                &online(LinkClass::Wifi, Metered::Unknown),
                Tier::Conservative
            ),
            Tier::Conservative
        );
    }

    #[test]
    fn an_override_never_lifts_a_path_that_is_not_there() {
        // NFR-38's zero attempts is a fact about the path, not a judgement the user can
        // correct: an override for a network never turns no path or a portal into a fetch.
        let mut o = Overrides::default();
        assert!(o.set("net-1", Tier::Unrestricted));
        let c = online(LinkClass::Wifi, Metered::No);
        for detected in [Tier::OfflineNoPath, Tier::OfflinePortal, Tier::Paused] {
            assert_eq!(o.apply(&c, detected), detected);
        }
    }

    #[test]
    fn only_the_working_path_rows_can_be_chosen() {
        let mut o = Overrides::default();
        for refused in [Tier::OfflineNoPath, Tier::OfflinePortal, Tier::Paused] {
            assert!(!o.set("net-1", refused), "{refused:?} was accepted");
        }
        assert_eq!(o.get("net-1"), None);
        assert!(o.set("net-1", Tier::Minimal));
        assert!(
            o.set("net-1", Tier::Unrestricted),
            "a second answer replaces the first"
        );
        assert_eq!(o.get("net-1"), Some(Tier::Unrestricted));
        o.clear("net-1");
        assert_eq!(
            o.apply(
                &online(LinkClass::Wifi, Metered::Unknown),
                Tier::Conservative
            ),
            Tier::Conservative,
            "a cleared override still won"
        );
    }

    #[test]
    fn a_network_with_no_identity_takes_no_override() {
        let mut o = Overrides::default();
        assert!(o.set("net-1", Tier::Unrestricted));
        let c = Conditions {
            network_identity: None,
            ..online(LinkClass::Wifi, Metered::Unknown)
        };
        assert_eq!(o.apply(&c, Tier::Conservative), Tier::Conservative);
    }

    #[test]
    fn override_names_round_trip_and_cover_only_the_overridable_rows() {
        for tier in [
            Tier::Unrestricted,
            Tier::Conservative,
            Tier::Minimal,
            Tier::OfflinePortal,
            Tier::OfflineNoPath,
            Tier::Paused,
        ] {
            match tier.override_name() {
                Some(name) => {
                    assert!(tier.is_overridable());
                    assert_eq!(Tier::from_override_name(name), Some(tier));
                }
                None => assert!(!tier.is_overridable()),
            }
        }
        assert_eq!(Tier::from_override_name("paused"), None);
    }

    #[test]
    fn accounting_counts_per_account_per_link_class() {
        let mut a = Accounting::default();
        a.record(1, LinkClass::Wifi, 100);
        a.record(1, LinkClass::Cellular, 50);
        a.record(2, LinkClass::Wifi, 999);
        assert_eq!(a.total_for(1), 150);
        assert_eq!(a.total_for(2), 999);
    }

    #[test]
    fn installation_traffic_counts_toward_no_accounts_cap() {
        // Otherwise adding a second account would pause the first one's mail — and FR-3's
        // autoconfiguration happens before the account exists, so charging it to one is
        // impossible as well as wrong.
        let mut a = Accounting::default();
        a.record_installation(10_000);
        a.record(1, LinkClass::Wifi, 10);
        assert!(!a.over_cap(1, Some(100)));
        assert_eq!(a.installation_total(), 10_000);
    }

    #[test]
    fn a_cap_fires_on_the_accounts_own_traffic() {
        let mut a = Accounting::default();
        a.record(1, LinkClass::Cellular, 100);
        assert!(a.over_cap(1, Some(100)));
        assert!(!a.over_cap(1, None), "an account with no cap was capped");
    }

    #[test]
    fn a_server_search_goes_wherever_an_on_demand_fetch_does_and_nowhere_else() {
        // FR-21 puts server search under this table. It is a request a person made, so the
        // metered tiers allow it; pause stops fetching, and neither offline state may spend
        // an attempt on it — NFR-38 says zero, and D-96's reattempt is not a search's.
        for tier in [Tier::Unrestricted, Tier::Conservative, Tier::Minimal] {
            assert!(tier.permits_server_search(), "{tier:?}");
        }
        for tier in [Tier::OfflinePortal, Tier::OfflineNoPath, Tier::Paused] {
            assert!(!tier.permits_server_search(), "{tier:?}");
        }
    }
}
