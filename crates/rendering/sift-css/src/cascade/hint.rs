//! The colours an element has before any rule is read: those of its attributes, and below them
//! the engine's own (#467, D-154).
//!
//! HTML gives a colour attribute the weight of an author's rule with no specificity, ahead of
//! every rule there is. So one of these is an element's colour only where no rule and no `style`
//! attribute sets the property, which is the whole of its place in the cascade.

use super::value::{Meaning, Value};
use super::{GROUND, INK, PICTURE, PROPERTIES};
use crate::colour::{self, Rgb};
use crate::selector::Element;
use crate::work::{Budget, Work};
use std::rc::Rc;

/// The attributes that give an element a colour: its tag, the attribute, and the property.
///
/// Every one that the sanitizer lets through has to be here, or the body view shows a colour the
/// dark transform never saw. A test beside the pipeline holds the two lists to each other.
pub const COLOUR_ATTRIBUTES: [(&str, &str, &str); 10] = [
    ("body", "bgcolor", PROPERTIES[GROUND]),
    ("body", "text", PROPERTIES[INK]),
    ("table", "bgcolor", PROPERTIES[GROUND]),
    ("thead", "bgcolor", PROPERTIES[GROUND]),
    ("tbody", "bgcolor", PROPERTIES[GROUND]),
    ("tfoot", "bgcolor", PROPERTIES[GROUND]),
    ("tr", "bgcolor", PROPERTIES[GROUND]),
    ("td", "bgcolor", PROPERTIES[GROUND]),
    ("th", "bgcolor", PROPERTIES[GROUND]),
    ("font", "color", PROPERTIES[INK]),
];

/// The same for those that the sanitizer does not let through, so that only a message as its
/// sender wrote it has them.
const UNKEPT_ATTRIBUTES: [(&str, &str, &str); 3] = [
    ("col", "bgcolor", PROPERTIES[GROUND]),
    ("colgroup", "bgcolor", PROPERTIES[GROUND]),
    ("marquee", "bgcolor", PROPERTIES[GROUND]),
];

/// The elements that show the image of a `background` attribute.
const PICTURED: [&str; 8] = ["body", "table", "thead", "tbody", "tfoot", "tr", "td", "th"];

/// The attribute, and what it is on, that gives a colour to every link of the message which has
/// none of its own, in place of the engine's (D-157).
pub const LINK_ATTRIBUTE: (&str, &str) = ("body", "link");

/// The colours the body view's engine gives an element on a light page by itself, where nothing
/// else does: a link's text, and both of a `mark`'s.
pub(super) struct Defaults {
    link: Rc<Value>,
    mark_ink: Rc<Value>,
    mark_ground: Rc<Value>,
}

impl Defaults {
    pub(super) fn new() -> Self {
        let named = |r, g, b| {
            let a = 1.0;
            Rc::new(Value::of(Meaning::Colour(Rgb { r, g, b, a })))
        };
        Self {
            link: Rc::new(Value::of(Meaning::Link)),
            mark_ink: named(0.0, 0.0, 0.0),
            mark_ground: named(1.0, 1.0, 0.0),
        }
    }

    /// The text and the ground an element has where no rule gives it one. Asked of each element in
    /// document order, because the page's own says what a link after it is.
    pub(super) fn of<E: Element>(
        &mut self,
        element: &E,
        budget: &mut Budget,
    ) -> [(usize, Option<Rc<Value>>); 3] {
        let is = |tag: &str| element.tag().eq_ignore_ascii_case(tag);
        let (page, link) = LINK_ATTRIBUTE;
        if is(page)
            && let Some(written) = element.attribute(link)
        {
            budget.took(Work::Name, written.len());
            if let Some(colour) = legacy_colour(written) {
                self.link = Rc::new(Value::of(Meaning::Colour(colour)));
            }
        }
        let mut attribute = |place: usize| {
            let (_, name, _) = COLOUR_ATTRIBUTES
                .iter()
                .chain(&UNKEPT_ATTRIBUTES)
                .find(|(tag, _, property)| is(tag) && *property == PROPERTIES[place])?;
            let written = element.attribute(name)?;
            budget.took(Work::Name, written.len());
            let colour = Meaning::Colour(legacy_colour(written)?);
            Some(Rc::new(Value::of(colour)))
        };
        let ink = attribute(INK).or_else(|| {
            if is("a") && element.attribute("href").is_some() {
                Some(Rc::clone(&self.link))
            } else {
                is("mark").then(|| Rc::clone(&self.mark_ink))
            }
        });
        let ground = attribute(GROUND).or_else(|| is("mark").then(|| Rc::clone(&self.mark_ground)));
        let has_image = element
            .attribute("background")
            .is_some_and(|a| !a.is_empty())
            && PICTURED.iter().any(|tag| is(tag));
        let picture = has_image.then(|| Rc::new(Value::elsewhere()));
        [(INK, ink), (GROUND, ground), (PICTURE, picture)]
    }
}

impl Value {
    /// A colour that no declaration wrote.
    fn of(meaning: Meaning) -> Self {
        let mut value = Self {
            text: Box::default(),
            meaning,
        };
        value.text = value.colour().map(Rgb::to_css).unwrap_or_default().into();
        value
    }
}

/// HTML's rules for a colour in an attribute, by which almost every text is some colour.
///
/// They are not CSS's: `fff` is `#0f0f0f` and `chucknorris` is `#c00000`. `None` where the
/// attribute gives no colour at all.
#[must_use]
pub fn legacy_colour(written: &str) -> Option<Rgb> {
    // Empty gives none, and nothing but whitespace gives black.
    if written.is_empty() {
        return None;
    }
    let text = written.trim_matches(|c: char| c.is_ascii_whitespace());
    if text.eq_ignore_ascii_case("transparent") {
        return None;
    }
    let short = text.strip_prefix('#').filter(|hex| hex.len() == 3);
    if let Some(colour) = colour::named(text).or_else(|| colour::parse_hex(short?)) {
        return Some(colour);
    }

    // Counted as UTF-16 does, in which one character past U+FFFF is two that are no digit.
    let mut digits: Vec<u8> = text
        .chars()
        .flat_map(|c| std::iter::repeat_n(c, c.len_utf16()))
        .take(128)
        .enumerate()
        .filter(|(at, c)| *at > 0 || *c != '#')
        .map(|(_, c)| c.to_digit(16).map_or(0, |digit| digit as u8))
        .collect();
    while digits.is_empty() || !digits.len().is_multiple_of(3) {
        digits.push(0);
    }

    // A third for each part. Of each, the last eight, less the zeros that all three begin with,
    // and then the first two of what is left.
    let each = digits.len() / 3;
    let mut parts: [&[u8]; 3] = std::array::from_fn(|i| {
        let part = &digits[i * each..(i + 1) * each];
        &part[each.saturating_sub(8)..]
    });
    while parts[0].len() > 2 && parts.iter().all(|part| part[0] == 0) {
        parts = parts.map(|part| &part[1..]);
    }
    let [r, g, b] = parts.map(|part| {
        let byte = part.iter().take(2).fold(0, |byte, digit| byte * 16 + digit);
        f64::from(byte) / 255.0
    });
    Some(Rgb { r, g, b, a: 1.0 })
}
