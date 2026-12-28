//! Whether a sender's `html` may show on the light page (D-155).
//!
//! The sanitizer drops much of what a sender gives `body`: its attributes, its `style`, and any
//! `background` shorthand. What they gave `html` in a stylesheet is kept. So the black of an `html`
//! can be all that is left of a message whose `body` was white, and its text is then black on
//! black. Sift's white therefore stays on `body`, over `html`, unless every text reads as well
//! without it.
//!
//! **This is for as long as the sanitizer drops them.** Once it carries `body`'s colours through
//! (#473) the page can be stated on `html` alone, and this file, [`Canvas::Html`] and the field
//! `has_text` of a read-back element can go.

use super::{BLACK, Canvas, WHITE, over};
use crate::CascadeElement;
use sift_css::cascade::{Stylesheet, Viewport, resolve};
use sift_css::colour::{contrast_ratio, contrast_threshold};
use sift_css::work::Budget;
use sift_sanitize::document::Document;

/// Whether no text is harder to read on [`Canvas::Html`] than on [`Canvas::Light`], or is legible
/// all the same.
///
/// Where Sift cannot tell, the answer is no, and the page is the light one. Asked of no message
/// whose stylesheet does not name `html`, so that ordinary mail pays nothing for it. What it takes
/// is held to L-9 and L-58 by itself, because its declarations are read again to darken them.
pub(crate) fn html_shows(document: &Document) -> bool {
    let budget = &mut Budget::default();
    let css = &document.stylesheet;
    // An at-rule may apply in the view where Sift takes it not to, or the other way round.
    if !css.to_ascii_lowercase().contains("html") || css.contains('@') {
        return false;
    }
    let Some(shown) = contrasts(document, &Canvas::Html, budget) else {
        return false;
    };
    let Some(covered) = contrasts(document, &Canvas::Light, budget) else {
        return false;
    };
    let legible = contrast_threshold(false);
    std::iter::zip(shown, covered).all(|(shown, covered)| shown >= legible || shown >= covered)
}

/// The contrast of each text of the document on `canvas`, as the view would show it.
///
/// `None` where a colour is one Sift cannot name or be sure of, where the message is past L-9 or
/// L-58, or where `canvas` is to show an `html` that is white anyway.
fn contrasts(document: &Document, canvas: &Canvas, budget: &mut Budget) -> Option<Vec<f64>> {
    let css = [&canvas.rules(), &*document.stylesheet].concat();
    let sheet = Stylesheet::parse(&css, Viewport::default(), budget).ok()?;
    // A colour of a part of an element is not one of an element's.
    if sheet.colours_an_unnamed_part() || sheet.coloured_parts().len() > 0 {
        return None;
    }
    let elements: Vec<_> = document.elements.iter().map(CascadeElement).collect();
    let inline: Vec<_> = document
        .elements
        .iter()
        .map(|element| element.inline_style.as_deref())
        .collect();
    if *canvas == Canvas::Html {
        // The first element is `html`, and what it has depends on no other.
        let html = resolve(&sheet, inline.get(..1)?, elements.get(..1)?, budget).ok()?;
        if html[0].colour("background-color") == Some(WHITE) {
            return None;
        }
    }

    let styles = resolve(&sheet, &inline, &elements, budget).ok()?;
    let mut grounds = Vec::with_capacity(styles.len());
    let mut contrasts = Vec::new();
    for (element, style) in std::iter::zip(&document.elements, &styles) {
        let unsure = style.ink_is_contested()
            || style.ground_is_contested()
            || style.is_unknown("color")
            || style.is_unknown("background-color");
        if unsure {
            return None;
        }
        let beneath = element.parent.map_or(WHITE, |parent| grounds[parent]);
        let ground = style
            .colour("background-color")
            .map_or(beneath, |own| over(own, beneath));
        grounds.push(ground);
        // A list item's marker is text, and so is what stands in for an image.
        if element.has_text || matches!(element.tag.as_str(), "li" | "img") {
            let ink = style.colour("color").unwrap_or(BLACK);
            contrasts.push(contrast_ratio(over(ink, ground), ground));
        }
    }
    Some(contrasts)
}
