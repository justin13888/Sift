//! D-76 — the page format, and D-42's layer beneath the database engine.
//!
//! Every page written to disk is encrypted and authenticated; the engine above is
//! unmodified. **The write-ahead log is covered by the same layer** — under a key of its own,
//! because it keeps a counter of its own (D-106, [`derive::part_key`](crate::derive::part_key))
//! — and so are the two installation-scoped stores.
//!
//! # Why the nonce is the whole decision
//!
//! Nonce reuse under an AEAD is not a weakening. It is a break: it leaks plaintext and
//! permits forgery. D-76 records why this is the dangerous part rather than merely the
//! subtle part — deriving a nonce from the page number alone **does not fail a test, does
//! not corrupt a file, and nothing observable goes wrong**. The store works perfectly while
//! being broken, for as long as nobody looks.
//!
//! So the nonce is the page number *and* a write counter that is part of the file's state:
//!
//! ```text
//! nonce (96 bits) = page number (u32, big-endian) ‖ write counter (u64, big-endian)
//! ```
//!
//! A page written twice gets two nonces because the counter advanced. The counter's
//! high-water mark lives in the header so that **derivation resumes across a restart** — a
//! counter that reset on open would reissue every nonce it had ever issued.
//!
//! # Why AES-256-GCM
//!
//! D-75 requires the platform's own audited cipher behind one portable interface producing
//! **one byte-identical on-disk format**, and requires that where a platform cannot supply
//! the chosen construction the fallback is a vendored implementation of *that*
//! construction — never a different one chosen because it was available.
//!
//! AES-256-GCM is the construction both target platforms audit and ship: `AES.GCM` in
//! CryptoKit on macOS, and the same primitive in every Linux crypto library. Its 96-bit
//! nonce is exactly 32 + 64, which is what makes the derivation above fit without
//! truncating either field — a 192-bit construction would have more headroom and is not
//! offered by CryptoKit, and choosing it would be choosing a different construction
//! because it was available.
//!
//! # The counter must be stored with the page
//!
//! A reader knows a page's number and not which counter sealed it, so the counter is
//! written alongside the ciphertext. That is where D-76's per-page overhead comes from:
//!
//! ```text
//! sealed page = write counter (8) ‖ ciphertext (len) ‖ tag (16)
//! ```
//!
//! Twenty-four bytes per page, which "reduces usable bytes in every page, changing store
//! size and page-fault behaviour" — a cost NFR-5's benchmark measures on the reference rig,
//! rather than one this module can argue away.
//!
//! # What this does not defend against, stated rather than discovered
//!
//! **Per-page rollback.** An attacker with filesystem write access can replace a page with
//! an *older sealed version of the same page*: it carries a real counter and a real tag, so
//! it authenticates. D-76 chose independent per-page seals over one seal across the whole
//! file, and this is the cost of that choice — a whole-file seal would catch it and would
//! make every write rewrite the file.
//!
//! It is bounded rather than absent. The header's high-water mark means a rolled-back page
//! whose counter exceeds it is caught, and the [threat model](../../../docs/security/threat-model.md)
//! scopes the same-user adversary to "what a peer process can reach *without entering
//! Sift*" against a store the provider can refill. A reviewer should still know this is
//! here, because it is the kind of property that reads as an oversight when it is a trade.
//!
//! # Where the cipher comes from
//!
//! Everything above — the nonce, the additional data, the header, the counter written with
//! the page — is this module's, and is the same code on every platform. Only the AEAD call
//! itself is the platform's, behind [`backend`], which seals and opens one message under a
//! stated key, nonce and additional data and knows nothing else:
//!
//! - **macOS:** CryptoKit's `AES.GCM`. CryptoKit has no C interface, so a Swift file of four
//!   C-named functions (`platform/cryptokit.swift`, compiled by `build.rs`) is the bridge.
//! - **Everywhere else:** the vendored implementation of the same construction. D-75 names
//!   the Linux platform library as the eventual source; until it is wired, this is the
//!   fallback D-75 permits — *that* construction, vendored — not a different one.
//!
//! [`BACKEND`] says which one a build carries. The byte-for-byte fixture runs through it on
//! every platform, and on macOS every CryptoKit seal is additionally compared against the
//! vendored construction, so a disagreement (R-16) fails a test rather than a store.

use core::sync::atomic::{AtomicU64, Ordering};

pub use backend::BACKEND;

/// Identifies a file as a Sift store.
///
/// D-76: a file that cannot say what it is forces a decryption attempt against arbitrary
/// bytes, and D-32 refuses to open a newer schema rather than guessing at it.
pub const MAGIC: [u8; 8] = *b"SIFTPG01";

/// The on-disk format version.
///
/// Distinct from the *schema* version D-32 owns: this is the shape of the envelope, that
/// is the shape of what is inside it. A build refuses a file whose format version it does
/// not know, for the same reason it refuses a newer schema.
pub const FORMAT_VERSION: u16 = 1;

/// Bytes the GCM tag adds.
pub const TAG_LEN: usize = 16;
/// Bytes the stored write counter adds.
pub const COUNTER_LEN: usize = 8;
/// Total per-page overhead. See the module documentation.
pub const PAGE_OVERHEAD: usize = COUNTER_LEN + TAG_LEN;

/// The fixed-size file header.
///
/// ```text
/// 0..8    magic
/// 8..10   format version
/// 10..26  key identifier
/// 26..34  counter high-water mark
/// 34..50  retiring key identifier, zero when no rotation is in progress
/// 50..58  retiring boundary counter
/// 58..64  salt: which incarnation of the file this is (D-106)
/// ```
pub const HEADER_LEN: usize = 64;

/// Bytes of per-file salt the header carries. See [`Header::salt`].
pub const SALT_LEN: usize = 6;

/// Identifies which key a file is sealed under.
///
/// D-76 requires this so that **a file under a destroyed key is recognisable rather than
/// merely unreadable** — which is the difference between FR-4's erasure being provable and
/// being believed. It is also what lets D-22's rotation be lazy: both generations stay
/// readable while any page still carries the old identifier.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct KeyId(pub [u8; 16]);

/// A 256-bit key. Zeroed on drop.
pub struct PageKey([u8; 32]);

impl PageKey {
    #[must_use]
    pub const fn from_bytes(b: [u8; 32]) -> Self {
        Self(b)
    }

    /// The raw key. Crate-private on purpose: key material leaving this crate is how it
    /// ends up somewhere NFR-23 forbids, and the only legitimate readers are the cipher
    /// below and the derivation tests that assert two keys differ.
    pub(crate) const fn bytes(&self) -> &[u8; 32] {
        &self.0
    }
}

impl Drop for PageKey {
    fn drop(&mut self) {
        // Not a guarantee against a determined attacker in the address space — the threat
        // model puts that out of scope because the platform prevents it — but key material
        // should not outlive its use in a resident process that runs for weeks.
        for b in &mut self.0 {
            // Volatile so the write is not elided as dead.
            unsafe { core::ptr::write_volatile(b, 0) };
        }
    }
}

impl core::fmt::Debug for PageKey {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("PageKey(redacted)")
    }
}

/// What can go wrong opening a sealed page or a header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PageError {
    /// Not a Sift store. Refused rather than attempted.
    NotASiftStore,
    /// A format version this build does not know. **Refused, never guessed at.**
    UnknownFormatVersion(u16),
    /// The file is sealed under a different key than the one supplied.
    WrongKey,
    /// Authentication failed.
    ///
    /// **Indistinguishable from tampering, and therefore MUST NOT be treated as a
    /// recoverable read error.** The failure model requires the account enter *storage
    /// unavailable*, the queue be drained or exported, and recovery be removal and resync.
    FailedAuthentication,
    /// Too short to contain what it claims.
    Truncated,
    /// The page is sealed under a key generation this cipher does not hold.
    ///
    /// **Recognised, not corrupt.** D-76's identifier exists so that a page under a destroyed
    /// key reads as *that* rather than as tampering: the page's counter places it in a
    /// generation the header names, and the key for that generation was not supplied. The
    /// identifier is the generation's, so the caller can say which key it would need.
    KeyNotHeld(KeyId),
}

/// The previous key generation of a file part-way through D-22's lazy rotation.
///
/// **The boundary is a counter, and that is what makes the rotation lazy rather than a
/// flag day.** A page does not carry its key identifier on disk, but it does carry its write
/// counter, in the clear and bound into both the nonce and the additional data. The counter
/// is monotonic across the file's life and resumes above the header's high-water mark, so
/// when a rotation begins every counter the old key ever issued is at or below that mark and
/// every counter the new key issues is above it. One number therefore says which generation
/// sealed any page, without a trial decryption and without a per-page table.
///
/// Editing the boundary in the clear header cannot make a page open under the wrong key: the
/// key identifier is in the additional data and the two keys differ, so a misrouted page
/// fails authentication. It is a refusal an attacker can cause, not a forgery.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Retiring {
    /// The identifier of the key being retired.
    pub key_id: KeyId,
    /// The highest counter the retiring key may have issued. Pages whose counter is at or
    /// below this are under the retiring key; pages above it are under the current one.
    pub through: u64,
}

/// The file header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Header {
    pub format_version: u16,
    pub key_id: KeyId,
    /// The highest counter issued when this header was last written.
    ///
    /// Nonce derivation resumes **above** this, which is what makes it safe across a crash.
    pub counter_high_water: u64,
    /// The generation still being retired, while any page may carry it.
    ///
    /// Stored in bytes the first header left zero, so a file that has never rotated encodes
    /// exactly as it did before rotation existed — the byte-for-byte fixture still holds.
    pub retiring: Option<Retiring>,
    /// Chosen at random when the file is created, and fixed for its life.
    ///
    /// D-106: the key a file is sealed under is derived from its database's key, its part and
    /// this salt (`derive::part_key`). A file deleted and created again at the same path starts
    /// its counter over, and a new salt is what keeps that from reissuing the nonces of the file
    /// before it. It sits in bytes the first header left zero, so a header built by
    /// [`new`](Self::new) still encodes as the byte-for-byte fixture pins it.
    pub salt: [u8; SALT_LEN],
}

impl Header {
    #[must_use]
    pub fn new(key_id: KeyId) -> Self {
        Self {
            format_version: FORMAT_VERSION,
            key_id,
            counter_high_water: 0,
            retiring: None,
            salt: [0u8; SALT_LEN],
        }
    }

    #[must_use]
    pub fn encode(&self) -> [u8; HEADER_LEN] {
        let mut out = [0u8; HEADER_LEN];
        out[0..8].copy_from_slice(&MAGIC);
        out[8..10].copy_from_slice(&self.format_version.to_be_bytes());
        out[10..26].copy_from_slice(&self.key_id.0);
        out[26..34].copy_from_slice(&self.counter_high_water.to_be_bytes());
        if let Some(retiring) = self.retiring {
            out[34..50].copy_from_slice(&retiring.key_id.0);
            out[50..58].copy_from_slice(&retiring.through.to_be_bytes());
        }
        out[58..64].copy_from_slice(&self.salt);
        out
    }

    /// # Errors
    /// Refuses anything that is not a Sift store of a known format version.
    pub fn decode(bytes: &[u8]) -> Result<Self, PageError> {
        if bytes.len() < HEADER_LEN {
            return Err(PageError::Truncated);
        }
        if bytes[0..8] != MAGIC {
            return Err(PageError::NotASiftStore);
        }
        let format_version = u16::from_be_bytes([bytes[8], bytes[9]]);
        if format_version != FORMAT_VERSION {
            return Err(PageError::UnknownFormatVersion(format_version));
        }
        let mut key_id = [0u8; 16];
        key_id.copy_from_slice(&bytes[10..26]);
        let mut hw = [0u8; 8];
        hw.copy_from_slice(&bytes[26..34]);
        // An all-zero identifier is the "never rotated" encoding. A derived identifier is a
        // BLAKE3 output, so zero is not one a real key has.
        let mut retiring_id = [0u8; 16];
        retiring_id.copy_from_slice(&bytes[34..50]);
        let mut through = [0u8; 8];
        through.copy_from_slice(&bytes[50..58]);
        let retiring = (retiring_id != [0u8; 16]).then(|| Retiring {
            key_id: KeyId(retiring_id),
            through: u64::from_be_bytes(through),
        });
        let mut salt = [0u8; SALT_LEN];
        salt.copy_from_slice(&bytes[58..64]);
        Ok(Self {
            format_version,
            key_id: KeyId(key_id),
            counter_high_water: u64::from_be_bytes(hw),
            retiring,
            salt,
        })
    }

    /// The generation a page with this stored counter was sealed under.
    ///
    /// Counter zero is never issued — [`PageCipher::seal`] pre-increments — so a zero counter
    /// is space that was never sealed, and belongs to no generation.
    #[must_use]
    pub fn generation_of(&self, counter: u64) -> Option<KeyId> {
        if counter == 0 {
            return None;
        }
        match self.retiring {
            Some(r) if counter <= r.through => Some(r.key_id),
            _ => Some(self.key_id),
        }
    }
}

/// The retiring generation, as a cipher holds it.
struct Previous {
    /// `None` where the retiring key was not supplied — destroyed, or simply not presented.
    cipher: Option<backend::Aead>,
    retiring: Retiring,
}

/// Seals and opens the pages of one file.
///
/// Seals only ever under the current key. Opens under the current key, or — for a page whose
/// counter places it in the retiring generation — under the retiring key, which is how D-22's
/// rotation leaves both generations readable while any page still carries the old one.
pub struct PageCipher {
    cipher: backend::Aead,
    key_id: KeyId,
    previous: Option<Previous>,
    /// The file's salt, carried so every header this cipher writes keeps it.
    salt: [u8; SALT_LEN],
    counter: AtomicU64,
}

impl core::fmt::Debug for PageCipher {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("PageCipher")
            .field("key_id", &self.key_id)
            .field("retiring", &self.retiring())
            .finish_non_exhaustive()
    }
}

impl PageCipher {
    /// Open a file's cipher, resuming the counter **above** the header's high-water mark.
    ///
    /// Where the header names a retiring generation, its pages are recognised and refused
    /// with [`PageError::KeyNotHeld`]; [`with_retiring`](Self::with_retiring) is the
    /// constructor that can open them.
    #[must_use]
    pub fn new(key: &PageKey, header: &Header) -> Self {
        Self::build(key, header, None)
    }

    /// Open a file's cipher with both generations: the current key the header names, and the
    /// retiring key its [`Retiring`] names.
    ///
    /// A header with no retiring generation ignores `retiring` — there is nothing for it to
    /// open, and holding a key with no use is key material outliving its purpose.
    #[must_use]
    pub fn with_retiring(key: &PageKey, header: &Header, retiring: &PageKey) -> Self {
        Self::build(key, header, Some(retiring))
    }

    fn build(key: &PageKey, header: &Header, retiring_key: Option<&PageKey>) -> Self {
        let cipher = backend::Aead::new(key.bytes());
        let previous = header.retiring.map(|retiring| Previous {
            cipher: retiring_key.map(|k| backend::Aead::new(k.bytes())),
            retiring,
        });
        Self {
            cipher,
            key_id: header.key_id,
            previous,
            salt: header.salt,
            counter: AtomicU64::new(header.counter_high_water),
        }
    }

    #[must_use]
    pub const fn key_id(&self) -> KeyId {
        self.key_id
    }

    /// The generation being retired, if this file is part-way through a rotation.
    #[must_use]
    pub fn retiring(&self) -> Option<Retiring> {
        self.previous.as_ref().map(|p| p.retiring)
    }

    /// The header to write with a given high-water mark: this cipher's key identifier, its
    /// retiring generation and its salt, so that writing a header can never forget a rotation
    /// or re-key the file it describes.
    #[must_use]
    pub fn header(&self, counter_high_water: u64) -> Header {
        Header {
            format_version: FORMAT_VERSION,
            key_id: self.key_id,
            counter_high_water,
            retiring: self.retiring(),
            salt: self.salt,
        }
    }

    /// The counter to record in the header. Written **before** the pages it covers, so a
    /// crash leaves the mark ahead of reality rather than behind it — ahead wastes counter
    /// values, behind reissues nonces.
    #[must_use]
    pub fn high_water(&self) -> u64 {
        self.counter.load(Ordering::SeqCst)
    }

    /// Seal one page.
    ///
    /// # Errors
    /// Only if the underlying AEAD fails, which for this construction means the input is
    /// implausibly large.
    pub fn seal(&self, page_number: u32, plaintext: &[u8]) -> Result<Vec<u8>, PageError> {
        let counter = self.counter.fetch_add(1, Ordering::SeqCst) + 1;
        self.seal_with_counter(page_number, counter, plaintext)
    }

    /// Seal with a stated counter. Exposed so that the byte-for-byte fixture can be
    /// reproduced exactly; ordinary writes go through [`seal`](Self::seal).
    ///
    /// # Errors
    /// As [`seal`](Self::seal).
    pub fn seal_with_counter(
        &self,
        page_number: u32,
        counter: u64,
        plaintext: &[u8],
    ) -> Result<Vec<u8>, PageError> {
        let nonce = nonce_for(page_number, counter);
        let aad = aad_for(self.key_id, page_number, counter);
        let mut out = vec![0u8; COUNTER_LEN + plaintext.len() + TAG_LEN];
        out[..COUNTER_LEN].copy_from_slice(&counter.to_be_bytes());
        self.cipher
            .seal(&nonce, &aad, plaintext, &mut out[COUNTER_LEN..])
            .map_err(|()| PageError::FailedAuthentication)?;
        Ok(out)
    }

    /// Open one page.
    ///
    /// # Errors
    /// [`PageError::FailedAuthentication`] on any tampering, on a page presented under the
    /// wrong number, or under the wrong key. [`PageError::KeyNotHeld`] for a page of the
    /// retiring generation when the retiring key was not supplied.
    pub fn open(&self, page_number: u32, sealed: &[u8]) -> Result<Vec<u8>, PageError> {
        if sealed.len() < PAGE_OVERHEAD {
            return Err(PageError::Truncated);
        }
        let mut c = [0u8; 8];
        c.copy_from_slice(&sealed[..COUNTER_LEN]);
        let counter = u64::from_be_bytes(c);

        // Which generation sealed it, from the counter alone. See [`Retiring`].
        let (cipher, key_id) = match &self.previous {
            Some(p) if counter <= p.retiring.through => match &p.cipher {
                Some(cipher) => (cipher, p.retiring.key_id),
                None => return Err(PageError::KeyNotHeld(p.retiring.key_id)),
            },
            _ => (&self.cipher, self.key_id),
        };

        let nonce = nonce_for(page_number, counter);
        let aad = aad_for(key_id, page_number, counter);
        let body = &sealed[COUNTER_LEN..];
        let mut out = vec![0u8; body.len() - TAG_LEN];
        cipher
            .open(&nonce, &aad, body, &mut out)
            .map_err(|()| PageError::FailedAuthentication)?;
        Ok(out)
    }
}

/// The one call that is the platform's: AES-256-GCM over one message.
///
/// Both implementations keep the same contract, and it is all of D-75's "one interface":
///
/// - `new` takes the 32-byte key.
/// - `seal` writes `plaintext.len() + 16` bytes into `out` — ciphertext, then the tag.
/// - `open` takes that shape back and writes `sealed.len() - 16` bytes, only on a verified tag.
/// - Any failure is `Err(())`, undistinguished, because the caller must treat every one as
///   [`PageError::FailedAuthentication`].
///
/// Callers size `out` exactly; a mismatch is a failure, never a partial write.
mod backend;

/// `page number ‖ counter`, which is exactly 96 bits.
fn nonce_for(page_number: u32, counter: u64) -> [u8; 12] {
    let mut n = [0u8; 12];
    n[0..4].copy_from_slice(&page_number.to_be_bytes());
    n[4..12].copy_from_slice(&counter.to_be_bytes());
    n
}

/// Additional authenticated data.
///
/// The nonce already binds the page number and counter cryptographically, so this is
/// belt and braces for those two — but the key identifier and format version are *not* in
/// the nonce, and binding them here is what makes a key-confusion or a format-downgrade
/// attempt fail as authentication rather than succeed as a decrypt.
fn aad_for(key_id: KeyId, page_number: u32, counter: u64) -> [u8; 8 + 2 + 16 + 4 + 8] {
    let mut aad = [0u8; 38];
    aad[0..8].copy_from_slice(&MAGIC);
    aad[8..10].copy_from_slice(&FORMAT_VERSION.to_be_bytes());
    aad[10..26].copy_from_slice(&key_id.0);
    aad[26..30].copy_from_slice(&page_number.to_be_bytes());
    aad[30..38].copy_from_slice(&counter.to_be_bytes());
    aad
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod byte_for_byte;

#[cfg(all(test, target_os = "macos"))]
mod cryptokit_agrees_with_the_vendored_construction;
