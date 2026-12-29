//! D-66: the boundary's closed sets of values, as Swift enums a `switch` is checked against.
//!
//! The header gives each value of a set a `#define`, which Swift imports as a bare integer, and
//! a `switch` over an integer must have a `default:`. That branch is where a value the core
//! adds goes unnoticed. So each set is written out again as a closed enum, from the same
//! header, and a value with no `case` in the shell does not compile.
//!
//! **To add a set, add a line to [`SETS`].** A constant in the header that no line covers fails
//! the generator, and so does a C enum other than [`STATUS`], so a new set cannot cross without one.

use std::fmt::Write as _;

/// The line every generated file carries: `sift.h` from `cbindgen.toml`, and this one.
pub(crate) const MARKER: &str = "GENERATED FROM crates/abi/sift-abi. Do not edit.";

struct Set {
    /// The enum's name in Swift.
    name: &'static str,
    /// What its constants start with in the header. More than one where a value is drawn from
    /// more than one group.
    prefixes: &'static [&'static str],
    /// Its values are bits, and several may be set at once.
    flags: bool,
}

const fn set(name: &'static str, prefixes: &'static [&'static str]) -> Set {
    Set {
        name,
        prefixes,
        flags: false,
    }
}

const fn flags(name: &'static str, prefixes: &'static [&'static str]) -> Set {
    Set {
        name,
        prefixes,
        flags: true,
    }
}

const SETS: &[Set] = &[
    set("AccountCondition", &["SiftCondition_"]),
    set("AccountAttention", &["SIFT_ACCOUNT_ATTENTION_"]),
    set("UnreachableCause", &["SIFT_UNREACHABLE_"]),
    set("RefusedCause", &["SIFT_REFUSED_"]),
    set("OpenRefusal", &["SiftOpenRefusal_"]),
    set("SignInOutcome", &["SIFT_SIGN_IN_"]),
    set("JunkReporting", &["SiftJunkReporting_"]),
    set("GestureStage", &["SiftGestureStage_"]),
    set("RowSource", &["SIFT_SOURCE_"]),
    set("QueryValues", &["SIFT_QUERY_VALUES_"]),
    set("TokenReading", &["SIFT_TOKEN_"]),
    set("Reachability", &["SIFT_REACH_"]),
    set("LinkKind", &["SIFT_LINK_"]),
    set("Metering", &["SIFT_METERED_"]),
    set("PolicyTier", &["SIFT_TIER_"]),
    // A tier, or one of the two answers that are not one.
    set("NetworkOverride", &["SIFT_OVERRIDE_", "SIFT_TIER_"]),
    set("SettingKind", &["SIFT_SETTING_"]),
    set("ReaderAttention", &["SIFT_ATTENTION_"]),
    set("SealedState", &["SIFT_SEALED_"]),
    set("SealingScheme", &["SIFT_SCHEME_"]),
    set("InvitationKind", &["SIFT_INVITATION_"]),
    set("MomentForm", &["SIFT_MOMENT_"]),
    flags("AttachmentWarning", &["SIFT_WARN_"]),
    set("ResourceAnswer", &["SiftResourceAnswer_"]),
];

/// Constants that name one value of an open range, such as a handle's zero.
const NOT_SETS: &[&str] = &["SiftObservation_", "Generation_"];

/// The one C enum the header may hold: what every call returns. Swift imports a C enum as an open
/// one, so a set declared as an enum would escape the check a set of constants gets.
const STATUS: &str = "SiftStatus";

/// Whether `name` is one of the header's constants for a value of a set.
pub(crate) fn names_a_value(name: &str) -> bool {
    SETS.iter()
        .flat_map(|s| s.prefixes)
        .any(|p| name.starts_with(p))
}

/// The Swift file, from the generated header.
pub(super) fn swift(header: &str) -> Result<String, String> {
    only_the_status_is_an_enum(header)?;
    let values = values(header)?;
    let mut out = format!("// {MARKER}\n{PREAMBLE}");
    for set in SETS {
        let kind = if set.flags {
            "BoundaryFlags"
        } else {
            "BoundarySet"
        };
        let from: Vec<String> = set.prefixes.iter().map(|p| format!("`{p}*`")).collect();
        let _ = write!(
            out,
            "\n/// {}.\nenum {}: UInt32, {kind} {{\n",
            from.join(" and "),
            set.name
        );
        for prefix in set.prefixes {
            let mut found = false;
            for (name, value) in &values {
                if let Some(rest) = name.strip_prefix(prefix) {
                    found = true;
                    let _ = writeln!(out, "    case {} = {value}", case(rest));
                }
            }
            if !found {
                return Err(format!(
                    "no constant in the header starts with `{prefix}`, which {} in \
                     xtask/src/header/sets.rs is made from",
                    set.name
                ));
            }
        }
        out.push_str("}\n");
    }
    Ok(out)
}

const PREAMBLE: &str = "\
//
// D-66: each closed set of values that crosses the boundary, as an enum whose every `switch` the
// compiler checks. `mise run bless-header` writes this file, and `xtask/src/header/sets.rs` lists
// the sets. A `switch` over one has a `case` for each value and no `default:`.

protocol BoundarySet: RawRepresentable, CaseIterable where RawValue == UInt32 {}

extension BoundarySet {
    /// The value the core handed over. Core and shell ship in one binary, so a value outside the
    /// set is a defect in one of them, and it stops here rather than being said as something else.
    init(crossing raw: UInt32) {
        guard let value = Self(rawValue: raw) else {
            preconditionFailure(\"\\(Self.self) has no value \\(raw)\")
        }
        self = value
    }
}

/// A set whose values are bits, several of which may cross at once.
protocol BoundaryFlags: BoundarySet {}

extension BoundaryFlags {
    /// The values set in `bits`, in the header's order. Any other bit stops, as above.
    static func members(of bits: UInt32) -> [Self] {
        let known = allCases.reduce(0) { $0 | $1.rawValue }
        precondition(bits & ~known == 0, \"\\(Self.self) has no value for all of \\(bits)\")
        return allCases.filter { bits & $0.rawValue != 0 }
    }
}
";

/// Refuse any C enum but [`STATUS`]. A Rust enum with no fixed width is written as a `typedef enum`
/// whose name comes last, and one with a width as an `enum` whose name comes first.
fn only_the_status_is_an_enum(header: &str) -> Result<(), String> {
    let refuse = |name: &str| {
        Err(format!(
            "`{name}` crosses the boundary as a C enum, which Swift does not hold a `switch` to \
             (D-66).\n\
             Make it constants in crates/abi/sift-abi, with a line in SETS in \
             xtask/src/header/sets.rs."
        ))
    };
    let mut lines = header.lines();
    while let Some(line) = lines.next() {
        if line == "enum" || line.starts_with("enum ") {
            return refuse(line["enum".len()..].trim_matches([' ', '{']));
        }
        if line.starts_with("typedef enum") {
            let name = lines
                .find_map(|l| l.strip_prefix('}'))
                .unwrap_or_default()
                .trim_matches([' ', ';']);
            if name != STATUS {
                return refuse(name);
            }
        }
    }
    Ok(())
}

/// Every constant in the header that names a value of a set, in the header's order.
fn values(header: &str) -> Result<Vec<(&str, u32)>, String> {
    let mut out = Vec::new();
    for line in header.lines() {
        let Some((name, value)) = line
            .strip_prefix("#define ")
            .and_then(|l| l.split_once(' '))
        else {
            continue;
        };
        if NOT_SETS.iter().any(|p| name.starts_with(p)) {
            continue;
        }
        if !names_a_value(name) {
            return Err(format!(
                "`{name}` crosses the boundary and belongs to no set (D-66).\n\
                 Add its set to SETS in xtask/src/header/sets.rs, or to NOT_SETS there if it is \
                 one value of an open range."
            ));
        }
        let value = value
            .trim()
            .parse()
            .map_err(|e| format!("`{name}` is `{value}`, which is not a set's value: {e}"))?;
        out.push((name, value));
    }
    Ok(out)
}

/// `NAME_UNRESOLVED` as `nameUnresolved`.
fn case(name: &str) -> String {
    let mut out = String::new();
    for (i, word) in name.split('_').enumerate() {
        let word = word.to_ascii_lowercase();
        if i == 0 {
            out.push_str(&word);
        } else {
            out.push_str(&word[..1].to_ascii_uppercase());
            out.push_str(&word[1..]);
        }
    }
    if KEYWORDS.contains(&out.as_str()) {
        format!("`{out}`")
    } else {
        out
    }
}

/// Swift's reserved words that a value could plausibly be called.
const KEYWORDS: &[&str] = &[
    "break",
    "case",
    "class",
    "continue",
    "default",
    "do",
    "else",
    "extension",
    "false",
    "for",
    "if",
    "import",
    "in",
    "init",
    "internal",
    "is",
    "operator",
    "private",
    "protocol",
    "public",
    "repeat",
    "return",
    "self",
    "static",
    "switch",
    "throw",
    "true",
    "where",
    "while",
];

#[cfg(test)]
mod tests {
    use super::*;

    const HEADER: &str = include_str!("../../../crates/abi/include/sift.h");

    #[test]
    fn a_value_added_to_the_header_is_a_case_in_swift() {
        let before = swift(HEADER).expect("generated");
        assert!(!before.contains("beingMoved"));
        let after = swift(&format!("{HEADER}#define SIFT_REFUSED_BEING_MOVED 3\n"));
        assert!(
            after
                .expect("generated")
                .contains("    case beingMoved = 3\n")
        );
    }

    #[test]
    fn a_constant_of_no_known_set_fails_rather_than_being_left_out() {
        let found = swift(&format!("{HEADER}#define SIFT_NOVEL_THING 0\n")).unwrap_err();
        assert!(found.contains("SIFT_NOVEL_THING"), "{found}");
    }

    #[test]
    fn a_c_enum_other_than_the_status_fails_rather_than_being_left_out() {
        assert!(HEADER.contains("} SiftStatus;"));
        for novel in [
            "typedef enum {\n  One = 0,\n} SiftNovel;\n",
            "enum SiftNovel {\n  One = 0,\n};\ntypedef uint32_t SiftNovel;\n",
        ] {
            for header in [format!("{HEADER}{novel}"), format!("{novel}{HEADER}")] {
                let found = swift(&header).unwrap_err();
                assert!(found.contains("`SiftNovel`"), "{found}");
            }
        }
    }

    #[test]
    fn a_set_whose_constants_are_gone_fails() {
        let without: String = HEADER
            .lines()
            .filter(|l| !l.starts_with("#define SIFT_WARN_"))
            .map(|l| format!("{l}\n"))
            .collect();
        assert!(swift(&without).unwrap_err().contains("AttachmentWarning"));
    }

    #[test]
    fn a_value_that_is_not_a_number_fails() {
        assert!(swift(&format!("{HEADER}#define SIFT_TIER_ODD \"x\"\n")).is_err());
    }

    #[test]
    fn a_handle_is_not_a_set() {
        assert!(!names_a_value("SiftObservation_NONE"));
        assert!(!swift(HEADER).expect("generated").contains("Observation"));
    }

    #[test]
    fn names_are_swift_ones() {
        assert_eq!(case("NAME_UNRESOLVED"), "nameUnresolved");
        assert_eq!(case("NONE"), "none");
        assert_eq!(case("EXTENSION"), "`extension`");
    }
}
