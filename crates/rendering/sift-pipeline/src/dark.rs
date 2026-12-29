//! Stage 6: whether a message is shown dark, and with which of its sender's colours.
//!
//! D-27's steps 2 through 5, composed. **Honour the sender first and stop** (step 2), build the
//! colour graph from a resolved cascade rather than from the declarations an element wrote (step 3,
//! and the reason a cascade was needed at all — `color` is inherited), transform in a perceptual
//! space (step 4) and repair contrast (step 5, "the step separating usable from
//! technically-inverted") — against the ground each foreground actually sits on, the canvas
//! included, which is the contrast rule [`canvas`] owns.

use crate::TransformOutcome;
use crate::canvas::{self, Applied, Canvas, Painted};
use crate::page::{CascadeElement, Kept, Message, inline_styles, is_safe_dark};
use sift_css::cascade::{Stylesheet, Viewport, resolve};
use sift_css::transform::{Skipped, run};
use sift_css::work::Budget;

/// How stage 7 shows a message.
#[derive(Debug)]
pub(crate) struct Shown<'a> {
    /// The message that all the rest is for.
    pub message: &'a Message,
    pub outcome: TransformOutcome,
    pub applied: Applied<'a>,
    pub canvas: Canvas,
}

/// Choose how a message is shown, which is `plain` without the page its sender gave it.
///
/// On a dark page as on a light one, nothing that can be read without the page its sender gave it
/// is lost to that page. Where that cannot be had, or cannot be said, it goes dark without (D-157).
pub(crate) fn dark_transform<'a>(
    plain: &'a Message,
    kept: Option<&'a mut Kept>,
    enabled: bool,
    increased_contrast: bool,
) -> Shown<'a> {
    let (light, lines, budget) = match kept {
        Some(kept) => (&kept.message, Some(&kept.lines), &mut kept.budget),
        None => (plain, None, &mut Budget::default()),
    };
    // The system's page for a sender who declared their own dark mode whether or not the
    // reader asked for dark: the view evaluates their scheme query against the system
    // either way, and their dark rules expect a dark page under them.
    let as_sent = |outcome| Shown {
        message: light,
        outcome,
        applied: Applied::default(),
        canvas: Canvas::as_sent(light.page, &light.document.stylesheet),
    };
    if !enabled {
        return as_sent(TransformOutcome::NotRequested);
    }
    // FR-32 is read off the **sanitized** stylesheet rather than the sender's. Honouring a
    // declaration that did not survive would leave the message untransformed for a reason
    // nothing in it explains.
    if sift_sanitize::transform_input_declares_dark_mode_in(&light.document.stylesheet) {
        return as_sent(TransformOutcome::SenderDeclaredTheirOwn);
    }
    // What the page costs is counted apart, so that it is never why there is no dark page at all.
    let without = match darken(plain, increased_contrast, &mut Budget::default()) {
        Ok(without) => without,
        Err(outcome) => return as_sent(outcome),
    };
    let Some(lines) = lines else {
        return without.shown;
    };
    budget.read_again();
    let with = darken(light, increased_contrast, budget).ok();
    let with = with.filter(|with| {
        with.reads_where_it_did
            && is_safe_dark(
                (&plain.document, &without.painted),
                (&light.document, &with.painted),
                lines,
                budget,
            )
            .unwrap_or(false)
    });
    with.unwrap_or(without).shown
}

struct Darkened<'a> {
    shown: Shown<'a>,
    painted: Vec<Painted>,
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
    let computed = resolve(&sheet, &inline_styles(document), &elements, budget)?;

    let transformed = match run(css, true, increased_contrast, &computed, budget) {
        Ok(transformed) => transformed,
        Err(Skipped::TooMuchWork) => return Err(TransformOutcome::CssRefused),
        Err(Skipped::SenderDeclaredDarkMode) => {
            return Err(TransformOutcome::SenderDeclaredTheirOwn);
        }
        Err(Skipped::NotEnabled) => return Err(TransformOutcome::NotRequested),
    };
    let adapted = canvas::adapt(
        message.page,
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
        painted: adapted.painted,
        reads_where_it_did: adapted.reads_where_it_did,
    })
}
