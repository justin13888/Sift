//! The transport an adapter speaks over, and D-65's fixture-replay harness.
//!
//! # Why the transport is a trait
//!
//! `docs/build/verification.md` puts the fixture-and-replay harness in P0, before the
//! adapters it tests, and gives two reasons that are really one: it **makes NFR-29's
//! degradation assertable against servers nobody has**, and it turns D-31's warning — that
//! "small subset of IMAP" has defeated better-resourced projects — into a growing corpus
//! rather than a growing worry.
//!
//! Neither is possible if an adapter talks to a socket directly.
//!
//! **Fixtures MUST be scrubbed of addresses, subjects and content before they are
//! committed.** NFR-22 reaches the test tree: a corpus of real mail in a public repository
//! is the disclosure the whole privacy posture exists to prevent, arriving through the door
//! nobody was watching.
//!
//! # The request is split from the exchange, deliberately
//!
//! [`Exchange`] is verb and target and nothing else, because it is the **fixture key**.
//! Headers are carried beside it in [`Request`], and a bearer token, an idempotency key and
//! a content type are exactly the parts of a request that differ between two runs of the
//! same session. A fixture keyed on them would match nothing on the second run, and a
//! corpus scrubbed of them would be a corpus of keys that no longer identify anything.

use std::collections::BTreeMap;

pub mod hangup;
pub use hangup::Hangup;

/// A request, in the shape every provider's transport shares.
///
/// **This is the fixture key.** It holds what identifies the exchange and nothing that
/// varies between two runs of the same session.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Exchange {
    /// The protocol verb or HTTP method.
    pub verb: String,
    /// The endpoint, command, or path.
    pub target: String,
}

impl Exchange {
    pub fn new(verb: &str, target: &str) -> Self {
        Self {
            verb: verb.to_owned(),
            target: target.to_owned(),
        }
    }
}

/// One request: the exchange that identifies it, the headers that authorize it, and a body.
#[derive(Debug, Clone)]
pub struct Request<'a> {
    pub exchange: Exchange,
    /// Header names are compared case-insensitively by the transport; they are stored as the
    /// caller wrote them.
    pub headers: Vec<(String, String)>,
    pub body: &'a [u8],
    /// Whether the caller declares that the request changes nothing on the server, so that
    /// sending it twice is the same as sending it once.
    ///
    /// A `GET` or `HEAD` is that by its verb. A `POST` is only by its caller's word — a
    /// protocol that carries reads and writes over the one verb knows which a body is, and the
    /// transport does not. Kept beside the exchange, not in it: it is not part of what a
    /// fixture is keyed on.
    pub replayable: bool,
    /// How long the far end may withhold its answer, where the caller expects it to: a
    /// long-polled change stream answers only when something changes (#176).
    ///
    /// `None` is every other request, which the transport waits for under its own short I/O
    /// timeout. `Some` replaces that wait for this exchange's answer only, and an answer the
    /// far end withheld past it is lost as any unanswered read is — the hold running out, and
    /// **not redialled**: a stream that said nothing for the whole hold has nothing to say on a
    /// second connection either.
    pub held: Option<core::time::Duration>,
}

impl<'a> Request<'a> {
    #[must_use]
    pub fn new(verb: &str, target: &str) -> Self {
        Self {
            exchange: Exchange::new(verb, target),
            headers: Vec::new(),
            body: &[],
            replayable: false,
            held: None,
        }
    }

    /// Declare that the far end may withhold its answer for up to `hold`, as the `held` field
    /// says.
    #[must_use]
    pub const fn held(mut self, hold: core::time::Duration) -> Self {
        self.held = Some(hold);
        self
    }

    /// Declare whether this request changes nothing on the server, as the `replayable` field
    /// says.
    #[must_use]
    pub const fn replayable(mut self, replayable: bool) -> Self {
        self.replayable = replayable;
        self
    }

    /// Whether a transport may send this request again after an attempt whose outcome is
    /// unknown: its verb is `GET` or `HEAD`, or its caller declared it `replayable`.
    #[must_use]
    pub fn may_be_reissued(&self) -> bool {
        self.replayable || matches!(self.exchange.verb.as_str(), "GET" | "HEAD")
    }

    #[must_use]
    pub fn header(mut self, name: &str, value: &str) -> Self {
        self.headers.push((name.to_owned(), value.to_owned()));
        self
    }

    #[must_use]
    pub const fn body(mut self, body: &'a [u8]) -> Self {
        self.body = body;
        self
    }
}

/// One answer.
///
/// **The status crosses the transport boundary rather than being collapsed into an error.**
/// The distinction an adapter needs most is between two failures that are both "the server
/// said no": a cursor the server no longer accepts is D-82's `Invalidated` and NFR-18's
/// recovery, while a message that is simply gone is an ordinary removal. Collapsing both
/// into a refusal would make a routine delta look like a broken account.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Response {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Response {
    #[must_use]
    pub fn ok(body: &[u8]) -> Self {
        Self {
            status: 200,
            headers: Vec::new(),
            body: body.to_vec(),
        }
    }

    #[must_use]
    pub const fn is_success(&self) -> bool {
        self.status >= 200 && self.status < 300
    }

    /// A header, matched case-insensitively.
    #[must_use]
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
}

/// Where on an established connection an exchange was lost — what a
/// [`TransportError::Unknown`] carries (#284).
///
/// A connection that could not be made at all is not one of these: that is
/// [`TransportError::Unresolved`] or [`TransportError::Unreachable`]. Each stage is decided by
/// the transport from the socket's own state, never from text the far end sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    /// The TLS handshake failed for a reason other than an untrusted certificate: a protocol
    /// or cipher the far end would not agree to, an alert, or a close mid-handshake. Nothing
    /// was sent.
    Tls,
    /// Writing the request failed, for a reason other than the far end closing.
    Write,
    /// The far end closed or reset the connection before any byte of an answer arrived.
    Reset,
    /// The answer's first byte did not arrive before the read timed out.
    FirstByte,
    /// Reading the answer failed in a way that is neither a close nor a timeout, or an answer
    /// began and was cut off, or was not HTTP this transport reads.
    Answer,
}

impl Stage {
    /// The stage's name, as the log writes it: lowercase ASCII letters and `_`.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Tls => "tls",
            Self::Write => "write",
            Self::Reset => "reset",
            Self::FirstByte => "first_byte",
            Self::Answer => "answer",
        }
    }
}

/// What can go wrong on the wire.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TransportError {
    /// Retryable. The scheduler decides when, under D-87 and L-24 — never the adapter, and
    /// never by sleeping.
    Transient,
    /// The provider asked for a delay.
    ///
    /// **A deadline on the timing wheel, never a sleep.** A sleeping adapter is a per-account
    /// sleep loop, which D-25 prohibits outright — and the stated delay is a *floor* rather
    /// than an instruction, because the wheel coalesces and a throttled account resumes on
    /// the first tick at or after the instant.
    Throttled { retry_after_millis: u64 },
    /// The host name did not resolve. Retryable, as [`Self::Transient`] is: it may be the
    /// network rather than the name. Kept apart from it so a log can say which (NFR-55).
    Unresolved,
    /// The name resolved and no address it named accepted a connection. Retryable.
    Unreachable,
    /// The far end answered with a server error that states no delay. Retryable — the
    /// provider's own trouble, not the account's — with the status kept for the log.
    ServerError { status: u16 },
    /// The name resolved only to addresses this transport may not dial: the network policy
    /// that keeps a sender from aiming the reader's machine at their own network.
    Inadmissible(String),
    /// The provider refused, in its own well-formed terms.
    Refused(String),
    /// The server's certificate did not verify against the platform's trust store (D-30).
    ///
    /// Kept apart from [`Self::Refused`] because it is the one setup failure a person can act
    /// on — a self-signed certificate, a name the certificate does not cover, an inspection
    /// proxy — and FR-1's add flow says which it was. Nothing was sent: verification happens
    /// before the request is written.
    Untrusted,
    /// The request went out and no answer came back, failing at the [`Stage`] it carries.
    ///
    /// D-85 moves the intent to *Reconciling*: the adapter establishes server state before
    /// retrying rather than blindly replaying, which is what NFR-17 means by exactly-once
    /// **observable**. The stage changes none of that; it is what NFR-55's log and the
    /// account's condition say about *where* the exchange was lost (#284).
    Unknown(Stage),
    /// The answer exceeded L-13 without the explicit confirmation NFR-39 requires.
    ///
    /// Refused rather than truncated, which is `docs/limits.md`'s rule for every bound it
    /// holds bar one: a truncated answer is one whose shape the sender chose.
    TooLarge { limit_bytes: u64 },
    /// No fixture covers this exchange. Only reachable under replay.
    NoFixture(Exchange),
}

impl TransportError {
    /// Whether the server answered, and this is what became of its answer.
    ///
    /// A [`Self::Refused`] is not taken for one: it is also a connection that could not be set
    /// up, and missing an answer costs less than inventing one.
    #[must_use]
    pub const fn is_answer(&self) -> bool {
        matches!(
            self,
            Self::Throttled { .. } | Self::ServerError { .. } | Self::TooLarge { .. }
        )
    }

    /// The failure's kind, for NFR-55's log. The text a variant carries is not consulted.
    #[must_use]
    pub const fn reason(&self) -> crate::adapter::Reason {
        use crate::adapter::Reason;
        match self {
            // Retryable at the scheduler's discretion and saying nothing more specific: a
            // socket that could not be configured, or a replayed fault.
            Self::Transient => Reason::Retryable,
            Self::Unresolved => Reason::NameUnresolved,
            Self::Unreachable => Reason::Unreachable,
            Self::ServerError { status } => Reason::Status(*status),
            Self::Throttled { .. } => Reason::Throttled,
            Self::Inadmissible(_) => Reason::AddressRefused,
            Self::Refused(_) => Reason::TransportRefused,
            Self::Untrusted => Reason::CertificateUntrusted,
            Self::Unknown(stage) => Reason::NoAnswer(*stage),
            Self::TooLarge { .. } => Reason::TooLarge,
            Self::NoFixture(_) => Reason::NoFixture,
        }
    }
}

/// What an adapter uses to reach a provider.
pub trait Transport {
    /// # Errors
    /// See [`TransportError`].
    fn exchange(&mut self, request: &Request<'_>) -> Result<Response, TransportError>;

    /// Bytes actually written to and read from the socket, since the transport was created.
    ///
    /// FR-36 counts **bytes on the wire**, which is neither the body's length nor the
    /// decoded length: it is what the interface carried, compression, headers, and the
    /// handshake included. A transport that reported the decoded body would understate a
    /// gzipped feed and overstate nothing, which is the wrong direction for a data cap.
    ///
    /// The default is zero for transports that do not touch a socket — the replay harness
    /// is not on anybody's data plan.
    fn wire_bytes(&self) -> (u64, u64) {
        (0, 0)
    }
}

/// How many exchanges a server has answered, counted by the adapter where each one ends.
///
/// An adapter can settle what it was asked from what it already holds, or refuse it, without a
/// request, so its result alone does not say a server was reached (#404). This does.
#[derive(Debug, Default)]
pub struct AnswerCount(core::cell::Cell<u64>);

impl AnswerCount {
    /// `exchanged`, counted if the server answered it.
    ///
    /// # Errors
    /// `exchanged`'s own.
    pub fn heard(
        &self,
        exchanged: Result<Response, TransportError>,
    ) -> Result<Response, TransportError> {
        if exchanged
            .as_ref()
            .map_or_else(TransportError::is_answer, |_| true)
        {
            self.0.set(self.0.get().saturating_add(1));
        }
        exchanged
    }

    /// How many there have been.
    #[must_use]
    pub const fn total(&self) -> u64 {
        self.0.get()
    }
}

/// D-65's fixture-and-replay harness.
///
/// Replays recorded exchanges, and **fails loudly on one it has never seen**. An unrecorded
/// exchange returning an empty success would let an adapter quietly change what it asks for,
/// which is the drift a fixture corpus exists to catch.
#[derive(Debug, Default)]
pub struct Replay {
    responses: BTreeMap<Exchange, Vec<Response>>,
    /// Exchanges the adapter actually performed, in order.
    ///
    /// Recorded so a test can assert on *what was asked*, not only on what came back.
    /// "Sift MUST NOT fetch whole messages" is a claim about requests, and only this can
    /// check it.
    pub performed: Vec<Exchange>,
    /// The headers each performed request carried, in step with `performed`.
    ///
    /// "No scope is requested for sending" and "the idempotency key is the
    /// client-assigned intent identifier" are both claims about headers, and neither is
    /// checkable against a response.
    pub headers: Vec<Vec<(String, String)>>,
    /// The bodies each performed request carried, in step with `performed`.
    pub bodies: Vec<Vec<u8>>,
    /// Whether each performed request [may be reissued](Request::may_be_reissued), in step with
    /// `performed`.
    ///
    /// The transport sends a lost read once more and never a lost write (NFR-17, #284); which
    /// one a request is, is the adapter's declaration, and only this can check it.
    pub reissuable: Vec<bool>,
    /// How long each performed request let the far end withhold its answer, in step with
    /// `performed` — [`Request::held`].
    ///
    /// A change stream held under the transport's short timeout would be lost every half
    /// minute, so whether the adapter declared its hold is a claim about the request (#176).
    pub held: Vec<Option<core::time::Duration>>,
    /// Deliberate failures, keyed by how many times the exchange has been seen.
    faults: BTreeMap<(Exchange, usize), TransportError>,
    /// How many times each exchange has been performed.
    ///
    /// Kept apart from the record, because which fixture answers — the *n*th page, the *n*th
    /// fault — depends on it whether or not anything is recorded. One entry per distinct
    /// exchange that has a response or a fault; an exchange the fixtures do not know fails
    /// loudly and gets no entry, so it is bounded by the corpus rather than by how long the
    /// replay runs or what it is asked for.
    seen: BTreeMap<Exchange, usize>,
    /// Whether `performed`, `headers`, `bodies`, `reissuable` and `held` are kept.
    ///
    /// A test asserts on them, so they are kept by default. A replay handed to the
    /// application as a recorded account is boxed behind an adapter where nothing can read
    /// them, and it lives as long as the account: kept there, they are one entry per request
    /// for the life of the process — NFR-12's ratchet, found by the soak (#89).
    unrecorded: bool,
}

impl Replay {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Stop recording what is asked for. Answers, paging and faults are unchanged.
    ///
    /// For a replay nothing will inspect — the recorded corpus an account is added from —
    /// so that its memory is bounded by its fixtures rather than growing with every request.
    #[must_use]
    pub fn unrecorded(mut self) -> Self {
        self.unrecorded = true;
        self
    }

    /// Record a successful response. Repeated calls queue successive responses for the same
    /// exchange, which is how a paged delta is expressed.
    pub fn on(&mut self, verb: &str, target: &str, response: &[u8]) -> &mut Self {
        self.respond(verb, target, Response::ok(response))
    }

    /// Record a response with its own status — an expired cursor, a throttle, a refusal.
    pub fn respond(&mut self, verb: &str, target: &str, response: Response) -> &mut Self {
        self.responses
            .entry(Exchange::new(verb, target))
            .or_default()
            .push(response);
        self
    }

    /// Inject a failure at the *n*th occurrence of an exchange, counted from zero.
    ///
    /// Fault injection is what makes NFR-29's degradation assertable: a server that stops
    /// advertising an extension, a delta link that expires, a throttle. None of those can be
    /// arranged against a real provider on demand.
    pub fn fail_nth(
        &mut self,
        verb: &str,
        target: &str,
        n: usize,
        error: TransportError,
    ) -> &mut Self {
        self.faults.insert((Exchange::new(verb, target), n), error);
        self
    }

    /// How many times an exchange the fixtures know has been performed. An exchange with
    /// no response and no fault is never counted — it failed with `NoFixture` — so it is 0.
    #[must_use]
    pub fn count_of(&self, verb: &str, target: &str) -> usize {
        self.seen
            .get(&Exchange::new(verb, target))
            .copied()
            .unwrap_or(0)
    }

    /// The headers of the *n*th performed request.
    #[must_use]
    pub fn header_of(&self, n: usize, name: &str) -> Option<&str> {
        self.headers.get(n)?.iter().find_map(|(k, v)| {
            if k.eq_ignore_ascii_case(name) {
                Some(v.as_str())
            } else {
                None
            }
        })
    }
}

impl Transport for Replay {
    fn exchange(&mut self, request: &Request<'_>) -> Result<Response, TransportError> {
        let exchange = &request.exchange;
        // Counted by lookup rather than by scanning the record: a scan made every request
        // cost time linear in the requests before it, which is why the soak's round rate
        // fell the longer it ran.
        //
        // Only an exchange the fixtures know — a response or a fault — gets an entry, so the
        // map is bounded by the fixtures however many unknown exchanges are asked for. An
        // unknown one fails below with `NoFixture` and is never counted.
        let known = self.responses.contains_key(exchange)
            || self
                .faults
                .range((exchange.clone(), 0)..=(exchange.clone(), usize::MAX))
                .next()
                .is_some();
        let seen = match self.seen.get_mut(exchange) {
            Some(n) => {
                *n += 1;
                *n - 1
            }
            None if known => {
                self.seen.insert(exchange.clone(), 1);
                0
            }
            None => 0,
        };
        if !self.unrecorded {
            self.performed.push(exchange.clone());
            self.headers.push(request.headers.clone());
            self.bodies.push(request.body.to_vec());
            self.reissuable.push(request.may_be_reissued());
            self.held.push(request.held);
        }

        if let Some(fault) = self.faults.get(&(exchange.clone(), seen)) {
            return Err(fault.clone());
        }
        match self.responses.get(exchange) {
            Some(responses) => Ok(responses
                .get(seen)
                .or_else(|| responses.last())
                .cloned()
                .unwrap_or_else(|| Response::ok(&[]))),
            // Loudly. An unrecorded exchange returning an empty success would let an adapter
            // quietly change what it asks for.
            None => Err(TransportError::NoFixture(exchange.clone())),
        }
    }
}

/// Whether a stated retry delay is honoured by sleeping.
///
/// **Never.** D-87: it is a deadline on the wheel. A sleeping adapter is a per-account sleep
/// loop, which is the thing D-25 prohibits outright rather than tolerating.
#[must_use]
pub const fn a_stated_delay_is_slept_on() -> bool {
    false
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_transport_failure_names_its_kind_without_reading_its_text() {
        use crate::adapter::Reason;
        assert_eq!(TransportError::Unresolved.reason(), Reason::NameUnresolved);
        assert_eq!(TransportError::Unreachable.reason(), Reason::Unreachable);
        assert_eq!(
            TransportError::Inadmissible("a private address".into()).reason(),
            Reason::AddressRefused
        );
        assert_eq!(
            TransportError::ServerError { status: 502 }.reason(),
            Reason::Status(502)
        );
        assert_eq!(
            TransportError::Refused("a content coding".into()).reason(),
            Reason::TransportRefused
        );
        assert_eq!(
            TransportError::Unknown(Stage::Reset).reason(),
            Reason::NoAnswer(Stage::Reset)
        );
        assert_eq!(
            TransportError::Untrusted.reason(),
            Reason::CertificateUntrusted
        );
        assert_eq!(TransportError::Transient.reason(), Reason::Retryable);
        assert_eq!(
            TransportError::Throttled {
                retry_after_millis: 1
            }
            .reason(),
            Reason::Throttled
        );
    }

    use super::*;

    #[test]
    fn only_an_exchange_the_server_answered_is_counted() {
        let answers = AnswerCount::default();
        for lost in [
            TransportError::Transient,
            TransportError::Unresolved,
            TransportError::Unreachable,
            TransportError::Untrusted,
            TransportError::Inadmissible("a private address".into()),
            TransportError::Refused("no handshake".into()),
            TransportError::Unknown(Stage::FirstByte),
            TransportError::NoFixture(Exchange::new("GET", "/x")),
        ] {
            assert!(answers.heard(Err(lost)).is_err());
        }
        assert_eq!(answers.total(), 0);
        for (n, answered) in [
            Ok(Response::ok(b"")),
            Err(TransportError::ServerError { status: 500 }),
            Err(TransportError::Throttled {
                retry_after_millis: 0,
            }),
            Err(TransportError::TooLarge { limit_bytes: 1 }),
        ]
        .into_iter()
        .enumerate()
        {
            assert_eq!(answers.heard(answered.clone()), answered);
            assert_eq!(answers.total(), n as u64 + 1);
        }
    }

    #[test]
    fn only_a_read_or_a_request_declared_harmless_may_be_reissued() {
        // #284: NFR-17 forbids replaying a write whose outcome is unknown; a read its caller
        // vouches for is not one.
        assert!(Request::new("GET", "/x").may_be_reissued());
        assert!(Request::new("HEAD", "/x").may_be_reissued());
        assert!(!Request::new("POST", "/api").may_be_reissued());
        assert!(
            Request::new("POST", "/api")
                .replayable(true)
                .may_be_reissued()
        );
    }

    #[test]
    fn an_unrecorded_exchange_fails_loudly() {
        // Returning an empty success would let an adapter quietly change what it asks for,
        // which is the drift a fixture corpus exists to catch.
        let mut r = Replay::new();
        assert!(matches!(
            r.exchange(&Request::new("GET", "/unrecorded")),
            Err(TransportError::NoFixture(_))
        ));
    }

    #[test]
    fn successive_responses_express_a_paged_delta() {
        let mut r = Replay::new();
        r.on("POST", "/delta", b"page1")
            .on("POST", "/delta", b"page2");
        let q = Request::new("POST", "/delta");
        assert_eq!(r.exchange(&q).map(|x| x.body), Ok(b"page1".to_vec()));
        assert_eq!(r.exchange(&q).map(|x| x.body), Ok(b"page2".to_vec()));
        assert_eq!(
            r.exchange(&q).map(|x| x.body),
            Ok(b"page2".to_vec()),
            "the last page repeats"
        );
    }

    #[test]
    fn a_fault_can_be_injected_at_a_chosen_attempt() {
        // NFR-29's degradations cannot be arranged against a real provider on demand.
        let mut r = Replay::new();
        r.on("GET", "/x", b"ok").fail_nth(
            "GET",
            "/x",
            1,
            TransportError::Throttled {
                retry_after_millis: 5_000,
            },
        );
        let q = Request::new("GET", "/x");
        assert!(r.exchange(&q).is_ok());
        assert!(matches!(
            r.exchange(&q),
            Err(TransportError::Throttled { .. })
        ));
        assert!(r.exchange(&q).is_ok(), "the fault repeated");
    }

    #[test]
    fn what_was_asked_for_is_recorded_not_only_what_came_back() {
        // "Sift MUST NOT fetch whole messages" is a claim about *requests*, and only this can
        // check it.
        let mut r = Replay::new();
        r.on("GET", "/envelopes", b"[]");
        let _ = r.exchange(&Request::new("GET", "/envelopes").header("Authorization", "Bearer x"));
        assert_eq!(r.performed, vec![Exchange::new("GET", "/envelopes")]);
        assert_eq!(r.count_of("GET", "/envelopes"), 1);
        assert_eq!(r.header_of(0, "authorization"), Some("Bearer x"));
    }

    #[test]
    fn an_unrecorded_replay_keeps_nothing_per_request_and_still_pages_and_faults() {
        // #89: a recorded account's replay lives as long as the account, and a record kept
        // there grew by one entry per request for the life of the process.
        let mut r = Replay::new().unrecorded();
        r.on("POST", "/delta", b"page1")
            .on("POST", "/delta", b"page2")
            .fail_nth("POST", "/delta", 2, TransportError::Transient);
        let q = Request::new("POST", "/delta").header("Authorization", "Bearer x");
        assert_eq!(r.exchange(&q).map(|x| x.body), Ok(b"page1".to_vec()));
        assert_eq!(r.exchange(&q).map(|x| x.body), Ok(b"page2".to_vec()));
        assert!(matches!(r.exchange(&q), Err(TransportError::Transient)));
        for _ in 0..1_000 {
            let _ = r.exchange(&q);
        }
        assert_eq!(r.count_of("POST", "/delta"), 1_003);
        assert!(r.performed.is_empty());
        assert!(r.headers.is_empty());
        assert!(r.bodies.is_empty());
        assert_eq!(r.seen.len(), 1, "one entry per distinct exchange");
    }

    #[test]
    fn an_exchange_the_fixtures_do_not_know_is_never_counted() {
        // #89: `seen` is bounded by the fixtures only if an unknown exchange adds nothing.
        let mut r = Replay::new().unrecorded();
        r.on("GET", "/known", b"ok")
            .fail_nth("GET", "/fault-only", 0, TransportError::Transient);
        for i in 0..100 {
            assert!(matches!(
                r.exchange(&Request::new("GET", &format!("/unknown/{i}"))),
                Err(TransportError::NoFixture(_))
            ));
        }
        assert!(matches!(
            r.exchange(&Request::new("GET", "/fault-only")),
            Err(TransportError::Transient)
        ));
        assert!(matches!(
            r.exchange(&Request::new("GET", "/fault-only")),
            Err(TransportError::NoFixture(_))
        ));
        assert!(r.exchange(&Request::new("GET", "/known")).is_ok());
        assert_eq!(r.count_of("GET", "/unknown/0"), 0);
        assert_eq!(r.count_of("GET", "/fault-only"), 2);
        assert_eq!(
            r.seen.len(),
            2,
            "only the exchanges with a response or a fault"
        );
    }

    #[test]
    fn a_header_does_not_change_which_fixture_matches() {
        // The point of splitting the request from the exchange: a bearer token differs
        // between two runs of the same session, so a fixture keyed on it would match nothing
        // the second time.
        let mut r = Replay::new();
        r.on("GET", "/x", b"body");
        assert!(
            r.exchange(&Request::new("GET", "/x").header("Authorization", "Bearer one"))
                .is_ok()
        );
        assert!(
            r.exchange(&Request::new("GET", "/x").header("Authorization", "Bearer two"))
                .is_ok()
        );
    }

    #[test]
    fn a_status_survives_the_boundary_rather_than_collapsing_into_an_error() {
        // A cursor the server no longer accepts is a recovery, not a broken account.
        let mut r = Replay::new();
        r.respond(
            "GET",
            "/history",
            Response {
                status: 404,
                headers: vec![],
                body: b"{}".to_vec(),
            },
        );
        let got = r.exchange(&Request::new("GET", "/history")).unwrap();
        assert_eq!(got.status, 404);
        assert!(!got.is_success());
    }

    #[test]
    fn the_replay_harness_is_not_on_anybodys_data_plan() {
        assert_eq!(Replay::new().wire_bytes(), (0, 0));
    }

    #[test]
    fn a_stated_delay_is_a_deadline_rather_than_a_sleep() {
        assert!(!a_stated_delay_is_slept_on());
    }
}
