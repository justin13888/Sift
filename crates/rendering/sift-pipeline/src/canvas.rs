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
//! where it falls short. One pair that cannot be repaired withholds the whole adaptation, and
//! the reader gets the light original instead: FR-31's asymmetry, applied to the canvas.

use sift_css::cascade::Computed;
use sift_css::colour::{Rgb, contrast_ratio, parse};
use sift_css::transform::{Override, repair_contrast, transform_colour};
use sift_sanitize::document::Element;
use sift_sanitize::sanitize::ELEMENT_HANDLE;

/// The page under the body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Canvas {
    /// White ground, black ink, light scheme — the page most mail was written for. The
    /// default whenever the transform did not run.
    Light,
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
    /// own. The dark page is `!important` instead, because a sender's light page left in place
    /// under transformed text is exactly the illegible pairing the contrast rule refuses.
    #[must_use]
    pub fn stylesheet(&self) -> String {
        match self {
            Self::Light => "<style>:root{color-scheme:light}\
                 html,body{background-color:#ffffff;color:#000000}</style>"
                .to_owned(),
            Self::System => "<style>:root{color-scheme:light dark}\
                 html,body{background-color:Canvas;color:CanvasText}</style>"
                .to_owned(),
            Self::Dark {
                background,
                foreground,
            } => format!(
                "<style>:root{{color-scheme:dark}}html,body{{background-color:{background} \
                 !important;color:{foreground} !important}}</style>"
            ),
        }
    }
}

/// The transform's output once the contrast rule has been applied to it.
#[derive(Debug)]
pub(crate) struct Adapted {
    pub overrides: Vec<Override>,
    /// Foregrounds that could not be made legible on the ground they sit on.
    pub unrepaired: usize,
    pub canvas: Canvas,
}

/// Apply the contrast rule to the transform's overrides.
///
/// `elements` and `computed` are in step, in document order. The canvas is derived from the
/// sender's own page — the resolved style of the parser's `body`, else `html` — transformed
/// like any other colour, so a sender who painted their page a tint keeps a tint.
pub(crate) fn adapt(
    elements: &[Element],
    computed: &[Computed],
    mut overrides: Vec<Override>,
    threshold: f64,
) -> Adapted {
    let page = ["body", "html"]
        .iter()
        .find_map(|tag| elements.iter().position(|e| e.tag == *tag));
    let declared = |property: &str| {
        page.and_then(|i| computed.get(i))
            .and_then(|style| style.get(property))
            .and_then(|v| parse(v))
            .filter(|c| c.a > 0.0)
    };
    let white = Rgb {
        r: 1.0,
        g: 1.0,
        b: 1.0,
        a: 1.0,
    };
    let black = Rgb {
        r: 0.0,
        g: 0.0,
        b: 0.0,
        a: 1.0,
    };
    let background = transform_colour(declared("background-color").unwrap_or(white));
    let mut foreground = transform_colour(declared("color").unwrap_or(black));

    let mut unrepaired = 0;
    match repair_contrast(foreground, background, threshold) {
        Some(repaired) => foreground = repaired,
        None => unrepaired += 1,
    }

    // Document order, so an ancestor's foreground is final — repaired where it needed it —
    // before any descendant inherits it.
    for index in 0..elements.len() {
        // Two kinds of pair. A foreground the transform wrote sits on the nearest background
        // at or above it. A foreground the element only inherits — an ancestor's override, or
        // the canvas's — is checked where the ground under it changes: on an element whose
        // own background the transform wrote. Below that, until another background or
        // foreground is written, the pair is the same one and was checked there.
        let (fg, ground) = match last(&overrides, index, "color") {
            Some(fg) => (
                fg,
                nearest(elements, &overrides, Some(index), "background-color")
                    .unwrap_or(background),
            ),
            None => match last(&overrides, index, "background-color") {
                Some(own) => (
                    nearest(elements, &overrides, parent(elements, index), "color")
                        .unwrap_or(foreground),
                    own,
                ),
                None => continue,
            },
        };
        if contrast_ratio(fg, ground) >= threshold {
            continue;
        }
        match repair_contrast(fg, ground, threshold) {
            // Written on the element itself, so an inherited foreground repaired here is the
            // one its descendants inherit in turn.
            Some(repaired) => {
                overrides.retain(|o| !(o.element == index && o.property == "color"));
                overrides.push(Override {
                    element: index,
                    property: "color".to_owned(),
                    value: repaired.to_css(),
                });
            }
            // Counted only where the element is one stage 7 can address. A scaffolding
            // element's foreground is the canvas's, and was counted above; its background
            // is never written, so the ground under it is not the one checked here.
            None if elements[index].attribute(ELEMENT_HANDLE).is_some() => unrepaired += 1,
            None => {}
        }
    }

    Adapted {
        overrides,
        unrepaired,
        canvas: Canvas::Dark {
            background: background.to_css(),
            foreground: foreground.to_css(),
        },
    }
}

/// The value the transform wrote for `property` on `from` or its nearest ancestor that has
/// one — the background text is painted on, or the foreground it inherits. `None` is the
/// canvas's.
fn nearest(
    elements: &[Element],
    overrides: &[Override],
    from: Option<usize>,
    property: &str,
) -> Option<Rgb> {
    let mut at = from;
    // Bounded by the document's own depth: each step moves to a parent, which the reader
    // assigns from earlier elements only.
    for _ in 0..=elements.len() {
        let index = at?;
        if let Some(value) = last(overrides, index, property) {
            return Some(value);
        }
        at = parent(elements, index);
    }
    None
}

/// An element's parent, where the reader assigned one from an earlier element.
fn parent(elements: &[Element], index: usize) -> Option<usize> {
    elements[index].parent.filter(|p| *p < index)
}

/// The value the transform last wrote for one property of one element, where it parses and
/// paints anything.
fn last(overrides: &[Override], element: usize, property: &str) -> Option<Rgb> {
    overrides
        .iter()
        .rev()
        .find(|o| o.element == element && o.property == property)
        .and_then(|o| parse(&o.value))
        .filter(|c| c.a > 0.0)
}
