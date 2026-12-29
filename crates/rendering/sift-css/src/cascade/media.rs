//! Whether a conditional group applies, as far as Sift can tell (D-27, D-154).
//!
//! The queries mail is written with are evaluated exactly, at the pinned width. Every other one
//! is [`Truth::Unknown`], which claims nothing: taking it for true or for false would leave a
//! message dark on a guess about which of its rules an engine applies.

use super::Viewport;
use crate::work::{Budget, Work};
use cssparser::{Delimiter, ParseError, Parser, Token};

/// What a condition comes to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Truth {
    True,
    False,
    Unknown,
}

impl Truth {
    const fn of(holds: bool) -> Self {
        if holds { Self::True } else { Self::False }
    }
}

/// Whether the group of the at-rule `name` applies, from the prelude that `parser` is at the
/// start of. Reads up to the block, or to the `;` of an at-rule that has none.
///
/// A group whose rules are no element's, such as `@font-face`, is false.
pub(super) fn applies(
    name: &str,
    parser: &mut Parser<'_, '_>,
    viewport: Viewport,
    budget: &mut Budget,
) -> Truth {
    let is_media = name.eq_ignore_ascii_case("media");
    let mut truth = if is_media || name.eq_ignore_ascii_case("supports") {
        // What an engine supports is not known here.
        Truth::Unknown
    } else {
        Truth::False
    };
    let end = Delimiter::CurlyBracketBlock | Delimiter::Semicolon;
    let start = parser.position();
    let _ = parser.parse_until_before(end, |p| -> Result<(), ParseError<'_, ()>> {
        if is_media {
            truth = list(p, viewport);
        }
        Ok(())
    });
    // By its length, because most of what is not understood is passed over unread.
    budget.took(Work::Token, parser.slice_from(start).len());
    truth
}

/// A list applies where any of its queries does. An empty one always applies.
fn list(parser: &mut Parser<'_, '_>, viewport: Viewport) -> Truth {
    if parser.is_exhausted() {
        return Truth::True;
    }
    let mut any = Truth::False;
    loop {
        // An error where the query ends before its text does.
        let one = parser.parse_until_before(Delimiter::Comma, |p| {
            Ok::<_, ParseError<'_, ()>>(query(p, viewport).unwrap_or(Truth::Unknown))
        });
        any = match (any, one.unwrap_or(Truth::Unknown)) {
            (Truth::True, _) | (_, Truth::True) => Truth::True,
            (Truth::False, Truth::False) => Truth::False,
            _ => Truth::Unknown,
        };
        if parser.next().is_err() {
            return any;
        }
    }
}

/// One query: a media type, conditions, or both with `and` between them. `None` where it is
/// written in any other way.
///
/// Whether something Sift does not recognise is a condition or a mistake is not known either,
/// and a mistake makes the whole query false. So nothing is made of a `not` before one, although
/// a condition that is false would settle it.
fn query(parser: &mut Parser<'_, '_>, viewport: Viewport) -> Option<Truth> {
    let (mut negated, mut prefixed) = (false, false);
    let (mut fails, mut unknown) = (false, false);
    let mut first = true;
    loop {
        let part = match parser.next().ok()?.clone() {
            Token::Ident(name) if first => match &*name.to_ascii_lowercase() {
                "not" | "only" if !prefixed => {
                    prefixed = true;
                    negated = name.eq_ignore_ascii_case("not");
                    continue;
                }
                "all" | "screen" => Truth::True,
                "print" => Truth::False,
                "not" | "only" | "and" | "or" | "layer" => return None,
                _ => Truth::Unknown,
            },
            // Before a condition that has no type, `only` is a mistake, and `not` takes that
            // condition and no more.
            Token::ParenthesisBlock if !(first && prefixed) => condition(parser, viewport),
            Token::ParenthesisBlock if negated => {
                let truth = condition(parser, viewport);
                return parser.is_exhausted().then_some(match truth {
                    Truth::True => Truth::False,
                    Truth::False => Truth::True,
                    Truth::Unknown => Truth::Unknown,
                });
            }
            _ => return None,
        };
        first = false;
        fails |= part == Truth::False;
        unknown |= part == Truth::Unknown;
        match parser.next() {
            Err(_) => break,
            Ok(Token::Ident(and)) if and.eq_ignore_ascii_case("and") => {}
            Ok(_) => return None,
        }
    }
    Some(if unknown && (negated || !fails) {
        Truth::Unknown
    } else {
        Truth::of(fails == negated)
    })
}

/// A condition in the brackets just opened: a width, which is exact, or something unknown.
fn condition(parser: &mut Parser<'_, '_>, viewport: Viewport) -> Truth {
    // An error where the brackets hold more than the width.
    let holds = parser.parse_nested_block(|p| Ok::<_, ParseError<'_, ()>>(width(p, viewport)));
    holds.ok().flatten().map_or(Truth::Unknown, Truth::of)
}

/// `min-width`, `max-width` or `width`, in pixels or zero, against the pinned width.
fn width(parser: &mut Parser<'_, '_>, viewport: Viewport) -> Option<bool> {
    let feature = parser.expect_ident_cloned().ok()?.to_ascii_lowercase();
    parser.expect_colon().ok()?;
    let asked = match parser.next().ok()? {
        Token::Dimension { value, unit, .. } if unit.eq_ignore_ascii_case("px") => *value,
        Token::Number { value: 0.0, .. } => 0.0,
        _ => return None,
    };
    // Whether a negative width is a width at all differs between engines.
    if asked.is_sign_negative() {
        return None;
    }
    let (asked, is) = (f64::from(asked), f64::from(viewport.width));
    match &*feature {
        "min-width" => Some(is >= asked),
        "max-width" => Some(is <= asked),
        // Equal to a pinned width, which is whole.
        "width" => Some((is - asked).abs() < f64::EPSILON),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cssparser::ParserInput;

    /// What the prelude of `@media` comes to at the pinned width.
    fn media(prelude: &str) -> Truth {
        let css = format!("{prelude}{{}}");
        let mut input = ParserInput::new(&css);
        let mut parser = Parser::new(&mut input);
        let truth = applies(
            "media",
            &mut parser,
            Viewport::default(),
            &mut Budget::default(),
        );
        assert_eq!(parser.next(), Ok(&Token::CurlyBracketBlock), "{prelude}");
        truth
    }

    #[test]
    fn what_mail_asks_is_exact_and_nothing_else_is_guessed() {
        use Truth::{False, True, Unknown};
        for (prelude, expected) in [
            ("", True),
            (" ", True),
            ("/**/", True),
            ("all", True),
            (" SCREEN ", True),
            ("only screen", True),
            ("print", False),
            ("pr\\69nt", False),
            ("only print", False),
            ("(min-width:800px)", True),
            ("(min-width:801px)", False),
            ("(min-width:800.5px)", False),
            ("(max-width:800PX)", True),
            ("(max-width:799.9px)", False),
            ("( MIN-WIDTH : 0 )", True),
            ("(max-width:0)", False),
            ("(width:800px)", True),
            ("(width:799px)", False),
            ("screen and (max-width:600px)", False),
            (
                "only screen and (min-width:1px) and (max-width:900px)",
                True,
            ),
            ("(min-width:1px)and (max-width:900px)", True),
            // `not` takes everything after it.
            ("not print", True),
            ("not all", False),
            ("not print and (min-width:1px)", True),
            ("not all and (max-width:400px)", True),
            ("not all and (min-width:400px)", False),
            ("not (max-width:400px)", True),
            ("not (min-width:400px)", False),
            // Any of a list.
            ("print,(min-width:1px)", True),
            ("print , screen", True),
            ("print,(max-width:1px)", False),
            ("print,(hover)", Unknown),
            ("(hover),screen", True),
            ("screen,", True),
            ("print,", Unknown),
            (",", Unknown),
            // One that is false settles the rest, unless it is negated: the rest may be no
            // query, and then an engine takes the whole for false.
            ("print and (hover)", False),
            ("(hover) and (max-width:1px)", False),
            ("screen and (hover)", Unknown),
            ("not print and (hover)", Unknown),
            ("not all and (hover)", Unknown),
            // Not evaluated.
            ("tty", Unknown),
            ("not speech", Unknown),
            ("(hover)", Unknown),
            ("not (hover)", Unknown),
            ("(prefers-color-scheme:dark)", Unknown),
            ("(min-width:20em)", Unknown),
            ("(min-width:600)", Unknown),
            ("(min-width:-1px)", Unknown),
            ("(min-width:calc(1px))", Unknown),
            ("(min-width:1px 2px)", Unknown),
            ("(min-width:)", Unknown),
            ("(min-width)", Unknown),
            ("(width>=600px)", Unknown),
            ("((min-width:1px))", Unknown),
            ("()", Unknown),
            // Not a query, or not one Sift reads the shape of.
            ("(max-width:1px) or (min-width:1px)", Unknown),
            ("not (max-width:1px) and (max-width:1px)", Unknown),
            ("only (min-width:1px)", Unknown),
            ("not not all", Unknown),
            ("only", Unknown),
            ("and", Unknown),
            ("or", Unknown),
            ("screen and", Unknown),
            ("screen and(min-width:1px)", Unknown),
            ("screen (min-width:1px)", Unknown),
            ("screen screen", Unknown),
            ("(min-width:1px) and screen", Unknown),
            ("screen and print", Unknown),
            ("screen ) x", Unknown),
            ("\"screen\"", Unknown),
        ] {
            assert_eq!(media(prelude), expected, "{prelude}");
        }
    }

    #[test]
    fn a_group_of_another_kind_is_unknown_or_holds_no_elements_rules() {
        for (name, expected) in [
            ("MEDIA", Truth::True),
            ("supports", Truth::Unknown),
            ("Supports", Truth::Unknown),
            ("font-face", Truth::False),
            ("mediax", Truth::False),
            ("supportsx", Truth::False),
        ] {
            let mut input = ParserInput::new("all;x");
            let mut parser = Parser::new(&mut input);
            let budget = &mut Budget::default();
            let truth = applies(name, &mut parser, Viewport::default(), budget);
            assert_eq!(truth, expected, "{name}");
            assert_eq!(parser.next(), Ok(&Token::Semicolon), "{name}");
        }
    }

    #[test]
    fn a_query_is_counted_by_its_length_whatever_is_read_of_it() {
        for (name, one) in [
            ("media", "a "),
            ("media", "(b c)"),
            ("media", "((("),
            ("media", "a,"),
            ("supports", "(x:y)"),
        ] {
            let css = one.repeat(1_000);
            let mut input = ParserInput::new(&css);
            let mut parser = Parser::new(&mut input);
            let budget = &mut Budget::default();
            applies(name, &mut parser, Viewport::default(), budget);
            assert_eq!(budget.count(Work::Token), css.len(), "{one}");
        }
    }
}
