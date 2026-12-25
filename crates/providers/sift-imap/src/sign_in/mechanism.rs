//! Which mechanism signs in, how strong it is, and what each one sends.

use super::line::Offer;
use super::secret::{Outgoing, Secret, encode, joined};
use super::{Credential, Failure, Plan};
use std::collections::VecDeque;
use zeroize::Zeroizing;

/// How a sign-in proves who is asking. The strongest one both ends have is used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mechanism {
    /// Proves the password without sending it, and ties the proof to this connection.
    ScramSha256Plus,
    /// Proves the password without sending it.
    ScramSha256,
    /// Sends the password, inside TLS.
    Plain,
    /// Sends the password, inside TLS, for a server older than the mechanisms above.
    Login,
    /// Sends an access token, inside TLS.
    OAuthBearer,
    /// Sends an access token, inside TLS, for a server without the standard mechanism.
    XOAuth2,
}

/// What a mechanism leaves whoever answers the connection knowing, weakest first.
///
/// **Mechanisms that send the same secret are one strength.** A server that replaces PLAIN with
/// LOGIN is told exactly what it was told before, so refusing it would protect nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Strength {
    /// The password or token itself.
    Disclosed,
    /// A proof that is no use to anybody else, though it could be relayed.
    Proven,
    /// A proof that is no use on any other connection.
    Bound,
}

impl Mechanism {
    #[must_use]
    pub const fn strength(self) -> Strength {
        match self {
            Self::ScramSha256Plus => Strength::Bound,
            Self::ScramSha256 => Strength::Proven,
            Self::Plain | Self::Login | Self::OAuthBearer | Self::XOAuth2 => Strength::Disclosed,
        }
    }

    const fn name(self) -> &'static str {
        match self {
            Self::ScramSha256Plus => "SCRAM-SHA-256-PLUS",
            Self::ScramSha256 => "SCRAM-SHA-256",
            Self::Plain => "PLAIN",
            Self::Login => "LOGIN",
            Self::OAuthBearer => "OAUTHBEARER",
            Self::XOAuth2 => "XOAUTH2",
        }
    }
}

/// The strongest mechanism `offer` and `plan` share, where it is no weaker than last time.
pub(super) fn choose(plan: &Plan, offer: Offer, can_bind: bool) -> Result<Mechanism, Failure> {
    let chosen = match &plan.credential {
        Credential::Password(password) => {
            if [plan.user.as_str(), password.expose()]
                .iter()
                .any(|s| s.is_empty() || s.contains('\0'))
            {
                return Err(Failure::CredentialUnusable);
            }
            let provable =
                needs_no_preparation(&plan.user) && needs_no_preparation(password.expose());
            if offer.scram_plus && can_bind && provable {
                Mechanism::ScramSha256Plus
            } else if offer.scram && provable {
                Mechanism::ScramSha256
            } else if offer.plain {
                Mechanism::Plain
            } else if !offer.login_disabled {
                Mechanism::Login
            } else if !provable && (offer.scram || offer.scram_plus && can_bind) {
                return Err(Failure::CredentialUnusable);
            } else {
                return Err(Failure::NoMechanism);
            }
        }
        Credential::Bearer(token) => {
            // Either one could otherwise end its own field and begin another.
            if plan.user.is_empty()
                || plan.user.chars().any(char::is_control)
                || token.expose().is_empty()
                || !token.expose().bytes().all(|b| b.is_ascii_graphic())
            {
                return Err(Failure::CredentialUnusable);
            }
            if offer.oauthbearer {
                Mechanism::OAuthBearer
            } else if offer.xoauth2 {
                Mechanism::XOAuth2
            } else {
                return Err(Failure::NoMechanism);
            }
        }
    };
    match plan.remembered {
        Some(before) if chosen.strength() < before.strength => Err(Failure::Weaker {
            remembered: before.strength,
            offered: chosen.strength(),
        }),
        _ => Ok(chosen),
    }
}

/// Whether SCRAM's preparation of a string would change nothing: printable ASCII.
///
/// RFC 5802 has a client either prepare other text or refuse it. Sift refuses it, so SCRAM is
/// not used for such a password — see D-148 for what that costs.
fn needs_no_preparation(text: &str) -> bool {
    text.bytes().all(|b| (b' '..=b'~').contains(&b))
}

/// The command that begins `mechanism`, in the pieces the server must ask for one at a time.
/// **The secret, where one is sent at all, is only ever in the last.**
pub(super) fn command(
    mechanism: Mechanism,
    plan: &Plan,
    tag: &str,
    initial_response: bool,
    scram_first: &str,
) -> VecDeque<Outgoing> {
    let user = plan.user.as_bytes();
    let secret: &Secret = match &plan.credential {
        Credential::Password(secret) | Credential::Bearer(secret) => secret,
    };
    let secret = secret.expose().as_bytes();
    let response = match mechanism {
        Mechanism::Login => return login(tag, user, secret),
        Mechanism::ScramSha256Plus | Mechanism::ScramSha256 => joined(&[scram_first.as_bytes()]),
        Mechanism::Plain => joined(&[b"\0", user, b"\0", secret]),
        Mechanism::OAuthBearer => {
            let name = plan.user.replace('=', "=3D").replace(',', "=2C");
            let at = format!("n,a={name},\x01host={}\x01port={}", plan.host, plan.port);
            joined(&[at.as_bytes(), b"\x01auth=Bearer ", secret, b"\x01\x01"])
        }
        Mechanism::XOAuth2 => joined(&[b"user=", user, b"\x01auth=Bearer ", secret, b"\x01\x01"]),
    };
    let response = encode(&response);
    let start = format!("{tag} AUTHENTICATE {}", mechanism.name());
    if initial_response {
        VecDeque::from([Outgoing::of(&[start.as_bytes(), b" ", &response, b"\r\n"])])
    } else {
        VecDeque::from([
            Outgoing::of(&[start.as_bytes(), b"\r\n"]),
            Outgoing::of(&[&response, b"\r\n"]),
        ])
    }
}

/// `LOGIN`, whose arguments are strings: quoted where that can carry them, and otherwise a
/// counted literal the server asks for.
fn login(tag: &str, user: &[u8], password: &[u8]) -> VecDeque<Outgoing> {
    let mut pieces = VecDeque::new();
    let mut line = joined(&[tag.as_bytes(), b" LOGIN"]);
    for argument in [user, password] {
        if let Some(quoted) = quoted(argument) {
            line = joined(&[&line, b" ", &quoted]);
        } else {
            let count = format!(" {{{}}}\r\n", argument.len());
            pieces.push_back(Outgoing::of(&[&line, count.as_bytes()]));
            line = joined(&[argument]);
        }
    }
    pieces.push_back(Outgoing::of(&[&line, b"\r\n"]));
    pieces
}

fn quoted(text: &[u8]) -> Option<Zeroizing<Vec<u8>>> {
    if !text.iter().all(|b| (b' '..=b'~').contains(b)) {
        return None;
    }
    let mut out = Zeroizing::new(Vec::with_capacity(text.len() * 2 + 2));
    out.push(b'"');
    for byte in text {
        if matches!(byte, b'"' | b'\\') {
            out.push(b'\\');
        }
        out.push(*byte);
    }
    out.push(b'"');
    Some(out)
}
