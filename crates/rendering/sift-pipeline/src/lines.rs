//! The lines a message draws, its borders for the most part, as grounds that text may be over.
//!
//! A border can be as thick as its sender likes, and a margin can put text over one. The cascade
//! does not say which elements have one. So every one that is written anywhere counts (D-157).

use sift_css::colour::{Rgb, parse};
use sift_sanitize::document::Document;
use std::collections::HashSet;

/// What the lines of a message are drawn in.
#[derive(Debug, Default)]
pub(crate) struct Lines {
    /// Every opaque colour that one is given.
    pub colours: Vec<Rgb>,
    /// Whether one may be in the colour of its element's text.
    pub in_the_ink: bool,
}

/// The styles that draw a line in the one colour it has. The rest shade it.
const FLAT: [&str; 4] = ["solid", "dashed", "dotted", "double"];
const SHADED: [&str; 4] = ["groove", "ridge", "inset", "outset"];
const UNDRAWN: [&str; 2] = ["none", "hidden"];
/// Each may leave a line in the text's colour.
const NOT_A_COLOUR: [&str; 6] = [
    "currentcolor",
    "inherit",
    "initial",
    "unset",
    "revert",
    "revert-layer",
];

impl Lines {
    /// Read every declaration of `document`. `None` where one makes a colour that Sift cannot say,
    /// makes everything in an element translucent, or may have the engine write a list's marker or
    /// drop an element's box.
    ///
    /// Once for each that is different, so it takes time in proportion to the message.
    pub(crate) fn of(document: &Document) -> Option<Self> {
        let mut lines = Self::default();
        let mut seen: HashSet<&str> = HashSet::new();
        let inline = document.elements.iter();
        let styles = inline.filter_map(|element| element.inline_style.as_deref());
        for style in std::iter::once(&*document.stylesheet).chain(styles) {
            for declaration in style.split(['{', '}', ';']) {
                if seen.insert(declaration) {
                    lines.read(declaration)?;
                }
            }
        }
        // The engine draws these itself.
        for element in &document.elements {
            match &*element.tag {
                "table" => match element.attribute("border").map(str::trim) {
                    None | Some("0") => {}
                    Some("" | "1") => lines.in_the_ink = true,
                    Some(_) => return None,
                },
                // In a grey of its own, which no property here says.
                "hr" if lines.in_the_ink => return None,
                _ => {}
            }
        }
        Some(lines)
    }

    fn read(&mut self, declaration: &str) -> Option<()> {
        let Some((property, value)) = declaration.split_once(':') else {
            return Some(());
        };
        match property.trim() {
            // Any element can be made a list's item, and the engine then writes a marker in it. A
            // `body` that is only its contents gives the page no colour. A function, an escape or a
            // comment may hold either word.
            "display" => {
                let value = value.to_ascii_lowercase();
                let is_doubtful = ["list-item", "contents", "inherit", "(", "\\", "/"]
                    .iter()
                    .any(|part| value.contains(part));
                (!is_doubtful).then_some(())
            }
            "opacity" => {
                let value = value.trim().trim_end_matches("!important").trim_end();
                // Nothing of one that is wholly clear is there to be read.
                matches!(value.parse::<f64>(), Ok(all) if all <= 0.0 || all >= 1.0).then_some(())
            }
            // A thickness is the one part of it that a digit begins, but for a colour's.
            "text-decoration" if value.contains(|c: char| c.is_ascii_digit()) => {
                self.in_the_ink = true;
                self.colours_of(value)
            }
            // It has no style or colour, and an `hr` has both without.
            "border-width" => {
                self.in_the_ink = true;
                Some(())
            }
            "border" | "border-top" | "border-right" | "border-bottom" | "border-left"
            | "border-color" | "border-style" => self.colours_of(value),
            _ => Some(()),
        }
    }

    /// Take in the parts of a value.
    fn colours_of(&mut self, value: &str) -> Option<()> {
        let (mut is_drawn, mut is_coloured) = (false, false);
        for part in parts(value) {
            let part = part.to_ascii_lowercase();
            let part = &*part;
            if FLAT.contains(&part) {
                is_drawn = true;
            } else if NOT_A_COLOUR.contains(&part) {
                self.in_the_ink = true;
            } else if SHADED.contains(&part) {
                return None;
            } else if let Some(colour) = parse(part) {
                is_coloured = true;
                match colour.a {
                    a if a >= 1.0 => self.colours.push(colour),
                    a if a <= 0.0 => {}
                    _ => return None,
                }
            } else if !is_plain(part) {
                return None;
            }
        }
        self.in_the_ink |= is_drawn && !is_coloured;
        Some(())
    }
}

/// Whether this is a part that says nothing of a colour.
fn is_plain(part: &str) -> bool {
    let is_length = part.starts_with(|c: char| c.is_ascii_digit() || matches!(c, '.' | '+' | '-'))
        && !part.contains(['\\', '(', '/']);
    is_length
        || UNDRAWN.contains(&part)
        || matches!(
            part,
            "thin"
                | "medium"
                | "thick"
                | "underline"
                | "overline"
                | "line-through"
                | "!important"
                | "!"
                | "important"
        )
}

/// The parts of a value, between spaces that are in no bracket.
fn parts(value: &str) -> impl Iterator<Item = &str> {
    let mut depth = 0_usize;
    value
        .split(move |c: char| {
            match c {
                '(' => depth += 1,
                ')' => depth = depth.saturating_sub(1),
                _ => {}
            }
            depth == 0 && c.is_ascii_whitespace()
        })
        .filter(|part| !part.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;
    use sift_sanitize::document::read;

    fn of(html: &str) -> Option<(usize, bool)> {
        let lines = Lines::of(&read(html))?;
        Some((lines.colours.len(), lines.in_the_ink))
    }

    #[test]
    fn a_line_is_in_the_colour_it_is_given_or_in_its_texts() {
        for (style, lines) in [
            ("border:0", Some((0, false))),
            ("border:none", Some((0, false))),
            ("border:1px solid #333", Some((1, false))),
            ("border:1px solid rgb(1, 2, 3) !important", Some((1, false))),
            ("border-color:red blue", Some((2, false))),
            ("border:1px solid transparent", Some((0, false))),
            ("border:1px solid", Some((0, true))),
            ("border-style:solid", Some((0, true))),
            ("border-width:2px", Some((0, true))),
            ("border-color:currentColor", Some((0, true))),
            ("border:1px SOLID Inherit", Some((0, true))),
            ("border:1px solid rgba(0,0,0,.5)", None),
            ("border:1px solid var(--x)", None),
            ("border:1px solid #333\\9", None),
            ("border:9px inset red", None),
            (
                "border-collapse:collapse;border-radius:3px",
                Some((0, false)),
            ),
            ("text-decoration:none", Some((0, false))),
            ("text-decoration:underline 20px red", Some((1, true))),
            ("display:inline-block", Some((0, false))),
            ("display:block flow list-item", None),
            ("display:var(--x)", None),
            ("opacity:1", Some((0, false))),
            ("opacity:0", Some((0, false))),
            ("opacity:.5", None),
            ("opacity:50%", None),
            ("opacity:var(--x)", None),
        ] {
            assert_eq!(of(&format!("<p style='{style}'>x")), lines, "{style}");
            let sheet = format!("<style>p{{color:red}}@media all{{p{{{style}}}}}</style>x");
            assert_eq!(of(&sheet), lines, "{style}");
        }
    }

    #[test]
    fn the_engines_own_lines_count() {
        let table = |border: &str| of(&format!("<table {border}><td>x</table>"));
        assert_eq!(table(""), Some((0, false)));
        assert_eq!(table("border=0"), Some((0, false)));
        assert_eq!(table("border"), Some((0, true)));
        assert_eq!(table("border=1"), Some((0, true)));
        assert_eq!(table("border=60"), None);
        assert_eq!(of("<hr>"), Some((0, false)));
        assert_eq!(of("<hr style='border:1px solid red'>"), Some((1, false)));
        assert_eq!(of("<hr style='border-width:40px'>"), None);
    }
}
