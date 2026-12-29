//! What a declaration does to how an element is painted besides giving it a colour (D-157).
//!
//! The sanitizer lets none of these through, so only a message as its sender wrote it has them. They
//! are read so that such a message is never taken for one that shows its colours and no more.

use super::value::{CLEAR, Meaning, Value};
use super::{MOVED, PAINT, PICTURE, SCHEME};
use cssparser::{Parser, ParserInput, Token};

/// The place past [`super::PROPERTIES`] that `property: value` sets, and what it sets it to. `None`
/// where it does nothing of the kind.
///
/// A `background` is asked of only where an engine takes its value.
pub(super) fn read(property: &str, value: &str) -> Option<(usize, Value)> {
    let lower = value.to_ascii_lowercase();
    let is_none_of = |words: &[&str]| !words.contains(&lower.as_str());
    let (place, is_there) = match property {
        "background" => (PICTURE, has_image(value)),
        "background-image" => (PICTURE, is_none_of(&["none", "initial", "unset"])),
        "-webkit-text-fill-color" => (
            PAINT,
            is_none_of(&["currentcolor", "inherit", "initial", "unset"]),
        ),
        "background-clip" | "-webkit-background-clip" => (PAINT, lower.contains("text")),
        "filter" | "-webkit-filter" | "backdrop-filter" | "-webkit-backdrop-filter" => {
            (PAINT, is_none_of(&["none"]))
        }
        "mix-blend-mode" | "background-blend-mode" => (PAINT, is_none_of(&["normal"])),
        "box-shadow" | "-webkit-box-shadow" => (PAINT, lower.contains("inset")),
        "all" => (PAINT, true),
        "color-scheme" => (SCHEME, lower.contains("dark")),
        "position" => (
            MOVED,
            is_none_of(&["static", "relative", "initial", "unset"]),
        ),
        // Of these, only what is `relative` heeds the first four, and what is anything else has
        // moved already.
        "top" | "right" | "bottom" | "left" | "inset" => {
            (MOVED, is_none_of(&["auto", "0", "0px", "initial", "unset"]))
        }
        "transform" | "-webkit-transform" | "translate" | "offset-path" => {
            (MOVED, is_none_of(&["none", "initial", "unset"]))
        }
        _ => return None,
    };
    if is_there {
        return Some((place, Value::elsewhere()));
    }
    // This takes away the image that an earlier rule asked for. The others share a place, and that
    // one of them is not there would take away another that is.
    let none = Value {
        text: Box::default(),
        meaning: Meaning::Colour(CLEAR),
    };
    (place == PICTURE).then_some((place, none))
}

/// Whether a `background` has an image in any of its layers.
fn has_image(value: &str) -> bool {
    let mut input = ParserInput::new(value);
    let mut parser = Parser::new(&mut input);
    while let Ok(token) = parser.next() {
        let is_image = match token {
            Token::UnquotedUrl(_) => true,
            Token::Function(name) => {
                let name = name.to_ascii_lowercase();
                ["url", "image", "cross-fade", "element"].contains(&name.as_str())
                    || name.ends_with("gradient")
                    || name.ends_with("image-set")
            }
            _ => false,
        };
        if is_image {
            return true;
        }
    }
    false
}
