//! The register's tests.

use super::*;
use std::collections::BTreeSet;

#[test]
fn the_register_holds_every_identifier_the_document_owns_exactly_once() {
    // docs/limits.md says it owns L-1 through L-61. A gap here means a bound that
    // exists in the specification and is enforced by nothing, or the reverse.
    let ids: BTreeSet<&str> = ALL.iter().map(|l| l.id).collect();
    assert_eq!(ids.len(), ALL.len(), "an identifier appears twice");
    for n in 1..=61 {
        let id = format!("L-{n}");
        assert!(
            ids.contains(id.as_str()),
            "{id} is in docs/limits.md and not here"
        );
    }
    assert_eq!(
        ALL.len(),
        61,
        "an identifier is here and not in docs/limits.md"
    );
}

#[test]
fn every_parse_limit_rejects_the_message_rather_than_truncating_it() {
    // The rule docs/limits.md exists to state. Truncating hands the sanitizer's
    // output contract to the attacker: the sender chooses the document's structure by
    // choosing where the cap falls.
    for id in [
        "L-1", "L-2", "L-3", "L-4", "L-5", "L-6", "L-7", "L-8", "L-35", "L-53", "L-57",
    ] {
        let l = get(id).expect("present");
        assert_eq!(
            l.consequence,
            Consequence::RejectToRawView,
            "{id} bounds a parse and must reject to the raw view"
        );
    }
}

#[test]
fn a_bound_on_darkening_withholds_only_that() {
    // D-150: the message is whole without the transform, so neither bound hides it behind its
    // source, and no other bound may claim the exemption.
    let withholding: BTreeSet<&str> = ALL
        .iter()
        .filter(|l| l.consequence == Consequence::WithholdTransform)
        .map(|l| l.id)
        .collect();
    assert_eq!(withholding, BTreeSet::from(["L-9", "L-58"]));
}

#[test]
fn only_derived_summaries_truncate() {
    // "One exception, and it is not a message." The snippet is a summary Sift derives
    // for the list; the display value is a header rendered into native chrome. Neither
    // is a document, so neither can be a parse differential. Anything else truncating
    // is the mistake this test exists to catch.
    let truncating: BTreeSet<&str> = ALL
        .iter()
        .filter(|l| l.consequence == Consequence::Truncate)
        .map(|l| l.id)
        .collect();
    assert_eq!(truncating, BTreeSet::from(["L-16", "L-25"]));
}

#[test]
fn no_resource_limit_is_handed_over_partially() {
    for id in ["L-10", "L-11", "L-12", "L-14"] {
        assert_eq!(
            get(id).expect("present").consequence,
            Consequence::Blocked,
            "{id}"
        );
    }
}

#[test]
fn the_register_agrees_with_the_constants() {
    // The register is a second statement of each number and could drift from the
    // first. It cannot drift silently.
    assert_eq!(
        get("L-1").unwrap().magnitude,
        Magnitude::Bytes(L1_BODY_PART_BYTES)
    );
    assert_eq!(
        get("L-7").unwrap().magnitude,
        Magnitude::Count(L7_DOM_NODES)
    );
    assert_eq!(
        get("L-11").unwrap().magnitude,
        Magnitude::Pixels(L11_DECODE_PIXELS)
    );
    assert_eq!(
        get("L-16").unwrap().magnitude,
        Magnitude::Chars(L16_SNIPPET_CHARS)
    );
    assert_eq!(
        get("L-17").unwrap().magnitude,
        Magnitude::Time(L17_INTENT_EXPIRY)
    );
}

#[test]
fn a_vector_image_is_bounded_by_what_it_rasterizes_into() {
    // L-12 is stated as "the same 40 megapixels" rather than as its own number, and
    // the two moving apart would be a silent widening of the decode-bomb bound.
    assert_eq!(L12_RASTER_PIXELS, L11_DECODE_PIXELS);
}

#[test]
fn the_generator_is_handed_the_boundary_rather_than_guessing_it() {
    let l = get("L-8").expect("present");
    assert_eq!(l.boundary(), Some([255, 256, 257]));
    // A duration is not something an input generator produces.
    assert_eq!(get("L-22").unwrap().boundary(), None);
}

#[test]
fn a_limit_is_an_inclusive_maximum() {
    let l = get("L-3").expect("present");
    assert!(!l.exceeded_by(L3_MIME_DEPTH), "the stated value is legal");
    assert!(l.exceeded_by(L3_MIME_DEPTH + 1), "one more is not");
}

#[test]
fn every_limit_says_what_it_bounds() {
    for l in ALL {
        assert!(l.bounds.len() > 10, "{} does not say what it bounds", l.id);
    }
}

#[test]
fn the_backfill_page_is_smaller_than_the_envelope_budget_can_hold() {
    // L-26 is the granularity a resumed backfill rewinds to. A page larger than the
    // budget could hold would make D-53's first sync unable to complete a single page.
    let per_message_estimate = 2 * KIB;
    assert!(L26_BACKFILL_PAGE * per_message_estimate < L20_ENVELOPE_INDEX_BUDGET);
}

mod agrees_with_the_specification {
    //! `docs/limits.md` and this register are two statements of the same twenty-nine
    //! numbers, and the project's working rule is that changing a decision means changing
    //! two places — "leaving the two disagreeing is a defect". This is that defect made
    //! into a test failure.
    //!
    //! Compiled in with `include_str!` rather than read at runtime, so the check runs
    //! wherever the tests run and fails loudly if the document is moved or renamed.

    use crate::limits::*;
    use std::collections::BTreeSet;

    const DOC: &str = include_str!("../../../../../docs/limits.md");

    /// Identifiers as the document's tables write them: `| **L-7** | ...`.
    fn ids_in_doc() -> BTreeSet<String> {
        DOC.lines()
            .filter_map(|line| {
                let rest = line.strip_prefix("| **L-")?;
                let n = rest.split("**").next()?;
                n.parse::<u32>().ok().map(|n| format!("L-{n}"))
            })
            .collect()
    }

    #[test]
    fn every_limit_in_the_document_is_enforced_here() {
        let doc = ids_in_doc();
        assert!(
            !doc.is_empty(),
            "no identifiers parsed — has the table format changed?"
        );
        let register: BTreeSet<String> = ALL.iter().map(|l| l.id.to_owned()).collect();

        let missing: Vec<_> = doc.difference(&register).collect();
        assert!(
            missing.is_empty(),
            "in docs/limits.md and enforced by nothing: {missing:?}\n\
             A new limit arrives in the register, not beside the code that enforces it."
        );

        let extra: Vec<_> = register.difference(&doc).collect();
        assert!(
            extra.is_empty(),
            "enforced here and absent from docs/limits.md: {extra:?}\n\
             A bound the document does not carry is invisible to the two other consumers \
             that must assert it."
        );
    }

    #[test]
    fn the_document_still_states_the_rejection_rule() {
        // The rule this whole module is shaped by. If it is ever softened in the document,
        // the Consequence assignments here stop being justified and must be revisited
        // rather than quietly left as they are.
        assert!(
            DOC.contains("Exceeding a limit rejects; it does not truncate"),
            "docs/limits.md no longer states the rejection rule this register encodes"
        );
    }
}
