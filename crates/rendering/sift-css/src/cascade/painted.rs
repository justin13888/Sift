//! What each element's text is shown in, in a form that two messages are held to each other by
//! (D-157).
//!
//! It is asked of a message as its sender wrote it and of what the sanitizer makes of it. It names
//! no colour. It says whether text has the same one on the same ground in both, whatever a rule that
//! Sift cannot evaluate comes to, and that it has not wherever Sift cannot say.

use super::sheet::sign;
use super::value::{CLEAR, Meaning, Value};
use super::{Computed, GROUND, INK, MOVED, PAINT, PICTURE, SCHEME, Stylesheet};
use crate::colour::Rgb;
use crate::selector::Element;

/// What the text of one element is shown in.
#[derive(Debug, Clone, Copy)]
pub struct Painted {
    /// The text's colour, and all that is painted behind it. `None` where Sift cannot say.
    ink: Option<u64>,
    ground: Option<u64>,
    /// Something in it takes the place of its colours, and of those of all within it.
    is_overpainted: bool,
    /// Nothing at all is painted behind the text, by it or by anything it is in.
    pub is_bare: bool,
}

impl Painted {
    /// Whether text in this and text in `other` is known to be shown alike.
    #[must_use]
    pub fn is_same(&self, other: &Self) -> bool {
        self.ink.is_some()
            && self.ground.is_some()
            && (self.ink, self.ground) == (other.ink, other.ground)
    }
}

/// What each of `elements` is shown in, where a rule of `sheet` or a style attribute gave it what
/// it `computed` to. `asks_for_dark` is whether the message asks for the engine's own dark colours
/// besides.
///
/// `sheet` is one from [`Stylesheet::parse_to_compare`]. `None` where it may colour anything.
#[must_use]
pub fn painted<E: Element>(
    sheet: &Stylesheet,
    elements: &[E],
    computed: &[Computed],
    asks_for_dark: bool,
) -> Option<Vec<Painted>> {
    // What the tree has behind the text is then not known to be behind it, of any text.
    let is_moved = |style: &Computed| style.values[MOVED].is_some();
    if sheet.is_unread || computed.iter().any(is_moved) {
        return None;
    }
    let is_dark = asks_for_dark
        || sheet.asks_for_dark
        || computed.iter().any(|style| style.values[SCHEME].is_some());
    // What nothing colours is black on white, or the system's own two colours.
    let nothing = Painted {
        ink: (!is_dark).then(|| sign_of(BLACK)),
        ground: (!is_dark).then_some(0),
        is_overpainted: false,
        is_bare: true,
    };
    let mut all: Vec<Painted> = Vec::with_capacity(computed.len());
    for (element, style) in elements.iter().zip(computed) {
        let above = element.parent().and_then(|parent| all.get(parent));
        all.push(paint(style, above.unwrap_or(&nothing), is_dark));
    }
    Some(all)
}

const BLACK: Rgb = Rgb { a: 1.0, ..CLEAR };

fn sign_of(Rgb { r, g, b, a }: Rgb) -> u64 {
    sign([r, g, b, a].map(f64::to_bits))
}

fn paint(style: &Computed, above: &Painted, is_dark: bool) -> Painted {
    let is_overpainted =
        above.is_overpainted || style.values[PAINT].is_some() || style.doubt.is_unread;
    let doubted = |place: usize, own: Option<u64>| match style.contested[place] {
        true => own.map(|own| sign((own, style.doubt.signs[place]))),
        false => own,
    };
    let sign_of_value = |value: &Value| match value.meaning {
        Meaning::Link if is_dark => None,
        _ => value.sign(),
    };

    let ink = match &style.values[INK] {
        Some(own) if !style.inherits_ink() => sign_of_value(own),
        _ => above.ink,
    };

    let own = style.values[GROUND].as_deref();
    let is_opaque = own.is_some_and(Value::is_opaque);
    let is_clear = own.is_none_or(|own| own.colour().is_some_and(|colour| colour.a <= 0.0));
    // An image over an opaque colour is not asked for, and the colour is what shows.
    let has_image = !is_opaque && style.values[PICTURE].as_deref().is_some_and(is_an_image);
    let ground = match own {
        _ if has_image => None,
        Some(own) if is_opaque => own.sign(),
        Some(own) if !is_clear => {
            Option::zip(above.ground, own.sign()).map(|(above, own)| sign((above, own)))
        }
        _ => above.ground,
    };
    // Where another rule may give it another, what is above may be seen through that.
    let ground = match style.contested[GROUND] {
        true => Option::zip(above.ground, doubted(GROUND, ground)).map(sign),
        false => ground,
    };

    Painted {
        ink: doubted(INK, ink).filter(|_| !is_overpainted),
        ground: ground.filter(|_| !is_overpainted),
        is_overpainted,
        is_bare: above.is_bare && is_clear && !has_image && !style.contested[GROUND],
    }
}

/// Whether what `background-image` has is one.
fn is_an_image(value: &Value) -> bool {
    value.meaning == Meaning::Elsewhere
}
