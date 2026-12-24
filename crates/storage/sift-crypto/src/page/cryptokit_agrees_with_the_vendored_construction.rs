//! R-16 beyond one vector. The fixture pins one input; this compares CryptoKit with the
//! vendored construction across page sizes, additional data and nonces a single vector
//! cannot cover — the empty page, one byte, a block boundary either side, the store's
//! page size and a large one — and requires both to refuse the same forgeries.

use super::TAG_LEN;
use super::backend::{Aead as Platform, vendored::Aead as Vendored};

/// A small deterministic generator, so a failure names a reproducible case.
struct Lcg(u64);
impl Lcg {
    fn next(&mut self) -> u8 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 56) as u8
    }
    fn fill(&mut self, buf: &mut [u8]) {
        for b in buf {
            *b = self.next();
        }
    }
}

const LENGTHS: &[usize] = &[0, 1, 15, 16, 17, 31, 32, 33, 255, 4095, 4096, 4097, 65_536];

#[test]
fn both_seal_every_input_to_the_same_bytes_and_open_each_others() {
    let mut rng = Lcg(0x5EED_D075);
    for case in 0..16 {
        let mut key = [0u8; 32];
        let mut nonce = [0u8; 12];
        rng.fill(&mut key);
        rng.fill(&mut nonce);
        let platform = Platform::new(&key);
        let vendored = Vendored::new(&key);

        for &len in LENGTHS {
            let mut aad = vec![0u8; usize::from(rng.next()) % 64];
            rng.fill(&mut aad);
            let mut plain = vec![0u8; len];
            rng.fill(&mut plain);

            let mut a = vec![0u8; len + TAG_LEN];
            let mut b = vec![0u8; len + TAG_LEN];
            platform.seal(&nonce, &aad, &plain, &mut a).unwrap();
            vendored.seal(&nonce, &aad, &plain, &mut b).unwrap();
            assert_eq!(
                a, b,
                "case {case}, length {len}: CryptoKit and vendored disagree"
            );

            let mut out = vec![0u8; len];
            platform.open(&nonce, &aad, &b, &mut out).unwrap();
            assert_eq!(
                out, plain,
                "case {case}, length {len}: CryptoKit opening vendored"
            );
            out.fill(0);
            vendored.open(&nonce, &aad, &a, &mut out).unwrap();
            assert_eq!(
                out, plain,
                "case {case}, length {len}: vendored opening CryptoKit"
            );
        }
    }
}

#[test]
fn both_refuse_the_same_forgeries() {
    let key = [0x42u8; 32];
    let nonce = [7u8; 12];
    let aad = b"additional data";
    let platform = Platform::new(&key);
    let vendored = Vendored::new(&key);
    let plain = b"a page of a Sift store";
    let mut sealed = vec![0u8; plain.len() + TAG_LEN];
    platform.seal(&nonce, aad, plain, &mut sealed).unwrap();

    let mut out = vec![0u8; plain.len()];
    for i in 0..sealed.len() {
        let mut t = sealed.clone();
        t[i] ^= 0x80;
        assert_eq!(
            platform.open(&nonce, aad, &t, &mut out),
            Err(()),
            "byte {i}"
        );
        assert_eq!(
            vendored.open(&nonce, aad, &t, &mut out),
            Err(()),
            "byte {i}"
        );
    }
    let mut other_nonce = nonce;
    other_nonce[11] ^= 1;
    assert_eq!(platform.open(&other_nonce, aad, &sealed, &mut out), Err(()));
    assert_eq!(
        platform.open(&nonce, b"other data", &sealed, &mut out),
        Err(())
    );
}

#[test]
fn a_wrongly_sized_buffer_is_refused_rather_than_overrun() {
    // The shim's length checks are the only thing between a caller's mistake and a
    // write past the end of `out`, so they are asserted rather than trusted.
    let platform = Platform::new(&[1u8; 32]);
    let nonce = [0u8; 12];
    let plain = [9u8; 32];
    let mut short = vec![0u8; plain.len() + TAG_LEN - 1];
    assert_eq!(platform.seal(&nonce, &[], &plain, &mut short), Err(()));
    let mut long = vec![0u8; plain.len() + TAG_LEN + 1];
    assert_eq!(platform.seal(&nonce, &[], &plain, &mut long), Err(()));

    let mut sealed = vec![0u8; plain.len() + TAG_LEN];
    platform.seal(&nonce, &[], &plain, &mut sealed).unwrap();
    let mut out = vec![0u8; plain.len() - 1];
    assert_eq!(platform.open(&nonce, &[], &sealed, &mut out), Err(()));
    assert_eq!(
        platform.open(&nonce, &[], &sealed[..TAG_LEN - 1], &mut []),
        Err(())
    );
}

#[test]
fn one_key_is_usable_from_many_threads_at_once() {
    // `PageCipher` is shared between the VFS's handles, which is what the `Send` and
    // `Sync` claims on the CryptoKit handle rest on.
    let platform = std::sync::Arc::new(Platform::new(&[3u8; 32]));
    let vendored = Vendored::new(&[3u8; 32]);
    let mut expected = vec![0u8; 4096 + TAG_LEN];
    vendored
        .seal(&[5u8; 12], b"aad", &[6u8; 4096], &mut expected)
        .unwrap();
    let threads: Vec<_> = (0..8)
        .map(|_| {
            let p = std::sync::Arc::clone(&platform);
            std::thread::spawn(move || {
                let mut out = vec![0u8; 4096 + TAG_LEN];
                for _ in 0..200 {
                    p.seal(&[5u8; 12], b"aad", &[6u8; 4096], &mut out).unwrap();
                }
                out
            })
        })
        .collect();
    for t in threads {
        assert_eq!(t.join().unwrap(), expected);
    }
}
