//! D-75's fixture check, which `docs/build/verification.md` requires **from the first
//! commit rather than after the first divergence**.
//!
//! R-16 is the risk it exists for: one portable interface over two platforms'
//! libraries produces one format only as long as both agree about it, and **a mismatch
//! does not fail loudly**. It writes a store the other platform cannot read, or worse,
//! reads one incorrectly. This fixture is the only thing standing between the design
//! and a class of bug a single vendored implementation would not have had.
//!
//! The vector below is the format's definition. A platform backend that produces
//! different bytes for these inputs is wrong, however audited its cipher is.

use super::*;

const FIXTURE: &str = include_str!("../../fixtures/page-format-v1.txt");

fn parse(label: &str) -> Vec<u8> {
    let line = FIXTURE
        .lines()
        .find(|l| l.starts_with(label))
        .unwrap_or_else(|| panic!("fixture has no `{label}` line"));
    let hex = line.split_once('=').expect("label = hex").1.trim();
    (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).expect("hex"))
        .collect()
}

#[test]
fn the_format_produces_exactly_these_bytes() {
    let key_bytes: [u8; 32] = parse("key").try_into().expect("32-byte key");
    let key_id_bytes: [u8; 16] = parse("key_id").try_into().expect("16-byte key id");
    let plaintext = parse("plaintext");
    let expected = parse("sealed");

    let cipher = PageCipher::new(
        &PageKey::from_bytes(key_bytes),
        &Header::new(KeyId(key_id_bytes)),
    );
    // A stated counter and page number, so the vector is reproducible rather than
    // depending on how many pages a test happened to write first.
    let sealed = cipher.seal_with_counter(7, 42, &plaintext).unwrap();

    assert_eq!(
        sealed, expected,
        "the on-disk format changed.\n\
         If this was deliberate it is a format version bump and a migration, not an \
         edit to the fixture — every store already written is in the old format.\n\
         If it was not deliberate, this is the divergence R-16 predicted."
    );
}

#[test]
fn the_header_produces_exactly_these_bytes() {
    let key_id_bytes: [u8; 16] = parse("key_id").try_into().expect("16-byte key id");
    let mut header = Header::new(KeyId(key_id_bytes));
    header.counter_high_water = 42;
    assert_eq!(header.encode().to_vec(), parse("header"));
}

#[test]
fn the_fixture_round_trips_through_open() {
    // A fixture that only pins bytes could pin bytes nothing can read.
    let key_bytes: [u8; 32] = parse("key").try_into().unwrap();
    let key_id_bytes: [u8; 16] = parse("key_id").try_into().unwrap();
    let cipher = PageCipher::new(
        &PageKey::from_bytes(key_bytes),
        &Header::new(KeyId(key_id_bytes)),
    );
    assert_eq!(
        cipher.open(7, &parse("sealed")).unwrap(),
        parse("plaintext")
    );
}

#[test]
fn this_build_seals_with_its_platforms_backend() {
    // The fixture above proves whichever backend is compiled in. This pins *which* one,
    // so a build that quietly fell back to the vendored construction on macOS — the
    // alternative D-75 rejected, arriving through a cfg — fails here rather than passing
    // the fixture and meaning nothing about CryptoKit.
    let expected = if cfg!(target_os = "macos") {
        "CryptoKit AES.GCM"
    } else {
        "vendored AES-256-GCM"
    };
    assert_eq!(BACKEND, expected);
}
