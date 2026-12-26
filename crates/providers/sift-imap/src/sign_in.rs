//! D-148 — signing in to an IMAP server: TLS first, then the strongest proof both ends have.
//!
//! # It is given bytes and gives bytes
//!
//! Nothing here opens a socket, reads a clock or writes a log. The wire client (#41) carries
//! out each [`Step`]: it writes what [`Step::Send`] holds, reads, does the handshake at
//! [`Step::Secure`], and reports a connection that ended. **Nothing uses this yet**, and it has
//! signed in to no real server.
//!
//! # What the shape holds
//!
//! - **There is no plaintext mode.** A credential is sent only after [`SignIn::secured`] was
//!   told the certificate was verified, and there is no other way there.
//! - **What arrived before a STARTTLS handshake is forgotten**, the capabilities included.
//! - **A weaker sign-in than last time is refused**, and only a person can accept one, by the
//!   caller leaving [`Plan::remembered`] out.
//! - **A server using SCRAM proves itself too**, before it is called signed in.
//! - **The server's words stop here.** A [`Failure`] is one of a fixed set and carries no text,
//!   so there is none to log or to show.
//!
//! One value signs in once, on one connection. A sign-in that failed is over: its connection is
//! closed, and nothing here tries a second mechanism, because falling back is a downgrade.

mod line;
mod mechanism;
mod scram;
mod secret;
#[cfg(test)]
mod tests;

pub use mechanism::{Mechanism, Strength};
pub use secret::{Outgoing, Secret};

use line::{Code, Lines, Offer, Reply, Status};
use scram::{Binding, Exchange, Proof, Refusal, Stop};
use std::collections::VecDeque;

/// When TLS begins. There is no third choice.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Security {
    /// With the first byte. The default.
    ImplicitTls,
    /// After the server agrees to it in the clear. Only where a person chose it.
    StartTls,
}

impl Security {
    /// The port each one is served on unless a person says otherwise.
    #[must_use]
    pub const fn default_port(self) -> u16 {
        match self {
            Self::ImplicitTls => 993,
            Self::StartTls => 143,
        }
    }
}

/// What the account signs in with. One account has one kind, and neither stands in for the
/// other.
#[derive(Debug)]
pub enum Credential {
    Password(Secret),
    /// An OAuth access token.
    Bearer(Secret),
}

/// What worked last time, kept with the account. It is not a secret.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Remembered {
    pub security: Security,
    pub strength: Strength,
}

/// One sign-in, as the account's settings describe it.
#[derive(Debug)]
pub struct Plan {
    pub host: String,
    pub port: u16,
    pub security: Security,
    pub user: String,
    pub credential: Credential,
    /// `None` for an account that has never signed in, or where a person accepted a weaker
    /// sign-in than the one remembered.
    pub remembered: Option<Remembered>,
    /// Whether a person chose to sign in without binding to the connection, after a server or
    /// something in front of it refused to. Kept with the account: a server that offered binding
    /// once offers it again. It lifts no [`Plan::remembered`], which that choice also clears.
    pub unbound: bool,
}

/// How the TLS handshake ended.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Handshake {
    /// The platform's trust store accepted the certificate for this host (D-30).
    Verified {
        /// The connection's RFC 9266 value, or `None` where it has none.
        channel_binding: Option<[u8; 32]>,
    },
    Untrusted,
    Failed,
}

impl core::fmt::Debug for Handshake {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(match self {
            Self::Verified { .. } => "Verified",
            Self::Untrusted => "Untrusted",
            Self::Failed => "Failed",
        })
    }
}

/// What the caller does next.
#[derive(Debug, PartialEq, Eq)]
pub enum Step {
    /// Write this, then read.
    Send(Outgoing),
    /// Read more.
    Read,
    /// Do the TLS handshake now, throwing away anything already read, and report it with
    /// [`SignIn::secured`].
    Secure,
    SignedIn(SignedIn),
    /// Close the connection.
    Failed(Failure),
}

#[derive(PartialEq, Eq)]
pub struct SignedIn {
    pub mechanism: Mechanism,
    /// To keep with the account in place of what it had.
    pub remembered: Remembered,
    /// What the server sent after its answer, for whatever reads the connection next.
    pub unread: Vec<u8>,
}

impl core::fmt::Debug for SignedIn {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("SignedIn")
            .field("mechanism", &self.mechanism)
            .field("remembered", &self.remembered)
            .finish_non_exhaustive()
    }
}

/// Why a sign-in ended without success.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Failure {
    /// The connection ended, or the server said goodbye. **Never a refused password.**
    Dropped,
    /// The server said it cannot answer now.
    Unavailable,
    /// The platform does not trust the certificate. Nothing was sent.
    Untrusted,
    TlsFailed,
    /// STARTTLS was chosen and not offered. Nothing was sent.
    StartTlsMissing,
    /// STARTTLS was offered and then refused. Nothing was sent.
    StartTlsRefused,
    /// What answered did not speak the protocol, or went past a limit.
    Unintelligible,
    /// The server refused this password or token.
    CredentialRefused,
    /// No mechanism the server offers can carry this user name and credential.
    CredentialUnusable,
    /// The credential was accepted, or was not in question, and the server still refuses the
    /// account (D-49's *access refused*).
    AccessRefused,
    /// The server refused and did not say what. The user name, or the binding, may be why, and
    /// nothing here can tell which: **never a reason to suggest signing in unbound.**
    Declined,
    /// The server offers no mechanism Sift has.
    NoMechanism,
    /// The server offers less than it did. Nothing was sent.
    Weaker {
        remembered: Strength,
        offered: Strength,
    },
    /// The account is set to STARTTLS and last signed in over implicit TLS. Nothing was sent.
    WeakerSecurity,
    /// The server named the binding as its reason: the two ends do not see the same TLS
    /// connection, or the server cannot bind to it this way.
    BindingRefused,
    /// The server asked for too little or too much password hashing. No proof was sent.
    IterationCount,
    /// The server claimed success and did not prove it knows the password.
    ServerUnproven,
    /// The server claims to know who this is before being told.
    Preauthenticated,
}

/// What a failure asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Next {
    /// It may pass. Try again on the schedule every failed sync is on.
    Later,
    /// A new password or a new grant. Nothing more is sent until there is one.
    NewCredential,
    /// A person has to decide something, and no new password is asked for. Nothing more is sent
    /// until then.
    Person,
}

impl Failure {
    /// The table in D-148. An account stops only where what ends the failure is a person's
    /// choice in Sift, or where trying again would hand a proof to a server that failed to show
    /// it is the account's.
    #[must_use]
    pub const fn next(self) -> Next {
        match self {
            Self::Dropped
            | Self::Unavailable
            | Self::Untrusted
            | Self::TlsFailed
            | Self::StartTlsMissing
            | Self::StartTlsRefused
            | Self::Unintelligible
            | Self::Preauthenticated
            | Self::AccessRefused
            | Self::NoMechanism
            | Self::IterationCount => Next::Later,
            Self::CredentialRefused | Self::CredentialUnusable => Next::NewCredential,
            Self::Declined
            | Self::Weaker { .. }
            | Self::WeakerSecurity
            | Self::BindingRefused
            | Self::ServerUnproven => Next::Person,
        }
    }
}

/// The system gave no randomness, so no sign-in is begun (D-71).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NoRandomness;

enum State {
    Greeting,
    /// `CAPABILITY` was sent; what it has listed so far.
    Capability(Option<Offer>),
    StartTls,
    Securing,
    Authenticating(Authenticating),
    Over(Failure),
}

struct Authenticating {
    mechanism: Mechanism,
    /// What the server has still to ask for.
    pieces: VecDeque<Outgoing>,
    then: Then,
}

/// What a challenge means once the whole command has been sent.
enum Then {
    /// Nothing: the mechanism has none.
    Answer,
    /// The reason a token was refused, which is acknowledged before the refusal itself.
    BearerRefusal,
    ScramFirst(Exchange),
    ScramFinal(Proof),
    /// The server proved it knows the password.
    ScramProven,
}

/// A sign-in under way.
pub struct SignIn {
    plan: Plan,
    nonce: String,
    lines: Lines,
    state: State,
    /// Set only by [`SignIn::secured`]: the certificate was verified, and what to bind to.
    verified: Option<Option<[u8; 32]>>,
    tag: u32,
}

impl core::fmt::Debug for SignIn {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("SignIn")
            .field("security", &self.plan.security)
            .field("verified", &self.verified.is_some())
            .finish_non_exhaustive()
    }
}

impl SignIn {
    /// Begin on a connection that has just been made.
    ///
    /// # Errors
    /// Where the system has no randomness for the exchange.
    pub fn begin(plan: Plan) -> Result<(Self, Step), NoRandomness> {
        let mut random = [0; 24];
        getrandom::fill(&mut random).map_err(|_| NoRandomness)?;
        let nonce = String::from_utf8_lossy(&secret::encode(&random)).into_owned();
        Ok(Self::with_nonce(plan, nonce))
    }

    fn with_nonce(plan: Plan, nonce: String) -> (Self, Step) {
        let (state, step) = match (plan.security, plan.remembered) {
            (Security::StartTls, Some(before)) if before.security == Security::ImplicitTls => (
                State::Over(Failure::WeakerSecurity),
                Step::Failed(Failure::WeakerSecurity),
            ),
            (Security::StartTls, _) => (State::Greeting, Step::Read),
            (Security::ImplicitTls, _) => (State::Securing, Step::Secure),
        };
        let sign_in = Self {
            plan,
            nonce,
            lines: Lines::default(),
            state,
            verified: None,
            tag: 0,
        };
        (sign_in, step)
    }

    /// The handshake [`Step::Secure`] asked for has ended.
    pub fn secured(&mut self, handshake: Handshake) -> Step {
        if !matches!(self.state, State::Securing) {
            return self.fail(Failure::Unintelligible);
        }
        match handshake {
            Handshake::Untrusted => self.fail(Failure::Untrusted),
            Handshake::Failed => self.fail(Failure::TlsFailed),
            Handshake::Verified { channel_binding } => {
                self.verified = Some(channel_binding);
                match self.plan.security {
                    Security::ImplicitTls => {
                        self.state = State::Greeting;
                        Step::Read
                    }
                    // No greeting comes after this handshake, and what was offered before it
                    // was offered by anybody.
                    Security::StartTls => self.ask_capabilities(),
                }
            }
        }
    }

    /// The connection ended. Returns why the sign-in did, where that was already known.
    pub fn closed(&mut self) -> Failure {
        if let State::Over(failure) = self.state {
            return failure;
        }
        self.state = State::Over(Failure::Dropped);
        Failure::Dropped
    }

    /// The server sent `bytes`.
    ///
    /// Answering a SCRAM challenge costs up to L-56 hashes, so this is called off the main
    /// thread.
    pub fn receive(&mut self, bytes: &[u8]) -> Step {
        match self.state {
            State::Over(failure) => return Step::Failed(failure),
            // Anything that comes before the handshake is nobody's.
            State::Securing => return Step::Secure,
            _ => {}
        }
        self.lines.push(bytes);
        loop {
            let Ok(line) = self.lines.next() else {
                return self.fail(Failure::Unintelligible);
            };
            let Some(line) = line else {
                return Step::Read;
            };
            let Some(reply) = line::read(&line, &format!("S{}", self.tag)) else {
                return self.fail(Failure::Unintelligible);
            };
            let step = self.on(reply);
            if !matches!(step, Step::Read) {
                return step;
            }
        }
    }

    fn on(&mut self, reply: Reply) -> Step {
        if reply == Reply::Goodbye {
            return self.fail(Failure::Dropped);
        }
        match &mut self.state {
            State::Greeting => match reply {
                Reply::Greeting(Code::Capability(offer)) => self.offered(offer),
                Reply::Greeting(_) => self.ask_capabilities(),
                Reply::Preauthenticated => self.fail(Failure::Preauthenticated),
                _ => self.fail(Failure::Unintelligible),
            },
            State::Capability(listed) => match reply {
                Reply::Capabilities(offer) | Reply::Greeting(Code::Capability(offer)) => {
                    *listed = Some(offer);
                    Step::Read
                }
                Reply::Answer(Status::Ok, code) => {
                    let offer = match code {
                        Code::Capability(offer) => Some(offer),
                        _ => *listed,
                    };
                    match offer {
                        Some(offer) => self.offered(offer),
                        None => self.fail(Failure::Unintelligible),
                    }
                }
                Reply::Greeting(_) | Reply::Aside => Step::Read,
                _ => self.fail(Failure::Unintelligible),
            },
            State::StartTls => match reply {
                Reply::Answer(Status::Ok, _) => {
                    self.lines.discard();
                    self.state = State::Securing;
                    Step::Secure
                }
                Reply::Answer(..) => self.fail(Failure::StartTlsRefused),
                Reply::Greeting(_) | Reply::Capabilities(_) | Reply::Aside => Step::Read,
                _ => self.fail(Failure::Unintelligible),
            },
            State::Authenticating(_) => match reply {
                Reply::Prompt(challenge) => self.prompted(&challenge),
                Reply::Answer(status, code) => self.answered(status, &code),
                Reply::Greeting(_) | Reply::Capabilities(_) | Reply::Aside => Step::Read,
                _ => self.fail(Failure::Unintelligible),
            },
            State::Securing => Step::Secure,
            State::Over(failure) => Step::Failed(*failure),
        }
    }

    fn ask_capabilities(&mut self) -> Step {
        self.state = State::Capability(None);
        self.send("CAPABILITY")
    }

    fn send(&mut self, command: &str) -> Step {
        self.tag += 1;
        let line = format!("S{} {command}\r\n", self.tag);
        Step::Send(Outgoing::of(&[line.as_bytes()]))
    }

    fn offered(&mut self, offer: Offer) -> Step {
        let Some(channel_binding) = self.verified else {
            if !offer.starttls {
                return self.fail(Failure::StartTlsMissing);
            }
            self.state = State::StartTls;
            return self.send("STARTTLS");
        };
        let channel_binding = channel_binding.filter(|_| !self.plan.unbound);
        let mechanism = match mechanism::choose(&self.plan, offer, channel_binding.is_some()) {
            Ok(mechanism) => mechanism,
            Err(failure) => return self.fail(failure),
        };
        let binding = match (channel_binding, offer.scram_plus) {
            (Some(value), true) => Binding::Bound(value),
            (Some(_), false) => Binding::NotOffered,
            (None, _) => Binding::Unsupported,
        };
        let exchange = Exchange::new(&self.plan.user, &self.nonce, binding);
        self.tag += 1;
        let mut pieces = mechanism::command(
            mechanism,
            &self.plan,
            &format!("S{}", self.tag),
            offer.initial_response,
            &exchange.first(),
        );
        let Some(first) = pieces.pop_front() else {
            return self.fail(Failure::NoMechanism);
        };
        let then = match mechanism {
            Mechanism::ScramSha256Plus | Mechanism::ScramSha256 => Then::ScramFirst(exchange),
            Mechanism::OAuthBearer | Mechanism::XOAuth2 => Then::BearerRefusal,
            Mechanism::Plain | Mechanism::Login => Then::Answer,
        };
        self.state = State::Authenticating(Authenticating {
            mechanism,
            pieces,
            then,
        });
        Step::Send(first)
    }

    fn prompted(&mut self, challenge: &str) -> Step {
        let State::Authenticating(auth) = &mut self.state else {
            return self.fail(Failure::Unintelligible);
        };
        // Asking for the next piece. What the server says beside it is prose.
        if let Some(piece) = auth.pieces.pop_front() {
            return Step::Send(piece);
        }
        let failure = match core::mem::replace(&mut auth.then, Then::Answer) {
            Then::Answer | Then::ScramProven => Failure::Unintelligible,
            Then::BearerRefusal => {
                let acknowledged: &[u8] = match auth.mechanism {
                    Mechanism::OAuthBearer => b"AQ==\r\n",
                    _ => b"\r\n",
                };
                return Step::Send(Outgoing::of(&[acknowledged]));
            }
            Then::ScramFirst(exchange) => {
                let Credential::Password(password) = &self.plan.credential else {
                    return self.fail(Failure::Unintelligible);
                };
                match secret::decode(challenge)
                    .ok_or(Stop::Malformed)
                    .and_then(|c| exchange.answer(password, &c))
                {
                    Ok((answer, proof)) => {
                        auth.then = Then::ScramFinal(proof);
                        let answer = secret::encode(answer.as_bytes());
                        return Step::Send(Outgoing::of(&[&answer, b"\r\n"]));
                    }
                    Err(Stop::Malformed) => Failure::Unintelligible,
                    Err(Stop::Iterations) => Failure::IterationCount,
                    Err(Stop::Refused(refusal)) => refusal.into(),
                }
            }
            Then::ScramFinal(proof) => {
                match proof.check(&secret::decode(challenge).unwrap_or_default()) {
                    Ok(true) => {
                        auth.then = Then::ScramProven;
                        return Step::Send(Outgoing::of(&[b"\r\n"]));
                    }
                    Ok(false) => Failure::ServerUnproven,
                    Err(refusal) => refusal.into(),
                }
            }
        };
        self.fail(failure)
    }

    fn answered(&mut self, status: Status, code: &Code) -> Step {
        let State::Authenticating(auth) = &self.state else {
            return self.fail(Failure::Unintelligible);
        };
        let whole = auth.pieces.is_empty();
        match status {
            Status::Ok => match auth.then {
                Then::ScramFirst(_) | Then::ScramFinal(_) => self.fail(Failure::ServerUnproven),
                _ if !whole => self.fail(Failure::Unintelligible),
                _ => self.succeed(auth.mechanism),
            },
            // A command called bad was not judged, so without a reason nothing is blamed.
            Status::Bad => self.fail(named(code).unwrap_or(Failure::Declined)),
            Status::No => {
                let failure = named(code).unwrap_or_else(|| unnamed(auth, whole));
                self.fail(failure)
            }
        }
    }

    fn succeed(&mut self, mechanism: Mechanism) -> Step {
        // Whatever is said to this value next, the sign-in is no longer in progress.
        self.state = State::Over(Failure::Dropped);
        Step::SignedIn(SignedIn {
            mechanism,
            remembered: Remembered {
                security: self.plan.security,
                strength: mechanism.strength(),
            },
            unread: self.lines.take(),
        })
    }

    fn fail(&mut self, failure: Failure) -> Step {
        self.lines.discard();
        self.state = State::Over(failure);
        Step::Failed(failure)
    }
}

impl From<Refusal> for Failure {
    fn from(refusal: Refusal) -> Self {
        match refusal {
            Refusal::Credential => Self::CredentialRefused,
            Refusal::Binding => Self::BindingRefused,
            Refusal::Busy => Self::Unavailable,
            Refusal::Other => Self::Declined,
        }
    }
}

/// The reason a response code names, or `None` where there is no code or it names none.
///
/// **It decides, whatever had been sent**, on every mechanism alike, and on a tagged `BAD` as on
/// a `NO`: RFC 9051, section 7.1.3, lets either carry one.
fn named(code: &Code) -> Option<Failure> {
    let Code::Named(name) = code else {
        return None;
    };
    match name.as_str() {
        "UNAVAILABLE" | "SERVERBUG" | "INUSE" | "LIMIT" | "THROTTLED" => Some(Failure::Unavailable),
        "AUTHORIZATIONFAILED" | "CONTACTADMIN" | "PRIVACYREQUIRED" => Some(Failure::AccessRefused),
        "AUTHENTICATIONFAILED" | "EXPIRED" => Some(Failure::CredentialRefused),
        _ => None,
    }
}

/// What a tagged `NO` that names no reason refused. `whole` is whether the entire command had
/// been sent. The protocol's own meaning of `NO` stands, "credentials rejected", but only once a
/// password, a token or a proof was presented.
fn unnamed(auth: &Authenticating, whole: bool) -> Failure {
    match auth.then {
        // The password was right: both ends had proved it.
        Then::ScramProven => Failure::AccessRefused,
        Then::ScramFirst(_) => Failure::Declined,
        _ if whole => Failure::CredentialRefused,
        _ => Failure::Declined,
    }
}
