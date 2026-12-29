//! What the value of a colour property is, as far as Sift can tell.
//!
//! An engine drops a declaration whose value is not valid, and the one before it stands. Mail
//! relies on that: `color:#222;color:black\9` is black to an old client and `#222` to every
//! other. So a value that is **certainly** invalid is dropped here too. One that an engine may
//! accept and Sift cannot name, such as a `var()`, is kept as [`Meaning::Unknown`], and the
//! contrast rule then refuses to darken the message rather than guess (D-150).

use super::sheet::sign;
use super::{GROUND, INK, PROPERTIES};
use crate::colour::{self, Rgb};
use cssparser::{ParseError, Parser, ParserInput, Token};

/// A declared value. Every element it reaches shares it, so a long one is held once.
#[derive(Debug, PartialEq)]
pub struct Value {
    pub(super) text: Box<str>,
    /// Read once here rather than for each element: a value can be megabytes long.
    pub(super) meaning: Meaning,
}

/// The colour the body view's engine gives a link on a light page by itself, `#0000ee`.
const LINK: Rgb = Rgb {
    r: 0.0,
    g: 0.0,
    b: 238.0 / 255.0,
    a: 1.0,
};

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Meaning {
    Colour(Rgb),
    /// [`LINK`], where nothing coloured the link. No declaration means this.
    Link,
    /// The parent's value.
    Inherit,
    /// The element's own `color`.
    Current,
    /// An engine may accept it, and Sift cannot say what it shows. The same text on the same element
    /// shows the same.
    Unknown,
    /// As that, and what it shows is not in its text: a custom property's value, or an image.
    Elsewhere,
}

impl Value {
    /// The colour, where Sift can name it.
    pub(super) const fn colour(&self) -> Option<Rgb> {
        match self.meaning {
            Meaning::Colour(colour) => Some(colour),
            Meaning::Link => Some(LINK),
            _ => None,
        }
    }

    /// One whose colour is not in its text.
    pub(super) fn elsewhere() -> Self {
        Self {
            text: Box::default(),
            meaning: Meaning::Elsewhere,
        }
    }

    pub(super) fn is_opaque(&self) -> bool {
        self.colour().is_some_and(|colour| colour.a >= 1.0)
    }

    /// The same number for two values that show the same. `None` where the value does not tell.
    pub(super) fn sign(&self) -> Option<u64> {
        match self.meaning {
            Meaning::Elsewhere => None,
            _ => Some(match self.colour() {
                Some(Rgb { r, g, b, a }) => sign([r, g, b, a].map(f64::to_bits)),
                None => sign(self.text.to_ascii_lowercase()),
            }),
        }
    }
}

/// What may stand in the value of one property.
struct Syntax {
    /// How many colours at most.
    colours: usize,
    /// The words of a shorthand that are not colours. Empty where only colours may stand.
    words: &'static [&'static str],
    /// Images, and the commas and slashes between layers.
    images: bool,
}

const BACKGROUND: &[&str] = &[
    "none",
    "repeat",
    "repeat-x",
    "repeat-y",
    "no-repeat",
    "space",
    "round",
    "scroll",
    "fixed",
    "local",
    "left",
    "right",
    "top",
    "bottom",
    "center",
    "auto",
    "cover",
    "contain",
    "border-box",
    "padding-box",
    "content-box",
];

/// The words of a `background` that make its colour only as large as the letters or the border.
const CLIPS: &[&str] = &["border-area", "text"];

const BORDER: &[&str] = &[
    "none", "hidden", "dotted", "dashed", "solid", "double", "groove", "ridge", "inset", "outset",
    "thin", "medium", "thick",
];

/// The system's colours, today's and the deprecated ones, which differ between systems.
const SYSTEM: &[&str] = &[
    "accentcolor",
    "accentcolortext",
    "activeborder",
    "activecaption",
    "activetext",
    "appworkspace",
    "background",
    "buttonborder",
    "buttonface",
    "buttonhighlight",
    "buttonshadow",
    "buttontext",
    "captiontext",
    "field",
    "fieldtext",
    "graytext",
    "highlight",
    "highlighttext",
    "inactiveborder",
    "inactivecaption",
    "inactivecaptiontext",
    "infobackground",
    "infotext",
    "linktext",
    "mark",
    "marktext",
    "menu",
    "menutext",
    "scrollbar",
    "selecteditem",
    "selecteditemtext",
    "threeddarkshadow",
    "threedface",
    "threedhighlight",
    "threedlightshadow",
    "threedshadow",
    "visitedtext",
    "windowframe",
];

/// The place in [`PROPERTIES`] that `property: value` sets, and what it sets it to. `None` where
/// an engine drops the declaration, or where the cascade keeps nothing of it.
///
/// D-27 lists shorthand expansion as part of what a real cascade does, and the reason it
/// cannot be skipped is narrow and concrete: `background: #fff` sets a background colour,
/// and a transform that only looked at `background-color` would invert the text and leave
/// the background alone.
pub(super) fn read(property: &str, value: &str) -> Option<(usize, Value)> {
    let only = |colours| Syntax {
        colours,
        words: &[],
        images: false,
    };
    let (longhand, syntax) = match property {
        "background" => (
            "background-color",
            Syntax {
                words: BACKGROUND,
                images: true,
                ..only(1)
            },
        ),
        "border" => (
            "border-color",
            Syntax {
                words: BORDER,
                ..only(1)
            },
        ),
        "border-color" => (property, only(4)),
        _ => (property, only(1)),
    };
    let place = PROPERTIES.iter().position(|p| *p == longhand)?;
    let (text, meaning) = syntax.read(place, value)?;
    let text = text.into();
    Some((place, Value { text, meaning }))
}

/// What one part of a value is.
enum Part {
    Is(Meaning),
    /// A keyword every property has, which stands alone or not at all.
    Wide,
    /// Something a shorthand holds besides its colour.
    Other,
    Invalid,
    /// Replaced when the style is computed. Until then an engine accepts what is beside it.
    Substituted,
}

impl Syntax {
    /// The colour in `value`, as written, and what it means.
    fn read<'v>(&self, place: usize, value: &'v str) -> Option<(&'v str, Meaning)> {
        let mut input = ParserInput::new(value);
        let mut parser = Parser::new(&mut input);
        let mut parts = 0;
        let mut colours = 0;
        let mut found = None;
        let (mut wide, mut invalid, mut substituted) = (false, false, false);
        loop {
            let from = parser.position();
            let Ok(token) = parser.next().cloned() else {
                break;
            };
            if matches!(token, Token::Function(_)) {
                super::sheet::skip_nested(&mut parser);
            }
            let text = parser.slice_from(from).trim();
            parts += 1;
            match self.part(&token, text)? {
                Part::Is(meaning) => {
                    colours += 1;
                    found = Some((text, meaning));
                }
                Part::Wide => wide = true,
                Part::Other => {}
                Part::Invalid => invalid = true,
                Part::Substituted => substituted = true,
            }
        }
        if substituted {
            return Some((value, Meaning::Elsewhere));
        }
        if invalid || colours > self.colours || (wide && parts > 1) {
            return None;
        }
        if wide {
            return Some((value, everywhere(place, value)));
        }
        if colours > 1 {
            // A colour for each side, and nothing reads them apart.
            return Some((value, Meaning::Unknown));
        }
        // A background that names no colour is transparent, and takes away what an earlier rule gave.
        let clear = (self.images && parts > 0).then_some(("transparent", Meaning::Colour(CLEAR)));
        found.or(clear)
    }

    /// `None` is a token that no value may hold, whatever is beside it.
    fn part(&self, token: &Token<'_>, text: &str) -> Option<Part> {
        let shorthand = !self.words.is_empty();
        let where_allowed = |allowed| if allowed { Part::Other } else { Part::Invalid };
        Some(match token {
            Token::Hash(hex) | Token::IDHash(hex) => {
                colour::parse_hex(hex).map_or(Part::Invalid, colour_part)
            }
            Token::Ident(name) => self.word(&name.to_ascii_lowercase()),
            Token::Function(name) => self.function(&name.to_ascii_lowercase(), text),
            // A background's are lengths, and of those only zero needs no unit.
            Token::Number { value, .. } if self.images && *value != 0.0 => Part::Invalid,
            Token::Number { .. } | Token::Percentage { .. } => where_allowed(shorthand),
            // `1px\9` is no length either.
            Token::Dimension { unit, .. } => {
                where_allowed(shorthand && unit.bytes().all(|b| b.is_ascii_alphabetic()))
            }
            Token::UnquotedUrl(_) | Token::Comma | Token::Delim('/') => where_allowed(self.images),
            Token::BadString(_)
            | Token::BadUrl(_)
            | Token::CloseParenthesis
            | Token::CloseSquareBracket
            | Token::CloseCurlyBracket
            | Token::Semicolon
            | Token::Delim('!') => return None,
            _ => Part::Invalid,
        })
    }

    /// A word, in lower case.
    fn word(&self, name: &str) -> Part {
        if let Some(colour) = colour::named(name) {
            return colour_part(colour);
        }
        match name {
            "inherit" | "initial" | "unset" => Part::Wide,
            _ if name.starts_with("revert") => Part::Wide,
            "currentcolor" => Part::Is(Meaning::Current),
            // Desktop mail sets its text in these two. Both are the page's in a light window,
            // which is what the message was written for.
            "windowtext" | "canvastext" => colour_part(BLACK),
            "window" | "canvas" => colour_part(WHITE),
            _ if self.words.contains(&name) => Part::Other,
            _ if self.images && CLIPS.contains(&name) => Part::Substituted,
            _ if name.starts_with('-') || SYSTEM.contains(&name) => Part::Is(Meaning::Unknown),
            _ => Part::Invalid,
        }
    }

    /// A function, its name in lower case, with its arguments in `text`.
    fn function(&self, name: &str, text: &str) -> Part {
        const SUBSTITUTED: [&str; 4] = ["var", "env", "attr", "if"];
        if name.starts_with("--") || SUBSTITUTED.contains(&name) {
            return Part::Substituted;
        }
        if name == "url" {
            return if self.images {
                Part::Other
            } else {
                Part::Invalid
            };
        }
        if let Some(colour) = colour::parse(text) {
            return colour_part(colour);
        }
        let arguments = text.to_ascii_lowercase();
        if SUBSTITUTED
            .iter()
            .any(|name| arguments.contains(&format!("{name}(")))
        {
            return Part::Substituted;
        }
        let image = name.ends_with("gradient") || name.ends_with("image-set");
        let length = ["calc", "min", "max", "clamp"].contains(&name);
        if (image && self.images) || (length && !self.words.is_empty()) {
            Part::Other
        } else if is_no_colour(name, text) {
            Part::Invalid
        } else {
            // A colour function Sift does not compute, or one it has never heard of.
            Part::Is(Meaning::Unknown)
        }
    }
}

/// Whether an `rgb()` or `hsl()` that [`colour::parse`] could not read is one no engine can.
///
/// Certain only where each argument is a plain number, percentage or dimension, or the hex colour
/// that `rgba(#000, .5)` has. Then every form an engine takes is one [`colour::parse`] reads, bar
/// a number too large for it. A word or a function may be `none`, `from` or `calc()`, or something
/// newer.
fn is_no_colour(name: &str, text: &str) -> bool {
    // One left open has the rest of the stylesheet in it, and an engine closes it.
    if !["rgb", "rgba", "hsl", "hsla"].contains(&name) || !text.ends_with(')') {
        return false;
    }
    let mut input = ParserInput::new(text);
    let mut parser = Parser::new(&mut input);
    parser
        .parse_entirely(|p| -> Result<(), ParseError<'_, ()>> {
            p.expect_function()?;
            p.parse_nested_block(|p| {
                while let Ok(token) = p.next() {
                    let plain = match token {
                        Token::Number { value, .. } | Token::Dimension { value, .. } => {
                            value.is_finite()
                        }
                        Token::Percentage { unit_value, .. } => unit_value.is_finite(),
                        Token::Comma | Token::Delim('/') | Token::Hash(_) | Token::IDHash(_) => {
                            true
                        }
                        _ => false,
                    };
                    if !plain {
                        return Err(p.new_custom_error(()));
                    }
                }
                Ok(())
            })
        })
        .is_ok()
}

const fn grey(level: f64) -> Rgb {
    Rgb {
        r: level,
        g: level,
        b: level,
        a: 1.0,
    }
}

const BLACK: Rgb = grey(0.0);
const WHITE: Rgb = grey(1.0);
pub(super) const CLEAR: Rgb = Rgb { a: 0.0, ..BLACK };

const fn colour_part(colour: Rgb) -> Part {
    Part::Is(Meaning::Colour(colour))
}

/// What a keyword that every property has means for the property at `place`.
fn everywhere(place: usize, keyword: &str) -> Meaning {
    match (place, keyword.to_ascii_lowercase().as_str()) {
        (INK | GROUND, "inherit") | (INK, "unset") => Meaning::Inherit,
        (INK, "initial") => Meaning::Colour(BLACK),
        (GROUND, "initial" | "unset") => Meaning::Colour(CLEAR),
        // `revert` is the view's own style, and the rest are of borders, which hold no text.
        _ => Meaning::Unknown,
    }
}
