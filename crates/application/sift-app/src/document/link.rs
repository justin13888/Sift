//! A document's links, and a withheld resource's reason, in the reader's terms.

use super::*;

impl Link {
    /// The presentation-facing form of a destination the block layer resolved.
    pub(super) fn of(destination: &sift_block::link::Destination) -> Self {
        Self {
            displayed: destination.display.clone(),
            target: destination.resolved.clone(),
            wrapper: destination.wrapper.clone(),
            needs_a_mail_handler: destination.needs_a_mail_handler,
        }
    }
}

/// Name a refusal in the words that are true of it.
///
/// The shed is not "blocked by a rule" — no rule ran. Saying so is the difference between a
/// user believing a filter list caught something and knowing that Sift withheld it because it
/// had nothing to decide with.
///
/// **With the authority absent, a sender refusal is reported as the shed**, because that is
/// the answer that stays true after the user acts: allowing the sender would still fetch
/// nothing, and a reason that invites a click which cannot help is the complaint FR-8's
/// button was built to answer.
///
/// **Every sentence is in the reader's terms** (failure-model: a notice names its cause in
/// the user's terms). The layer verdicts, the heuristic evidence, and the limits-register
/// identifier belong to FR-33's debug view, not here: a reader cannot act on
/// "authority and backstop agreed: Block", and a `Debug` dump of findings is not a cause.
pub(super) fn describe(reason: &Reason, authority_loaded: bool) -> String {
    match reason {
        Reason::Shed => SHED.to_owned(),
        Reason::NotAllowedBySender if !authority_loaded => SHED.to_owned(),
        Reason::NotAllowedBySender => "remote content is blocked until you allow it".to_owned(),
        Reason::Rule(_) => "a filter list identifies this address as a tracker".to_owned(),
        Reason::Heuristic(findings) => {
            let signs: Vec<&str> = findings.iter().map(|f| f.reason.name()).collect();
            if signs.is_empty() {
                "it looks like a tracker".to_owned()
            } else {
                format!("it looks like a tracker: {}", signs.join(", "))
            }
        }
        Reason::NetworkPolicy => "the current network policy allows no fetches".to_owned(),
        Reason::Paused => "syncing is paused for this account, so nothing is fetched".to_owned(),
        Reason::Bounds(bound) if bound.starts_with("L-11") || bound.starts_with("L-12") => {
            "the image's dimensions are larger than Sift will decode".to_owned()
        }
        Reason::Bounds(_) => "the image is larger than Sift will load".to_owned(),
        Reason::Validation(_) => "it is not an image format Sift will display".to_owned(),
    }
}

/// FR-33's reason when D-10's authority is absent.
const SHED: &str = "no filter list is loaded, so nothing is fetched";

/// FR-42 — the unsubscribe destination a message declares, recovered from what is renderable.
///
/// **The header form is the authoritative one and is not available here yet**: `List-Unsubscribe`
/// is a header, and the envelope Sift stores does not carry it. Until it does, this recovers the
/// in-body form, which is what most senders provide anyway and is the one a person actually
/// clicks. When the header arrives it takes precedence and this becomes the fallback.
///
/// Matching is on the address rather than on link text because link text is the sender's, and a
/// sender who wants a click will label anything "unsubscribe".
pub(super) fn unsubscribe_among(links: &[Link]) -> Option<Link> {
    links
        .iter()
        .find(|l| {
            let target = l.target.to_ascii_lowercase();
            target.contains("unsubscribe")
                || target.contains("optout")
                || target.contains("opt-out")
                || (l.needs_a_mail_handler && target.contains("unsub"))
        })
        .cloned()
}
