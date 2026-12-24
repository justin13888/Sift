//! What a body view is configured with, read across the boundary.

use super::*;

/// N-1, D-28: a shell is told the scheme and the refusal of every other, and says neither.
#[test]
fn the_body_views_scheme_and_rules_are_the_cores_and_no_shell_restates_them() {
    let read = |call: unsafe extern "C" fn(*mut SiftStr<'static>) -> SiftStatus| {
        let mut out = SiftStr::null();
        assert_eq!(unsafe { call(&raw mut out) }, SiftStatus::Ok);
        // SAFETY: the call answered, and the text it lends is static.
        unsafe { out.as_str() }.expect("text").to_owned()
    };
    let scheme = read(sift_internal_scheme);
    assert_eq!(scheme, sift_foundation::identifiers::INTERNAL_SCHEME);
    let rules = read(sift_body_view_rules);
    assert_eq!(rules, sift_layer::body_view_rules());

    // The macOS shell cannot differ from what it does not spell. Its comments may not either,
    // because a comment is where a copied literal starts.
    let shell = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../shells/macos/Sources/SiftShell");
    let mut body_view = String::new();
    for entry in std::fs::read_dir(shell).expect("the macOS shell's sources") {
        let path = entry.expect("an entry").path();
        if path.extension().is_none_or(|e| e != "swift") {
            continue;
        }
        let text = std::fs::read_to_string(&path).expect("a source file");
        for restated in [scheme.as_str(), "url-filter"] {
            assert!(
                !text.contains(restated),
                "{} spells `{restated}`, which it is to read across the boundary",
                path.display()
            );
        }
        if path.ends_with("BodyView.swift") {
            body_view = text;
        }
    }
    for read in ["sift_internal_scheme", "sift_body_view_rules"] {
        assert!(
            body_view.contains(read),
            "BodyView.swift never reads {read}"
        );
    }
}
