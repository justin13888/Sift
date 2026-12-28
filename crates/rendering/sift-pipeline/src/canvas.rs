//! The canvas a body is painted on, and the contrast rule that decides whether it may be dark.
//!
//! `docs/rendering/dark-mode.md`, "The canvas": a body that declares no background of its own
//! is shown on a **light page** by default. Most mail is written for one — text set dark and
//! a background left to the client — and painting it on a dark window is how a sender's
//! `#333` becomes unreadable. So stage 7 states the canvas rather than leaving it to whatever
//! the view happens to sit on, and it states it **before** the sender's own styles, so a
//! sender who did declare a page background keeps it.
//!
//! The page goes dark only where the reader asked for dark (FR-31) and the transform's output
//! stays legible on it: every foreground the transform wrote is checked against the ground it
//! actually sits on — its own background, the nearest ancestor's, or the canvas — and repaired
//! where it falls short. One pair that cannot be repaired, or that has a colour Sift cannot
//! name, withholds the whole adaptation, and the reader gets the light original instead:
//! FR-31's asymmetry, applied to the canvas.

use sift_css::cascade::{Computed, CssError, Stylesheet};
use sift_css::colour::{Rgb, contrast_ratio, parse};
use sift_css::transform::{Override, repair_contrast, transform_colour};
use sift_css::work::Budget;
use sift_sanitize::demote;
use sift_sanitize::document::Element;
use sift_sanitize::sanitize::{ELEMENT_HANDLE, is_handle};
use std::collections::HashSet;

mod html_shows;

pub(crate) use html_shows::html_shows;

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
    /// White ground, black ink, light scheme — the page most mail was written for. The
    /// default whenever the transform did not run. It covers a background of the sender's `html`.
    Light,
    /// The light page with the sender's `html` showing, where [`html_shows()`] says it may.
    Html,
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
    /// The stylesheet stage 7 puts **first** in the document.
    ///
    /// First, and at ordinary importance for the light and system pages, so a sender's own
    /// `body` rule comes later and wins: the canvas is for bodies with no background of their
    /// own. The dark page is `!important` and [`layered`] instead, because a sender's light page
    /// left in place under transformed text is exactly the illegible pairing the contrast rule
    /// refuses.
    ///
    /// Stated on `body` as well as `html`, a page covers what a sender gave `html`. Stated on
    /// `html` alone it does not (D-155).
    #[must_use]
    pub fn stylesheet(&self) -> String {
        format!("<style>{}</style>", self.rules())
    }

    fn rules(&self) -> String {
        match self {
            Self::Light => ":root{color-scheme:light}\
                 html,body{background-color:#ffffff;color:#000000}"
                .to_owned(),
            Self::Html => ":root{color-scheme:light}\
                 html{background-color:#ffffff;color:#000000}"
                .to_owned(),
            Self::System => ":root{color-scheme:light dark}\
                 html,body{background-color:Canvas;color:CanvasText}"
                .to_owned(),
            Self::Dark {
                background,
                foreground,
            } => format!(
                ":root{{color-scheme:dark}}{}",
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
}

/// Apply the contrast rule to the transform's overrides.
///
/// `elements` and `computed` are in step, in document order. The canvas is derived from the
/// sender's own page as `light` has it: `body`'s text colour, and the ground that `body`'s
/// background makes over white, with `html`'s between them where that shows. Both are transformed
/// like any other colour, so a sender who painted their page a tint keeps a tint.
///
/// # Errors
/// The repairs took the message past L-58.
pub(crate) fn adapt(
    elements: &[Element],
    computed: &[Computed],
    mut overrides: Vec<Override>,
    light: &Canvas,
    threshold: f64,
    budget: &mut Budget,
) -> Result<Adapted, CssError> {
    let of_page = |tag: &str, property: &str| {
        let at = elements.iter().position(|e| e.tag == tag)?;
        computed.get(at)?.colour(property).filter(|c| c.a > 0.0)
    };
    // Where one of them has no background, or one Sift cannot name, the page is what lies
    // beneath it. The dark page is written over both, so nothing of theirs is left to show.
    let showing: &[&str] = match light {
        Canvas::Html => &["html", "body"],
        _ => &["body"],
    };
    let ground = showing
        .iter()
        .filter_map(|tag| of_page(tag, "background-color"))
        .fold(WHITE, |beneath, colour| over(colour, beneath));
    let background = transform_colour(ground);
    let mut foreground = transform_colour(of_page("body", "color").unwrap_or(BLACK));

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

    // What each element paints with: the foreground and background the transform wrote on it or
    // on its nearest ancestor that has one. `None` is the canvas's. Kept for every element, so
    // that a deep document is not climbed again from each one.
    let mut painted: Vec<(Option<Rgb>, Option<Rgb>)> = Vec::with_capacity(elements.len());

    // Whether each element's text is in the ink the canvas gives the page.
    let mut in_page_ink: Vec<bool> = Vec::with_capacity(elements.len());

    // Document order, so an ancestor's foreground is final — repaired where it needed it —
    // before any descendant inherits it.
    for (index, element) in elements.iter().enumerate() {
        budget.check()?;
        // The reader assigns a parent from the elements before.
        let above = element.parent.and_then(|p| painted.get(p)).copied();
        let (inherited, behind) = above.unwrap_or_default();
        let value = |at: Option<usize>| at.and_then(|at| paints(&overrides[at].value));
        let own_fg = value(written[index].color);
        let own_bg = value(written[index].background);
        let ground = own_bg.or(behind);
        painted.push((own_fg.or(inherited), ground));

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
                value: own.or(inherited).unwrap_or(foreground).to_css(),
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
        let fg = own_fg.or(inherited).unwrap_or(foreground);
        let ground = ground.unwrap_or(background);
        if contrast_ratio(fg, ground) >= threshold {
            continue;
        }
        match repair_contrast(fg, ground, threshold, budget) {
            // Written on the element itself, so an inherited foreground repaired here is the
            // one its descendants inherit in turn.
            Some(repaired) => {
                let value = repaired.to_css();
                painted[index].0 = paints(&value).or(inherited);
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

    Ok(Adapted {
        overrides,
        unrepaired,
        canvas: Canvas::Dark {
            background: background.to_css(),
            foreground: foreground.to_css(),
        },
    })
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
            outranking: outranking(overrides, elements),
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

/// The colour that `top` makes over `beneath`, which is opaque.
fn over(top: Rgb, beneath: Rgb) -> Rgb {
    let mix = |top_part: f64, part: f64| top_part * top.a + part * (1.0 - top.a);
    Rgb {
        r: mix(top.r, beneath.r),
        g: mix(top.g, beneath.g),
        b: mix(top.b, beneath.b),
        a: 1.0,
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
) -> HashSet<(&'a str, &'static str)> {
    overrides
        .iter()
        .filter(|over| matches!(over.property, "color" | "background-color"))
        .filter_map(|over| {
            let element = elements.get(over.element)?;
            // No escape can stand for the `!`.
            element.inline_style.as_ref().filter(|s| s.contains('!'))?;
            Some((handle(element)?, over.property))
        })
        .collect()
}
