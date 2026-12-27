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

use sift_css::cascade::{Computed, CssError};
use sift_css::colour::{Rgb, contrast_ratio, parse};
use sift_css::transform::{Override, repair_contrast, transform_colour};
use sift_css::work::Budget;
use sift_sanitize::document::Element;
use sift_sanitize::sanitize::{ELEMENT_HANDLE, is_handle};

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
    /// Elements whose text could not be made legible on its ground, or whose text or ground is
    /// a colour Sift cannot name.
    pub unrepaired: usize,
    pub canvas: Canvas,
}

/// Apply the contrast rule to the transform's overrides.
///
/// `elements` and `computed` are in step, in document order. The canvas is derived from the
/// sender's own page — the resolved style of the parser's `body`, else `html` — transformed
/// like any other colour, so a sender who painted their page a tint keeps a tint.
///
/// # Errors
/// The repairs took the message past L-58.
pub(crate) fn adapt(
    elements: &[Element],
    computed: &[Computed],
    mut overrides: Vec<Override>,
    threshold: f64,
    budget: &mut Budget,
) -> Result<Adapted, CssError> {
    let page = ["body", "html"]
        .iter()
        .find_map(|tag| elements.iter().position(|e| e.tag == *tag));
    let declared = |property: &str| {
        page.and_then(|i| computed.get(i))
            .and_then(|style| style.colour(property))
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
    match repair_contrast(foreground, background, threshold, budget) {
        Some(repaired) => foreground = repaired,
        None => unrepaired += 1,
    }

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

        // The canvas states its ink on the page itself, `!important`, so it is what text there
        // inherits whatever the sender gave the page. Only an `!important` of theirs may outrank it.
        let style = computed.get(index);
        let page_ink = style.is_some_and(|style| {
            if handle(element).is_none() && matches!(element.tag.as_str(), "html" | "body") {
                !style.has_important_ink()
            } else {
                let above = element.parent.and_then(|p| in_page_ink.get(p));
                style.inherits_ink() && above == Some(&true)
            }
        });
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
            // Counted only where the element is one stage 7 can address. A scaffolding
            // element's foreground is the canvas's, and was counted above; its background
            // is never written, so the ground under it is not the one checked here.
            None if handle(element).is_some() => unrepaired += 1,
            None => {}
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
/// The handle is an `id`, so an override also outranks a rule of the sender's that is
/// `!important`, unless that rule has an `id` in its own selector. None of theirs can have this one.
///
/// An element with no handle is skipped rather than addressed approximately. In practice
/// that is the scaffolding a parser invents — `html`, `head`, `body` — which the sanitizer
/// unwrapped and which therefore has no appearance of the sender's to transform.
pub(crate) fn as_stylesheet(overrides: &[Override], elements: &[Element]) -> String {
    let mut declarations = String::new();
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
    format!("<style>{declarations}</style>")
}
