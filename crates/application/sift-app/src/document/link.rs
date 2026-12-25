//! A document's links, where it says to unsubscribe, and a withheld resource's reason, in the
//! reader's terms.

use sift_foundation::destination::{Scheme as Protocol, reach};

use super::*;

/// The presentation-facing form of an address the sender wrote — FR-30, for every address a
/// person is asked to open.
pub(super) fn shown(address: &str) -> Link {
    let destination = sift_block::link::unwrap(address, sift_block::link::bundled_removals());
    Link {
        displayed: destination.display,
        target: destination.resolved,
        wrapper: destination.wrapper,
        needs_a_mail_handler: destination.needs_a_mail_handler,
    }
}

/// An address in a message can carry a token that names its recipient, so a `Debug` dump, which
/// a log or a panic can print, says only what kind of link it is.
impl core::fmt::Debug for Link {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Link")
            .field("wrapped", &self.wrapper.is_some())
            .field("needs_a_mail_handler", &self.needs_a_mail_handler)
            .finish_non_exhaustive()
    }
}

/// FR-42's destination, and what its confirmation has to say of it — D-138.
#[derive(Clone, PartialEq, Eq)]
pub struct Unsubscribe {
    pub link: Link,
    /// The host the address names, alone and marked as FR-30 marks it, because an address with
    /// a long path hides it.
    pub host: String,
    /// The address is `http`, so others on the network can read it.
    pub unencrypted: bool,
    /// FR-28 attests nobody as the message's sender, so opening the address may only tell a
    /// stranger that this one is in use.
    pub unattested: bool,
}

impl Unsubscribe {
    /// `link` as a destination, or `None` where it goes nowhere Sift will offer.
    pub(super) fn at(link: Link, unattested: bool) -> Option<Self> {
        let reach = reach(&link.target)?;
        Some(Self {
            link,
            host: sift_block::link::display_host(&reach.host),
            unencrypted: reach.scheme == Protocol::Http,
            unattested,
        })
    }
}

impl core::fmt::Debug for Unsubscribe {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Unsubscribe")
            .field("link", &self.link)
            .field("unencrypted", &self.unencrypted)
            .field("unattested", &self.unattested)
            .finish_non_exhaustive()
    }
}

impl Document {
    /// What this document offers once `known` is: the header's destination where the message
    /// turned out to declare one, and the body's guess where it does not — either judged by the
    /// sender's origin as it is now.
    #[must_use]
    pub fn reconsidered(&self, known: &crate::body::Reconsidered) -> Option<Unsubscribe> {
        known.unsubscribe.clone().or_else(|| {
            let offered = self.unsubscribe.clone()?;
            Some(Unsubscribe {
                unattested: !known.may_always_allow,
                ..offered
            })
        })
    }
}

/// The address `id`'s stored header declares, where one was read.
pub(super) fn declared_destination(account: &crate::OpenAccount, id: LocalId) -> Option<String> {
    sift_sync::ingest::declared_unsubscribe(&account.store.store, id)
        .ok()
        .flatten()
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

/// FR-42 — an unsubscribe destination guessed from the body's links, for a message whose header
/// declares none.
///
/// Matching is on the address rather than on link text because link text is the sender's, and a
/// sender who wants a click will label anything "unsubscribe". A match that goes nowhere Sift
/// will offer — a telephone number, a host with two readings — is passed over for the next.
pub(super) fn unsubscribe_among(links: &[Link], unattested: bool) -> Option<Unsubscribe> {
    links
        .iter()
        .filter(|l| {
            let target = l.target.to_ascii_lowercase();
            target.contains("unsubscribe")
                || target.contains("optout")
                || target.contains("opt-out")
                || (l.needs_a_mail_handler && target.contains("unsub"))
        })
        .find_map(|l| Unsubscribe::at(l.clone(), unattested))
}
