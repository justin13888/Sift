//! What the platform can tell us, and what it cannot.

/// Whether a usable path exists.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reachability {
    Online,
    /// A path that carries packets but not to the provider — D-96.
    ///
    /// **Only ever the platform's own report.** A failed handshake or a foreign response is a
    /// sign of a portal and not proof of one, so nothing here infers this from a connection.
    /// macOS reports none, so its shell never sends it.
    CaptivePortal,
    /// A path that is up but restricted.
    Limited,
    /// No path at all.
    Offline,
}

/// What kind of link it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkClass {
    Wired,
    Wifi,
    Cellular,
    Tethered,
    Vpn,
    /// **Not a failure to report — a report.** D-14: "when nothing resolves, report unknown.
    /// Never guess 'not metered'."
    Unknown,
}

/// Whether the link is metered.
///
/// Three-valued rather than boolean, because the third value is the common one and the
/// expensive one to get wrong: NFR-30 maps unknown to Conservative, and a boolean would have
/// to pick a default, which is the guess D-14 forbids.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Metered {
    Yes,
    No,
    Unknown,
}

/// One observation of the network.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Conditions {
    pub reachability: Reachability,
    pub link: LinkClass,
    pub metered: Metered,
    /// The platform's own low-data or constrained mode.
    pub constrained: bool,
    /// A stable identity for this network, so FR-35's override can be remembered against it.
    ///
    /// Without one, a per-network override is a per-session override — which is not what
    /// "the detection will be wrong sometimes" needs, because the network it is wrong about
    /// is one the user returns to.
    pub network_identity: Option<String>,
}

impl Default for Conditions {
    /// What is assumed before anything is observed.
    ///
    /// Offline and unknown, so that the first decision made with no information is the
    /// conservative one rather than the permissive one.
    fn default() -> Self {
        Self {
            reachability: Reachability::Offline,
            link: LinkClass::Unknown,
            metered: Metered::Unknown,
            constrained: false,
            network_identity: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_observed_is_the_conservative_assumption() {
        let c = Conditions::default();
        assert_eq!(c.metered, Metered::Unknown);
        assert_eq!(c.reachability, Reachability::Offline);
    }

    #[test]
    fn metered_is_three_valued_because_unknown_is_the_common_case() {
        // A boolean would have to pick a default, which is the guess D-14 forbids.
        assert_ne!(Metered::Unknown, Metered::No);
        assert_ne!(Metered::Unknown, Metered::Yes);
    }
}
