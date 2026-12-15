//! The refusal side of the request path: checks 2 to 6, and the bounds they hold a position to.

use super::{Document, Position, Reason};
use sift_block::engine::{Authority, Decision};
use sift_block::heuristic::{self, Candidate};
use sift_block::origin::Infrastructure;
use sift_foundation::limits::{
    L10_IMAGE_BYTES, L11_DECODE_PIXELS, L12_RASTER_PIXELS, L13_FETCH_BYTES,
};

/// The broker-wide state checks 3 to 5 read.
pub(super) struct Gate<'a> {
    pub(super) tier_permits_fetch: bool,
    pub(super) allowed_origins: &'a [(String, String)],
    pub(super) authority: &'a Authority,
    pub(super) infrastructure: &'a Infrastructure,
}

/// Checks 2 through 6 of [`Broker::answer`](super::Broker::answer): why this position is
/// refused, or `None`.
///
/// The order is the design. Bounds **before any decoder is handed bytes**, then policy, then
/// the sender, then the authority, then the heuristics — which run whether or not a list
/// matched, because public lists cover email tracking poorly.
pub(super) fn refusal(
    gate: &Gate<'_>,
    document: &Document,
    position: &Position,
    transferred: Option<u64>,
) -> Option<Reason> {
    // 2. Bounded means bounded **before the decode, not during it**. A decode bomb is a
    //    denial of service under NFR-19, and checking dimensions after handing bytes to a
    //    decoder is checking them too late.
    if let Some(bound) = exceeds_a_bound(position, transferred) {
        return Some(Reason::Bounds(bound));
    }

    // 3. May it be fetched now? The tier's answer does not depend on the message.
    if !gate.tier_permits_fetch {
        return Some(Reason::NetworkPolicy);
    }
    //    And the account's own pause, which the tier does not see.
    if document.held {
        return Some(Reason::Paused);
    }

    // 4. Has the user allowed this sender? Remote content is blocked **by default**.
    // **A durable allowance is matched only for an origin that could have earned one.**
    // Without the second condition a `From:` header alone matches a domain the user
    // granted on an attested message, so a spoof inherits the real sender's allowances —
    // which is the property `Origin` exists to hold and states in its own header.
    let allowed = document.allowed_once
        || (document.origin.can_carry_a_durable_allowance()
            && document.origin.domain().is_some_and(|d| {
                let d = d.to_ascii_lowercase();
                gate.allowed_origins
                    .iter()
                    .any(|(scope, key)| scope == &document.scope && key == &d)
            }));
    let first_party = gate
        .infrastructure
        .is_first_party(&document.origin, host_of(&position.url));
    if !allowed && !first_party {
        return Some(Reason::NotAllowedBySender);
    }

    // 5. The authority. An absent one denies, and names the shed rather than a rule.
    let source = document.origin.domain().unwrap_or("invalid.");
    match gate
        .authority
        .decide(&position.url, source, &position.request_type)
    {
        Decision::AbsentAuthority => return Some(Reason::Shed),
        d if !d.permits_fetch() => return Some(Reason::Rule(describe(&d))),
        _ => {}
    }

    // 6. FR-29's heuristics, independent of filter-list coverage.
    let findings = heuristic::examine(
        &Candidate {
            url: &position.url,
            declared_width: position.declared_width,
            declared_height: position.declared_height,
            style: position.style.as_deref(),
            alt: position.alt.as_deref(),
            in_zero_height_container: position.in_zero_height_container,
        },
        &document.origin,
    );
    if !findings.is_empty() {
        return Some(Reason::Heuristic(findings));
    }
    None
}

/// Every bound checked before a decoder sees a byte.
fn exceeds_a_bound(position: &Position, transferred: Option<u64>) -> Option<&'static str> {
    // L-10 is checked against the declared length **and** enforced against the transferred
    // length, because a sender controls both and a small declaration with a large body is
    // the obvious way around a declared-length check.
    if position
        .declared_length
        .is_some_and(|n| n > L10_IMAGE_BYTES)
        || transferred.is_some_and(|n| n > L10_IMAGE_BYTES)
    {
        return Some("L-10 image bytes");
    }
    if position
        .declared_length
        .is_some_and(|n| n > L13_FETCH_BYTES)
        || transferred.is_some_and(|n| n > L13_FETCH_BYTES)
    {
        return Some("L-13 single fetch without confirmation");
    }
    // L-11 is the decode-bomb bound, checked against the **declared dimensions in the
    // container** before any decoder runs.
    if position
        .declared_pixels
        .is_some_and(|p| p > L11_DECODE_PIXELS)
    {
        return Some("L-11 decoded pixels");
    }
    if let (Some(w), Some(h)) = (position.declared_width, position.declared_height)
        && u64::from(w) * u64::from(h) > L12_RASTER_PIXELS
    {
        return Some("L-12 rasterized pixels");
    }
    None
}

/// The bound a count of bytes actually received breaks, if any.
///
/// The transferred half of [`exceeds_a_bound`], in the same order, for a fetch that counts
/// as it streams: a sender controls the declaration and the body both, so what arrives is
/// held to the bound whatever was declared.
pub(crate) const fn transferred_bound(received: u64) -> Option<&'static str> {
    if received > L10_IMAGE_BYTES {
        return Some("L-10 image bytes");
    }
    if received > L13_FETCH_BYTES {
        return Some("L-13 single fetch without confirmation");
    }
    None
}

fn describe(decision: &Decision) -> String {
    match decision {
        Decision::Agreed(v) => format!("authority and backstop agreed: {v:?}"),
        Decision::Disagreed {
            authority,
            backstop,
        } => {
            // Surfaced rather than silently resolved — D-10 requires the debug view show it.
            format!("layers disagreed: authority {authority:?}, backstop {backstop:?}")
        }
        Decision::AbsentAuthority => "no authority loaded".to_owned(),
    }
}

fn host_of(url: &str) -> &str {
    url.split("://")
        .nth(1)
        .unwrap_or(url)
        .split('/')
        .next()
        .unwrap_or("")
}
