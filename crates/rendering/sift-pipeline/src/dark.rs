//! Stage 6: whether a message is shown dark, and with which of its sender's colours.
//!
//! D-27's steps 2 through 5, composed. **Honour the sender first and stop** (step 2), build the
//! colour graph from a resolved cascade rather than from the declarations an element wrote (step 3,
//! and the reason a cascade was needed at all — `color` is inherited), transform in a perceptual
//! space (step 4) and repair contrast (step 5, "the step separating usable from
//! technically-inverted") — against the ground each foreground actually sits on, the canvas
//! included, which is the contrast rule [`canvas`] owns.

use crate::TransformOutcome;
use crate::canvas::{self, Applied, Canvas};
use sift_css::cascade::{Stylesheet, Viewport, resolve};
use sift_css::transform::{Skipped, run};
use sift_css::work::Budget;
use sift_sanitize::Sanitized;
use sift_sanitize::document::{Document, read};
use sift_sanitize::sanitize::sanitize_without_page;
use std::cell::OnceCell;

/// A message as stage 3 left it, and read back.
#[derive(Debug)]
pub(crate) struct Message {
    pub sanitized: Sanitized,
    pub document: Document,
}

impl Message {
    pub(crate) fn new(sanitized: Sanitized) -> Self {
        let document = read(&sanitized.html);
        Self {
            sanitized,
            document,
        }
    }
}

/// How stage 7 shows a message.
#[derive(Debug)]
pub(crate) struct Shown<'a> {
    /// The message that all the rest is for.
    pub message: &'a Message,
    pub outcome: TransformOutcome,
    pub applied: Applied<'a>,
    pub canvas: Canvas,
}

/// Choose how `message` is shown, which was made from `source`.
///
/// Dark, `message` may keep grounds that some text of it could be read on as sent and cannot now.
/// It is then darkened without them, and `plainer` holds what that is made from (D-157).
pub(crate) fn dark_transform<'a>(
    source: &str,
    message: &'a Message,
    plainer: &'a OnceCell<Message>,
    enabled: bool,
    increased_contrast: bool,
) -> Shown<'a> {
    // The system's page for a sender who declared their own dark mode whether or not the
    // reader asked for dark: the view evaluates their scheme query against the system
    // either way, and their dark rules expect a dark page under them.
    let as_sent = |outcome| Shown {
        message,
        outcome,
        applied: Applied::default(),
        canvas: Canvas::as_sent(message.sanitized.page, &message.document.stylesheet),
    };
    if !enabled {
        return as_sent(TransformOutcome::NotRequested);
    }
    // FR-32 is read off the **sanitized** stylesheet rather than the sender's. Honouring a
    // declaration that did not survive would leave the message untransformed for a reason
    // nothing in it explains.
    if sift_sanitize::transform_input_declares_dark_mode_in(&message.document.stylesheet) {
        return as_sent(TransformOutcome::SenderDeclaredTheirOwn);
    }
    // L-9 and L-58 are over the message, so what both attempts cost is one sum.
    let mut budget = Budget::default();
    let darkened = darken(message, increased_contrast, &mut budget).and_then(|darkened| {
        if darkened.reads_where_it_did {
            return Ok(darkened.shown);
        }
        // Refused by a bound or with other addresses to fetch, it is not this message.
        let without = sanitize_without_page(source)
            .ok()
            .filter(|without| without.positions == message.sanitized.positions)
            .ok_or(TransformOutcome::CssRefused)?;
        let plainer = plainer.get_or_init(|| Message::new(without));
        darken(plainer, increased_contrast, &mut budget).map(|darkened| darkened.shown)
    });
    darkened.unwrap_or_else(as_sent)
}

struct Darkened<'a> {
    shown: Shown<'a>,
    /// See [`canvas::Adapted`].
    reads_where_it_did: bool,
}

/// Resolve the cascade and transform what it resolves to. The error is why there is no dark page.
fn darken<'a>(
    message: &'a Message,
    increased_contrast: bool,
    budget: &mut Budget,
) -> Result<Darkened<'a>, TransformOutcome> {
    let document = &message.document;
    let css = &document.stylesheet;
    // Q-15's assumption: the body view is pinned to a fixed layout width, so the resolved
    // cascade does not depend on a viewport the transform cannot see. It is also D-50's
    // stated retreat if the non-script height mechanism fails, so one mechanism serves both.
    let sheet = Stylesheet::parse(css, Viewport::default(), budget)?;
    let elements: Vec<CascadeElement<'_>> = document.elements.iter().map(CascadeElement).collect();
    let inline: Vec<Option<&str>> = document
        .elements
        .iter()
        .map(|e| e.inline_style.as_deref())
        .collect();
    let computed = resolve(&sheet, &inline, &elements, budget)?;

    let transformed = match run(css, true, increased_contrast, &computed, budget) {
        Ok(transformed) => transformed,
        Err(Skipped::TooMuchWork) => return Err(TransformOutcome::CssRefused),
        Err(Skipped::SenderDeclaredDarkMode) => {
            return Err(TransformOutcome::SenderDeclaredTheirOwn);
        }
        Err(Skipped::NotEnabled) => return Err(TransformOutcome::NotRequested),
    };
    let adapted = canvas::adapt(
        message.sanitized.page,
        &document.elements,
        &computed,
        transformed.overrides,
        sift_css::colour::contrast_threshold(increased_contrast),
        budget,
    )?;
    // A colour of the sender's on a part of an element that no rule of Sift's can name would be
    // shown as it is, and cannot be checked.
    let unrepaired = adapted.unrepaired + usize::from(sheet.colours_an_unnamed_part());
    if unrepaired > 0 {
        return Err(TransformOutcome::Withheld { unrepaired });
    }
    let shown = Shown {
        message,
        outcome: TransformOutcome::Ran {
            overrides: adapted.overrides.len(),
        },
        applied: Applied::new(&adapted.overrides, &document.elements, &sheet),
        canvas: adapted.canvas,
    };
    Ok(Darkened {
        shown,
        reads_where_it_did: adapted.reads_where_it_did,
    })
}

/// The cascade's element view over a read-back document.
struct CascadeElement<'a>(&'a sift_sanitize::document::Element);

impl sift_css::selector::Element for CascadeElement<'_> {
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
