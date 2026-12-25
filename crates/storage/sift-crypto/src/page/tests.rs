//! The page cipher's tests.

use super::*;
use std::collections::BTreeSet;

fn key() -> PageKey {
    PageKey::from_bytes([0x42; 32])
}
fn key_id() -> KeyId {
    KeyId([0xAB; 16])
}
fn cipher() -> PageCipher {
    PageCipher::new(&key(), &Header::new(key_id()))
}

#[test]
fn a_page_round_trips() {
    let c = cipher();
    let plain = b"a database page".repeat(100);
    let sealed = c.seal(7, &plain).unwrap();
    assert_eq!(c.open(7, &sealed).unwrap(), plain);
}

#[test]
fn the_overhead_is_twenty_four_bytes_per_page() {
    // NFR-5's benchmark measures what this costs on the reference rig, so the number it is
    // measured with is asserted rather than assumed.
    let c = cipher();
    let plain = [0u8; 4096];
    assert_eq!(
        c.seal(1, &plain).unwrap().len(),
        plain.len() + PAGE_OVERHEAD
    );
    assert_eq!(PAGE_OVERHEAD, 24);
}

#[test]
fn any_single_flipped_bit_fails_authentication() {
    let c = cipher();
    let sealed = c.seal(3, b"secret").unwrap();
    for i in 0..sealed.len() {
        let mut t = sealed.clone();
        t[i] ^= 1;
        assert_eq!(
            c.open(3, &t),
            Err(PageError::FailedAuthentication),
            "a flip at byte {i} was accepted"
        );
    }
}

#[test]
fn a_page_presented_under_another_number_is_refused() {
    // Without this an attacker could swap two pages and the store would open happily
    // with its contents rearranged.
    let c = cipher();
    let sealed = c.seal(5, b"page five").unwrap();
    assert_eq!(c.open(6, &sealed), Err(PageError::FailedAuthentication));
}

#[test]
fn a_page_from_another_key_is_refused() {
    let a = cipher();
    let b = PageCipher::new(&PageKey::from_bytes([0x99; 32]), &Header::new(key_id()));
    let sealed = a.seal(1, b"mine").unwrap();
    assert_eq!(b.open(1, &sealed), Err(PageError::FailedAuthentication));
}

#[test]
fn a_page_sealed_under_another_key_identifier_is_refused() {
    // The key bytes are the same and only the identifier differs. The nonce does not
    // carry the identifier, so this is caught by the additional authenticated data or
    // it is not caught at all.
    let a = cipher();
    let b = PageCipher::new(&key(), &Header::new(KeyId([0xCD; 16])));
    let sealed = a.seal(1, b"mine").unwrap();
    assert_eq!(b.open(1, &sealed), Err(PageError::FailedAuthentication));
}

#[test]
fn a_truncated_page_is_refused_rather_than_panicking() {
    let c = cipher();
    assert_eq!(c.open(1, &[]), Err(PageError::Truncated));
    assert_eq!(
        c.open(1, &[0u8; PAGE_OVERHEAD - 1]),
        Err(PageError::Truncated)
    );
}

#[test]
fn a_nonce_is_never_reused() {
    // The property the whole format exists to hold. Reuse under an AEAD is a break,
    // not a weakening, and D-76 notes it "does not fail a test, does not corrupt a
    // file; nothing observable goes wrong" — so it is asserted directly.
    let c = cipher();
    let mut nonces = BTreeSet::new();
    for round in 0..200u32 {
        for page in 0..50u32 {
            let sealed = c.seal(page, b"x").unwrap();
            let mut ctr = [0u8; 8];
            ctr.copy_from_slice(&sealed[..8]);
            let n = nonce_for(page, u64::from_be_bytes(ctr));
            assert!(
                nonces.insert(n),
                "nonce reused at round {round} page {page}"
            );
        }
    }
    assert_eq!(nonces.len(), 200 * 50);
}

#[test]
fn writing_one_page_twice_uses_two_nonces() {
    // The case a page-number-only nonce gets wrong, and the reason the counter exists.
    let c = cipher();
    let first = c.seal(9, b"before").unwrap();
    let second = c.seal(9, b"after").unwrap();
    assert_ne!(
        &first[..8],
        &second[..8],
        "the same nonce sealed both writes"
    );
}

#[test]
fn the_counter_resumes_above_the_high_water_mark_across_a_restart() {
    // "A counter that resets on open reuses every nonce it has issued."
    let c = cipher();
    for p in 0..10 {
        c.seal(p, b"x").unwrap();
    }
    let mark = c.high_water();
    assert!(mark >= 10);

    let mut header = Header::new(key_id());
    header.counter_high_water = mark;
    let after_restart = PageCipher::new(&key(), &header);

    let sealed = after_restart.seal(0, b"y").unwrap();
    let mut ctr = [0u8; 8];
    ctr.copy_from_slice(&sealed[..8]);
    assert!(
        u64::from_be_bytes(ctr) > mark,
        "the counter restarted at or below the high-water mark"
    );
}

#[test]
fn a_header_round_trips() {
    let mut h = Header::new(key_id());
    h.counter_high_water = 123_456;
    assert_eq!(Header::decode(&h.encode()).unwrap(), h);
}

#[test]
fn a_file_that_is_not_a_sift_store_is_refused_rather_than_attempted() {
    // "A file that cannot say what it is forces a decryption attempt against arbitrary
    // bytes."
    let mut bytes = [0u8; HEADER_LEN];
    bytes[0..8].copy_from_slice(b"NOTSIFT!");
    assert_eq!(Header::decode(&bytes), Err(PageError::NotASiftStore));
}

#[test]
fn an_unknown_format_version_is_refused_never_guessed_at() {
    let mut h = Header::new(key_id()).encode();
    h[8..10].copy_from_slice(&99u16.to_be_bytes());
    assert_eq!(Header::decode(&h), Err(PageError::UnknownFormatVersion(99)));
}

#[test]
fn a_short_header_is_refused() {
    assert_eq!(Header::decode(&[0u8; 4]), Err(PageError::Truncated));
}

#[test]
fn a_key_identifier_survives_so_a_destroyed_key_is_recognisable() {
    // The difference between FR-4's erasure being provable and being believed: a file
    // under a destroyed key reads as *that*, rather than as corrupt.
    let h = Header::new(key_id());
    assert_eq!(Header::decode(&h.encode()).unwrap().key_id, key_id());
}

fn old_key() -> PageKey {
    PageKey::from_bytes([0x11; 32])
}
fn old_id() -> KeyId {
    KeyId([0x01; 16])
}

/// A file written under the old key, then carried into a rotation to the new one: the
/// header the new cipher starts from, and a page sealed by the old generation.
fn rotated() -> (Header, Vec<u8>) {
    let old = PageCipher::new(&old_key(), &Header::new(old_id()));
    let sealed = old.seal(2, b"written before the rotation").unwrap();
    let mut header = Header::new(key_id());
    header.counter_high_water = old.high_water();
    header.retiring = Some(Retiring {
        key_id: old_id(),
        through: old.high_water(),
    });
    (header, sealed)
}

#[test]
fn a_header_with_a_retiring_generation_round_trips() {
    let (header, _) = rotated();
    assert_eq!(Header::decode(&header.encode()).unwrap(), header);
}

#[test]
fn a_header_that_never_rotated_encodes_exactly_as_before() {
    // The retiring fields live in bytes the first format left zero, which is why the
    // byte-for-byte fixture did not have to move — asserted here too, from the other side.
    let mut h = Header::new(key_id());
    h.counter_high_water = 9;
    assert!(h.encode()[34..].iter().all(|b| *b == 0));
    assert_eq!(Header::decode(&h.encode()).unwrap().retiring, None);
}

#[test]
fn a_salt_round_trips_and_every_header_the_cipher_writes_keeps_it() {
    // D-106: the salt is an input to the file's key. A header written without it would, at
    // the next open, derive a different key and refuse every page the file holds.
    let (mut header, _) = rotated();
    header.salt = [1, 2, 3, 4, 5, 6];
    let decoded = Header::decode(&header.encode()).unwrap();
    assert_eq!(decoded, header);
    assert_eq!(&header.encode()[58..64], &[1, 2, 3, 4, 5, 6]);

    let c = PageCipher::with_retiring(&key(), &header, &old_key());
    assert_eq!(c.header(99).salt, header.salt);
}

#[test]
fn both_generations_open_while_a_rotation_is_in_progress() {
    // D-22: "both generations are readable while any page carries the old identifier."
    let (header, old_page) = rotated();
    let c = PageCipher::with_retiring(&key(), &header, &old_key());
    assert_eq!(
        c.open(2, &old_page).unwrap(),
        b"written before the rotation"
    );

    let new_page = c.seal(2, b"re-sealed").unwrap();
    assert_eq!(c.open(2, &new_page).unwrap(), b"re-sealed");
}

#[test]
fn a_page_is_re_sealed_under_the_new_generation_and_its_counter_says_so() {
    // Every seal is under the current key, and its counter lands above the boundary — so
    // the next open, and the retirement scan, place it in the new generation.
    let (header, _) = rotated();
    let c = PageCipher::with_retiring(&key(), &header, &old_key());
    let sealed = c.seal(2, b"re-sealed").unwrap();
    let mut ctr = [0u8; 8];
    ctr.copy_from_slice(&sealed[..8]);
    let counter = u64::from_be_bytes(ctr);
    assert!(counter > header.retiring.unwrap().through);
    assert_eq!(header.generation_of(counter), Some(key_id()));

    // And it is genuinely under the new key: a cipher holding only the old one refuses it.
    let old_only = PageCipher::new(&old_key(), &Header::new(old_id()));
    assert_eq!(
        old_only.open(2, &sealed),
        Err(PageError::FailedAuthentication)
    );
}

#[test]
fn a_page_under_a_destroyed_old_key_is_recognised_rather_than_corrupt() {
    // The difference D-76's identifier exists for. Without the retiring key, an old page is
    // named as belonging to a key this cipher does not hold — not reported as tampering.
    let (header, old_page) = rotated();
    let c = PageCipher::new(&key(), &header);
    assert_eq!(c.open(2, &old_page), Err(PageError::KeyNotHeld(old_id())));

    // New pages still open without it.
    let new_page = c.seal(3, b"after").unwrap();
    assert_eq!(c.open(3, &new_page).unwrap(), b"after");
}

#[test]
fn a_tampered_old_page_is_still_refused_as_tampering() {
    // Two generations must not become two chances: a flipped bit in an old page fails
    // authentication under the retiring key exactly as it would have before the rotation.
    let (header, old_page) = rotated();
    let c = PageCipher::with_retiring(&key(), &header, &old_key());
    let mut forged = old_page;
    let last = forged.len() - 1;
    forged[last] ^= 1;
    assert_eq!(c.open(2, &forged), Err(PageError::FailedAuthentication));
}

#[test]
fn a_page_cannot_be_moved_across_the_boundary_by_editing_its_counter() {
    // The counter is in the clear, so an attacker can relabel a new page as old. It then
    // opens under the retiring key with a different nonce and fails, rather than opening.
    let (header, _) = rotated();
    let c = PageCipher::with_retiring(&key(), &header, &old_key());
    let mut sealed = c.seal(2, b"new").unwrap();
    sealed[..8].copy_from_slice(&1u64.to_be_bytes());
    assert_eq!(c.open(2, &sealed), Err(PageError::FailedAuthentication));
}

#[test]
fn the_cipher_writes_its_rotation_into_every_header_it_produces() {
    // A header written without the retiring generation would, after a restart, route every
    // old page to the new key — and D-73 would discard a store that was merely rotating.
    let (header, _) = rotated();
    let c = PageCipher::with_retiring(&key(), &header, &old_key());
    assert_eq!(c.header(77).retiring, header.retiring);
    assert_eq!(c.header(77).key_id, key_id());
    assert_eq!(c.header(77).counter_high_water, 77);
}

#[test]
fn counter_zero_belongs_to_no_generation() {
    // Never issued, so a zero counter is space that was never sealed — which the
    // retirement scan must not count as a page still carrying the old key.
    let (header, _) = rotated();
    assert_eq!(header.generation_of(0), None);
    assert_eq!(header.generation_of(1), Some(old_id()));
}

/// The property this format deliberately does **not** have, asserted so that it is a
/// recorded trade rather than a discovered surprise.
#[test]
fn an_older_sealed_version_of_the_same_page_still_authenticates() {
    // D-76 chose independent per-page seals over one seal across the whole file. The
    // cost is that an attacker with filesystem write access can roll one page back:
    // the old bytes carry a real counter and a real tag. A whole-file seal would catch
    // this and would make every write rewrite the file.
    //
    // If this test ever fails, the format gained rollback resistance and the module
    // documentation is now wrong — which is a good problem, and still a change.
    let c = cipher();
    let old = c.seal(4, b"balance: 100").unwrap();
    let _new = c.seal(4, b"balance: 0").unwrap();
    assert_eq!(
        c.open(4, &old).unwrap(),
        b"balance: 100",
        "per-page rollback is a known property of D-76's choice"
    );
}
