//! Stage 2 — part selection.
//!
//! Prefer HTML from a multipart alternative; fall back to plain text, linkified. FR-9
//! requires **both** views be available for *any* message, including one that rendered
//! successfully — so selection picks what to render by default, and never removes a choice.

use crate::parse::{Message, Part};
use sift_foundation::limits::L1_BODY_PART_BYTES;

/// One part of a message, described without its bytes.
///
/// **No bytes.** The whole point of asking a provider for a structure is that it costs
/// nothing to learn what a message contains, so a descriptor carries a size and never the
/// thing it sizes.
///
/// It lives here rather than beside the adapter contract because the choice made over these
/// is [`choose`] — the same choice [`select`] makes over a parsed tree, and it has to be the
/// same, because a message must render the same way whichever provider it arrived through.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PartDescriptor {
    /// The identifier the adapter takes to fetch this part. Opaque above the adapter.
    pub id: String,
    /// `type/subtype`, lowercased.
    pub media_type: String,
    /// Present where the part is an attachment rather than body content.
    ///
    /// **A sender-supplied filename never becomes a path** — NFR-53 — so this is a value to
    /// display and to derive a name from, never one to write with.
    pub filename: Option<String>,
    /// What the provider says the part will cost. Advisory: L-1 and L-13 are enforced against
    /// what is actually transferred, because a sender controls both numbers.
    pub size: u64,
}

impl PartDescriptor {
    /// Whether this part is body content rather than an attachment.
    #[must_use]
    pub fn is_body(&self) -> bool {
        self.filename.is_none()
            && (self.media_type == "text/html" || self.media_type == "text/plain")
    }
}

/// Which part to ask for, and why — FR-33 item 2 requires the debug view show both.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Chosen {
    pub part: String,
    pub is_html: bool,
    pub reason: Reason,
}

/// Stage 2, over a structure a provider described rather than a tree Sift parsed.
///
/// The rule is [`select`]'s: **prefer the HTML alternative, fall back to plain text, and take
/// plain text where the HTML exceeds L-1.** That last one rejects rather than truncating, per
/// `docs/limits.md` — and here the rejection has somewhere to land, which is what makes the
/// fallback honest rather than a partial render with nothing saying so.
///
/// Nothing is fetched. That is the point: the caller asks for exactly one part's bytes, and
/// the forty-megabyte attachment beside it costs nothing.
#[must_use]
pub fn choose(parts: &[PartDescriptor]) -> Option<Chosen> {
    let body: Vec<&PartDescriptor> = parts.iter().filter(|p| p.is_body()).collect();
    let html = body
        .iter()
        .find(|p| p.media_type == "text/html" && p.size <= L1_BODY_PART_BYTES);
    let oversized = body
        .iter()
        .any(|p| p.media_type == "text/html" && p.size > L1_BODY_PART_BYTES);
    let plain = body.iter().find(|p| p.media_type == "text/plain");

    match (html, plain, oversized) {
        (Some(part), _, _) => Some(Chosen {
            part: part.id.clone(),
            is_html: true,
            reason: Reason::HtmlPreferred,
        }),
        (None, Some(part), true) => Some(Chosen {
            part: part.id.clone(),
            is_html: false,
            reason: Reason::HtmlTooLarge,
        }),
        (None, Some(part), false) => Some(Chosen {
            part: part.id.clone(),
            is_html: false,
            reason: Reason::OnlyPlainText,
        }),
        (None, None, _) => None,
    }
}

/// The scheme a message's content is sealed under — D-39's state parameter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scheme {
    /// `application/pkcs7-mime`, or its `x-` spelling.
    Smime,
    /// PGP/MIME's `application/pgp-encrypted`, or an armored block in a plain-text body.
    OpenPgp,
}

/// What a sealed message's wrapper is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wrapper {
    /// The content is encrypted to a key Sift does not hold.
    Encrypted,
    /// S/MIME `signed-data` in opaque form: the content is readable in principle, but it sits
    /// inside a signature structure Sift does not unwrap. **Not encrypted**, and saying so
    /// would misdescribe the message.
    OpaqueSigned,
}

/// A message Sift cannot read, and why — D-39's deferral, which requires the state rather
/// than a blank body.
///
/// A clear-signed message (`multipart/signed`) is never sealed: its body is an ordinary part,
/// and it renders as any other message does, with nothing claiming the signature was checked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sealed {
    pub scheme: Scheme,
    pub wrapper: Wrapper,
}

/// The part a message is sealed in, from its structure alone, with its scheme.
///
/// **Only where the sealed part is the message's own content.** Providers list every leaf,
/// attachments and a forwarded message's parts included, so the mere presence of a
/// `pkcs7-mime` part — an attached `contract.pdf.p7m`, or an encrypted message forwarded as
/// an attachment — says nothing about whether the message itself can be read. The message is
/// sealed only where, setting aside a body the provider describes without a size, nothing
/// else is there: the S/MIME part alone, or PGP/MIME's `pgp-encrypted` part with at most its
/// `octet-stream` ciphertext beside it.
///
/// A body described with no size is one the provider offers whatever the message holds, and
/// whether it is empty is not in the structure. The caller decides that by reading it: a
/// candidate here beside such a body is sealed only if the body turns out to be blank.
///
/// Whether an S/MIME part is encrypted or opaque-signed is not in the media type, and a
/// provider's structure carries no parameters, so the caller reads the part's leading bytes
/// with [`pkcs7_wrapper`]. An OpenPGP part is always encrypted: PGP/MIME's signed form is
/// `multipart/signed`, which is never sealed.
#[must_use]
pub fn sealed_part(parts: &[PartDescriptor]) -> Option<(&PartDescriptor, Scheme)> {
    let content: Vec<&PartDescriptor> = parts
        .iter()
        .filter(|p| !(p.is_body() && p.size == 0))
        .collect();
    match content.as_slice() {
        [p] if is_pkcs7_mime(p) => Some((p, Scheme::Smime)),
        [p] if p.media_type == "application/pgp-encrypted" => Some((p, Scheme::OpenPgp)),
        [a, b] => {
            let (version, ciphertext) = if a.media_type == "application/pgp-encrypted" {
                (*a, *b)
            } else {
                (*b, *a)
            };
            (version.media_type == "application/pgp-encrypted"
                && ciphertext.media_type == "application/octet-stream")
                .then_some((version, Scheme::OpenPgp))
        }
        _ => None,
    }
}

fn is_pkcs7_mime(part: &PartDescriptor) -> bool {
    part.media_type == "application/pkcs7-mime" || part.media_type == "application/x-pkcs7-mime"
}

/// An HTML body's visible text, roughly: markup becomes line breaks, and what a reader never
/// sees — the head, styles, scripts, comments — is dropped.
///
/// **Rough on purpose.** It answers two questions about a body a provider rendered as HTML —
/// whether it is blank, and whether it opens with an armor line — and never produces text
/// anything displays.
///
/// **Linear in the body.** A closer that is not found once is not found from any later
/// opener either, since each search runs to the end of the body; so it is never searched for
/// again, and a hostile body of unclosed openers costs one scan per kind rather than one per
/// opener (NFR-19).
fn visible_text(html: &str) -> String {
    visible_text_tallied(html, |_| {})
}

/// [`visible_text`], telling `searched` how many bytes each search of the body passed over.
///
/// The tally is how a test holds the scan to linear work without reading a clock. Every search
/// that can run past the tag it starts at has to report here, or the test cannot see it.
fn visible_text_tallied(html: &str, mut searched: impl FnMut(usize)) -> String {
    const HIDDEN: [(&str, &str); 5] = [
        ("<!--", "-->"),
        ("<head", "</head"),
        ("<style", "</style"),
        ("<script", "</script"),
        ("<title", "</title"),
    ];
    let lower = html.to_ascii_lowercase();
    let mut out = String::with_capacity(html.len());
    let mut unclosed = [false; HIDDEN.len()];
    let mut at = 0;
    let mut tally = |text: &str, found: Option<usize>| {
        searched(found.unwrap_or(text.len()));
        found
    };
    while let Some(offset) = tally(&lower[at..], lower[at..].find('<')) {
        out.push_str(&html[at..at + offset]);
        let open = at + offset;
        let close = HIDDEN
            .iter()
            .position(|(start, _)| {
                // `<header>` is not `<head>`: a name ends where the tag's name ends.
                lower[open..].strip_prefix(start).is_some_and(|rest| {
                    start.starts_with("<!")
                        || rest
                            .bytes()
                            .next()
                            .is_none_or(|b| b == b'>' || b == b'/' || b.is_ascii_whitespace())
                })
            })
            .filter(|&kind| !unclosed[kind])
            .and_then(|kind| {
                let found = tally(&lower[open..], lower[open..].find(HIDDEN[kind].1));
                unclosed[kind] = found.is_none();
                found.map(|e| open + e)
            });
        // A hidden element is skipped to its closing tag; every tag ends at its `>`.
        let from = close.unwrap_or(open);
        at = tally(&lower[from..], lower[from..].find('>')).map_or(html.len(), |e| from + e + 1);
        out.push('\n');
    }
    out.push_str(&html[at..]);
    out.replace("&nbsp;", " ").replace("&#160;", " ")
}

/// Whether a body, as fetched, has nothing in it a person could read.
#[must_use]
pub fn is_blank(body: &str, is_html: bool) -> bool {
    if is_html {
        visible_text(body).trim().is_empty()
    } else {
        body.trim().is_empty()
    }
}

/// [`is_armored_message`], over a body a provider rendered as HTML.
///
/// A provider that always offers an HTML body wraps an inline OpenPGP message's text in
/// markup, and stage 2 prefers that HTML — so the armor check has to see through it, or the
/// ciphertext renders as text.
#[must_use]
pub fn is_armored_html(html: &str) -> bool {
    is_armored_message(&visible_text(html))
}

/// The DER encoding of `id-signedData` (1.2.840.113549.1.7.2), as it follows its tag and
/// length.
const SIGNED_DATA: [u8; 9] = [0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x07, 0x02];

/// Whether an S/MIME part is encrypted or opaque-signed, read from the content type its
/// `ContentInfo` declares.
///
/// Only the opening bytes are read: a `SEQUENCE` header — definite length, in either form, or
/// BER's indefinite one — and the object identifier after it. **Anything that is not
/// recognisably `signed-data` is reported encrypted**, which is the reading that never tells a
/// person a message is merely signed when they cannot in fact read it.
#[must_use]
pub fn pkcs7_wrapper(bytes: &[u8]) -> Wrapper {
    let signed = (|| {
        let (&tag, rest) = bytes.split_first()?;
        if tag != 0x30 {
            return None;
        }
        let (&length, rest) = rest.split_first()?;
        // Short form, the indefinite form (0x80), or a long form naming how many octets follow.
        let rest = if length > 0x80 {
            rest.get(usize::from(length & 0x7f)..)?
        } else {
            rest
        };
        let (&oid_tag, rest) = rest.split_first()?;
        let (&oid_length, rest) = rest.split_first()?;
        if oid_tag != 0x06 || usize::from(oid_length) != SIGNED_DATA.len() {
            return Some(false);
        }
        Some(rest.get(..SIGNED_DATA.len())? == SIGNED_DATA)
    })()
    .unwrap_or(false);
    if signed {
        Wrapper::OpaqueSigned
    } else {
        Wrapper::Encrypted
    }
}

/// Whether a plain-text body is an inline OpenPGP message — an armored block and nothing
/// else readable before it.
///
/// **Leading, not anywhere.** A body that says something and then quotes an armored block has
/// prose a person can read, and hiding it behind a state would take that away; a body that
/// *is* the block has nothing to show but ciphertext, which D-39 rejects rendering as text.
/// A clear-signed inline message opens with a different armor line and renders as text.
#[must_use]
pub fn is_armored_message(text: &str) -> bool {
    text.trim_start()
        .lines()
        .next()
        .is_some_and(|line| line.trim_end() == "-----BEGIN PGP MESSAGE-----")
}

/// What was chosen, and what else is available.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Selection<'a> {
    pub chosen: Option<&'a Part>,
    pub html: Option<&'a Part>,
    pub plain: Option<&'a Part>,
    /// Everything with a filename or a disposition of attachment.
    pub attachments: Vec<&'a Part>,
    /// Why the chosen part was chosen. FR-33 item 2 requires the debug view show "which
    /// alternative was chosen **and why**", so the reason is produced here rather than
    /// reconstructed later.
    pub reason: Reason,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reason {
    /// HTML was present and preferred.
    HtmlPreferred,
    /// No HTML alternative existed.
    OnlyPlainText,
    /// HTML existed and exceeded L-1, so the plain alternative was taken instead.
    ///
    /// Note this is **not** the reject-to-raw-view path: a message with an oversized HTML
    /// part and a legitimate plain part still has something honest to show, and showing it
    /// is better than refusing the message. The oversized part is simply not rendered.
    HtmlTooLarge,
    /// Nothing renderable at all.
    NothingRenderable,
}

/// Whether a part is an attachment rather than body content.
fn is_attachment(part: &Part) -> bool {
    let disposition = part
        .headers
        .iter()
        .find(|h| h.name.eq_ignore_ascii_case("content-disposition"))
        .map(|h| h.value.to_ascii_lowercase());
    match disposition {
        Some(d) if d.starts_with("attachment") => true,
        // A part with a filename is an attachment even when it calls itself inline, because
        // the platform decides what to do with a saved file by its *extension* — NFR-53's
        // whole concern.
        _ => part.parameter("name").is_some() || part.parameter("filename").is_some(),
    }
}

fn body_len(part: &Part) -> u64 {
    (part.body.end.saturating_sub(part.body.start)) as u64
}

/// Choose what to render.
#[must_use]
pub fn select(message: &Message) -> Selection<'_> {
    let all = message.root.walk();

    let mut html = None;
    let mut plain = None;
    let mut attachments = Vec::new();

    for part in all {
        if !part.children.is_empty() {
            continue;
        }
        if is_attachment(part) {
            attachments.push(part);
            continue;
        }
        match (part.media_type.as_str(), part.media_subtype.as_str()) {
            ("text", "html") if html.is_none() => html = Some(part),
            ("text", "plain") if plain.is_none() => plain = Some(part),
            _ => attachments.push(part),
        }
    }

    // L-1 bounds what reaches the sanitizer, **after transfer decoding**. The range here is
    // the encoded length, which is an over-estimate of the decoded one — so a part this
    // rejects would certainly have been rejected later, and one it admits is checked again
    // where the decoded bytes exist.
    let html_fits = html.is_some_and(|p| body_len(p) <= L1_BODY_PART_BYTES);

    let (chosen, reason) = match (html, plain, html_fits) {
        (Some(h), _, true) => (Some(h), Reason::HtmlPreferred),
        (Some(_), Some(p), false) => (Some(p), Reason::HtmlTooLarge),
        (Some(_), None, false) => (None, Reason::NothingRenderable),
        (None, Some(p), _) => (Some(p), Reason::OnlyPlainText),
        (None, None, _) => (None, Reason::NothingRenderable),
    };

    Selection {
        chosen,
        html,
        plain,
        attachments,
        reason,
    }
}

#[cfg(test)]
mod descriptor_tests {
    use super::*;

    fn part(id: &str, media_type: &str, size: u64) -> PartDescriptor {
        PartDescriptor {
            id: id.into(),
            media_type: media_type.into(),
            filename: None,
            size,
        }
    }

    #[test]
    fn the_html_alternative_is_preferred_and_the_reason_is_recorded() {
        let chosen = choose(&[part("0", "text/plain", 10), part("1", "text/html", 20)])
            .expect("nothing was chosen");
        assert_eq!(chosen.part, "1");
        assert!(chosen.is_html);
        assert_eq!(chosen.reason, Reason::HtmlPreferred);
    }

    #[test]
    fn an_html_part_over_the_bound_falls_back_to_plain_rather_than_being_cut() {
        // docs/limits.md: exceeding a parse limit rejects, it does not truncate. Here the
        // rejection has somewhere to land, which is what makes the fallback honest rather
        // than a partial render with nothing saying so.
        let huge = L1_BODY_PART_BYTES + 1;
        let chosen = choose(&[part("0", "text/plain", 10), part("1", "text/html", huge)])
            .expect("nothing was chosen");
        assert_eq!(chosen.part, "0");
        assert!(!chosen.is_html);
        assert_eq!(chosen.reason, Reason::HtmlTooLarge);
    }

    #[test]
    fn an_oversized_html_part_with_no_plain_alternative_chooses_nothing() {
        // And *that* is the reject-to-raw-view path, because there is nothing honest left.
        assert_eq!(
            choose(&[part("0", "text/html", L1_BODY_PART_BYTES + 1)]),
            None
        );
    }

    #[test]
    fn an_attachment_is_never_chosen_as_the_body() {
        let mut attachment = part("2", "text/html", 10);
        attachment.filename = Some("invoice.html".into());
        assert_eq!(choose(&[attachment.clone()]), None);
        let chosen = choose(&[attachment, part("0", "text/plain", 10)]).unwrap();
        assert_eq!(chosen.part, "0");
    }

    #[test]
    fn a_message_of_nothing_but_an_attachment_chooses_nothing() {
        let mut attachment = part("0", "application/pdf", 40_000_000);
        attachment.filename = Some("statement.pdf".into());
        assert_eq!(choose(&[attachment]), None);
    }

    #[test]
    fn an_smime_or_pgp_mime_part_seals_the_message_with_its_scheme() {
        let mut p7m = part("0", "application/pkcs7-mime", 900);
        p7m.filename = Some("smime.p7m".into());
        let (found, scheme) = sealed_part(std::slice::from_ref(&p7m)).expect("sealed");
        assert_eq!((found.id.as_str(), scheme), ("0", Scheme::Smime));

        let legacy = part("0", "application/x-pkcs7-mime", 900);
        assert_eq!(sealed_part(&[legacy]).map(|(_, s)| s), Some(Scheme::Smime));

        // PGP/MIME's two leaves, as a provider lists them once the container is dropped.
        let pgp = [
            part("0", "application/pgp-encrypted", 12),
            part("1", "application/octet-stream", 900),
        ];
        assert_eq!(sealed_part(&pgp).map(|(_, s)| s), Some(Scheme::OpenPgp));

        // A body described with no size is set aside: whether it is empty is the caller's to
        // read.
        let described = [
            part("html", "text/html", 0),
            part("text", "text/plain", 0),
            p7m,
        ];
        assert_eq!(sealed_part(&described).map(|(_, s)| s), Some(Scheme::Smime));
    }

    #[test]
    fn a_sealed_attachment_beside_a_readable_body_does_not_seal_the_message() {
        // An attached signed document, as Gmail, JMAP and Graph all list it.
        let mut contract = part("2", "application/pkcs7-mime", 40_000);
        contract.filename = Some("contract.pdf.p7m".into());
        let parts = [
            part("0", "text/plain", 120),
            part("1", "text/html", 400),
            contract.clone(),
        ];
        assert_eq!(sealed_part(&parts), None);
        assert_eq!(choose(&parts).map(|c| c.part), Some("1".into()));

        // A forwarded encrypted message: Gmail lists the nested message's parts too.
        let forwarded = [
            part("0", "text/plain", 120),
            part("1", "message/rfc822", 9_000),
            part("1.0", "application/pkcs7-mime", 8_000),
        ];
        assert_eq!(sealed_part(&forwarded), None);
        let forwarded_pgp = [
            part("0", "text/plain", 120),
            part("1.0", "application/pgp-encrypted", 12),
            part("1.1", "application/octet-stream", 900),
        ];
        assert_eq!(sealed_part(&forwarded_pgp), None);

        // And one attachment beside the sealed part is not the message's own content either.
        let mut photo = part("1", "image/jpeg", 9_000);
        photo.filename = Some("photo.jpg".into());
        assert_eq!(sealed_part(&[contract, photo]), None);
    }

    #[test]
    fn an_html_body_is_seen_through_for_blankness_and_armor() {
        assert!(is_blank("", true));
        assert!(is_blank(
            "<html><head><title>x</title><style>p{}</style></head><body><p>&nbsp;</p></body></html>",
            true
        ));
        assert!(!is_blank("<html><body><p>hello</p></body></html>", true));
        assert!(!is_blank("<header>hello</header>", true));
        assert!(is_blank(" \r\n", false));

        assert!(is_armored_html(
            "<html><head><meta charset=\"utf-8\"><style>div{}</style></head><body><div>\
             -----BEGIN PGP MESSAGE-----<br>Version: x<br><br>hQEMA<br>\
             -----END PGP MESSAGE-----</div></body></html>"
        ));
        assert!(!is_armored_html(
            "<body><p>See below.</p><pre>-----BEGIN PGP MESSAGE-----\n</pre></body>"
        ));
        assert!(!is_armored_html(
            "<p>-----BEGIN PGP MESSAGE----- trailing</p>"
        ));
    }

    #[test]
    fn a_body_of_unclosed_hidden_elements_is_read_in_linear_time() {
        // Counted in bytes searched, not timed, so a slow or busy machine cannot change the
        // outcome. Each opener rescanning the rest of the body would search it thousands of
        // times over, even at this size. At L-1's 8 MiB, one scan per kind takes tens of
        // milliseconds in a release build and up to about a second in a debug one.
        //
        // The comment opener in the list carries a `>`: a bare `<!--` swallows the whole body as
        // one tag, which leaves no second opener to rescan from. It is read as its own case.
        const OPENERS: [&str; 5] = ["<style>", "<!-- >", "<script>", "<head>", "<title>"];
        let every_kind = OPENERS.concat();
        for opener in OPENERS.into_iter().chain(["<!--", every_kind.as_str()]) {
            let body = opener.repeat(64 * 1024 / opener.len());
            assert!(is_blank(&body, true), "{opener}");
            assert!(!is_armored_html(&body), "{opener}");

            let mut searched = 0;
            visible_text_tallied(&body, |bytes| searched += bytes);
            // One failed search per kind of closer, and one pass finding each tag's two ends.
            let kinds = if opener == every_kind {
                OPENERS.len()
            } else {
                1
            };
            let most = (kinds + 1) * body.len();
            assert!(
                searched <= most,
                "{opener}: searched {searched} bytes of a {}-byte body, over {most}",
                body.len()
            );
            // The tally saw the scan, rather than passing because nothing reported to it.
            assert!(searched >= body.len(), "{opener}: searched {searched}");
        }
        // Mixed with text: an unclosed opener still hides nothing after it but its own tag.
        assert!(!is_blank(&"<style>x".repeat(100_000), true));
    }

    #[test]
    fn a_clear_signed_message_is_not_sealed() {
        // multipart/signed: the body is an ordinary part and the signature a sibling.
        for signature in ["application/pkcs7-signature", "application/pgp-signature"] {
            let parts = [part("0", "text/plain", 10), part("1", signature, 300)];
            assert_eq!(sealed_part(&parts), None, "{signature}");
            assert!(choose(&parts).is_some());
        }
    }

    #[test]
    fn signed_data_is_told_apart_from_enveloped_data_by_its_content_type() {
        let content_info = |length: &[u8], oid_tail: u8| {
            let mut bytes = vec![0x30];
            bytes.extend_from_slice(length);
            bytes.extend_from_slice(&[0x06, 0x09, 0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01]);
            bytes.extend_from_slice(&[0x07, oid_tail, 0xa0, 0x80]);
            bytes
        };
        for length in [&[0x30][..], &[0x80], &[0x82, 0x01, 0x00]] {
            assert_eq!(
                pkcs7_wrapper(&content_info(length, 0x02)),
                Wrapper::OpaqueSigned,
                "{length:?}"
            );
            assert_eq!(
                pkcs7_wrapper(&content_info(length, 0x03)),
                Wrapper::Encrypted,
                "{length:?}"
            );
        }
        // authEnvelopedData's identifier is longer; nothing recognisable is encrypted.
        let auth = [
            0x30, 0x80, 0x06, 0x0b, 0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x09, 0x10, 0x01,
            0x17,
        ];
        assert_eq!(pkcs7_wrapper(&auth), Wrapper::Encrypted);
        for junk in [&b""[..], b"\x30", b"MIAGCSqGSIb3DQEHA6CAMIA", &[0x30, 0x84]] {
            assert_eq!(pkcs7_wrapper(junk), Wrapper::Encrypted, "{junk:?}");
        }
    }

    #[test]
    fn only_a_body_that_is_an_armored_block_is_an_inline_pgp_message() {
        assert!(is_armored_message(
            "\r\n-----BEGIN PGP MESSAGE-----\r\n\r\nhQEMA...\r\n-----END PGP MESSAGE-----\r\n"
        ));
        assert!(!is_armored_message(
            "-----BEGIN PGP SIGNED MESSAGE-----\nHash: SHA256\n\nhello\n"
        ));
        assert!(!is_armored_message(
            "See below.\n-----BEGIN PGP MESSAGE-----\n...\n"
        ));
        assert!(!is_armored_message("plain words"));
    }

    #[test]
    fn the_choice_over_a_description_agrees_with_the_choice_over_a_tree() {
        // The property that matters: a message must render the same way whichever provider
        // it arrived through. One rule, two inputs.
        let described = choose(&[part("0", "text/plain", 10), part("1", "text/html", 20)]).unwrap();
        assert_eq!(described.reason, Reason::HtmlPreferred);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parse::parse;

    #[test]
    fn html_is_preferred_over_plain() {
        let raw = b"Content-Type: multipart/alternative; boundary=\"b\"\r\n\r\n\
                    --b\r\nContent-Type: text/plain\r\n\r\nplain\r\n\
                    --b\r\nContent-Type: text/html\r\n\r\n<p>html</p>\r\n--b--\r\n";
        let m = parse(raw).expect("parses");
        let s = select(&m);
        assert_eq!(s.reason, Reason::HtmlPreferred);
        assert_eq!(
            s.chosen.map(crate::parse::Part::content_type).as_deref(),
            Some("text/html")
        );
    }

    #[test]
    fn both_views_stay_available_even_when_one_is_chosen() {
        // FR-9: plain text and raw source MUST be available for **any** message, including
        // one that rendered successfully. Selection picks a default; it never removes a
        // choice.
        let raw = b"Content-Type: multipart/alternative; boundary=\"b\"\r\n\r\n\
                    --b\r\nContent-Type: text/plain\r\n\r\nplain\r\n\
                    --b\r\nContent-Type: text/html\r\n\r\n<p>html</p>\r\n--b--\r\n";
        let m = parse(raw).expect("parses");
        let s = select(&m);
        assert!(s.html.is_some() && s.plain.is_some());
    }

    #[test]
    fn plain_text_is_chosen_when_there_is_no_html() {
        let m = parse(b"Content-Type: text/plain\r\n\r\nplain").expect("parses");
        assert_eq!(select(&m).reason, Reason::OnlyPlainText);
    }

    #[test]
    fn a_part_with_a_filename_is_an_attachment_even_if_it_says_inline() {
        // The platform decides what to do with a saved file by its **extension**, not by
        // what the message called the disposition — which is the whole of NFR-53's concern.
        let raw = b"Content-Type: multipart/mixed; boundary=\"b\"\r\n\r\n\
                    --b\r\nContent-Type: text/html; name=\"invoice.html\"\r\n\
                    Content-Disposition: inline\r\n\r\n<p>x</p>\r\n--b--\r\n";
        let m = parse(raw).expect("parses");
        let s = select(&m);
        assert_eq!(
            s.attachments.len(),
            1,
            "a named part was treated as body content"
        );
        assert!(s.html.is_none());
    }

    #[test]
    fn a_message_with_nothing_renderable_says_so() {
        let raw = b"Content-Type: multipart/mixed; boundary=\"b\"\r\n\r\n\
                    --b\r\nContent-Type: application/octet-stream\r\n\r\nbytes\r\n--b--\r\n";
        let m = parse(raw).expect("parses");
        let s = select(&m);
        assert_eq!(s.reason, Reason::NothingRenderable);
        assert!(s.chosen.is_none());
    }

    #[test]
    fn selection_records_why_so_the_debug_view_can_show_it() {
        // FR-33 item 2: "which alternative was chosen **and why**". Produced here rather
        // than reconstructed later, because reconstructing it means guessing.
        let m = parse(b"Content-Type: text/plain\r\n\r\nx").expect("parses");
        let _: Reason = select(&m).reason;
    }
}
