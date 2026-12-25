//! What a sign-in must not leave behind: values that are wiped when dropped and never printed.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use zeroize::Zeroizing;

/// A password or an access token. Wiped when dropped; its debug form is empty (NFR-23).
pub struct Secret(Zeroizing<String>);

impl Secret {
    #[must_use]
    pub fn new(value: String) -> Self {
        Self(Zeroizing::new(value))
    }

    pub(super) fn expose(&self) -> &str {
        &self.0
    }
}

impl core::fmt::Debug for Secret {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("Secret(..)")
    }
}

/// Bytes to write to the server. They may hold the credential, so they are wiped when dropped
/// and the debug form is empty, whatever they hold.
#[derive(PartialEq, Eq)]
pub struct Outgoing(Zeroizing<Vec<u8>>);

impl Outgoing {
    #[must_use]
    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }

    /// `parts` one after another, in one allocation of the right size so none is left behind.
    pub(super) fn of(parts: &[&[u8]]) -> Self {
        Self(joined(parts))
    }
}

impl core::fmt::Debug for Outgoing {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("Outgoing(..)")
    }
}

pub(super) fn joined(parts: &[&[u8]]) -> Zeroizing<Vec<u8>> {
    let mut out = Zeroizing::new(Vec::with_capacity(parts.iter().map(|p| p.len()).sum()));
    for part in parts {
        out.extend_from_slice(part);
    }
    out
}

pub(super) fn encode(bytes: &[u8]) -> Zeroizing<Vec<u8>> {
    let mut out = Zeroizing::new(vec![0; bytes.len().div_ceil(3) * 4]);
    // The length is exact by construction, so this cannot fail; were it to, nothing is sent
    // that a server could take for a credential.
    let written = STANDARD.encode_slice(bytes, &mut out).unwrap_or(0);
    out.truncate(written);
    out
}

pub(super) fn decode(text: &str) -> Option<Vec<u8>> {
    STANDARD.decode(text).ok()
}
