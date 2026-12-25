//! SCRAM-SHA-256, the client's half: RFC 5802 with RFC 7677's hash and RFC 9266's binding.
//!
//! # Why the construction is written here
//!
//! HMAC and PBKDF2 are a few lines over the hash the tree already vendors, and RFC 7677's own
//! exchange checks the whole of it. What is taken from a crate is what cannot be checked by a
//! test vector: the hash, the wiping, and the constant-time comparison.
//!
//! The hash's internal state is not wiped, because the vendored version of it cannot be. What
//! that leaves in freed memory is a digest of the password, never the password.

use super::secret::{Secret, decode, encode, joined};
use sha2::{Digest, Sha256};
use sift_foundation::limits::{L56_SCRAM_ITERATIONS, L56_SCRAM_ITERATIONS_FLOOR};
use subtle::ConstantTimeEq as _;
use zeroize::Zeroizing;

type Hash = Zeroizing<[u8; 32]>;

/// What the client says about binding the sign-in to the TLS connection.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Binding {
    /// It is bound, to this value.
    Bound([u8; 32]),
    /// Sift could have bound it, and the server did not offer to. **A server that did offer
    /// refuses on seeing this**, which is how an offer removed on the way is found out.
    NotOffered,
    /// Sift has nothing to bind to, or a person chose not to.
    Unsupported,
}

impl Binding {
    fn header(self) -> &'static str {
        match self {
            Self::Bound(_) => "p=tls-exporter,,",
            Self::NotOffered => "y,,",
            Self::Unsupported => "n,,",
        }
    }
}

/// Why the exchange cannot go on from the server's first message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Stop {
    Malformed,
    /// Outside L-56 and its floor.
    Iterations,
    Refused(Refusal),
}

/// The reasons RFC 5802 lets a server give, as far as they differ in what to do next.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Refusal {
    Credential,
    Binding,
    Busy,
    Other,
}

impl Refusal {
    fn read(reason: &str) -> Self {
        match reason {
            "invalid-proof" | "unknown-user" | "invalid-username-encoding" => Self::Credential,
            "channel-bindings-dont-match"
            | "server-does-support-channel-binding"
            | "channel-binding-not-supported"
            | "unsupported-channel-binding-type" => Self::Binding,
            "no-resources" => Self::Busy,
            _ => Self::Other,
        }
    }
}

pub(super) struct Exchange {
    binding: Binding,
    nonce: String,
    /// The first message without its binding header, which the proof covers.
    bare: String,
}

impl Exchange {
    pub(super) fn new(user: &str, nonce: &str, binding: Binding) -> Self {
        let user = user.replace('=', "=3D").replace(',', "=2C");
        Self {
            binding,
            nonce: nonce.to_owned(),
            bare: format!("n={user},r={nonce}"),
        }
    }

    pub(super) fn first(&self) -> String {
        format!("{}{}", self.binding.header(), self.bare)
    }

    /// The answer to the server's first message, and what its last one must prove.
    ///
    /// The cost is the server's iteration count, up to L-56, so this is work for a worker and
    /// never for the main thread.
    pub(super) fn answer(
        &self,
        password: &Secret,
        challenge: &[u8],
    ) -> Result<(String, Proof), Stop> {
        let challenge = core::str::from_utf8(challenge).map_err(|_| Stop::Malformed)?;
        if let Some(reason) = challenge.strip_prefix("e=") {
            return Err(Stop::Refused(Refusal::read(reason)));
        }
        // An extension the client must understand comes first, as `m=`, and so fails here.
        let mut fields = challenge.split(',');
        let mut field = |name: &str| fields.next().and_then(|f| f.strip_prefix(name));
        let nonce = field("r=").ok_or(Stop::Malformed)?;
        let salt = field("s=").and_then(decode).ok_or(Stop::Malformed)?;
        let iterations = iterations(field("i=").ok_or(Stop::Malformed)?)?;
        // The server adds to the nonce. One that did not is replaying, or is not a server.
        let added = nonce.strip_prefix(self.nonce.as_str());
        if added.is_none_or(str::is_empty) || salt.is_empty() {
            return Err(Stop::Malformed);
        }

        let header = self.binding.header().as_bytes();
        let bound: &[u8] = match &self.binding {
            Binding::Bound(value) => value,
            Binding::NotOffered | Binding::Unsupported => &[],
        };
        let bound = encode(&joined(&[header, bound]));
        let without_proof = format!("c={},r={nonce}", String::from_utf8_lossy(&bound));
        let signed = format!("{},{challenge},{without_proof}", self.bare);

        let salted = stretch(password.expose().as_bytes(), &salt, iterations);
        let client_key = Mac::new(&*salted).of(&[b"Client Key"]);
        let stored_key: Hash = Zeroizing::new(Sha256::digest(*client_key).into());
        let mut proof = Mac::new(&*stored_key).of(&[signed.as_bytes()]);
        for (p, k) in proof.iter_mut().zip(client_key.iter()) {
            *p ^= k;
        }
        let server_key = Mac::new(&*salted).of(&[b"Server Key"]);
        let expected = Mac::new(&*server_key).of(&[signed.as_bytes()]);

        let proof = encode(&*proof);
        Ok((
            format!("{without_proof},p={}", String::from_utf8_lossy(&proof)),
            Proof(expected),
        ))
    }
}

/// The count, where it is one Sift will do the work for.
fn iterations(stated: &str) -> Result<u32, Stop> {
    if stated.is_empty() || !stated.bytes().all(|b| b.is_ascii_digit()) {
        return Err(Stop::Malformed);
    }
    // More digits than the type holds is a count past the bound, not a malformed one.
    let count = stated.parse::<u32>().map_err(|_| Stop::Iterations)?;
    if (L56_SCRAM_ITERATIONS_FLOOR..=L56_SCRAM_ITERATIONS).contains(&u64::from(count)) {
        Ok(count)
    } else {
        Err(Stop::Iterations)
    }
}

/// What the server must send to show it knows the password too.
pub(super) struct Proof(Hash);

impl Proof {
    /// Whether the server's last message proves it. A server that cannot is not the account's.
    pub(super) fn check(&self, message: &[u8]) -> Result<bool, Refusal> {
        let Ok(message) = core::str::from_utf8(message) else {
            return Ok(false);
        };
        if let Some(reason) = message.strip_prefix("e=") {
            return Err(Refusal::read(reason.split(',').next().unwrap_or(reason)));
        }
        let signature = message
            .split(',')
            .next()
            .and_then(|f| f.strip_prefix("v="))
            .and_then(decode);
        Ok(signature.is_some_and(|s| bool::from(s.as_slice().ct_eq(self.0.as_slice()))))
    }
}

/// HMAC-SHA-256 with the key already absorbed, so that each use costs two blocks.
#[derive(Clone)]
struct Mac {
    inner: Sha256,
    outer: Sha256,
}

impl Mac {
    fn new(key: &[u8]) -> Self {
        let mut block = Zeroizing::new([0_u8; 64]);
        if key.len() > block.len() {
            let short: Hash = Zeroizing::new(Sha256::digest(key).into());
            block[..32].copy_from_slice(&*short);
        } else {
            block[..key.len()].copy_from_slice(key);
        }
        let inner = Zeroizing::new(block.map(|b| b ^ 0x36));
        let outer = Zeroizing::new(block.map(|b| b ^ 0x5c));
        Self {
            inner: Sha256::new_with_prefix(*inner),
            outer: Sha256::new_with_prefix(*outer),
        }
    }

    fn of(&self, parts: &[&[u8]]) -> Hash {
        let mut inner = self.inner.clone();
        for part in parts {
            inner.update(part);
        }
        let mut outer = self.outer.clone();
        outer.update(inner.finalize());
        Zeroizing::new(outer.finalize().into())
    }
}

/// PBKDF2 for one block of output, which is what SCRAM's `Hi` is.
fn stretch(password: &[u8], salt: &[u8], iterations: u32) -> Hash {
    let mac = Mac::new(password);
    let mut last = mac.of(&[salt, &1_u32.to_be_bytes()]);
    let mut out = last.clone();
    for _ in 1..iterations {
        last = mac.of(&[&*last]);
        for (o, l) in out.iter_mut().zip(last.iter()) {
            *o ^= l;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const NONCE: &str = "rOprNGfwEbeRWgbNEkqO";
    const FIRST: &str =
        "r=rOprNGfwEbeRWgbNEkqO%hvYDpWUa2RaTCAfuxFIlj)hNlF$k0,s=W22ZaJ0SNY7soEsUEjb6gQ==,i=4096";

    fn pencil() -> Secret {
        Secret::new("pencil".to_owned())
    }

    fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|b| format!("{b:02x}")).collect()
    }

    fn stopped(challenge: &str) -> Option<Stop> {
        Exchange::new("user", NONCE, Binding::Unsupported)
            .answer(&pencil(), challenge.as_bytes())
            .err()
    }

    #[test]
    fn the_exchange_is_the_one_the_specification_prints() {
        // D-148: RFC 7677, section 3, every byte of both sides.
        let exchange = Exchange::new("user", NONCE, Binding::Unsupported);
        assert_eq!(exchange.first(), "n,,n=user,r=rOprNGfwEbeRWgbNEkqO");
        let Ok((answer, proof)) = exchange.answer(&pencil(), FIRST.as_bytes()) else {
            panic!("the specification's challenge was refused");
        };
        assert_eq!(
            answer,
            "c=biws,r=rOprNGfwEbeRWgbNEkqO%hvYDpWUa2RaTCAfuxFIlj)hNlF$k0,\
             p=dHzbZapWIk4jUhN+Ute9ytag9zjfMHgsqmmiz7AndVQ="
        );
        let proven = b"v=6rriTRBi23WpRR/wtup+mMhUZUn/dB5nLTJRsjl95G4=";
        assert_eq!(proof.check(proven), Ok(true));
        let other = b"v=7rriTRBi23WpRR/wtup+mMhUZUn/dB5nLTJRsjl95G4=";
        assert_eq!(proof.check(other), Ok(false));
        assert_eq!(proof.check(b"v="), Ok(false), "an empty proof proved it");
        assert_eq!(proof.check(b""), Ok(false));
    }

    #[test]
    fn a_key_of_any_length_is_absorbed_as_the_specification_says() {
        // RFC 4231, cases 2 and 6: a short key, and one longer than a block.
        assert_eq!(
            hex(&*Mac::new(b"Jefe").of(&[b"what do ya want ", b"for nothing?"])),
            "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
        );
        assert_eq!(
            hex(&*Mac::new(&[0xaa; 131])
                .of(&[b"Test Using Larger Than Block-Size Key - Hash Key First"])),
            "60e431591ee0b67f0d8a26aacbf5b77f8e0bc6213728c5140546040f0ee37f54"
        );
    }

    #[test]
    fn a_bound_sign_in_carries_the_connections_own_value() {
        let exchange = Exchange::new("user", NONCE, Binding::Bound([7; 32]));
        assert_eq!(
            exchange.first(),
            "p=tls-exporter,,n=user,r=rOprNGfwEbeRWgbNEkqO"
        );
        let Ok((answer, _)) = exchange.answer(&pencil(), FIRST.as_bytes()) else {
            panic!("refused");
        };
        let sent = answer
            .strip_prefix("c=")
            .and_then(|a| a.split(',').next())
            .and_then(decode)
            .unwrap();
        assert_eq!(sent, [b"p=tls-exporter,,".as_slice(), &[7; 32]].concat());
    }

    #[test]
    fn a_name_cannot_add_a_field() {
        let exchange = Exchange::new("a,r=b=c", "n", Binding::NotOffered);
        assert_eq!(exchange.first(), "y,,n=a=2Cr=3Db=3Dc,r=n");
    }

    #[test]
    fn a_count_is_accepted_only_inside_its_bounds() {
        // L-56 and its floor: too few is weak, too many is a stall.
        assert_eq!(iterations("4096"), Ok(4096));
        assert_eq!(iterations("1000000"), Ok(1_000_000));
        for past in [
            "0",
            "1",
            "4095",
            "1000001",
            "4294967296",
            "99999999999999999999",
        ] {
            assert_eq!(iterations(past), Err(Stop::Iterations), "{past}");
        }
        for not_one in ["", "-4096", "+4096", "4096 ", "0x1000"] {
            assert_eq!(iterations(not_one), Err(Stop::Malformed), "{not_one}");
        }
    }

    #[test]
    fn a_first_message_that_is_not_the_specifications_is_refused() {
        for (why, challenge) in [
            ("someone else's nonce", "r=other,s=W22Z,i=4096"),
            (
                "a nonce with nothing added",
                "r=rOprNGfwEbeRWgbNEkqO,s=W22Z,i=4096",
            ),
            ("no salt", "r=rOprNGfwEbeRWgbNEkqOx,s=,i=4096"),
            (
                "a salt in no encoding",
                "r=rOprNGfwEbeRWgbNEkqOx,s=!,i=4096",
            ),
            ("no count", "r=rOprNGfwEbeRWgbNEkqOx,s=W22Z"),
            (
                "an extension Sift must know",
                "m=x,r=rOprNGfwEbeRWgbNEkqOx,s=W22Z,i=4096",
            ),
            ("nothing", ""),
        ] {
            assert_eq!(stopped(challenge), Some(Stop::Malformed), "{why}");
        }
    }

    #[test]
    fn a_servers_reason_says_what_to_do_next() {
        for (reason, refusal) in [
            ("invalid-proof", Refusal::Credential),
            ("unknown-user", Refusal::Credential),
            ("channel-bindings-dont-match", Refusal::Binding),
            ("server-does-support-channel-binding", Refusal::Binding),
            ("unsupported-channel-binding-type", Refusal::Binding),
            ("no-resources", Refusal::Busy),
            ("other-error", Refusal::Other),
        ] {
            let message = format!("e={reason}");
            assert_eq!(stopped(&message), Some(Stop::Refused(refusal)), "{reason}");
            let proof = Proof(Zeroizing::new([0; 32]));
            assert_eq!(proof.check(message.as_bytes()), Err(refusal), "{reason}");
        }
    }
}
