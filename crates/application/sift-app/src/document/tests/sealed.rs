use super::*;

fn described(id: &str, media_type: &str, filename: Option<&str>) -> PartDescriptor {
    PartDescriptor {
        id: id.into(),
        media_type: media_type.into(),
        filename: filename.map(Into::into),
        size: 10,
    }
}

use sift_mime::select::{PartDescriptor, Scheme, Sealed, Wrapper};

/// D-39: the state, with its scheme, rather than a blank body — and nothing of the sealed
/// content handed to the pipeline as text.
#[test]
fn a_sealed_message_selects_an_empty_body_and_names_its_scheme_and_wrapper() {
    let enveloped = [
        0x30, 0x80, 0x06, 0x09, 0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x07, 0x03,
    ];
    let mut signed = enveloped;
    signed[12] = 0x02;
    let p7m = [described("0", "application/pkcs7-mime", Some("smime.p7m"))];
    for (bytes, wrapper) in [
        (enveloped, Wrapper::Encrypted),
        (signed, Wrapper::OpaqueSigned),
    ] {
        let mut asked = Vec::new();
        let (selected, sealed) = select_or_seal(&p7m, |part| {
            asked.push(part.to_owned());
            Ok(bytes.to_vec())
        })
        .expect("selected");
        assert_eq!(
            sealed,
            Some(Sealed {
                scheme: Scheme::Smime,
                wrapper
            })
        );
        assert_eq!(asked, ["0"], "only the S/MIME part is read");
        assert_eq!(selected.text.as_deref(), Some(""));
        assert!(selected.html.is_none());
    }

    // PGP/MIME is encrypted by its type alone, and nothing is fetched to say so.
    let pgp = [
        described("1", "application/pgp-encrypted", None),
        described("2", "application/octet-stream", Some("encrypted.asc")),
    ];
    let (selected, sealed) =
        select_or_seal(&pgp, |_| panic!("nothing should be fetched")).expect("selected");
    assert_eq!(
        sealed,
        Some(Sealed {
            scheme: Scheme::OpenPgp,
            wrapper: Wrapper::Encrypted
        })
    );
    assert_eq!(selected.text.as_deref(), Some(""));
}

/// An S/MIME part that cannot be fetched — past L-13, or a transport failure — is still
/// the message's sealed content, and reads as encrypted rather than "could not be shown".
#[test]
fn an_smime_part_that_cannot_be_fetched_is_reported_encrypted() {
    let p7m = [described("0", "application/pkcs7-mime", Some("smime.p7m"))];
    let (_, sealed) =
        select_or_seal(&p7m, |_| Err("the part exceeds L-13".into())).expect("selected");
    assert_eq!(
        sealed,
        Some(Sealed {
            scheme: Scheme::Smime,
            wrapper: Wrapper::Encrypted
        })
    );
}

/// A readable body with an attached signed document renders; the attachment never seals
/// the message it is attached to.
#[test]
fn a_readable_body_beside_a_p7m_attachment_renders() {
    let parts = [
        described("0", "text/plain", None),
        described("1", "text/html", None),
        described("2", "application/pkcs7-mime", Some("contract.pdf.p7m")),
    ];
    let mut asked = Vec::new();
    let (selected, sealed) = select_or_seal(&parts, |part| {
        asked.push(part.to_owned());
        Ok(b"<p>Signed contract attached.</p>".to_vec())
    })
    .expect("selected");
    assert_eq!(sealed, None);
    assert_eq!(asked, ["1"], "only the body is read");
    assert_eq!(
        selected.html.as_deref(),
        Some("<p>Signed contract attached.</p>")
    );
}

/// A provider that describes an HTML and a plain body whatever the message holds, with no
/// size: the sealed attachment decides only where the body read is blank.
#[test]
fn a_body_described_without_a_size_is_read_to_decide() {
    let unsized_body = |id: &str, media_type: &str| PartDescriptor {
        size: 0,
        ..described(id, media_type, None)
    };
    let enveloped = vec![
        0x30, 0x80, 0x06, 0x09, 0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x07, 0x03,
    ];
    let parts = [
        unsized_body("html", "text/html"),
        unsized_body("text", "text/plain"),
        described("a", "application/pkcs7-mime", Some("smime.p7m")),
    ];
    let mut asked = Vec::new();
    let (_, sealed) = select_or_seal(&parts, |part| {
        asked.push(part.to_owned());
        Ok(match part {
            "html" => b"<html><head></head><body></body></html>".to_vec(),
            _ => enveloped.clone(),
        })
    })
    .expect("selected");
    assert_eq!(asked, ["html", "a"]);
    assert_eq!(
        sealed,
        Some(Sealed {
            scheme: Scheme::Smime,
            wrapper: Wrapper::Encrypted
        })
    );

    // The same structure with a body in it is a readable message with an attachment.
    let (selected, sealed) =
        select_or_seal(
            &parts,
            |_| Ok(b"<p>See the attached contract.</p>".to_vec()),
        )
        .expect("selected");
    assert_eq!(sealed, None);
    assert!(selected.html.is_some());

    // PGP/MIME as such a provider lists it: two attachments beside an empty body.
    let pgp = [
        unsized_body("html", "text/html"),
        unsized_body("text", "text/plain"),
        described("1", "application/pgp-encrypted", Some("PGPMIME version")),
        described("2", "application/octet-stream", Some("encrypted.asc")),
    ];
    let (_, sealed) = select_or_seal(&pgp, |_| Ok(Vec::new())).expect("selected");
    assert_eq!(sealed.map(|s| s.scheme), Some(Scheme::OpenPgp));
}

/// Stage 2 prefers HTML, so an inline OpenPGP message a provider rendered as HTML is
/// checked through its markup.
#[test]
fn an_armored_body_chosen_as_html_is_sealed() {
    let parts = [
        described("0", "text/plain", None),
        described("1", "text/html", None),
    ];
    let (selected, sealed) = select_or_seal(&parts, |_| {
        Ok(
            b"<html><body><div>-----BEGIN PGP MESSAGE-----<br><br>hQEMA<br>\
                 -----END PGP MESSAGE-----</div></body></html>"
                .to_vec(),
        )
    })
    .expect("selected");
    assert_eq!(sealed.map(|s| s.scheme), Some(Scheme::OpenPgp));
    assert!(selected.html.is_none(), "ciphertext rendered as HTML");
}

#[test]
fn an_armored_plain_body_is_sealed_and_a_clear_signed_one_renders() {
    let plain = [described("0", "text/plain", None)];
    let (selected, sealed) = select_or_seal(&plain, |_| {
        Ok(b"-----BEGIN PGP MESSAGE-----\n\nhQEMA\n-----END PGP MESSAGE-----\n".to_vec())
    })
    .expect("selected");
    assert_eq!(sealed.map(|s| s.scheme), Some(Scheme::OpenPgp));
    assert_eq!(
        selected.text.as_deref(),
        Some(""),
        "ciphertext rendered as text"
    );

    // multipart/signed: the body renders as it always did, and nothing is sealed.
    let signed = [
        described("0", "text/plain", None),
        described("1", "application/pkcs7-signature", Some("smime.p7s")),
    ];
    let (selected, sealed) = select_or_seal(&signed, |_| Ok(b"hello".to_vec())).expect("selected");
    assert_eq!(sealed, None);
    assert_eq!(selected.text.as_deref(), Some("hello"));
}
