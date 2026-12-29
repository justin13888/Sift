//! What the filter kept of a run of declarations, and what became of the colours in it (D-157).

use super::Removal;
use super::background::{Shorthand, is_substituted, read};
use crate::css::Lexer;
use cssparser::Token;

/// The place of a text colour, and of a ground, in a pair of them.
pub(super) const INK: usize = 0;
pub(super) const GROUND: usize = 1;

/// Why a declaration that fetches is not kept.
pub(super) const FETCHES: &str = "I2 no implicit egress — CSS fetching position";

/// How much of what is beneath it a background hides.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
pub(super) enum Ground {
    /// All of what is beneath shows.
    #[default]
    None,
    /// Some of it does, or may.
    Translucent,
    Opaque,
}

impl Ground {
    /// What a value of `background-color` paints.
    fn of(value: &str) -> Self {
        let mut tokens = Lexer::new(value)
            .filter(|lexeme| lexeme.is_significant())
            .map(|lexeme| lexeme.token);
        match tokens.next() {
            Some(Token::Hash(hex) | Token::IDHash(hex)) => match hex.len() {
                3 | 6 => Self::Opaque,
                length @ (4 | 8) => {
                    let alpha = hex.get(length - length / 4..).unwrap_or_default();
                    Self::of_alpha(match alpha.to_ascii_lowercase().as_str() {
                        "f" | "ff" => 1.0,
                        "0" | "00" => 0.0,
                        _ => 0.5,
                    })
                }
                _ => Self::None,
            },
            Some(Token::Ident(name)) => match &*name.to_ascii_lowercase() {
                // `inherit` is `html`'s, and nothing else is beneath a page.
                "transparent" | "inherit" | "initial" | "unset" | "revert" => Self::None,
                "window" | "canvas" => Self::Opaque,
                name if cssparser::color::parse_named_color(name).is_ok() => Self::Opaque,
                // Text's own colour, or one of the system's.
                _ => Self::Translucent,
            },
            Some(Token::Function(name)) => {
                let is_plain = ["rgb", "rgba", "hsl", "hsla"]
                    .iter()
                    .any(|plain| name.eq_ignore_ascii_case(plain));
                let (mut commas, mut has_slash, mut last) = (0, false, None);
                for token in tokens {
                    match token {
                        Token::Number { value, .. } => last = Some(value),
                        Token::Percentage { unit_value, .. } => last = Some(unit_value),
                        Token::Comma => commas += 1,
                        Token::Delim('/') => has_slash = true,
                        Token::CloseParenthesis => break,
                        Token::Dimension { .. } => {}
                        _ => return Self::Translucent,
                    }
                }
                match last {
                    _ if !is_plain => Self::Translucent,
                    Some(alpha) if has_slash || commas > 2 => Self::of_alpha(alpha),
                    _ => Self::Opaque,
                }
            }
            _ => Self::None,
        }
    }

    fn of_alpha(alpha: f32) -> Self {
        if alpha >= 1.0 {
            Self::Opaque
        } else if alpha <= 0.0 {
            Self::None
        } else {
            Self::Translucent
        }
    }
}

/// What the filter made of a run of declarations.
#[derive(Debug, Default)]
pub(super) struct Filtered {
    /// The property and the value of each that is kept, in order.
    pub(super) kept: Vec<(String, String)>,
    pub(super) dropped: Vec<Removal>,
    /// Whether a text colour and a background colour are among what was asked for.
    pub(super) sets: [bool; 2],
    /// The most opaque background colour that is kept.
    pub(super) ground: Ground,
    /// An image was asked for, which nothing gets.
    pub(super) has_image: bool,
    /// A colour was asked for that is not kept, or that depends on something that is not.
    pub(super) has_lost_colour: bool,
    /// A `color-scheme` with `dark` in it was asked for, which is not kept.
    pub(super) has_dark_scheme: bool,
}

impl Filtered {
    /// Take in a declaration that is kept as it is.
    pub(super) fn keep(&mut self, property: String, value: &str) {
        let place = match &*property {
            "color" => Some(INK),
            "background-color" => Some(GROUND),
            _ => None,
        };
        if let Some(place) = place {
            self.sets[place] = true;
            self.has_lost_colour |= Lexer::new(value).any(
                |lexeme| matches!(&lexeme.token, Token::Function(name) if is_substituted(name)),
            );
        }
        if place == Some(GROUND) {
            self.ground = self.ground.max(Ground::of(value));
        }
        self.kept.push((property, value.to_owned()));
    }

    /// Take in a declaration that is refused under `rule`.
    pub(super) fn refuse(&mut self, property: String, value: &str, rule: &'static str) {
        match &*property {
            "background-image" => {
                self.sets[GROUND] = true;
                self.has_image |= !value.trim().eq_ignore_ascii_case("none");
            }
            "background" => match read(value) {
                Shorthand::Colour { .. } | Shorthand::Unknown => self.has_lost_colour = true,
                Shorthand::Image => self.has_image = true,
                Shorthand::Invalid => {}
            },
            "color" | "background-color" | "-webkit-text-fill-color" | "all" => {
                self.has_lost_colour = true;
            }
            // The ground is then only as large as the letters.
            "background-clip" | "-webkit-background-clip" => {
                self.has_lost_colour |= value.to_ascii_lowercase().contains("text");
            }
            "color-scheme" => {
                self.has_dark_scheme |= value.to_ascii_lowercase().contains("dark");
            }
            _ => {}
        }
        self.dropped.push(Removal {
            rule,
            what: property,
        });
    }

    /// Take in a `background`, of which only the colour is kept, and under its own name.
    /// `refusal` is what a colour is refused for.
    pub(super) fn translate(
        &mut self,
        property: String,
        value: &str,
        refusal: impl Fn(&str) -> Option<&'static str>,
    ) {
        self.sets[GROUND] = true;
        let Shorthand::Colour {
            colour,
            important,
            has_image,
        } = read(value)
        else {
            return self.refuse(property, value, FETCHES);
        };
        if let Some(rule) = refusal(colour) {
            return self.refuse(property, value, rule);
        }
        if has_image {
            self.has_image = true;
            self.dropped.push(Removal {
                rule: FETCHES,
                what: property,
            });
        }
        let mark = if important { " !important" } else { "" };
        self.keep("background-color".to_owned(), &format!("{colour}{mark}"));
    }

    /// Whether any of it is about a colour that text is read by.
    pub(super) const fn is_about_colour(&self) -> bool {
        self.sets[INK]
            || self.sets[GROUND]
            || self.has_image
            || self.has_lost_colour
            || self.has_dark_scheme
    }

    /// Whether the sender's image would have hidden what now shows.
    pub(super) fn shows_less(&self) -> bool {
        self.has_image && self.ground < Ground::Opaque
    }

    /// The same with none kept but the text and the background colour.
    pub(super) fn colours_alone(mut self) -> Self {
        self.kept
            .retain(|(property, _)| matches!(&**property, "color" | "background-color"));
        self
    }

    /// The declarations that are kept, as they are written.
    pub(super) fn css(&self) -> String {
        join(&self.kept)
    }
}

/// Declarations as they are written.
pub(super) fn join(declarations: &[(String, String)]) -> String {
    let declarations: Vec<String> = declarations
        .iter()
        .map(|(property, value)| format!("{property}:{value}"))
        .collect();
    declarations.join(";")
}

/// Whether CSS that is dropped unread, or a style that is, may have held a colour.
pub(super) fn may_hold_colour(css: &str) -> bool {
    let css = css.to_ascii_lowercase();
    // An escape could be any letter of either.
    css.contains("color") || css.contains("background") || css.contains('\\')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_ground_is_opaque_only_where_nothing_shows_through_it() {
        for (value, ground) in [
            ("#000", Ground::Opaque),
            ("#000000 !important", Ground::Opaque),
            ("#000f", Ground::Opaque),
            ("#000000FF", Ground::Opaque),
            ("#0008", Ground::Translucent),
            ("#00000080", Ground::Translucent),
            ("#0000", Ground::None),
            ("White", Ground::Opaque),
            ("window", Ground::Opaque),
            ("transparent", Ground::None),
            ("inherit", Ground::None),
            ("currentColor", Ground::Translucent),
            ("rgb(0,0,0)", Ground::Opaque),
            ("rgb(0 0 0)", Ground::Opaque),
            ("rgba(0,0,0,1)", Ground::Opaque),
            ("rgba(0,0,0,.5)", Ground::Translucent),
            ("rgba(0,0,0,0)", Ground::None),
            ("hsl(1deg 2% 3% / 100%)", Ground::Opaque),
            ("hsl(1deg 2% 3% / 10%)", Ground::Translucent),
            ("rgb(0 0 0 / var(--a))", Ground::Translucent),
            ("oklch(20% 0 0)", Ground::Translucent),
            ("", Ground::None),
        ] {
            assert_eq!(Ground::of(value), ground, "{value}");
        }
    }
}
