//! What a body view is configured with: the one scheme it is given, and the refusal of every
//! other — N-1 and D-28.
//!
//! **The core says both, and a shell restates neither.** The scheme is one word in the addresses
//! the pipeline writes into a document and in the handler a shell registers with its engine; two
//! spellings of it are a body whose images never load. The refusal is a security rule, and two
//! copies of one, in two languages, are two rules.

use std::sync::LazyLock;

use sift_foundation::identifiers::INTERNAL_SCHEME;

/// The scheme a body view registers a handler for, and the only one — D-28.
///
/// It is registered with the web engine and never with the operating system.
#[must_use]
pub const fn internal_scheme() -> &'static str {
    INTERNAL_SCHEME
}

/// N-1's per-load policy: refuse everything, then except the internal scheme.
///
/// In the content-blocker format, which both ports of the engine compile and apply before a load
/// leaves it. **Deny first**, so a scheme nobody thought of is refused rather than admitted: the
/// exception undoes only the rules before it, and a third rule after it would be one it does not
/// cover.
///
/// A shell compiles this before it shows a first document, and one that cannot renders nothing.
#[must_use]
pub fn body_view_rules() -> &'static str {
    static RULES: LazyLock<String> = LazyLock::new(|| {
        format!(
            r#"[{{"trigger":{{"url-filter":".*"}},"action":{{"type":"block"}}}},{{"trigger":{{"url-filter":"^{INTERNAL_SCHEME}:"}},"action":{{"type":"ignore-previous-rules"}}}}]"#
        )
    });
    &RULES
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    /// Whether a list refuses `url`, as the engine decides it: the rules in order, the last word
    /// standing.
    ///
    /// Reads the two filters the list uses and **fails on any other**, along with any trigger
    /// field that would narrow a rule, so a list this cannot judge is not one it passes.
    fn refuses(rules: &str, url: &str) -> bool {
        let rules: Value = serde_json::from_str(rules).expect("a rule list is JSON");
        let mut refused = false;
        for rule in rules.as_array().expect("a list") {
            let trigger = rule["trigger"].as_object().expect("a trigger");
            assert_eq!(trigger.len(), 1, "a rule is narrowed: {rule}");
            let filter = trigger["url-filter"].as_str().expect("a filter");
            let matches = if filter == ".*" {
                true
            } else {
                let prefix = filter.strip_prefix('^').expect("an anchored filter");
                assert!(
                    prefix
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | ':')),
                    "`{prefix}` is a pattern rather than a prefix"
                );
                url.to_ascii_lowercase().starts_with(prefix)
            };
            if matches {
                refused = match rule["action"]["type"].as_str() {
                    Some("block") => true,
                    Some("ignore-previous-rules") => false,
                    other => panic!("an action this list has no use for: {other:?}"),
                };
            }
        }
        refused
    }

    #[test]
    fn every_scheme_but_the_internal_one_is_refused() {
        let rules = body_view_rules();
        for url in [
            "http://a.test/x.png",
            "https://a.test/x.png",
            "ws://a.test/",
            "wss://a.test/",
            "ftp://a.test/x",
            "blob:https://a.test/1",
            "data:image/png;base64,AA==",
            "file:///etc/passwd",
            "about:blank",
            "a-scheme-nobody-thought-of://a.test/",
            // The internal scheme anywhere but at the front is somebody else's address.
            "https://a.test/sift-resource://token/0",
            "https://sift-resource:80/",
            "xsift-resource://token/0",
            "sift-resources://token/0",
            "sift-resource.test://token/0",
        ] {
            assert!(refuses(rules, url), "`{url}` is let through");
        }
        assert!(
            !refuses(rules, &format!("{}://token/0", internal_scheme())),
            "the broker's own addresses are refused, so no image would ever load"
        );
    }

    #[test]
    fn the_refusal_comes_before_its_one_exception() {
        // The order is the policy: an exception written first undoes nothing, and a list
        // whose last rule is not the exception refuses the internal scheme.
        let rules: Value = serde_json::from_str(body_view_rules()).expect("JSON");
        let actions: Vec<_> = rules
            .as_array()
            .expect("a list")
            .iter()
            .map(|r| r["action"]["type"].as_str().expect("an action"))
            .collect();
        assert_eq!(actions, ["block", "ignore-previous-rules"]);
    }
}
