//! D-13's drift check, for a protocol whose schema is its specification.
//!
//! The other adapters hold a committed list of endpoints. This protocol has one endpoint and
//! many methods, so the list that matters is of **methods** — [`wire::METHODS`] — and of the
//! capabilities a request declares — [`wire::USING`]. This module holds every request the
//! adapter can build against both, so a method or a capability nobody wrote down fails a test
//! rather than reaching a server.
//!
//! It is also where the hard constraint is enforced at the protocol's own level: **no
//! submission capability, and no method that belongs to it**, in anything this crate can send.

use crate::wire;

/// Methods that belong to sending, or to the identities sending uses. None of them may ever
/// be named by this crate.
pub const SENDING_METHODS: &[&str] = &[
    "EmailSubmission/get",
    "EmailSubmission/changes",
    "EmailSubmission/query",
    "EmailSubmission/queryChanges",
    "EmailSubmission/set",
    "Identity/get",
    "Identity/changes",
    "Identity/set",
];

/// Whether a method is one the adapter wrote down.
#[must_use]
pub fn is_known(method: &str) -> bool {
    wire::METHODS.contains(&method)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Map, Value, json};
    use sift_provider::adapter::{RemoteFolderId, RemoteMessageId, SearchTerm};

    /// Every request body the adapter can build.
    ///
    /// **Exhaustive by construction**: a builder added to `wire` without a line here has no
    /// test, and a method it names that is not in [`wire::METHODS`] fails below.
    fn every_request() -> Vec<Vec<u8>> {
        let folder = RemoteFolderId("a".into());
        let id = RemoteMessageId("m1".into());
        let mut update = Map::new();
        update.insert("m1".into(), json!({ "keywords/$seen": true }));
        vec![
            wire::request_body(&[wire::mailboxes_call("acc")]),
            wire::request_body(&[
                wire::state_call("acc"),
                wire::page_call("acc", &folder, None, 500),
            ]),
            wire::request_body(&[wire::page_call("acc", &folder, Some("m1"), 500)]),
            wire::request_body(&wire::changes_calls("acc", "s1", 500)),
            wire::request_body(&[wire::changes_call("acc", "s1", 500)]),
            wire::request_body(&[wire::membership_call("acc", &["m1".into()], "cm")]),
            wire::request_body(&[wire::envelopes_call("acc", core::slice::from_ref(&id))]),
            wire::request_body(&[wire::structure_call("acc", &id)]),
            wire::request_body(&[wire::set_call("acc", &update, &["m2"])]),
            wire::request_body(&[wire::search_call(
                "acc",
                wire::search_filter(&[SearchTerm::Word("x".into())], &[]).unwrap_or_default(),
                50,
            )]),
        ]
    }

    fn methods_of(body: &[u8]) -> Vec<String> {
        let value: Value = serde_json::from_slice(body).unwrap();
        value["methodCalls"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c[0].as_str().unwrap().to_owned())
            .collect()
    }

    #[test]
    fn every_method_the_adapter_names_is_one_somebody_wrote_down() {
        for body in every_request() {
            for method in methods_of(&body) {
                assert!(is_known(&method), "{method} is not in wire::METHODS");
            }
        }
    }

    #[test]
    fn no_request_declares_the_submission_capability_or_names_a_sending_method() {
        // The hard constraint, at the protocol's own level: a request that declared submission
        // would be asking for an account that sends.
        for body in every_request() {
            let value: Value = serde_json::from_slice(&body).unwrap();
            assert_eq!(value["using"], json!(wire::USING));
            let text = String::from_utf8_lossy(&body);
            assert!(!text.contains(wire::SUBMISSION), "{text}");
            for method in methods_of(&body) {
                assert!(!SENDING_METHODS.contains(&method.as_str()), "{method}");
            }
        }
    }

    #[test]
    fn nothing_in_the_written_list_sends() {
        assert!(!wire::USING.contains(&wire::SUBMISSION));
        for method in wire::METHODS {
            assert!(!SENDING_METHODS.contains(method), "{method}");
            assert!(
                !method.starts_with("EmailSubmission") && !method.starts_with("Identity"),
                "{method} would put a send path in the shipped binary"
            );
        }
    }
}
