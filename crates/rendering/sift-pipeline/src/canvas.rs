//! The canvas a body is painted on, and the contrast rule that decides whether it may be dark.
//!
//! `docs/rendering/dark-mode.md`, "The canvas": a message is shown on a **light page** by
//! default, which is what an ordinary browser would show it on: the sender's own background, over
//! white. Most mail is written for one — text set dark and a background left to the client — and
//! painting it on a dark window is how a sender's `#333` becomes unreadable. So stage 7 states the
//! canvas rather than leaving it to whatever the view happens to sit on, and it states it
//! **before** the sender's own styles, so a sender who did declare a page background keeps it.
//! The white is the view's, beneath the document (D-157).
//!
//! The page goes dark only where the reader asked for dark (FR-31) and the transform's output
//! stays legible on it: every foreground the transform wrote is checked against the ground it
//! actually sits on — its own background, the nearest ancestor's, or the canvas, each mixed over
//! what is beneath it where it is translucent — and repaired where it falls short. One pair that
//! cannot be repaired, or that has a colour Sift cannot name, withholds the whole adaptation, and
//! the reader gets the light original instead: FR-31's asymmetry, applied to the canvas.

use crate::faithful::Page;
use sift_css::cascade::{Computed, CssError, Stylesheet};
use sift_css::colour::{Rgb, parse};
use sift_css::transform::{
    Override, Repainted, reads_where_it_did, repair_contrast, transform_colour,
};
use sift_css::work::Budget;
use sift_sanitize::document::Element;
use sift_sanitize::sanitize::{ELEMENT_HANDLE, is_handle};
use sift_sanitize::{PAGE, demote};
use std::collections::HashSet;

const WHITE: Rgb = Rgb {
    r: 1.0,
    g: 1.0,
    b: 1.0,
    a: 1.0,
};

const BLACK: Rgb = Rgb {
    r: 0.0,
    g: 0.0,
    b: 0.0,
    a: 1.0,
};

/// `rules` in the one cascade layer of the page, which holds all that Sift makes `!important`.
///
/// Among `!important` rules a layer outranks everything outside it, whatever the selectors, and
/// the first layer named outranks the rest. None of a sender's `@layer`s survives the sanitizer,
/// so there is no other, and nothing of theirs is in this one (D-153).
fn layered(rules: &str) -> String {
    format!("@layer sift{{{rules}}}")
}

/// The page under the body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Canvas {
    /// The sender's own page over the view's white, black ink where they gave none, light scheme:
    /// what an ordinary browser shows. The default whenever the transform did not run.
    Light,
    /// The same with a white ground stated under the message, whatever `html` has. For a message
    /// that is not known to be in the colours it was sent in, whose page may then not be the one
    /// its text was chosen for, and for one that gives no ground at all.
    White,
    /// The sender declared their own dark mode (FR-32), so the page follows the system's
    /// scheme: the sender's dark rules expect a dark page under them, and their light rules a
    /// light one.
    System,
    /// The transform ran and every pair it produced is legible on this ground. Both values
    /// are CSS colours the transform derived from the sender's own page — white and black
    /// where they declared none.
    Dark {
        background: String,
        foreground: String,
    },
}

impl Canvas {
    /// The page of a message whose colours are left as the sender wrote them.
    ///
    /// A sender with rules for a dark system gets that system's page, for those rules expect it.
    /// Not where they always give the page a ground: text they left to the browser is black there,
    /// because it is the message, and not the page, that they say is dark.
    pub(crate) fn as_sent(page: Page, stylesheet: &str) -> Self {
        let declares_dark = sift_sanitize::transform_input_declares_dark_mode_in(stylesheet);
        match page {
            Page::Whole { has_ground: true } => Self::Light,
            _ if declares_dark => Self::System,
            Page::Whole { has_ground: false } => Self::Light,
            Page::Partial => Self::White,
        }
    }

    /// The stylesheet stage 7 puts **first** in the document.
    ///
    /// First, and at ordinary importance for all but the dark page, so a sender's own
    /// `body` rule comes later and wins: the canvas is for bodies with no background of their
    /// own. No selector of it outranks `html`, or that would lose. The dark page is `!important`
    /// and [`layered`] instead, because a sender's light page left in place under transformed text
    /// is exactly the illegible pairing the contrast rule refuses.
    #[must_use]
    pub fn stylesheet(&self) -> String {
        match self {
            Self::Light => "<style>:root{color-scheme:light}html{color:#000000}</style>".to_owned(),
            Self::White => "<style>:root{color-scheme:light}\
                 html,body{background-color:#ffffff;color:#000000}</style>"
                .to_owned(),
            Self::System => "<style>:root{color-scheme:light dark}\
                 html,body{background-color:Canvas;color:CanvasText}</style>"
                .to_owned(),
            Self::Dark {
                background,
                foreground,
            } => format!(
                "<style>:root{{color-scheme:dark}}{}</style>",
                layered(&format!(
                    "html,body{{background-color:{background} !important;\
                     color:{foreground} !important}}"
                ))
            ),
        }
    }
}

/// The transform's output once the contrast rule has been applied to it.
#[derive(Debug)]
pub(crate) struct Adapted {
    pub overrides: Vec<Override>,
    /// Elements whose text could not be made legible on its ground, or whose text or ground is
    /// a colour Sift cannot name.
    pub unrepaired: usize,
    pub canvas: Canvas,
    /// Whether text that could be read on any ground of the message as sent still can. Not asked
    /// of a message without all its colours, which has no other to be darkened as.
    pub reads_where_it_did: bool,
}

/// Apply the contrast rule to the transform's overrides.
///
/// `elements` and `computed` are in step, in document order. The canvas is derived from the
/// sender's own page: `body`'s text colour, and what `body`'s background makes over `html`'s, and
/// that over white (D-157). Both are transformed like any other colour, so a sender who painted
/// their page a tint keeps a tint. A background of `html`'s is no part of it where a colour of the
/// message is lost, because the text over it may have been chosen for another (D-155).
///
/// # Errors
/// The repairs took the message past L-58.
pub(crate) fn adapt(
    page: Page,
    elements: &[Element],
    computed: &[Computed],
    mut overrides: Vec<Override>,
    threshold: f64,
    budget: &mut Budget,
) -> Result<Adapted, CssError> {
    let of = |tag: &str, property| {
        let at = elements.iter().position(|e| e.tag == tag)?;
        computed.get(at)?.colour(property).filter(|c| c.a > 0.0)
    };
    let beneath = match page {
        Page::Whole { .. } => of("html", "background-color").map_or(WHITE, |own| own.over(WHITE)),
        Page::Partial => WHITE,
    };
    let ground = of("body", "background-color").map_or(beneath, |own| own.over(beneath));
    // Opaque, so all this does is take it to the whole bytes it is written in.
    let background = transform_colour(ground).over(WHITE);
    let mut foreground = transform_colour(of("body", "color").unwrap_or(BLACK));

    let mut unrepaired = 0;
    match repair_contrast(foreground, background, threshold, budget) {
        Some(repaired) => foreground = repaired,
        None => unrepaired += 1,
    }

    // The page's own elements have no handle, so no override of theirs is ever written. What they
    // paint is the canvas, and text on the page is checked against that.
    overrides.retain(|over| elements.get(over.element).and_then(handle).is_some());

    let mut written = vec![Written::default(); elements.len()];
    for (at, over) in overrides.iter().enumerate() {
        match over.property {
            "color" => written[over.element].color = Some(at),
            "background-color" => written[over.element].background = Some(at),
            _ => {}
        }
    }

    // What each element paints with. The foreground is the one the transform wrote on it or on its
    // nearest ancestor that has one, and else the canvas's. The ground is opaque: what the
    // element's own background makes over its parent's ground, and in the end over the canvas.
    // Kept for every element, so that each costs one mix and a deep document is not climbed again
    // from each one.
    let mut painted: Vec<(Rgb, Rgb)> = Vec::with_capacity(elements.len());

    // Whether each element's text is in the ink the canvas gives the page.
    let mut in_page_ink: Vec<bool> = Vec::with_capacity(elements.len());

    // Document order, so an ancestor's foreground is final — repaired where it needed it —
    // before any descendant inherits it.
    for (index, element) in elements.iter().enumerate() {
        budget.check()?;
        // The reader assigns a parent from the elements before.
        let above = element.parent.and_then(|p| painted.get(p)).copied();
        let (inherited, behind) = above.unwrap_or((foreground, background));
        let value = |at: Option<usize>| at.and_then(|at| paints(&overrides[at].value));
        let own_fg = value(written[index].color);
        let own_bg = value(written[index].background);
        let fg = own_fg.unwrap_or(inherited);
        let ground = own_bg.map_or(behind, |own| own.over(behind));
        painted.push((fg, ground));

        // The canvas states its ink on the page itself, above anything the sender gave the page,
        // so it is what text there inherits.
        let style = computed.get(index);
        let is_page = handle(element).is_none() && matches!(element.tag.as_str(), "html" | "body");
        let above = element.parent.and_then(|p| in_page_ink.get(p));
        let page_ink =
            is_page || (style.is_some_and(Computed::inherits_ink) && above == Some(&true));
        in_page_ink.push(page_ink);

        // The sender's text or ground is a colour the view may show and Sift cannot name, so
        // nothing written here can be said to be legible on it, or it on the page. Scaffolding
        // is painted by the canvas instead, and so is text that only inherits the page's ink.
        let unknown = style.is_some_and(|style| {
            (style.is_unknown("color") && !page_ink) || style.is_unknown("background-color")
        });
        if unknown && handle(element).is_some() {
            unrepaired += 1;
            continue;
        }

        // A rule Sift cannot evaluate may set either colour, so each is written, as what it is
        // without that rule. It is then the one shown, whichever elements the rule matches.
        let contested = style.filter(|_| handle(element).is_some());
        if own_bg.is_none() && contested.is_some_and(Computed::ground_is_contested) {
            overrides.push(Override {
                element: index,
                property: "background-color",
                value: "transparent".to_owned(),
            });
        }
        if written[index].color.is_none() && contested.is_some_and(Computed::ink_is_contested) {
            // One of its own with nothing written is a transparent one, and stays so.
            let own = style.and_then(|style| style.colour("color"));
            written[index].color = Some(overrides.len());
            overrides.push(Override {
                element: index,
                property: "color",
                value: own.unwrap_or(inherited).to_css(),
            });
        }

        // Two kinds of pair. A foreground the transform wrote sits on the nearest background
        // at or above it. A foreground the element only inherits — an ancestor's override, or
        // the canvas's — is checked where the ground under it changes: on an element whose
        // own background the transform wrote. Below that, until another background or
        // foreground is written, the pair is the same one and was checked there.
        if own_fg.is_none() && own_bg.is_none() {
            continue;
        }
        // Text its sender made fully transparent is not there to be read, and stays hidden.
        let ink = style.and_then(|style| style.colour("color"));
        if !page_ink && ink.is_some_and(|ink| ink.a <= 0.0) {
            continue;
        }
        match repair_contrast(fg, ground, threshold, budget) {
            // It reads well as it is. One that is translucent stays translucent.
            Some(repaired) if repaired == fg => {}
            // Written on the element itself, so an inherited foreground repaired here is the
            // one its descendants inherit in turn.
            Some(repaired) => {
                let value = repaired.to_css();
                painted[index].0 = repaired;
                match written[index].color {
                    Some(at) => overrides[at].value = value,
                    None => overrides.push(Override {
                        element: index,
                        property: "color",
                        value,
                    }),
                }
            }
            None => unrepaired += 1,
        }
    }
    budget.check()?;

    let is_partial = page == Page::Partial;
    let page = Repainted {
        sent: ground,
        dark: background,
    };
    // Where a rule that Sift cannot evaluate gives a colour, what the text was sent in is not known,
    // and so neither is what it could be read on. One that waits for a pointer gives none yet.
    let is_known = !computed.iter().any(Computed::is_in_lasting_doubt);
    let reads_where_it_did = is_partial
        || is_known && {
            let (inks, grounds) = repainted(page, elements, computed, &painted);
            reads_where_it_did(&inks, &grounds, budget)?
        };

    Ok(Adapted {
        overrides,
        unrepaired,
        reads_where_it_did,
        canvas: Canvas::Dark {
            background: background.to_css(),
            foreground: foreground.to_css(),
        },
    })
}

/// Every ink that `elements` have text in, and every ground they or the `page` paint, once each.
/// `painted` is what each has on the dark page.
fn repainted(
    page: Repainted,
    elements: &[Element],
    computed: &[Computed],
    painted: &[(Rgb, Rgb)],
) -> (Vec<Repainted>, Vec<Repainted>) {
    let mut inks = Distinct::default();
    let mut grounds = Distinct::default();
    grounds.add(page);
    // The ground of each as sent. The page's own elements paint the page, which is one already.
    let mut sent_grounds: Vec<Rgb> = Vec::with_capacity(elements.len());
    for ((element, style), &(ink, ground)) in elements.iter().zip(computed).zip(painted) {
        let above = element.parent.and_then(|p| sent_grounds.get(p)).copied();
        let behind = above.unwrap_or(page.sent);
        let own = style.colour("background-color");
        let own = own.filter(|own| own.a > 0.0 && handle(element).is_some());
        let sent = own.map_or(behind, |own| own.over(behind));
        sent_grounds.push(sent);
        if own.is_some() {
            grounds.add(Repainted { sent, dark: ground });
        }
        let sent = style.colour("color").unwrap_or(BLACK);
        if element.has_text && sent.a > 0.0 {
            inks.add(Repainted { sent, dark: ink });
        }
    }
    (inks.all, grounds.all)
}

/// Colours in the order they came, with no two the same.
#[derive(Default)]
struct Distinct {
    all: Vec<Repainted>,
    seen: HashSet<[u64; 8]>,
}

impl Distinct {
    fn add(&mut self, colour: Repainted) {
        let Repainted { sent, dark } = colour;
        let parts = [
            sent.r, sent.g, sent.b, sent.a, dark.r, dark.g, dark.b, dark.a,
        ];
        if self.seen.insert(parts.map(f64::to_bits)) {
            self.all.push(colour);
        }
    }
}

/// What stage 7 does to a document to show the transform's overrides. Nothing, by default.
#[derive(Debug, Default)]
pub(crate) struct Applied<'a> {
    /// See [`as_stylesheet`].
    stylesheet: String,
    /// See [`outranking`].
    outranking: HashSet<(&'a str, &'static str)>,
}

impl<'a> Applied<'a> {
    pub(crate) fn new(
        overrides: &[Override],
        elements: &'a [Element],
        senders: &Stylesheet,
    ) -> Self {
        Self {
            stylesheet: as_stylesheet(overrides, elements, senders),
            outranking: outranking(overrides, elements)
                .chain(outranking_the_page(elements))
                .collect(),
        }
    }

    /// The finished page: the canvas, the document, and the overrides.
    pub(crate) fn into_page(self, document: String, canvas: &Canvas) -> String {
        let document = if self.outranking.is_empty() {
            document
        } else {
            demote(&document, &self.outranking)
        };
        [canvas.stylesheet(), document, self.stylesheet].concat()
    }
}

/// Where the overrides hold what the transform wrote for one element.
#[derive(Clone, Copy, Default)]
struct Written {
    color: Option<usize>,
    background: Option<usize>,
}

/// The colour an override's value is, where it paints anything.
fn paints(value: &str) -> Option<Rgb> {
    parse(value).filter(|c| c.a > 0.0)
}

/// The handle the sanitizer stamped on an element, which stage 7 addresses it by.
///
/// Its form is checked rather than trusted, because the alternative is a selector built from an
/// attribute value that reached here from a document.
fn handle(element: &Element) -> Option<&str> {
    element
        .attribute(ELEMENT_HANDLE)
        .filter(|value| is_handle(value))
}

/// Turn the transform's per-element overrides into one appended stylesheet.
///
/// Each element is addressed by **the handle the sanitizer stamped on it**, not by a
/// selector guessed from its tag and classes. A guessed selector would apply to elements the
/// transform never examined, which is how a dark mode ends up inverting half a document.
///
/// The rules are [`layered`], so an override outranks every rule of the sender's. The handle is an
/// `id` for the body view's sake: it takes time in proportion to the square of the message for
/// rules that name another attribute (D-150).
///
/// An element with no handle is skipped rather than addressed approximately. In practice
/// that is the scaffolding a parser invents — `html`, `head`, `body` — which the sanitizer
/// unwrapped and which therefore has no appearance of the sender's to transform.
///
/// The parts of elements that a rule of the sender's colours come first ([`plain_part`]).
fn as_stylesheet(overrides: &[Override], elements: &[Element], senders: &Stylesheet) -> String {
    let mut declarations: String = senders.coloured_parts().map(plain_part).collect();
    for over in overrides {
        let Some(handle) = elements.get(over.element).and_then(handle) else {
            continue;
        };
        declarations.push_str(&format!(
            "#{handle}{{{}:{} !important}}",
            over.property, over.value
        ));
    }
    if declarations.is_empty() {
        return String::new();
    }
    format!("<style>{}</style>", layered(&declarations))
}

/// A rule that takes the sender's colours off a pseudo-element, wherever it is.
///
/// A first line or a list's marker is then in the ink of its element and on the same ground, and
/// that is a pair the contrast rule has checked. `revert` goes back to the view's own style, past
/// every rule of the sender's. Each part has a rule to itself, because an engine drops a whole rule
/// for one part it does not know.
///
/// A selection is the exception. The view shows one through a colour of the system's that no style
/// states, so it is given the system's pair by name.
fn plain_part(part: &str) -> String {
    let (ink, ground) = if part == "::selection" {
        ("HighlightText", "Highlight")
    } else {
        ("revert", "revert")
    };
    format!("{part}{{color:{ink} !important;background-color:{ground} !important}}")
}

/// The inline declarations that would outrank an override: each an element's handle and a property.
///
/// An `!important` in a `style` attribute outranks every stylesheet, layered or not. Only the two
/// colours a reader's contrast depends on are looked for. A border holds no text, and `border`
/// also gives it its width and its style, which are the sender's.
fn outranking<'a>(
    overrides: &[Override],
    elements: &'a [Element],
) -> impl Iterator<Item = (&'a str, &'static str)> {
    overrides
        .iter()
        .filter(|over| matches!(over.property, "color" | "background-color"))
        .filter_map(|over| {
            let element = elements.get(over.element)?;
            has_important(element).then_some((handle(element)?, over.property))
        })
}

/// The same of the page's own declarations, which would outrank the dark page.
fn outranking_the_page(elements: &[Element]) -> impl Iterator<Item = (&str, &'static str)> {
    let has_one = elements
        .iter()
        .find(|e| e.tag == PAGE)
        .is_some_and(has_important);
    let both = ["color", "background-color"].map(|property| (PAGE, property));
    both.into_iter().filter(move |_| has_one)
}

/// Whether an element's own style may have an `!important` in it. No escape can stand for the `!`.
fn has_important(element: &Element) -> bool {
    element
        .inline_style
        .as_ref()
        .is_some_and(|s| s.contains('!'))
}
