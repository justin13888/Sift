//! The platform's AES-256-GCM: CryptoKit on macOS, the vendored construction elsewhere.

#[cfg(target_os = "macos")]
pub(super) use cryptokit::Aead;
#[cfg(target_os = "macos")]
pub use cryptokit::BACKEND;
#[cfg(not(target_os = "macos"))]
pub(super) use vendored::Aead;
#[cfg(not(target_os = "macos"))]
pub use vendored::BACKEND;

#[cfg(target_os = "macos")]
mod cryptokit {
    use core::ffi::c_void;
    use core::ptr::NonNull;

    /// Which implementation this build seals with.
    pub const BACKEND: &str = "CryptoKit AES.GCM";

    unsafe extern "C" {
        fn sift_cryptokit_key_new(bytes: *const u8, len: usize) -> *mut c_void;
        fn sift_cryptokit_key_free(handle: *mut c_void);
        fn sift_cryptokit_seal(
            handle: *const c_void,
            nonce: *const u8,
            nonce_len: usize,
            aad: *const u8,
            aad_len: usize,
            msg: *const u8,
            msg_len: usize,
            out: *mut u8,
            out_len: usize,
        ) -> i32;
        fn sift_cryptokit_open(
            handle: *const c_void,
            nonce: *const u8,
            nonce_len: usize,
            aad: *const u8,
            aad_len: usize,
            sealed: *const u8,
            sealed_len: usize,
            out: *mut u8,
            out_len: usize,
        ) -> i32;
    }

    /// A CryptoKit `SymmetricKey`, owned through an opaque handle and released on drop.
    /// The key bytes live in CryptoKit's own storage, which zeroes itself on release.
    pub(crate) struct Aead(NonNull<c_void>);

    // SAFETY: the handle points at an immutable Swift object (`let key: SymmetricKey`);
    // CryptoKit's sealing and opening read it without mutation, so sharing one handle
    // across threads is sound. `PageCipher` is shared between the VFS's file handles.
    unsafe impl Send for Aead {}
    unsafe impl Sync for Aead {}

    impl Aead {
        pub(crate) fn new(key: &[u8; 32]) -> Self {
            // SAFETY: `key` is 32 readable bytes for the duration of the call; the shim
            // copies them into CryptoKit's storage and keeps no reference.
            let handle = unsafe { sift_cryptokit_key_new(key.as_ptr(), key.len()) };
            // The shim refuses only a key that is not 32 bytes, which the type rules out.
            Self(NonNull::new(handle).expect("CryptoKit refused a 32-byte key"))
        }

        pub(crate) fn seal(
            &self,
            nonce: &[u8; 12],
            aad: &[u8],
            plaintext: &[u8],
            out: &mut [u8],
        ) -> Result<(), ()> {
            // SAFETY: every pointer is paired with the length of the slice it came from,
            // and the shim reads or writes exactly those lengths, returning non-zero
            // before touching `out` if the lengths do not fit its contract.
            let rc = unsafe {
                sift_cryptokit_seal(
                    self.0.as_ptr(),
                    nonce.as_ptr(),
                    nonce.len(),
                    aad.as_ptr(),
                    aad.len(),
                    plaintext.as_ptr(),
                    plaintext.len(),
                    out.as_mut_ptr(),
                    out.len(),
                )
            };
            if rc == 0 { Ok(()) } else { Err(()) }
        }

        pub(crate) fn open(
            &self,
            nonce: &[u8; 12],
            aad: &[u8],
            sealed: &[u8],
            out: &mut [u8],
        ) -> Result<(), ()> {
            // SAFETY: as `seal`. `out` is written only after the tag verified.
            let rc = unsafe {
                sift_cryptokit_open(
                    self.0.as_ptr(),
                    nonce.as_ptr(),
                    nonce.len(),
                    aad.as_ptr(),
                    aad.len(),
                    sealed.as_ptr(),
                    sealed.len(),
                    out.as_mut_ptr(),
                    out.len(),
                )
            };
            if rc == 0 { Ok(()) } else { Err(()) }
        }
    }

    impl Drop for Aead {
        fn drop(&mut self) {
            // SAFETY: the handle came from `sift_cryptokit_key_new` and is released
            // exactly once, here.
            unsafe { sift_cryptokit_key_free(self.0.as_ptr()) };
        }
    }
}

#[cfg(any(not(target_os = "macos"), test))]
pub(super) mod vendored {
    use aes_gcm::aead::{AeadInPlace, KeyInit};
    use aes_gcm::{Aes256Gcm, Key, Nonce, Tag};

    /// Which implementation this build seals with.
    #[cfg(not(target_os = "macos"))]
    pub const BACKEND: &str = "vendored AES-256-GCM";

    /// The vendored construction. On macOS it exists only in tests, as the reference
    /// CryptoKit is compared against.
    pub(crate) struct Aead(Aes256Gcm);

    impl Aead {
        pub(crate) fn new(key: &[u8; 32]) -> Self {
            Self(Aes256Gcm::new(Key::<Aes256Gcm>::from_slice(key)))
        }

        pub(crate) fn seal(
            &self,
            nonce: &[u8; 12],
            aad: &[u8],
            plaintext: &[u8],
            out: &mut [u8],
        ) -> Result<(), ()> {
            if out.len() != plaintext.len() + super::super::TAG_LEN {
                return Err(());
            }
            let (body, tag_out) = out.split_at_mut(plaintext.len());
            body.copy_from_slice(plaintext);
            let tag = self
                .0
                .encrypt_in_place_detached(Nonce::from_slice(nonce), aad, body)
                .map_err(|_| ())?;
            tag_out.copy_from_slice(&tag);
            Ok(())
        }

        pub(crate) fn open(
            &self,
            nonce: &[u8; 12],
            aad: &[u8],
            sealed: &[u8],
            out: &mut [u8],
        ) -> Result<(), ()> {
            let tag_len = super::super::TAG_LEN;
            if sealed.len() < tag_len || out.len() != sealed.len() - tag_len {
                return Err(());
            }
            let (body, tag) = sealed.split_at(out.len());
            out.copy_from_slice(body);
            let result = self.0.decrypt_in_place_detached(
                Nonce::from_slice(nonce),
                aad,
                out,
                Tag::from_slice(tag),
            );
            if result.is_err() {
                // Nothing unauthenticated leaves, even into a buffer about to be dropped.
                out.fill(0);
                return Err(());
            }
            Ok(())
        }
    }

    #[cfg(test)]
    mod tests {
        use super::Aead;
        use crate::page::TAG_LEN;

        #[test]
        fn a_failed_open_leaves_nothing_unauthenticated_in_out() {
            // `open` copies the ciphertext into `out` before the tag is checked, so
            // without the zeroing a refused page would leave the forger's bytes behind.
            let aead = Aead::new(&[0x42; 32]);
            let nonce = [7u8; 12];
            let plain = [0x5Au8; 64];
            let mut sealed = vec![0u8; plain.len() + TAG_LEN];
            aead.seal(&nonce, b"aad", &plain, &mut sealed).unwrap();

            for i in 0..sealed.len() {
                let mut forged = sealed.clone();
                forged[i] ^= 0x01;
                let mut out = vec![0xAAu8; plain.len()];
                assert_eq!(aead.open(&nonce, b"aad", &forged, &mut out), Err(()));
                assert!(out.iter().all(|&b| b == 0), "byte {i}: out not zeroed");
            }
            let mut out = vec![0xAAu8; plain.len()];
            assert_eq!(aead.open(&nonce, b"other", &sealed, &mut out), Err(()));
            assert!(out.iter().all(|&b| b == 0), "wrong AAD: out not zeroed");
        }
    }
}
