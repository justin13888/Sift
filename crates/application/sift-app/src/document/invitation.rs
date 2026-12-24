//! FR-45 — the event an invitation describes, read beside the body and shown above it.

use sift_foundation::normalize;
use sift_foundation::state::ContentValue;
use sift_mime::calendar::{self, Invitation, Organizer};
/// What an invitation is, and when, as a shell's boundary reads them off a [`Summary`].
pub use sift_mime::calendar::{Kind, Moment};
use sift_mime::select::PartDescriptor;
use sift_provider::adapter::{Failure, RemoteMessageId};
use sift_provider::erased::{ErasedAdapter, ProviderError};

/// An invitation, ready for native chrome: every string normalized under NFR-54 and bounded
/// at L-25, as a subject is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Summary {
    pub kind: Kind,
    pub title: Option<ContentValue>,
    pub location: Option<ContentValue>,
    pub organizer_name: Option<ContentValue>,
    /// Shown beside the name rather than instead of it: the name is only the sender's claim.
    pub organizer_address: Option<ContentValue>,
    pub start: Option<When>,
    pub end: Option<When>,
    pub repeats: bool,
}

/// A [`Moment`], with its zone's name normalized.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct When {
    pub moment: Moment,
    pub zone: Option<ContentValue>,
}

impl Summary {
    pub(crate) fn of(invitation: &Invitation) -> Self {
        let when = |moment: &Option<Moment>| {
            moment.clone().map(|moment| When {
                zone: match &moment {
                    Moment::Local { zone, .. } => shown(zone.as_deref()),
                    Moment::Instant(_) | Moment::Day(_) => None,
                },
                moment,
            })
        };
        let Organizer { name, address } = &invitation.organizer;
        // A name that only repeats the address says nothing beside it.
        let name = name.as_ref().filter(|name| {
            address
                .as_ref()
                .is_none_or(|address| !address.eq_ignore_ascii_case(name.trim()))
        });
        Self {
            kind: invitation.kind,
            title: shown(invitation.title.as_deref()),
            location: shown(invitation.location.as_deref()),
            organizer_name: shown(name.map(String::as_str)),
            organizer_address: shown(address.as_deref()),
            start: when(&invitation.start),
            end: when(&invitation.end),
            repeats: invitation.repeats,
        }
    }
}

/// A sender's value as chrome may draw it, or nothing where normalization leaves nothing: a
/// value of control characters alone would otherwise be a label with no text.
fn shown(raw: Option<&str>) -> Option<ContentValue> {
    let raw = raw?;
    (!normalize::for_index(raw).trim().is_empty()).then(|| normalize::for_display(raw))
}

/// The provider half: the message's own calendar part where its structure lists one, and
/// otherwise whatever the adapter reads from the provider itself.
///
/// **Asked of the structure, never of the provider's name** (D-12): an adapter with nothing
/// of its own to add answers without a request.
pub(crate) fn read(
    adapter: &dyn ErasedAdapter,
    remote: &RemoteMessageId,
    parts: &[PartDescriptor],
) -> Result<Option<Invitation>, ProviderError> {
    if let Some(part) = calendar::calendar_part(parts)
        && let Some(found) = calendar::parse(&adapter.fetch_part(remote, &part.id)?)
    {
        return Ok(Some(found));
    }
    adapter.invitation(remote)
}

/// Whether a failed read is worth making again: one a later open may not repeat. Anything
/// else is the provider's settled answer, and is kept as *no invitation* so that a message it
/// will never describe is still cached.
pub(crate) const fn passing(failure: Failure) -> bool {
    !matches!(failure, Failure::Permanent)
}

#[cfg(test)]
mod tests;
