//! Between the stages that need only the message and the two that need the application.
//!
//! Stages 3, 6 and 7 read the body and two display preferences, and take as long as the sender
//! made the message take. Stages 4 and 5 read the sender's origin, the filter engine and the
//! broker, and are short. [`prepare`](crate::prepare) does the first three and [`commit`] the
//! other two, so a caller whose application is behind a lock holds it for [`commit`] alone
//! (D-92, D-122).
//!
//! **A [`Prepared`] is not a document.** It carries no token and nothing in it can be fetched:
//! its addresses are still stage 3's placeholders, which the broker cannot parse. One that is
//! dropped has nothing to revoke, and N-1 is as it was before the message was prepared.

use sift_block::engine::{Authority, Decision};
use sift_broker::broker::Position;
use sift_sanitize::sanitize::{FetchingPosition, Removal};

use crate::{Canvas, Context, Rendered, TransformOutcome, bind};

/// A message through every stage that needs nothing of the application's.
#[derive(Debug, Clone)]
pub struct Prepared {
    /// The assembled page, its addresses still stage 3's placeholders.
    pub(crate) html: String,
    pub(crate) positions: Vec<FetchingPosition>,
    pub(crate) links: Vec<String>,
    pub(crate) removals: Vec<Removal>,
    pub(crate) transform: TransformOutcome,
    pub(crate) canvas: Canvas,
    pub(crate) text: String,
}

impl Prepared {
    /// Every fetching position, in document order, as [`Rendered::positions`] will have them.
    #[must_use]
    pub fn positions(&self) -> &[FetchingPosition] {
        &self.positions
    }

    /// Navigation targets, as [`Rendered::links`] will have them.
    #[must_use]
    pub fn links(&self) -> &[String] {
        &self.links
    }

    /// The text a reader sees, as [`Rendered::text`] will have it.
    #[must_use]
    pub fn text(&self) -> &str {
        &self.text
    }
}

/// Stages 4 and 5: what the filter says of each position, and the document's token over all of
/// them. **The only step that makes a live document**, so what it is given is a message somebody
/// still wants.
pub fn commit(prepared: Prepared, context: &mut Context<'_>) -> Rendered {
    let Prepared {
        html,
        positions,
        links,
        removals,
        transform,
        canvas,
        text,
    } = prepared;

    // ---- 4. Cosmetic filter, on structure that can now be trusted.
    let source_domain = context.origin.domain().unwrap_or("").to_owned();
    let verdicts: Vec<Decision> = positions
        .iter()
        .map(|p| decide(context.blocker, &p.original, &source_domain))
        .collect();

    // ---- 5. Bind. D-90: the token is minted per *document*, and every address put under it.
    let registered: Vec<Position> = positions
        .iter()
        .map(|p| Position {
            url: p.original.clone(),
            declared_length: None,
            declared_width: p.width,
            declared_height: p.height,
            declared_pixels: None,
            style: p.style.clone(),
            alt: p.alt.clone(),
            // Not known without layout; FR-29's other three heuristics carry this case.
            in_zero_height_container: false,
            request_type: "image".to_owned(),
        })
        .collect();
    let token = context
        .broker
        .open_document(context.origin.clone(), registered);
    // Over the assembled page rather than the sanitized document: the canvas and the overrides
    // around it are Sift's own and hold no address, so the same ones are rewritten.
    let html = bind::bind(&html, &token, positions.len());

    Rendered {
        html,
        token,
        positions,
        verdicts,
        links,
        removals,
        stages: crate::STAGES[2..].to_vec(),
        transform,
        canvas,
        text,
    }
}

/// D-10: the filter engine is the authority, and **an absent authority denies**.
///
/// With no engine loaded every remote fetch is refused and the reason names the shed. It does
/// not fall through to the backstop, and it does not reload forty megabytes in response to a
/// pressure signal — the two failures the rule exists to prevent, and the second is worse
/// because it is a memory spike triggered by memory pressure.
fn decide(authority: Option<&Authority>, url: &str, source_domain: &str) -> Decision {
    match authority {
        Some(engine) => engine.decide(url, source_domain, "image"),
        None => Decision::AbsentAuthority,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Failure, Selected, prepare, render};
    use sift_block::origin::Origin;
    use sift_broker::broker::Broker;

    fn html(body: &str) -> Selected {
        Selected {
            html: Some(body.to_owned()),
            text: None,
            reason: None,
        }
    }

    fn context(broker: &mut Broker, dark: bool) -> Context<'_> {
        Context {
            origin: Origin::Null,
            blocker: None,
            dark,
            increased_contrast: false,
            broker,
        }
    }

    /// A message each stage has something to do to: two images, one of them condemned by its
    /// size, a colour the transform replaces, and one the sender marked important, which the
    /// page has to rewrite to be able to.
    const BUSY: &str = "<style>p{color:#111;background-color:#fff!important}</style>\
        <p style='color:#222!important'>x <a href='https://a.test/l'>go</a></p>\
        <img src='https://a.test/1.png'><img src='https://b.test/2.gif' width=1 height=1>\
        <pre>=\"sift-resource:/0\" as text</pre>";

    #[test]
    fn binding_the_assembled_page_is_binding_the_document_inside_it() {
        // What used to be bound was the sanitized document, before the page was put around it.
        let sanitized = sift_sanitize::sanitize::sanitize(BUSY).expect("sanitized");
        for dark in [false, true] {
            let prepared = prepare(&html(BUSY), dark, false, &|| false).expect("prepared");
            let unbound = prepared.html.clone();
            let mut broker = Broker::new();
            let bound = commit(prepared, &mut context(&mut broker, dark));

            let addresses = |html: &str| html.matches(bound.token.as_str()).count();
            let before = bind::bind(&sanitized.html, &bound.token, sanitized.positions.len());
            assert_eq!(addresses(&bound.html), addresses(&before), "dark: {dark}");
            assert_eq!(
                bound
                    .html
                    .replace(&format!("//{}/", bound.token.as_str()), "/"),
                unbound,
                "dark: {dark}"
            );
        }
    }

    #[test]
    fn a_prepared_message_has_no_live_document_until_it_is_committed() {
        let mut broker = Broker::new();
        let prepared = prepare(&html(BUSY), true, false, &|| false).expect("prepared");
        assert_eq!(prepared.positions().len(), 2);
        assert_eq!(prepared.links().len(), 1);
        assert_eq!(broker.live_documents(), 0);
        drop(prepared.clone());
        assert_eq!(broker.live_documents(), 0);

        let rendered = commit(prepared, &mut context(&mut broker, true));
        assert_eq!(broker.live_documents(), 1);
        assert!(rendered.html.contains(rendered.token.as_str()));
    }

    #[test]
    fn the_two_halves_are_the_whole() {
        for dark in [false, true] {
            let mut broker = Broker::new();
            let whole = render(&html(BUSY), &mut context(&mut broker, dark)).expect("rendered");
            let prepared = prepare(&html(BUSY), dark, false, &|| false).expect("prepared");
            let halves = commit(prepared, &mut context(&mut broker, dark));
            let without = |r: &Rendered| r.html.replace(r.token.as_str(), "");
            assert_eq!(without(&whole), without(&halves));
            assert_eq!(whole.verdicts, halves.verdicts);
            assert_eq!(whole.transform, halves.transform);
            assert_eq!(whole.text, halves.text);
        }
    }

    #[test]
    fn a_message_nobody_wants_any_more_is_given_up_between_two_stages() {
        // D-92: observed at a stage's boundary, so what is asked is asked once for each.
        for stop_at in 0..3 {
            let asked = std::cell::Cell::new(0);
            let given_up = prepare(&html(BUSY), true, false, &|| {
                asked.set(asked.get() + 1);
                asked.get() > stop_at
            });
            assert!(matches!(given_up, Err(Failure::Cancelled)), "{stop_at}");
            assert_eq!(asked.get(), stop_at + 1);
        }
    }
}
