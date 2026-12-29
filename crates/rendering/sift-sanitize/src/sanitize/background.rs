//! The colour in a `background` shorthand, which is all of one that the sanitizer keeps (D-157).
//!
//! The shorthand is a fetching position, so it is never copied to the output. What is written is
//! `background-color`, with the shorthand's own colour and its `!important`. A shorthand that an
//! engine would drop gives nothing, so this reads the value as an engine does: each of its parts
//! at most once, and the colour in the last layer only.

use crate::css::{Brackets, Lexeme, Lexer, runs_on};
use cssparser::Token;

/// What a `background` shorthand comes to.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Shorthand<'a> {
    /// It paints this colour, or `transparent` where it names none. `has_image` is whether it asks
    /// for an image as well.
    Colour {
        colour: &'a str,
        important: bool,
        has_image: bool,
    },
    /// It asks for an image, and has no colour to show without it.
    Image,
    /// What it paints depends on something the sanitizer does not keep.
    Unknown,
    /// An engine drops it.
    Invalid,
}

/// The functions whose value is put in when the style is computed.
const SUBSTITUTED: &[&str] = &["var", "env", "attr", "if"];

/// Whether a function's value is put in when the style is computed.
pub(super) fn is_substituted(function: &str) -> bool {
    function.starts_with("--")
        || SUBSTITUTED
            .iter()
            .any(|name| function.eq_ignore_ascii_case(name))
}

/// Read `value`, all of the shorthand's text up to the `;`.
pub(super) fn read(value: &str) -> Shorthand<'_> {
    let Some((parts, important)) = parts(value) else {
        return Shorthand::Invalid;
    };
    if parts.iter().any(|part| part.kind == Kind::Substituted) {
        return Shorthand::Unknown;
    }
    if let [part] = &parts[..]
        && part.kind == Kind::Wide
    {
        return Shorthand::Colour {
            colour: part.text,
            important,
            has_image: false,
        };
    }
    let layers: Option<Vec<Layer<'_>>> = parts
        .split(|part| part.kind == Kind::Comma)
        .map(Layer::read)
        .collect();
    let Some((last, before)) = layers.as_deref().and_then(<[_]>::split_last) else {
        return Shorthand::Invalid;
    };
    if before.iter().any(|layer| layer.colour.is_some()) {
        return Shorthand::Invalid;
    }
    let has_image = last.has_image || before.iter().any(|layer| layer.has_image);
    match last.colour {
        None if has_image => Shorthand::Image,
        colour => Shorthand::Colour {
            colour: colour.unwrap_or("transparent"),
            important,
            has_image,
        },
    }
}

/// One part of the shorthand, as the source has it: a token, or a function with its arguments.
struct Part<'a> {
    kind: Kind,
    text: &'a str,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Colour,
    Image,
    /// `none`, which is an image that is not there.
    None,
    Horizontal,
    Vertical,
    /// `center`, a length or a percentage: a place, or a size.
    Place,
    /// A length that is only a size, or a word that is.
    Size,
    Slash,
    Repeat,
    Attachment,
    Box,
    /// A keyword that every property has, which stands alone.
    Wide,
    Substituted,
    Comma,
}

/// The parts of `value`, and whether `!important` ends it. `None` where a token is one that no
/// background holds, or a bracket or a string is never closed.
fn parts(value: &str) -> Option<(Vec<Part<'_>>, bool)> {
    let mut parts = Vec::new();
    let mut open = Brackets::default();
    // The kind of the function that is open, and where it begins.
    let mut function: Option<(Kind, usize)> = None;
    let mut important = false;
    let mut last: Option<Lexeme<'_>> = None;
    let mut lexer = Lexer::new(value);
    while let Some(lexeme) = lexer.next() {
        if !lexeme.is_significant() {
            continue;
        }
        let token = &lexeme.token;
        // Of these, one may be a block's end or its start to an engine, and none is in a colour.
        if matches!(
            token,
            Token::BadUrl(_)
                | Token::BadString(_)
                | Token::AtKeyword(_)
                | Token::CurlyBracketBlock
                | Token::CloseCurlyBracket
                | Token::Semicolon
                | Token::Delim('\\')
        ) {
            return None;
        }
        let was_open = !open.is_empty();
        open.track(token);
        if let Token::Function(name) = token
            && is_substituted(name)
        {
            function = Some((Kind::Substituted, function.map_or(lexeme.start, |f| f.1)));
        } else if !was_open {
            match token {
                Token::Function(name) => function = Some((function_kind(name)?, lexeme.start)),
                Token::Delim('!') => {
                    let mut rest = lexer.by_ref().filter(Lexeme::is_significant);
                    let word = rest.next()?;
                    let is_important = matches!(&word.token,
                        Token::Ident(name) if name.eq_ignore_ascii_case("important"));
                    if !is_important || rest.next().is_some() {
                        return None;
                    }
                    important = true;
                    break;
                }
                _ => parts.push(Part {
                    kind: token_kind(token)?,
                    text: &value[lexeme.start..lexeme.end],
                }),
            }
        }
        if open.is_empty()
            && let Some((kind, start)) = function.take()
        {
            parts.push(Part {
                kind,
                text: &value[start..lexeme.end],
            });
        }
        last = Some(lexeme);
    }
    let runs_on = |last: Lexeme<'_>| last.end == value.len() && runs_on(&value[last.start..]);
    if !open.is_empty() || (!important && last.is_some_and(runs_on)) {
        return None;
    }
    Some((parts, important))
}

/// What a token outside every bracket is. `None` where no background holds it.
fn token_kind(token: &Token<'_>) -> Option<Kind> {
    Some(match token {
        Token::Ident(name) => word_kind(name)?,
        Token::Hash(hex) | Token::IDHash(hex) => {
            let is_hex = hex.bytes().all(|b| b.is_ascii_hexdigit());
            return (is_hex && matches!(hex.len(), 3 | 4 | 6 | 8)).then_some(Kind::Colour);
        }
        Token::UnquotedUrl(_) => Kind::Image,
        Token::Percentage { .. } | Token::Number { value: 0.0, .. } => Kind::Place,
        // `1px\9` is no length.
        Token::Dimension { unit, .. } if unit.bytes().all(|b| b.is_ascii_alphabetic()) => {
            Kind::Place
        }
        Token::Delim('/') => Kind::Slash,
        Token::Comma => Kind::Comma,
        _ => return None,
    })
}

fn word_kind(word: &str) -> Option<Kind> {
    Some(match &*word.to_ascii_lowercase() {
        "none" => Kind::None,
        "left" | "right" => Kind::Horizontal,
        "top" | "bottom" => Kind::Vertical,
        "center" => Kind::Place,
        "auto" | "cover" | "contain" => Kind::Size,
        "repeat" | "repeat-x" | "repeat-y" | "no-repeat" | "space" | "round" => Kind::Repeat,
        "scroll" | "fixed" | "local" => Kind::Attachment,
        "border-box" | "padding-box" | "content-box" => Kind::Box,
        // The colour is then only in the letters or the border, and its own property would fill
        // the box with it.
        "text" | "border-area" => Kind::Substituted,
        "inherit" | "initial" | "unset" | "revert" => Kind::Wide,
        // The page's own two pairs, which desktop mail is written in.
        "transparent" | "currentcolor" | "window" | "windowtext" | "canvas" | "canvastext" => {
            Kind::Colour
        }
        name => {
            return cssparser::color::parse_named_color(name)
                .is_ok()
                .then_some(Kind::Colour);
        }
    })
}

fn function_kind(name: &str) -> Option<Kind> {
    Some(match &*name.to_ascii_lowercase() {
        "rgb" | "rgba" | "hsl" | "hsla" | "hwb" | "lab" | "lch" | "oklab" | "oklch" | "color"
        | "color-mix" | "light-dark" => Kind::Colour,
        "calc" | "min" | "max" | "clamp" => Kind::Place,
        "url" | "image" | "cross-fade" | "element" => Kind::Image,
        name => {
            let is_image = name.ends_with("gradient") || name.ends_with("image-set");
            return is_image.then_some(Kind::Image);
        }
    })
}

/// One layer of the shorthand, as far as it matters here.
struct Layer<'a> {
    colour: Option<&'a str>,
    has_image: bool,
}

impl<'a> Layer<'a> {
    /// `None` where an engine would not take `parts` for a layer.
    fn read(parts: &[Part<'a>]) -> Option<Self> {
        let mut layer = Self {
            colour: None,
            has_image: false,
        };
        let (mut has_none, mut attached, mut repeats, mut boxes) = (false, false, 0, 0);
        let (mut placed, mut index) = (false, 0);
        while let Some(part) = parts.get(index) {
            index += 1;
            let again = match part.kind {
                Kind::Colour => layer.colour.replace(part.text).is_some(),
                Kind::Image => std::mem::replace(&mut layer.has_image, true) || has_none,
                Kind::None => std::mem::replace(&mut has_none, true) || layer.has_image,
                Kind::Attachment => std::mem::replace(&mut attached, true),
                Kind::Repeat => {
                    repeats += 1;
                    repeats > 2
                }
                Kind::Box => {
                    boxes += 1;
                    boxes > 2
                }
                // A place is all in one, and a size is only after one and a `/`.
                Kind::Horizontal | Kind::Vertical | Kind::Place => {
                    let rest = &parts[index - 1..];
                    let place = run(rest, |kind| {
                        matches!(kind, Kind::Horizontal | Kind::Vertical | Kind::Place)
                    });
                    index += place - 1;
                    if parts.get(index).is_some_and(|p| p.kind == Kind::Slash) {
                        let size = run(&parts[index + 1..], |kind| {
                            matches!(kind, Kind::Place | Kind::Size)
                        });
                        index += 1 + size;
                        if !(1..=2).contains(&size) {
                            return None;
                        }
                    }
                    std::mem::replace(&mut placed, true) || !is_place(&rest[..place])
                }
                Kind::Size | Kind::Slash | Kind::Wide | Kind::Substituted | Kind::Comma => true,
            };
            if again {
                return None;
            }
        }
        (!parts.is_empty()).then_some(layer)
    }
}

/// How many of the first `parts` are of a kind that `belongs`.
fn run(parts: &[Part<'_>], belongs: impl Fn(Kind) -> bool) -> usize {
    parts.iter().take_while(|part| belongs(part.kind)).count()
}

/// Whether `parts` name a place, as `left`, `10px top` and `right 10px bottom 10px` do.
fn is_place(parts: &[Part<'_>]) -> bool {
    let is_edge = |kind| matches!(kind, Kind::Horizontal | Kind::Vertical);
    let count = |kind| parts.iter().filter(|part| part.kind == kind).count();
    if count(Kind::Horizontal) > 1 || count(Kind::Vertical) > 1 {
        return false;
    }
    match parts {
        [_] => true,
        // Beside a length, a word goes on its own axis: across first, and then down. `center` is
        // of both.
        [first, second] => {
            let is_length = |part: &Part<'_>| {
                part.kind == Kind::Place && !part.text.eq_ignore_ascii_case("center")
            };
            !(first.kind == Kind::Vertical && is_length(second)
                || is_length(first) && second.kind == Kind::Horizontal)
        }
        [first, _, _] | [first, _, _, _] => {
            is_edge(first.kind) || first.text.eq_ignore_ascii_case("center")
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_colour_is_kept_and_nothing_else() {
        for (value, colour, has_image) in [
            ("#000", "#000", false),
            ("#000 url(x.png)", "#000", true),
            ("url( x.png ) no-repeat center / cover #FFF8", "#FFF8", true),
            ("url('x.png') top left repeat-x fixed Red", "Red", true),
            ("rgb(0, 0, 0)", "rgb(0, 0, 0)", false),
            (
                "RGBA(0 0 0 / calc(1/2)) none",
                "RGBA(0 0 0 / calc(1/2))",
                false,
            ),
            ("linear-gradient(red,#fff), url(b) , blue", "blue", true),
            ("0 0 #123", "#123", false),
            ("#123 0% 50% / auto 10px", "#123", false),
            ("right 1px bottom 2px #123", "#123", false),
            ("#123 padding-box border-box", "#123", false),
            ("oklch(20% 0 0)", "oklch(20% 0 0)", false),
            // No colour and no image is no paint, and not the colour some earlier rule gave.
            ("none", "transparent", false),
            ("0", "transparent", false),
            ("transparent", "transparent", false),
            ("inherit", "inherit", false),
            ("Initial", "Initial", false),
        ] {
            for (end, important) in [
                ("", false),
                ("!important", true),
                (" ! /**/ IMPORTANT", true),
            ] {
                let expected = Shorthand::Colour {
                    colour,
                    important,
                    has_image,
                };
                let value = format!("{value}{end}");
                assert_eq!(read(&value), expected, "{value}");
            }
        }
    }

    #[test]
    fn an_image_alone_and_a_value_that_is_put_in_later_give_no_colour() {
        for value in [
            "url(x)",
            "url(x) no-repeat",
            "u\\72l(x)",
            "linear-gradient(#000,#111)",
            "-webkit-gradient(linear, 0 0, 0 1, from(#000))",
            "image-set('x' 1x)",
            "url(a),none",
        ] {
            assert_eq!(read(value), Shorthand::Image, "{value}");
        }
        for value in [
            "var(--x)",
            "#000 var(--x)",
            "v\\61r(--x)",
            "rgb(var(--r) 0 0)",
            "url(x) env(y, #000)",
            "calc(1px + var(--y)) #000",
            "#000 text",
        ] {
            assert_eq!(read(value), Shorthand::Unknown, "{value}");
        }
    }

    #[test]
    fn what_an_engine_drops_gives_nothing() {
        for value in [
            "",
            "bogus",
            "#000 bogus",
            "#00",
            "#00g",
            "#fff\\9",
            "#000 #fff",
            "red,#000",
            "red,url(x)",
            "#000,",
            ",#000",
            "#000,,url(x)",
            "none url(x) #000",
            "#000 inherit",
            "inherit,#000",
            "#000 10",
            "#000 10px\\9",
            "#000 / cover",
            "#000 cover",
            "#000 0 / ",
            "#000 0 / 1px 1px 1px",
            "#000 left left",
            "#000 left url(x) top",
            "#000 top 1px",
            "#000 1px left",
            "#000 1px 1px 1px",
            "#000 left 1px top 1px 1px",
            "#000 fixed scroll",
            "#000 repeat repeat repeat",
            "#000 !",
            "#000 !imp",
            "#000 !important x",
            "#000 {}",
            "#000 []",
            "#000 (1px)",
            "#000 )",
            "#000 @x",
            "expression(alert(1)) #000",
            "#000 'x'",
            "#000 url(a b)",
            // One that never closes takes in what is written after it.
            "rgb(0,0,0",
            "#000 url(x",
            "#000 'x",
            "red\\",
        ] {
            assert_eq!(read(value), Shorthand::Invalid, "{value}");
        }
    }
}
