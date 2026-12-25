//! N-1 at the boundary — a shell is handed the core's own scheme and rule list.

use super::*;

#[test]
fn a_shell_is_given_the_scheme_and_rules_the_core_uses() {
    let mut scheme = SiftStr::new("");
    let mut rules = SiftStr::new("");
    // Before any layer exists: a body view's configuration is built without one.
    assert_eq!(
        unsafe { sift_internal_scheme(&raw mut scheme) },
        SiftStatus::Ok
    );
    assert_eq!(
        unsafe { sift_body_content_rules(&raw mut rules) },
        SiftStatus::Ok
    );
    // SAFETY: both strings are constant for the life of the process.
    let (scheme, rules) = unsafe { (scheme.as_str(), rules.as_str()) };
    assert_eq!(
        scheme.expect("utf-8"),
        sift_foundation::identifiers::INTERNAL_SCHEME
    );
    assert_eq!(rules.expect("utf-8"), sift_broker::policy::content_rules());
}
