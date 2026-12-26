//! FR-29 — email-specific heuristics, independent of filter-list coverage.
//!
//! > "**Public filter lists target web advertising and cover email tracking poorly.**"
//!
//! So these run whether or not a list matched, and **every heuristic block logs its
//! reason** — which is FR-33 item 5's requirement and also the only way a user can tell a
//! heuristic from a rule when something they wanted did not load.

use crate::origin::Origin;
use cssparser::{Parser, ParserInput, Token};

/// What a heuristic concluded, and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    pub reason: Reason,
    /// The specific evidence, for FR-33. A reason with no evidence is an accusation.
    pub evidence: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reason {
    /// Declared or intrinsic dimensions of at most two pixels.
    PixelDimensions,
    /// Hidden by `display`, `visibility`, or zero opacity.
    HiddenByStyle,
    /// A path carrying a high-entropy per-recipient token.
    ///
    /// The same signal FR-42 names as evidence of tracking in an unsubscribe destination —
    /// which is why Sift shows that destination and never requests it.
    PerRecipientToken,
    /// No alternative text, inside a zero-height container.
    ///
    /// Two weak signals that are strong together: a legitimate decorative image has one or
    /// the other, and a tracker has both because it is not meant to be seen or announced.
    UnannouncedAndInvisible,
}

impl Reason {
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::PixelDimensions => "tracking-pixel dimensions",
            Self::HiddenByStyle => "hidden by style",
            Self::PerRecipientToken => "per-recipient token in the address",
            Self::UnannouncedAndInvisible => "no alternative text in a zero-height container",
        }
    }
}

/// What is known about one candidate image.
#[derive(Debug, Clone, Default)]
pub struct Candidate<'a> {
    pub url: &'a str,
    pub declared_width: Option<u32>,
    pub declared_height: Option<u32>,
    pub style: Option<&'a str>,
    pub alt: Option<&'a str>,
    /// Whether an ancestor collapses this to zero height.
    pub in_zero_height_container: bool,
}

/// Run the heuristics.
///
/// Returns every finding rather than the first, because the debug view shows what was
/// concluded and a single reason would hide the others.
#[must_use]
pub fn examine(candidate: &Candidate<'_>, origin: &Origin) -> Vec<Finding> {
    let mut findings = Vec::new();

    if let (Some(w), Some(h)) = (candidate.declared_width, candidate.declared_height)
        && w <= 2
        && h <= 2
    {
        findings.push(Finding {
            reason: Reason::PixelDimensions,
            evidence: format!("{w}x{h}"),
        });
    }

    if let Some(marker) = candidate.style.and_then(hiding_declaration) {
        findings.push(Finding {
            reason: Reason::HiddenByStyle,
            evidence: marker.to_owned(),
        });
    }

    // A first-party image from an attested sender is not exempt from the dimension checks —
    // a sender can track its own recipients — but the token heuristic is where a false
    // positive is most likely, because legitimate first-party addresses carry opaque
    // identifiers all the time.
    let first_party = origin.domain().is_some_and(|d| candidate.url.contains(d));
    if !first_party && let Some(token) = high_entropy_segment(candidate.url) {
        findings.push(Finding {
            reason: Reason::PerRecipientToken,
            evidence: token,
        });
    }

    if candidate.in_zero_height_container && candidate.alt.is_none_or(str::is_empty) {
        findings.push(Finding {
            reason: Reason::UnannouncedAndInvisible,
            evidence: "no alt text, zero-height container".to_owned(),
        });
    }

    findings
}

/// The first declaration in an inline style that hides the element, as `property:value`.
///
/// Read as tokens rather than as text, because the style is the sender's and CSS allows a
/// comment between any two tokens and an escape in any name. The whole value is matched, so
/// `opacity:0.5` is not `opacity:0`. A later declaration that shows the element does not undo
/// one that hides it: which of them wins depends on which values an engine drops.
///
/// Only the top level is walked. The parser passes over what is inside a bracket in one
/// iterative scan, so nesting costs no stack.
fn hiding_declaration(style: &str) -> Option<&'static str> {
    let mut input = ParserInput::new(style);
    let mut parser = Parser::new(&mut input);
    let mut read = Read::Nothing;
    loop {
        match parser.next_including_whitespace_and_comments() {
            Ok(Token::WhiteSpace(_) | Token::Comment(_)) => {}
            Ok(Token::Semicolon) => {
                if let Some(hiding) = read.hiding() {
                    return Some(hiding);
                }
                read = Read::Nothing;
            }
            Ok(token) => read = read.then(token),
            Err(_) => return read.hiding(),
        }
    }
}

/// What has been read of one declaration.
#[derive(Clone, Copy)]
enum Read {
    Nothing,
    /// The name of a property that can hide an element.
    Property(&'static str),
    /// That name and its colon.
    Colon(&'static str),
    /// A whole declaration that hides the element.
    Hiding(&'static str),
    /// That, and the `!` of `!important`.
    Bang(&'static str),
    /// That, and `important`.
    Important(&'static str),
    /// An at-rule, which its block ends as well as a `;`.
    AtRule,
    /// Anything else, up to the next `;`.
    Other,
}

impl Read {
    fn then(self, token: &Token<'_>) -> Self {
        match (self, token) {
            (Self::Nothing, Token::AtKeyword(_)) => Self::AtRule,
            (Self::Nothing, Token::Ident(name)) => ["display", "visibility", "opacity"]
                .into_iter()
                .find(|property| name.eq_ignore_ascii_case(property))
                .map_or(Self::Other, Self::Property),
            (Self::Property(property), Token::Colon) => Self::Colon(property),
            (Self::Colon(property), value) => match (property, value) {
                ("display", Token::Ident(v)) if v.eq_ignore_ascii_case("none") => {
                    Self::Hiding("display:none")
                }
                ("visibility", Token::Ident(v)) if v.eq_ignore_ascii_case("hidden") => {
                    Self::Hiding("visibility:hidden")
                }
                (
                    "opacity",
                    Token::Number { value: v, .. } | Token::Percentage { unit_value: v, .. },
                ) if *v == 0.0 => Self::Hiding("opacity:0"),
                _ => Self::Other,
            },
            (Self::Hiding(hiding), Token::Delim('!')) => Self::Bang(hiding),
            (Self::Bang(hiding), Token::Ident(v)) if v.eq_ignore_ascii_case("important") => {
                Self::Important(hiding)
            }
            (Self::AtRule, Token::CurlyBracketBlock) => Self::Nothing,
            (Self::AtRule, _) => Self::AtRule,
            _ => Self::Other,
        }
    }

    /// The declaration as evidence, if it is a whole one that hides the element.
    const fn hiding(self) -> Option<&'static str> {
        match self {
            Self::Hiding(hiding) | Self::Important(hiding) => Some(hiding),
            _ => None,
        }
    }
}

/// The first path segment that looks like an opaque per-recipient identifier.
///
/// FR-29 names the **path**, so the scheme, host, query and fragment are never examined: a
/// host label or a cache-busting query is not where a per-recipient open beacon lives.
///
/// Deliberately conservative: length **and** mixed case **and** a digit, because a long
/// lowercase word is a slug, and a long single-case alphanumeric run is a content hash — the
/// hex or base32 digest a CDN names a file by, which is the same for every recipient. A
/// per-recipient token is minted from a wider alphabet to stay short, and carries both cases.
/// Getting this wrong blocks legitimate images after the user allowed them, which is a visible
/// failure; the failure direction is still the safe one, since a blocked image is reported.
fn high_entropy_segment(url: &str) -> Option<String> {
    const MINIMUM: usize = 20;
    path_of(url)
        .split(['/', '.', '-', '_', ';', ','])
        .filter(|s| s.len() >= MINIMUM)
        .find(|s| {
            s.chars().all(|c| c.is_ascii_alphanumeric())
                && s.chars().any(|c| c.is_ascii_digit())
                && s.chars().any(|c| c.is_ascii_lowercase())
                && s.chars().any(|c| c.is_ascii_uppercase())
        })
        .map(str::to_owned)
}

/// The path of an absolute URL: after the authority, before the query or fragment.
///
/// A URL with no `//` authority (a `data:` or relative address) is read as all path, which
/// only widens what the heuristic sees, which is the safe direction.
fn path_of(url: &str) -> &str {
    let path = match url.split_once("//") {
        // The authority ends at the first `/`, `?` or `#`; only a `/` starts a path.
        Some((_, authority_and_path)) => authority_and_path
            .find(['/', '?', '#'])
            .map_or("", |end| &authority_and_path[end..]),
        None => url,
    };
    path.split(['?', '#']).next().unwrap_or(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::origin::Authentication;

    fn attested(domain: &str) -> Origin {
        Origin::derive(&Authentication {
            signing_domain: Some(domain.to_owned()),
            ..Authentication::default()
        })
    }

    #[test]
    fn a_one_by_one_image_is_a_tracking_pixel() {
        let c = Candidate {
            url: "https://t.test/p.gif",
            declared_width: Some(1),
            declared_height: Some(1),
            ..Candidate::default()
        };
        let f = examine(&c, &Origin::Null);
        assert!(f.iter().any(|f| f.reason == Reason::PixelDimensions));
    }

    #[test]
    fn an_ordinary_image_is_not() {
        let c = Candidate {
            url: "https://cdn.test/hero.png",
            declared_width: Some(600),
            declared_height: Some(400),
            alt: Some("the hero image"),
            ..Candidate::default()
        };
        assert!(examine(&c, &attested("cdn.test")).is_empty());
    }

    #[test]
    fn hidden_by_style_is_caught_however_it_is_hidden() {
        for style in [
            "display:none",
            "visibility: hidden",
            "opacity:0",
            "opacity: 0.0",
            "OPACITY:0%",
            "width:1px; display: none !important",
        ] {
            let c = Candidate {
                url: "https://t.test/x",
                style: Some(style),
                ..Candidate::default()
            };
            let f = examine(&c, &Origin::Null);
            assert!(
                f.iter().any(|f| f.reason == Reason::HiddenByStyle),
                "{style} was not caught"
            );
        }
    }

    #[test]
    fn a_partly_transparent_or_visible_image_is_not_hidden() {
        // The style is the sender's, so a substring match would withhold these after consent.
        for style in [
            "opacity:0.5",
            "opacity: 0.05",
            "opacity:05%",
            "display:block",
            "visibility:visible",
            "max-width:100%; opacity:0.9",
        ] {
            let c = Candidate {
                url: "https://t.test/x",
                style: Some(style),
                ..Candidate::default()
            };
            let f = examine(&c, &Origin::Null);
            assert!(
                f.iter().all(|f| f.reason != Reason::HiddenByStyle),
                "{style} was flagged: {f:?}"
            );
        }
    }

    /// The evidence for `HiddenByStyle` on an image with this style and no other signal.
    fn hidden_by(style: &str) -> Option<String> {
        let c = Candidate {
            url: "https://t.test/x",
            style: Some(style),
            ..Candidate::default()
        };
        examine(&c, &Origin::Null)
            .into_iter()
            .find(|f| f.reason == Reason::HiddenByStyle)
            .map(|f| f.evidence)
    }

    #[test]
    fn a_hiding_style_is_caught_however_it_is_spelled() {
        for (style, evidence) in [
            ("display:/**/none", "display:none"),
            ("/**/display:none", "display:none"),
            ("display/**/:none/**/", "display:none"),
            ("display:n\\6fne", "display:none"),
            ("d\\69 splay:NONE", "display:none"),
            ("display:none ! important", "display:none"),
            ("display:none!/**/IMPORT\\41NT", "display:none"),
            ("visibility:/**/hidden", "visibility:hidden"),
            ("/**/visibility:hidden", "visibility:hidden"),
            ("visibility:h\\69 dden", "visibility:hidden"),
            ("visibility:hidden ! important", "visibility:hidden"),
            ("opacity:/**/0", "opacity:0"),
            ("/**/opacity:0.0", "opacity:0"),
            ("op\\61 city:0%", "opacity:0"),
            ("opacity:-0 ! important", "opacity:0"),
            // Neither a broken declaration nor an at-rule takes the next one with it.
            ("display:none none;opacity:0", "opacity:0"),
            ("color:rgb(0;0);display:none", "display:none"),
            ("@x{;}display:none", "display:none"),
            ("@x y;display:none", "display:none"),
        ] {
            assert_eq!(hidden_by(style).as_deref(), Some(evidence), "{style}");
        }
    }

    #[test]
    fn text_that_only_looks_like_a_hiding_declaration_is_not_one() {
        for style in [
            "",
            "display",
            "display:",
            "/*display:none*/",
            "/*;display:none;*/color:red",
            "content:\"x;display:none\"",
            "x:f(;display:none)",
            "x:{;display:none}",
            "@x{display:none}",
            "@x display:none",
            "display:none none",
            "display:none!",
            "display:none important",
            "display:none ! important x",
            "display:\"none\"",
            "display::none",
            "display none",
            "x display:none",
            "--display:none",
            "opacity:0px",
            "opacity:0 0",
        ] {
            assert_eq!(hidden_by(style), None, "{style}");
        }
    }

    #[test]
    fn a_hiding_declaration_counts_even_when_a_later_one_shows_the_image() {
        // Which declaration wins turns on which values an engine drops, and this does not know.
        for style in [
            "display:none;display:block",
            "display:none;display:nonsense",
            "display:block;display:none",
        ] {
            assert_eq!(hidden_by(style).as_deref(), Some("display:none"), "{style}");
        }
    }

    #[test]
    fn a_hostile_style_is_read_without_recursing() {
        const LENGTH: usize = 1 << 20;
        std::thread::Builder::new()
            .stack_size(2 << 20)
            .spawn(|| {
                for unit in ["(", "{[", "/*", "\\"] {
                    let hostile = unit.repeat(LENGTH / unit.len());
                    assert_eq!(hidden_by(&hostile), None, "{unit}");
                    assert_eq!(
                        hidden_by(&format!("display:none;{hostile}")).as_deref(),
                        Some("display:none"),
                        "{unit}"
                    );
                }
            })
            .expect("the thread starts")
            .join()
            .expect("every style is read to its end");
    }

    #[test]
    fn a_per_recipient_token_is_evidence() {
        let c = Candidate {
            url: "https://t.test/open/a8Fk29xQ7bLm3PzR6vT1/pixel.gif",
            ..Candidate::default()
        };
        let f = examine(&c, &Origin::Null);
        assert!(
            f.iter().any(|f| f.reason == Reason::PerRecipientToken),
            "{f:?}"
        );
    }

    #[test]
    fn a_readable_path_is_not_a_token() {
        // The false positive that matters: blocking a legitimate image is visible, and a
        // heuristic that fires on ordinary paths is one users turn off.
        for url in [
            "https://cdn.test/images/newsletter-header-october.png",
            "https://cdn.test/assets/logo.svg",
            "https://cdn.test/2026/quarterly/chart.png",
        ] {
            let c = Candidate {
                url,
                ..Candidate::default()
            };
            let f = examine(&c, &Origin::Null);
            assert!(
                !f.iter().any(|f| f.reason == Reason::PerRecipientToken),
                "{url} was called a token: {f:?}"
            );
        }
    }

    #[test]
    fn a_content_hash_or_an_address_outside_the_path_is_not_a_token() {
        // FR-29 names the path, and a CDN's content hash is the same for every recipient:
        // flagging either would withhold an ordinary newsletter image after consent.
        for url in [
            "https://cdn.test/assets/hero.3f9a1c2b7e4d5f60a1b2c3d4e5f60718.png",
            "https://img.cdn.test/a1b2c3d4e5f6a7b8c9d0e1f2a3b4c5d6/banner.jpg",
            "https://cdn.test/i/3F9A1C2B7E4D5F60A1B2C3D4E5F60718.png",
            "https://cdn.test/i/mfrggzdfmztwq2lknnwg23tpobyxe43u.png",
            "https://a8Fk29xQ7bLm3PzR6vT1.cdn.test/hero.png",
            "https://cdn.test/hero.png?v=a8Fk29xQ7bLm3PzR6vT1",
            "https://cdn.test/hero.png#a8Fk29xQ7bLm3PzR6vT1",
            "https://cdn.test?/a8Fk29xQ7bLm3PzR6vT1",
        ] {
            let c = Candidate {
                url,
                ..Candidate::default()
            };
            let f = examine(&c, &Origin::Null);
            assert!(
                !f.iter().any(|f| f.reason == Reason::PerRecipientToken),
                "{url} was called a token: {f:?}"
            );
        }
    }

    #[test]
    fn a_token_anywhere_in_the_path_is_evidence() {
        for url in [
            "https://t.test/o/a8Fk29xQ7bLm3PzR6vT1",
            "https://t.test/o/a8Fk29xQ7bLm3PzR6vT1.gif?campaign=october",
            "https://t.test/o/x_a8Fk29xQ7bLm3PzR6vT1-y/open.png",
        ] {
            let c = Candidate {
                url,
                ..Candidate::default()
            };
            let f = examine(&c, &Origin::Null);
            assert!(
                f.iter().any(|f| f.reason == Reason::PerRecipientToken
                    && f.evidence == "a8Fk29xQ7bLm3PzR6vT1"),
                "{url} was not caught: {f:?}"
            );
        }
    }

    #[test]
    fn a_first_party_address_is_spared_the_token_heuristic() {
        // Legitimate first-party addresses carry opaque identifiers constantly. The
        // dimension checks still apply — a sender can track its own recipients.
        let c = Candidate {
            url: "https://bank.test/i/a8Fk29xQ7bLm3PzR6vT1.png",
            ..Candidate::default()
        };
        let f = examine(&c, &attested("bank.test"));
        assert!(!f.iter().any(|f| f.reason == Reason::PerRecipientToken));
    }

    #[test]
    fn two_weak_signals_are_strong_together() {
        // A legitimate decorative image has alt text or visible height. A tracker has
        // neither, because it is meant to be neither seen nor announced.
        let c = Candidate {
            url: "https://t.test/x.gif",
            in_zero_height_container: true,
            alt: None,
            ..Candidate::default()
        };
        let f = examine(&c, &Origin::Null);
        assert!(
            f.iter()
                .any(|f| f.reason == Reason::UnannouncedAndInvisible)
        );

        let decorative = Candidate {
            url: "https://t.test/x.gif",
            in_zero_height_container: true,
            alt: Some("a decorative rule"),
            ..Candidate::default()
        };
        assert!(
            !examine(&decorative, &Origin::Null)
                .iter()
                .any(|f| f.reason == Reason::UnannouncedAndInvisible)
        );
    }

    #[test]
    fn every_finding_carries_its_evidence() {
        // "Every heuristic block MUST log its reason." A reason with no evidence is an
        // accusation, and the debug view would have nothing to show.
        let c = Candidate {
            url: "https://t.test/x",
            declared_width: Some(1),
            declared_height: Some(1),
            style: Some("display:none"),
            ..Candidate::default()
        };
        let findings = examine(&c, &Origin::Null);
        assert!(
            findings.len() >= 2,
            "only one reason was reported: {findings:?}"
        );
        for f in &findings {
            assert!(!f.evidence.is_empty(), "{f:?}");
            assert!(!f.reason.name().is_empty());
        }
    }
}
