//! Whether a message is shown on the page its sender gave it (D-157).
//!
//! The sanitizer can write a message in two forms: with the colours of its sender's page, and
//! without them, on the view's white. The page is what all the text of a message is over, and the
//! choice of a text's colour may not survive to go with it: a class goes, or an element is
//! unwrapped. So the form with the page is shown only where every text that can be read without it
//! can be read with it.
//!
//! **Only these two are compared, and never the message as it was sent.** What decides is then what
//! Sift itself writes, which its own cascade resolves, and what the sanitizer took out has no say.
//!
//! **Nor does it matter where anything is.** A float, a margin or a height can put text over any
//! box, so each text is asked about on every ground there is. The page is under all of them, so
//! nothing it gains can cover a text either.

use crate::canvas::{Canvas, Painted, WHITE};
use crate::lines::Lines;
use sift_css::cascade::{Computed, CssError, Stylesheet, Viewport, resolve};
use sift_css::colour::Rgb;
use sift_css::selector;
use sift_css::transform::{Repainted, reads_where_it_did, transform_colour};
use sift_css::work::Budget;
use sift_sanitize::document::{Document, Element, read};
use sift_sanitize::sanitize::{SanitizeError, sanitize_without_page};
use sift_sanitize::{Sanitized, transform_input_declares_dark_mode_in};
use std::collections::HashSet;

/// A message as stage 3 left it, and read back.
#[derive(Debug, Clone)]
pub(crate) struct Message {
    pub sanitized: Sanitized,
    pub document: Document,
    pub page: Page,
}

/// The page under a message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Page {
    /// Its sender's.
    Kept,
    /// The view's white, or what a stylesheet gives `body` by the name of the one property.
    Plain,
}

/// The forms a message may be shown in.
#[derive(Debug)]
pub(crate) struct Forms {
    pub plain: Message,
    /// The one to show, where there is one.
    pub kept: Option<Kept>,
}

/// A message on the page its sender gave it, where nothing is lost by that.
#[derive(Debug)]
pub(crate) struct Kept {
    pub message: Message,
    /// What this form has cost, darkened or not. The other is not refused a dark page for it.
    pub budget: Budget,
    /// See [`Lines`].
    pub lines: Lines,
}

impl Forms {
    /// The forms of `source`, where `sanitized` is what the sanitizer makes of it.
    ///
    /// # Errors
    /// `source` is past a bound without its page.
    pub(crate) fn of(source: &str, sanitized: Sanitized) -> Result<Self, SanitizeError> {
        let has_new_colours = sanitized.has_new_colours;
        let written = Message {
            document: read(&sanitized.html),
            sanitized,
            page: Page::Plain,
        };
        let mut budget = Budget::default();
        if has_new_colours {
            let plain = Message::without_page(source)?;
            let lines = same_addresses(&plain, &written)
                .then(|| lines_if_safe(&plain.document, &written.document, &mut budget))
                .flatten();
            let kept = lines.map(|lines| Kept {
                message: written.on(Page::Kept),
                budget,
                lines,
            });
            return Ok(Self { plain, kept });
        }
        // The sanitizer always kept what a stylesheet gives `html` by the property's own name, and
        // the white of the view's `body` hides it.
        let both = &written.document;
        let lines = gives_html_a_ground(both, &mut budget)
            .then(|| lines_if_safe(both, both, &mut budget))
            .flatten();
        let kept = lines.map(|lines| Kept {
            message: written.clone().on(Page::Kept),
            budget,
            lines,
        });
        Ok(Self {
            plain: written,
            kept,
        })
    }

    /// The form that is shown with its sender's colours unchanged.
    pub(crate) fn light(&self) -> &Message {
        self.kept.as_ref().map_or(&self.plain, |kept| &kept.message)
    }

    /// The form that is on `page`, or the one there is.
    pub(crate) fn into_the_one_on(self, page: Page) -> Message {
        match self.kept {
            Some(kept) if page == Page::Kept => kept.message,
            _ => self.plain,
        }
    }
}

impl Message {
    fn without_page(source: &str) -> Result<Self, SanitizeError> {
        let sanitized = sanitize_without_page(source)?;
        Ok(Self {
            document: read(&sanitized.html),
            sanitized,
            page: Page::Plain,
        })
    }

    fn on(self, page: Page) -> Self {
        Self { page, ..self }
    }
}

/// Whether the two ask for the same images in the same order, so that one opening serves either.
fn same_addresses(a: &Message, b: &Message) -> bool {
    a.sanitized.positions == b.sanitized.positions
}

/// Whether a stylesheet may give `html` a ground. Only the elements above the content are asked.
fn gives_html_a_ground(document: &Document, budget: &mut Budget) -> bool {
    let css = &document.stylesheet;
    if !css.contains("background-color") {
        return false;
    }
    let is_html = |element: &Element| element.tag == "html";
    let Some(at) = document.elements.iter().position(is_html) else {
        return false;
    };
    let top = [CascadeElement(&document.elements[at])];
    let resolved = Stylesheet::parse(css, Viewport::default(), budget)
        .and_then(|sheet| resolve::<_, &str>(&sheet, &[], &top, budget));
    // One past a bound has no other form.
    resolved.is_ok_and(|computed| computed[0].get("background-color").is_some())
}

/// The lines of `kept` where every text of `plain` that can be read still can in it, and `None`
/// where one cannot or Sift cannot say.
fn lines_if_safe(plain: &Document, kept: &Document, budget: &mut Budget) -> Option<Lines> {
    // The sender's rules for a dark system go with the system's page.
    if transform_input_declares_dark_mode_in(&kept.stylesheet) || !have_one_shape(plain, kept) {
        return None;
    }
    let lines = Lines::of(kept)?;
    // One that is past L-9 or L-58 is not known to be safe.
    let is_safe = is_safe(plain, kept, &lines, budget).unwrap_or(false);
    is_safe.then_some(lines)
}

/// Whether the two differ in nothing but colours: the same elements around the same text.
fn have_one_shape(plain: &Document, kept: &Document) -> bool {
    let shape = |document| shown(document).map(|(_, element)| (&*element.tag, element.has_text));
    plain.visible_text == kept.visible_text && shape(plain).eq(shape(kept))
}

/// The elements that show anything, with the place of each.
///
/// A stylesheet ahead of the content is moved by the parser, and which side of `body` it is on
/// depends on whether there is one.
fn shown(document: &Document) -> impl Iterator<Item = (usize, &Element)> {
    let elements = document.elements.iter().enumerate();
    elements.filter(|(_, element)| !matches!(&*element.tag, "head" | "style"))
}

/// See [`lines_if_safe`].
fn is_safe(
    plain: &Document,
    kept: &Document,
    lines: &Lines,
    budget: &mut Budget,
) -> Result<bool, CssError> {
    let before = Resolved::of(plain, &Canvas::White, budget)?;
    let after = Resolved::of(kept, &Canvas::Light, budget)?;
    let (Some((within, around)), Some((within_after, around_after))) =
        (page_of(plain, &before), page_of(kept, &after))
    else {
        return Ok(false);
    };
    // What a rule that Sift cannot evaluate may give is the same in both, so it is asked about as a
    // text and a ground of every element. One of a value Sift cannot name may be anything.
    let Some(doubtful) = after.sheet.doubtful() else {
        return Ok(false);
    };
    if after.sheet.asks_of_the_page()
        || before.sheet.asks_of_the_page()
        || after.sheet.borders_html()
        || after.sheet.colours_an_unnamed_part()
        // The view has none of another engine's.
        || !after.sheet.coloured_parts().all(|part| part.starts_with("::-moz-"))
        || doubtful.grounds.iter().any(is_translucent)
    {
        return Ok(false);
    }

    let mut colours = Colours::default();
    colours.grounds.add(Repainted {
        before: within,
        after: within_after,
    });
    colours.grounds.add(Repainted {
        before: around,
        after: around_after,
    });
    for ((at, element), (to, _)) in shown(plain).zip(shown(kept)) {
        let (a, b) = (&before.computed[at], &after.computed[to]);
        let is_page = matches!(&*element.tag, "html" | "body");
        match (a.colour("color"), b.colour("color")) {
            (Some(before), Some(after)) => {
                let ink = Repainted { before, after };
                if element.has_text || doubtful.inherits {
                    colours.inks.add(ink);
                }
                // A line in the text's colour is one more thing that text may be over.
                if lines.in_the_ink {
                    if is_translucent(&before) || is_translucent(&after) {
                        return Ok(false);
                    }
                    colours.grounds.add(ink);
                }
            }
            _ if element.has_text || doubtful.inherits || lines.in_the_ink => return Ok(false),
            _ => {}
        }
        if is_page {
            continue;
        }
        let ground = "background-color";
        if a.is_unknown(ground) || b.is_unknown(ground) {
            return Ok(false);
        }
        let opaque = |style: &Computed| style.colour(ground).filter(|own| own.a > 0.0);
        match (opaque(a), opaque(b)) {
            (None, None) => {}
            // What a translucent one makes depends on what it is over.
            (Some(before), Some(after)) if before.a >= 1.0 && after.a >= 1.0 => {
                colours.grounds.add(Repainted { before, after });
            }
            _ => return Ok(false),
        }
    }
    for ink in doubtful.inks {
        colours.inks.add(unchanged(ink));
    }
    for ground in doubtful.grounds.iter().chain(&lines.colours) {
        if ground.a > 0.0 {
            colours.grounds.add(unchanged(*ground));
        }
    }
    colours.read_where_they_did(budget)
}

/// Whether every text that can be read in `plain` can be in `kept`, each with what its elements are
/// painted with on its own dark page.
///
/// # Errors
/// Asking took the message past L-58.
pub(crate) fn is_safe_dark(
    (plain, before): (&Document, &[Painted]),
    (kept, after): (&Document, &[Painted]),
    lines: &Lines,
    budget: &mut Budget,
) -> Result<bool, CssError> {
    let mut colours = Colours::default();
    for ((at, element), (to, _)) in shown(plain).zip(shown(kept)) {
        let (a, b) = (before[at], after[to]);
        let ink = Repainted {
            before: a.ink,
            after: b.ink,
        };
        if element.has_text {
            colours.inks.add(ink);
        }
        if lines.in_the_ink {
            colours.grounds.add(ink);
        }
        colours.grounds.add(Repainted {
            before: a.ground,
            after: b.ground,
        });
    }
    // Whether a line's colour is changed is the same in both.
    for line in &lines.colours {
        colours.grounds.add(unchanged(*line));
        colours.grounds.add(unchanged(transform_colour(*line)));
    }
    colours.read_where_they_did(budget)
}

const fn is_translucent(colour: &Rgb) -> bool {
    colour.a > 0.0 && colour.a < 1.0
}

const fn unchanged(colour: Rgb) -> Repainted {
    Repainted {
        before: colour,
        after: colour,
    }
}

/// A document on a page of the view's, and what the cascade makes of it.
struct Resolved {
    sheet: Stylesheet,
    computed: Vec<Computed>,
}

impl Resolved {
    fn of(document: &Document, canvas: &Canvas, budget: &mut Budget) -> Result<Self, CssError> {
        budget.read_again();
        // The view's own rules go first, as in what is shown.
        let css = [&*canvas.rules(), &*document.stylesheet].concat();
        let sheet = Stylesheet::parse(&css, Viewport::default(), budget)?;
        let elements: Vec<CascadeElement<'_>> =
            document.elements.iter().map(CascadeElement).collect();
        let computed = resolve(&sheet, &inline_styles(document), &elements, budget)?;
        Ok(Self { sheet, computed })
    }
}

/// What is behind text inside `body`'s own box, and what is behind text that is moved out of it.
/// `None` where Sift cannot say.
fn page_of(document: &Document, resolved: &Resolved) -> Option<(Rgb, Rgb)> {
    let ground = |tag: &str| {
        let at = document.elements.iter().position(|e| e.tag == tag)?;
        let style = &resolved.computed[at];
        if style.is_unknown("background-color")
            || style.is_unknown("color")
            || style.ground_is_contested()
            || style.ink_is_contested()
        {
            return None;
        }
        let own = style.colour("background-color");
        Some(own.filter(|own| own.a > 0.0))
    };
    let (html, body) = (ground("html")?, ground("body")?);
    // `body`'s is the whole page's where `html` has none.
    let around = html.or(body).map_or(WHITE, |own| own.over(WHITE));
    Some((body.map_or(around, |own| own.over(around)), around))
}

/// Every colour of a message that text is in, and every one that it may be over.
#[derive(Default)]
pub(crate) struct Colours {
    pub inks: Distinct,
    pub grounds: Distinct,
}

impl Colours {
    pub(crate) fn read_where_they_did(&self, budget: &mut Budget) -> Result<bool, CssError> {
        reads_where_it_did(&self.inks.all, &self.grounds.all, budget)
    }
}

/// Colours in the order they came, with no two the same.
#[derive(Default)]
pub(crate) struct Distinct {
    all: Vec<Repainted>,
    seen: HashSet<[u64; 8]>,
}

impl Distinct {
    pub(crate) fn add(&mut self, colour: Repainted) {
        let Repainted {
            before: b,
            after: a,
        } = colour;
        let parts = [b.r, b.g, b.b, b.a, a.r, a.g, a.b, a.a];
        if self.seen.insert(parts.map(f64::to_bits)) {
            self.all.push(colour);
        }
    }
}

/// The `style` attribute of each element, for the cascade.
pub(crate) fn inline_styles(document: &Document) -> Vec<Option<&str>> {
    let elements = document.elements.iter();
    elements.map(|e| e.inline_style.as_deref()).collect()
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
