//! Stage 2 over a provider's structure: the part to render, or the state in its place.

use sift_mime::select::{PartDescriptor, Scheme, Sealed, Wrapper};

/// Why a message with neither a body part nor an event to show does not open.
pub(super) const NOTHING_TO_RENDER: &str = "this message carries no renderable part";

/// Stage 2, or D-39's state where the message is sealed.
///
/// `fetch` reads one part's bytes. It is called for the body chosen, for the S/MIME part whose
/// wrapper must be told apart, or — only where a sealed part sits beside a body described with
/// no size — for that body and then the S/MIME part. Never for anything else.
///
/// A sealed message is handed to the pipeline as an empty plain-text body rather than refused,
/// so it still gets a document and a token: the reader's lifetime is the same for every
/// message, and nothing of the ciphertext is rendered as text, which D-39 rejects.
pub(crate) fn select_or_seal(
    parts: &[PartDescriptor],
    mut fetch: impl FnMut(&str) -> Result<Vec<u8>, String>,
) -> Result<(sift_pipeline::Selected, Option<Sealed>), String> {
    let empty = |reason: &str| sift_pipeline::Selected {
        html: None,
        text: Some(String::new()),
        reason: Some(reason.to_owned()),
    };
    let seal = |fetch: &mut dyn FnMut(&str) -> Result<Vec<u8>, String>,
                part: &PartDescriptor,
                scheme: Scheme| {
        let wrapper = match scheme {
            // Unread means encrypted — `pkcs7_wrapper`'s own rule for bytes it cannot place.
            // A part that cannot be fetched (L-13, a transport failure) is still the message's
            // sealed content, and D-39's state says more than "could not be displayed".
            Scheme::Smime => fetch(&part.id).map_or(Wrapper::Encrypted, |bytes| {
                sift_mime::select::pkcs7_wrapper(&bytes)
            }),
            Scheme::OpenPgp => Wrapper::Encrypted,
        };
        (empty("Sealed"), Some(Sealed { scheme, wrapper }))
    };
    let candidate = sift_mime::select::sealed_part(parts);
    // A body described with no size is one a provider offers whatever the message holds;
    // beside a sealed candidate, whether it is empty decides, and only reading it says.
    let unsized_body = parts.iter().any(|p| p.is_body() && p.size == 0);
    if let Some((part, scheme)) = candidate
        && !unsized_body
    {
        return Ok(seal(&mut fetch, part, scheme));
    }

    // Stage 2: HTML preferred, plain text as the fallback, and plain text where the HTML
    // exceeds L-1 — which rejects rather than truncating.
    let Some(chosen) = sift_mime::select::choose(parts) else {
        // An invitation may be its calendar part and nothing else. Its body is empty and its
        // summary is what there is to show; the caller refuses it where there is no summary.
        // A body that is there and past L-1 is not that: an empty one in its place would say
        // nothing was withheld.
        return if !has_body(parts) && sift_mime::calendar::calendar_part(parts).is_some() {
            Ok((empty("CalendarOnly"), None))
        } else {
            Err(NOTHING_TO_RENDER.to_owned())
        };
    };
    let text = match fetch(&chosen.part) {
        Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
        Err(_) if candidate.is_some() => String::new(),
        Err(error) => return Err(error),
    };
    if let Some((part, scheme)) = candidate
        && sift_mime::select::is_blank(&text, chosen.is_html)
    {
        return Ok(seal(&mut fetch, part, scheme));
    }
    let armored = if chosen.is_html {
        sift_mime::select::is_armored_html(&text)
    } else {
        sift_mime::select::is_armored_message(&text)
    };
    if armored {
        return Ok((
            empty("Sealed"),
            Some(Sealed {
                scheme: Scheme::OpenPgp,
                wrapper: Wrapper::Encrypted,
            }),
        ));
    }
    Ok((
        sift_pipeline::Selected {
            html: chosen.is_html.then(|| text.clone()),
            text: (!chosen.is_html).then_some(text),
            reason: Some(format!("{:?}", chosen.reason)),
        },
        None,
    ))
}

/// Whether an unsealed message has no body part at all, so its event is all it could show.
pub(crate) fn nothing_but_an_event(parts: &[PartDescriptor], sealed: Option<Sealed>) -> bool {
    sealed.is_none() && !has_body(parts)
}

/// Whether the structure lists body content at all, whether or not it is small enough to render.
fn has_body(parts: &[PartDescriptor]) -> bool {
    parts.iter().any(PartDescriptor::is_body)
}
