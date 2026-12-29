//! Whether a message is shown with every ground its sender gave it (D-157).
//!
//! The sanitizer can keep the page's own colours, a `background`'s and a table row's. Each is a
//! ground that text was chosen for, and the choice of the text's colour may not survive: a class
//! goes, an element is unwrapped, a sibling is no longer the first. Which of the sender's rules
//! that is cannot be listed, so it is not: the same cascade is resolved over the message as it was
//! sent and over what the sanitizer makes of it. Where every character has the same colour on the
//! same ground in both, the grounds are kept. Everywhere else, and wherever Sift cannot say, the
//! message has none of them.

use sift_css::cascade::{
    Computed, CssError, Painted, Stylesheet, Viewport, legacy_colour, painted, resolve,
};
use sift_css::colour::{ACCEPTABLE_CONTRAST, Rgb, contrast_ratio};
use sift_css::selector;
use sift_css::work::Budget;
use sift_sanitize::document::{Document, Element, read, read_as_sent};
use sift_sanitize::sanitize::{SanitizeError, sanitize_without_page};
use sift_sanitize::{Sanitized, transform_input_declares_dark_mode_in};

/// A message as stage 3 left it, and read back.
#[derive(Debug)]
pub(crate) struct Message {
    pub sanitized: Sanitized,
    pub document: Document,
    pub page: Page,
}

/// Which of its sender's grounds a message has.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Page {
    /// All of them. `has_ground` is whether the page has one that is opaque and always there.
    Whole { has_ground: bool },
    /// Only those that never needed the rest of its colours.
    Partial,
}

impl Message {
    /// The message that `source` is shown as, where `sanitized` is what the sanitizer makes of it.
    ///
    /// # Errors
    /// `source` is past a bound without the grounds that were in question.
    pub(crate) fn choose(source: &str, sanitized: Sanitized) -> Result<Self, SanitizeError> {
        let document = read(&sanitized.html);
        let is_about_ground = || document.stylesheet.contains("background-color");
        // Where there is no ground to ask about, there is nothing to compare.
        let page = (sanitized.has_new_colours || is_about_ground())
            // One that is past L-9 or L-58 is not known to be the same.
            .then(|| whole(source, &document).ok().flatten())
            .flatten();
        match page {
            Some(page) => Ok(Self {
                sanitized,
                document,
                page,
            }),
            None if sanitized.has_new_colours => Self::without_page(source),
            None => Ok(Self {
                sanitized,
                document,
                page: Page::Partial,
            }),
        }
    }

    /// `source` with none of the grounds that need the rest of its colours.
    ///
    /// # Errors
    /// `source` is past a bound.
    pub(crate) fn without_page(source: &str) -> Result<Self, SanitizeError> {
        let sanitized = sanitize_without_page(source)?;
        let document = read(&sanitized.html);
        Ok(Self {
            sanitized,
            document,
            page: Page::Partial,
        })
    }
}

/// [`Page::Whole`] where `kept`, which is made from `source`, may be shown with every ground in it.
///
/// What this costs is counted apart from what darkening the message does, against the same bounds,
/// so that a message is not refused a dark page for having been compared.
fn whole(source: &str, kept: &Document) -> Result<Option<Page>, CssError> {
    let Some(sent) = read_as_sent(source).filter(|sent| !sent.is_styled_elsewhere) else {
        return Ok(None);
    };
    let budget = &mut Budget::default();
    let as_sent: Vec<AsSent<'_>> = sent.document.elements.iter().map(AsSent).collect();
    let sheets = sent.sheets.iter().map(|(media, css)| (&**media, &**css));
    let dark = sent.asks_for_dark;
    let Some((_, before)) = resolved(&sent.document, &as_sent, sheets, dark, budget)? else {
        return Ok(None);
    };
    let as_kept: Vec<CascadeElement<'_>> = kept.elements.iter().map(CascadeElement).collect();
    let sheets = [("", &*kept.stylesheet)];
    let Some((computed, after)) = resolved(kept, &as_kept, sheets, false, budget)? else {
        return Ok(None);
    };

    let has_ground = kept.elements.iter().zip(&computed).any(|(element, style)| {
        let ground = style.colour("background-color");
        matches!(&*element.tag, "html" | "body")
            && ground.is_some_and(|ground| ground.a >= 1.0)
            && !style.ground_is_contested()
    });
    // The sender's rules for a dark system go with the system's page, which is no ground of theirs.
    let is_on_the_systems = !has_ground && transform_input_declares_dark_mode_in(&kept.stylesheet);
    let is_whole = !is_on_the_systems
        && is_shown_alike((&sent.document, &before), (kept, &after))
        && !is_lost_on_white(kept, &computed, &after);
    Ok(is_whole.then_some(Page::Whole { has_ground }))
}

/// What each element of `document` computes to and is shown in. `None` where Sift cannot say of
/// any of them.
type Resolved = Option<(Vec<Computed>, Vec<Painted>)>;

fn resolved<'s, E: selector::Element>(
    document: &Document,
    elements: &[E],
    sheets: impl IntoIterator<Item = (&'s str, &'s str)>,
    asks_for_dark: bool,
    budget: &mut Budget,
) -> Result<Resolved, CssError> {
    let sheet = Stylesheet::parse_to_compare(sheets, Viewport::default(), budget)?;
    let inline = inline_styles(document);
    let computed = resolve(&sheet, &inline, elements, budget)?;
    let painted = painted(&sheet, elements, &computed, asks_for_dark);
    Ok(painted.map(|painted| (computed, painted)))
}

/// Whether two documents say the same, with every character in the same colour on the same ground.
///
/// What is written is how the elements of the one are found in the other. The sanitizer takes out
/// elements and puts in one, and leaves the characters as they were.
fn is_shown_alike(sent: (&Document, &[Painted]), kept: (&Document, &[Painted])) -> bool {
    let (mut before, mut after) = (glyphs(sent.0), glyphs(kept.0));
    // Of the characters of one word, all are in the same two elements.
    let mut last = None;
    loop {
        match (before.next(), after.next()) {
            (None, None) => return true,
            (Some((a, glyph)), Some((b, other))) if glyph == other => {
                if last != Some((a, b)) && !sent.1[a].is_same(&kept.1[b]) {
                    return false;
                }
                last = Some((a, b));
            }
            _ => return false,
        }
    }
}

/// Each character of `document` that can be seen, and the element it is in. `None` for what is
/// shown and is no character.
fn glyphs(document: &Document) -> impl Iterator<Item = (usize, Option<char>)> {
    document.runs.iter().flat_map(|(at, range)| {
        let text = &document.visible_text[range.clone()];
        let marker = text.is_empty().then_some(None);
        let seen = text.chars().filter(|c| !c.is_whitespace()).map(Some);
        marker.into_iter().chain(seen).map(|glyph| (*at, glyph))
    })
}

/// Whether text is in one of the page's own two colours with nothing behind it but the view's
/// white, and is hard to read there.
///
/// It was as hard to read as sent. But the page's colours were never kept without its ground, and a
/// message that could be read stays one that can.
fn is_lost_on_white(document: &Document, computed: &[Computed], painted: &[Painted]) -> bool {
    let Some(at) = document.elements.iter().position(|e| e.tag == "body") else {
        return false;
    };
    // `html`'s is `body`'s too, where that has none.
    let ink = computed[at]
        .get("color")
        .map(|_| computed[at].colour("color"));
    let link = document.elements[at].attribute("link").map(legacy_colour);
    let of_the_page: Vec<Option<Rgb>> = ink.into_iter().chain(link).collect();
    if of_the_page.is_empty() {
        return false;
    }
    let is_faint = |ink: Rgb| contrast_ratio(ink.over(WHITE), WHITE) < ACCEPTABLE_CONTRAST;
    document.runs.iter().any(|(at, _)| {
        let ink = computed[*at].colour("color");
        painted[*at].is_bare && of_the_page.contains(&ink) && ink.is_none_or(is_faint)
    })
}

const WHITE: Rgb = Rgb {
    r: 1.0,
    g: 1.0,
    b: 1.0,
    a: 1.0,
};

/// The `style` attribute of each element, for the cascade.
pub(crate) fn inline_styles(document: &Document) -> Vec<Option<&str>> {
    let elements = document.elements.iter();
    elements.map(|e| e.inline_style.as_deref()).collect()
}

/// The cascade's element view over a document as its sender wrote it.
struct AsSent<'a>(&'a Element);

impl selector::Element for AsSent<'_> {
    fn tag(&self) -> &str {
        &self.0.tag
    }
    fn id(&self) -> Option<&str> {
        self.0.id.as_deref()
    }
    fn classes(&self) -> &[String] {
        &self.0.classes
    }
    fn attribute(&self, name: &str) -> Option<&str> {
        self.0.attribute(name)
    }
    fn parent(&self) -> Option<usize> {
        self.0.parent
    }
}

/// The cascade's element view over a read-back document.
pub(crate) struct CascadeElement<'a>(pub &'a Element);

impl selector::Element for CascadeElement<'_> {
    fn tag(&self) -> &str {
        &self.0.tag
    }
    /// None. The one there is the sanitizer's handle, and no rule that names one is left. Every
    /// element has its own, so to file them would only blur what the elements above are known by.
    fn id(&self) -> Option<&str> {
        None
    }
    fn classes(&self) -> &[String] {
        &self.0.classes
    }
    fn attribute(&self, name: &str) -> Option<&str> {
        self.0.attribute(name)
    }
    fn parent(&self) -> Option<usize> {
        self.0.parent
    }
}
