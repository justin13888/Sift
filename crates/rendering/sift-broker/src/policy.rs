//! N-1 — the body view's network policy, written once for both shells.
//!
//! A shell's engine enforces this; it does not decide it. WebKit's Cocoa and GTK ports read the
//! same content-blocker format, so one list serves both, and neither shell can hold a copy that
//! drifts from the other's.

use sift_foundation::identifiers::INTERNAL_SCHEME;
use std::sync::LazyLock;

/// The rule list that denies every load except one to the internal scheme.
///
/// **Block everything, then except the internal scheme.** `ignore-previous-rules` is how the
/// format states an exception, and it overrides only the rules before it. So the list denies by
/// default, and a scheme nobody thought of is refused rather than admitted.
#[must_use]
pub fn content_rules() -> &'static str {
    static RULES: LazyLock<String> = LazyLock::new(|| {
        format!(
            concat!(
                r#"[{{"trigger":{{"url-filter":".*"}},"action":{{"type":"block"}}}},"#,
                r#"{{"trigger":{{"url-filter":"^{}:"}},"#,
                r#""action":{{"type":"ignore-previous-rules"}}}}]"#
            ),
            INTERNAL_SCHEME
        )
    });
    &RULES
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Exactly these bytes: block all, then except one scheme, anchored and with its colon.
    ///
    /// Compared whole rather than parsed, because order is the policy. With the two rules
    /// exchanged the list blocks the internal scheme too, and with the anchor or the colon lost
    /// it admits an address that merely contains the scheme, or one that begins with it.
    #[test]
    fn everything_is_blocked_except_the_internal_scheme() {
        assert_eq!(
            content_rules(),
            r#"[{"trigger":{"url-filter":".*"},"action":{"type":"block"}},{"trigger":{"url-filter":"^sift-resource:"},"action":{"type":"ignore-previous-rules"}}]"#
        );
    }

    /// The scheme goes into a regular expression, so it must hold nothing one would interpret.
    #[test]
    fn the_internal_scheme_is_literal_in_a_pattern() {
        assert!(
            INTERNAL_SCHEME
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b == b'-')
        );
    }
}
