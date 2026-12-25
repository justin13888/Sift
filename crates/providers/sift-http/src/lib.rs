//! The HTTPS transport an adapter reaches a provider over.
//!
//! # What this crate is, and what it deliberately is not
//!
//! It is the one place in Sift that opens a socket to somebody else's computer. It is not an
//! adapter: it knows no provider, holds no credential, and decides nothing about when to
//! run. `cargo xtask arch` enforces the first of those — this crate sits in the providers
//! layer beside the four adapters and is invisible to all of them individually.
//!
//! Four constraints from `docs/` shape every line:
//!
//! - **D-30 — the OS trust store.** Certificate verification goes through the platform's own
//!   verifier, never a root store bundled with Sift. The stated reason is generic IMAP
//!   behind a corporate inspection proxy: an installation whose administrator has placed a
//!   root in the system store expects it to work, and a bundled store silently breaks every
//!   such account with a certificate error the user cannot act on.
//! - **NFR-24 — never a listening socket.** Nothing here binds, listens, or accepts. There
//!   is one call that touches the network stack and it is an outbound connect.
//! - **FR-36 — bytes on the wire.** Counted at the socket, so the figure includes the TLS
//!   handshake, the record framing and the headers. A count taken above the encryption would
//!   understate a metered link, which is the wrong direction for a data cap.
//! - **D-87 — a stated delay is a deadline, never a sleep.** A throttle comes back as
//!   [`TransportError::Throttled`] carrying the provider's own number. Nothing here waits.
//!
//! And one from the resource broker: **a connection is only ever made to a public address.**
//! A host name is resolved once, every address it names on the reader's own machine or
//! network is dropped, and only a survivor is dialled — see [`resolve`] for why the check is
//! on the address rather than the name. The exceptions are the two hosts a person types in
//! themselves: a mail server, built with [`Https::to_named_server`], and the image proxy
//! ([`proxy`]). See [`resolve::Reach`] for why neither is a host a sender can choose.

pub mod binding;
pub mod proxy;
pub mod resolve;
pub mod wire;

use core::time::Duration;
use sift_foundation::limits::L13_FETCH_BYTES;
use sift_provider::transport::hangup::{Attached, Sever};
use sift_provider::transport::{Hangup, Request, Response, Stage, Transport, TransportError};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

/// How long a single request may take to connect, and how long it may stall mid-answer.
///
/// D-19 permits the runtime's own timer for **short I/O timeouts** and nothing else; every
/// periodic decision belongs to D-25's wheel. This is one of those short timeouts, and it is
/// not a retry policy: a request that times out returns and the scheduler decides.
pub const IO_TIMEOUT: Duration = Duration::from_secs(30);

/// Whether this crate ever binds or listens.
///
/// **No.** NFR-24 admits no exception "of any kind, for any purpose", and this is the crate
/// where an exception would be easiest to justify and hardest to notice.
#[must_use]
pub const fn opens_a_listening_socket() -> bool {
    false
}

/// Whether certificate verification uses a root store shipped with Sift.
///
/// **No** — D-30. See the module documentation for why the alternative breaks accounts
/// rather than merely differing from them.
#[must_use]
pub const fn uses_a_bundled_root_store() -> bool {
    false
}

/// The cryptography every connection is built from, named explicitly rather than left to
/// whichever provider the process happens to have installed.
///
/// D-125: on macOS, AWS-LC, which offers the hybrid post-quantum group X25519MLKEM768 first and
/// the classical groups after it. A server that accepts only hybrid groups is reached, and one
/// that has none still answers on X25519 or a NIST curve.
#[cfg(target_os = "macos")]
fn crypto_provider() -> rustls::crypto::CryptoProvider {
    rustls::crypto::aws_lc_rs::default_provider()
}

/// The cryptography every connection is built from: *ring*, named explicitly rather than
/// left to whichever provider the process happens to have installed.
///
/// D-125: classical key exchange only, off macOS. rustls deprecates *ring*'s provider because
/// it has no post-quantum hybrid group, and the provider that has one is not known to compile in
/// the vendored Linux build. The deprecation is that note and nothing else — the provider is not
/// unsound — so it is admitted here, at its single call, and nowhere else. `expect` rather than
/// `allow`, so the day the note is lifted the lint says to remove this.
#[cfg(not(target_os = "macos"))]
#[expect(
    deprecated,
    reason = "D-125 accepts classical key exchange off macOS; see deps/NOTES.md"
)]
fn crypto_provider() -> rustls::crypto::CryptoProvider {
    rustls::crypto::ring::default_provider()
}

/// A byte counter shared between the socket and whoever asks about FR-36.
#[derive(Debug, Clone, Default)]
pub struct Meter {
    sent: Arc<AtomicU64>,
    received: Arc<AtomicU64>,
}

impl Meter {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// `(sent, received)` — bytes on the wire, ciphertext and framing included.
    #[must_use]
    pub fn totals(&self) -> (u64, u64) {
        (
            self.sent.load(Ordering::Relaxed),
            self.received.load(Ordering::Relaxed),
        )
    }
}

/// A socket that counts what passes through it.
///
/// It wraps the *TCP* stream rather than the TLS stream on purpose: FR-36 is a claim about
/// the interface, and the interface carries ciphertext.
#[derive(Debug)]
struct Counted {
    inner: TcpStream,
    meter: Meter,
}

impl Read for Counted {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.inner.read(buf)?;
        self.meter.received.fetch_add(n as u64, Ordering::Relaxed);
        Ok(n)
    }
}

impl Write for Counted {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let n = self.inner.write(buf)?;
        self.meter.sent.fetch_add(n as u64, Ordering::Relaxed);
        Ok(n)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.inner.flush()
    }
}

type Tls = rustls::StreamOwned<rustls::ClientConnection, Counted>;

/// One origin, reached over TLS.
///
/// Holds at most one connection and reuses it. The alternative — a connection per request —
/// costs a handshake every time, and L-23 budgets connections per *installation*, so an
/// adapter that opened one per call would spend the budget on arithmetic rather than on
/// watched folders.
pub struct Https {
    host: String,
    port: u16,
    config: Arc<rustls::ClientConfig>,
    connection: Option<Tls>,
    meter: Meter,
    /// NFR-39's ceiling on a single fetch, defaulting to L-13.
    cap: u64,
    /// Turns the host into the addresses [`resolve::admissible`] filters.
    resolver: Arc<dyn resolve::Resolve>,
    /// Connects to them.
    dialler: Arc<dyn proxy::Dial>,
    /// Who chose the host — see [`resolve::Reach`]. Fixed when the transport is built.
    reach: resolve::Reach,
}

impl core::fmt::Debug for Https {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Https")
            .field("host", &self.host)
            .field("port", &self.port)
            .field("reach", &self.reach)
            .field("connected", &self.connection.is_some())
            .field("cap", &self.cap)
            .finish()
    }
}

impl Https {
    /// Open a transport to one origin.
    ///
    /// # Errors
    /// Where the platform's own trust store cannot be consulted at all. That is D-71's
    /// territory: a security guarantee that is absent **refuses** rather than degrading, so
    /// this returns an error rather than falling back to anything.
    pub fn to(host: &str) -> Result<Self, String> {
        let provider = Arc::new(crypto_provider());
        let verifier = rustls_platform_verifier::Verifier::new(Arc::clone(&provider))
            .map_err(|e| format!("the platform's trust store could not be consulted: {e}"))?;
        let config = rustls::ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .map_err(|e| format!("the TLS configuration could not be built: {e}"))?
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(verifier))
            .with_no_client_auth();
        Ok(Self {
            host: host.to_owned(),
            port: 443,
            config: Arc::new(config),
            connection: None,
            meter: Meter::new(),
            cap: L13_FETCH_BYTES,
            resolver: Arc::new(resolve::System),
            dialler: Arc::new(proxy::System),
            reach: resolve::Reach::Public,
        })
    }

    /// The same transport over another way of resolving and connecting — a caller's test, which
    /// may reach no network. Who may be connected to is decided as before, over what it answers.
    #[must_use]
    pub fn over(mut self, dial: Arc<dyn proxy::Dial>, resolve: Arc<dyn resolve::Resolve>) -> Self {
        self.dialler = dial;
        self.resolver = resolve;
        self
    }

    /// Open a transport to a server the person typed in themselves, at the port they gave.
    ///
    /// **The only constructor whose host may be on the reader's own machine or network**,
    /// and it exists for one reason: a self-hosted mail server on a LAN or VPN is where such an
    /// address is meant to lead. Nothing a message says reaches this constructor — the resource
    /// broker builds every transport it uses with [`Https::to`] — so the refusal that protects
    /// against a sender aiming the reader's machine at their printer is untouched. See
    /// [`resolve::Reach`].
    ///
    /// # Errors
    /// As [`Https::to`].
    pub fn to_named_server(host: &str, port: u16) -> Result<Self, String> {
        let mut https = Self::to(host)?;
        https.port = port;
        https.reach = resolve::Reach::NamedByTheUser;
        Ok(https)
    }

    /// The `Host` header's value: the name — an IPv6 literal in brackets — and the port where it
    /// is not the default.
    fn authority(&self) -> String {
        let host = if self.host.contains(':') {
            format!("[{}]", self.host)
        } else {
            self.host.clone()
        };
        if self.port == 443 {
            host
        } else {
            format!("{host}:{}", self.port)
        }
    }

    /// Raise the ceiling on one fetch, which NFR-39 permits **only on explicit
    /// confirmation** — the user was asked and said yes to this transfer.
    #[must_use]
    pub const fn with_confirmed_ceiling(mut self, bytes: u64) -> Self {
        self.cap = bytes;
        self
    }

    #[must_use]
    pub fn meter(&self) -> Meter {
        self.meter.clone()
    }

    #[must_use]
    pub fn is_connected(&self) -> bool {
        self.connection.is_some()
    }

    /// Resolve the host once, drop every address on the reader's own machine or network, and
    /// dial the survivors in the resolver's order.
    ///
    /// The addresses dialled are the ones checked: nothing resolves the name a second time, so
    /// a name that answers differently between the check and the connect (DNS rebinding) is
    /// still only ever connected to at an address that passed.
    fn connect(&mut self) -> Result<Tls, TransportError> {
        // A hold whose line was hung up dials nothing more (#327): a connect cannot be ended
        // from outside, and on a dead path it would wait out its timeout for nobody.
        if Hangup::current().is_some_and(|line| line.is_hung()) {
            return Err(TransportError::Transient);
        }
        let addresses =
            resolve::admissible_for(self.resolver.as_ref(), &self.host, self.port, self.reach)?;
        let tcp = addresses
            .iter()
            .find_map(|address| self.dialler.dial(address).ok())
            .ok_or(TransportError::Unreachable)?;
        self.greet(self.counted(tcp)?)
    }

    /// A connected socket under the I/O timeout, counted from its first byte.
    fn counted(&self, tcp: TcpStream) -> Result<Counted, TransportError> {
        tcp.set_read_timeout(Some(IO_TIMEOUT))
            .and_then(|()| tcp.set_write_timeout(Some(IO_TIMEOUT)))
            .map_err(|_| TransportError::Transient)?;
        Ok(Counted {
            inner: tcp,
            meter: self.meter.clone(),
        })
    }

    /// TLS to this transport's host over `socket`, whoever is at the other end of it.
    fn greet(&self, socket: Counted) -> Result<Tls, TransportError> {
        let name = rustls::pki_types::ServerName::try_from(self.host.clone())
            .map_err(|_| TransportError::Refused(format!("`{}` is not a host name", self.host)))?;
        let session = rustls::ClientConnection::new(self.config.clone(), name)
            .map_err(|e| TransportError::Refused(e.to_string()))?;
        Ok(rustls::StreamOwned::new(session, socket))
    }

    /// One attempt over one connection. The caller decides whether a failure may be retried.
    fn attempt(
        &mut self,
        mut tls: Tls,
        bytes: &[u8],
        held: Option<Duration>,
    ) -> Result<Response, TransportError> {
        let line = Hangup::current();
        let _on = on_the_line(line.as_ref(), &tls.sock.inner)?;
        tls.write_all(bytes)
            .and_then(|()| tls.flush())
            .map_err(|e| unanswered(&e, tls.conn.is_handshaking()))?;

        let held = hold_reads(&tls.sock.inner, held)?;
        let mut incoming = wire::Incoming::new(tls);
        let head = incoming.head().map_err(|e| unread(e, incoming.received))?;
        let framing = head.framing();
        let keep = head.keeps_alive();
        let body = incoming
            .body(framing, self.cap)
            .map_err(|e| unread(e, incoming.received))?;
        let body = decode(&head, body, self.cap)?;

        if keep {
            self.connection = incoming
                .into_source()
                .filter(|tls| release(&tls.sock.inner, held));
        }
        answer(head, body)
    }
}

/// A response whose body is read as it arrives, over a connection nothing else shares.
pub struct Streamed {
    head: wire::Head,
    body: wire::Body<Tls>,
}

impl Streamed {
    /// The answer's status line and headers.
    #[must_use]
    pub const fn head(&self) -> &wire::Head {
        &self.head
    }

    /// Bytes read from the socket for this answer so far, the head included.
    ///
    /// Above the TLS layer, so it undercounts FR-36's figure by the record framing; the
    /// transport's [`Meter`] is the one that counts the interface.
    #[must_use]
    pub const fn received(&self) -> u64 {
        self.body.received()
    }
}

impl Read for Streamed {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.body.read(buf)
    }
}

impl core::fmt::Debug for Streamed {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Streamed")
            .field("status", &self.head.status)
            .finish_non_exhaustive()
    }
}

impl Https {
    /// Issue one `GET` and hand back the head with the body still on the wire.
    ///
    /// **Always on a fresh connection, which the answer then owns.** A pooled one would be
    /// held for as long as the reader takes, and a body abandoned mid-stream leaves the
    /// connection in a state no later request may reuse — so neither direction of sharing
    /// is safe, and this one simply does not.
    ///
    /// The request asks for `identity`: a streamed body cannot be decompressed under a bound
    /// without buffering it, which is what streaming exists to avoid. An answer in any other
    /// coding is refused rather than passed on. No status is interpreted here; a streaming
    /// caller decides what a non-success status means for it.
    ///
    /// # Errors
    /// [`TransportError::Unresolved`] or [`TransportError::Unreachable`] where no connection
    /// could be made, [`TransportError::Inadmissible`] where the address may not be dialled, and
    /// [`TransportError::Refused`] or [`TransportError::Unknown`] where the far end's answer
    /// could not be read or used.
    pub fn get_streaming(
        &mut self,
        target: &str,
        headers: &[(String, String)],
    ) -> Result<Streamed, TransportError> {
        let tls = self.connect()?;
        self.stream_over(tls, target, headers)
    }

    /// The `GET` itself, over a connection made one way or the other.
    fn stream_over(
        &self,
        mut tls: Tls,
        target: &str,
        headers: &[(String, String)],
    ) -> Result<Streamed, TransportError> {
        let bytes =
            wire::serialize_accepting("GET", target, &self.authority(), headers, b"", "identity");
        tls.write_all(&bytes)
            .and_then(|()| tls.flush())
            .map_err(|e| unanswered(&e, tls.conn.is_handshaking()))?;
        let mut incoming = wire::Incoming::new(tls);
        let head = incoming.head().map_err(|e| unread(e, incoming.received))?;
        let coding = head
            .get("content-encoding")
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase();
        if !coding.is_empty() && coding != "identity" {
            return Err(TransportError::Refused(format!(
                "the answer used a content coding that was not asked for: `{coding}`"
            )));
        }
        let framing = head.framing();
        Ok(Streamed {
            head,
            body: incoming.into_body(framing),
        })
    }
}

/// The two calls [`quiet`] makes, so it can be tested over a socket pair rather than a
/// listening socket, which NFR-24 does not permit even in a test.
trait Probe {
    fn set_nonblocking(&self, nonblocking: bool) -> std::io::Result<()>;
    fn peek(&self, buf: &mut [u8]) -> std::io::Result<usize>;
}

impl Probe for TcpStream {
    fn set_nonblocking(&self, nonblocking: bool) -> std::io::Result<()> {
        Self::set_nonblocking(self, nonblocking)
    }
    fn peek(&self, buf: &mut [u8]) -> std::io::Result<usize> {
        Self::peek(self, buf)
    }
}

/// The one call a held answer makes on its socket, so the hold's set and restore are tested
/// over a socket pair rather than a listening socket, as [`Probe`] is.
trait Paced {
    fn set_read_timeout(&self, timeout: Option<Duration>) -> std::io::Result<()>;
}

impl Paced for TcpStream {
    fn set_read_timeout(&self, timeout: Option<Duration>) -> std::io::Result<()> {
        Self::set_read_timeout(self, timeout)
    }
}

/// Put a request's hold in place of the I/O timeout for its answer only (#176), and answer
/// the hold now in force.
///
/// A zero hold is no hold: the socket would read it as "wait forever", which is not what
/// anyone asked. A socket that will not take the hold is a transient failure, before anything
/// is read — reading under the 30-second timeout would lose the stream every half minute.
fn hold_reads(
    socket: &impl Paced,
    held: Option<Duration>,
) -> Result<Option<Duration>, TransportError> {
    let held = held.filter(|hold| !hold.is_zero());
    if let Some(hold) = held {
        socket
            .set_read_timeout(Some(hold))
            .map_err(|_| TransportError::Transient)?;
    }
    Ok(held)
}

/// What severs a connection on a [`Hangup`]'s line, so the severing is tested over a socket
/// pair rather than a listening socket, as [`Probe`] is.
trait Severable {
    fn severer(&self) -> std::io::Result<Sever>;
}

impl Severable for TcpStream {
    /// A second handle on the same socket, shut down in both directions: the read blocked on
    /// the first returns at once, as at a close.
    fn severer(&self) -> std::io::Result<Sever> {
        let socket = self.try_clone()?;
        Ok(Box::new(move || {
            let _ = socket.shutdown(std::net::Shutdown::Both);
        }))
    }
}

/// Put the connection about to carry a request on `line`, the one in scope on this thread,
/// for as long as its answer is read — #327.
///
/// With no line in scope, nothing: every exchange but a held stream's. A line already hung up
/// refuses the connection, and nothing is sent on it — transiently, because the hold is over
/// rather than failed, and its owner has already stopped counting it. A socket that cannot be
/// given a second handle is refused the same way: a hold nobody could end is the gap this
/// closes.
fn on_the_line<'a>(
    line: Option<&'a Hangup>,
    socket: &impl Severable,
) -> Result<Option<Attached<'a>>, TransportError> {
    let Some(line) = line else {
        return Ok(None);
    };
    let sever = socket.severer().map_err(|_| TransportError::Transient)?;
    line.attach(sever)
        .map(Some)
        .ok_or(TransportError::Transient)
}

/// Whether a connection whose answer was read under `held` may be pooled.
///
/// One read under the I/O timeout always may. One read under a hold may only once its own
/// timeout is back: the next request on it is an ordinary one, and a socket that could not be
/// reset is not one to send it on.
fn release(socket: &impl Paced, held: Option<Duration>) -> bool {
    held.is_none() || socket.set_read_timeout(Some(IO_TIMEOUT)).is_ok()
}

/// Whether an idle connection is still open and has nothing to say.
///
/// One non-blocking peek, which reads nothing: *would block* is the only answer that means
/// the connection is fit to carry the next request. End of stream is a close; bytes are a
/// TLS close alert, or an answer nobody asked for, and either way the next answer would not
/// be this request's. A socket that cannot be switched to non-blocking and back is answered
/// as closed, because a connection in an unknown mode is one a 30-second read could hang on.
fn quiet(socket: &impl Probe) -> bool {
    if socket.set_nonblocking(true).is_err() {
        return false;
    }
    let mut byte = [0u8; 1];
    let peeked = socket.peek(&mut byte);
    let restored = socket.set_nonblocking(false).is_ok();
    restored && matches!(peeked, Err(e) if e.kind() == std::io::ErrorKind::WouldBlock)
}

/// Translate a status into either an answer or one of D-87's and D-85's states.
///
/// The split matters: a 404 is an **answer** the adapter reads, and a 429 is a schedule.
fn answer(head: wire::Head, body: Vec<u8>) -> Result<Response, TransportError> {
    match head.status {
        // The provider stated a delay. D-87 puts it on the wheel.
        429 | 503 => Err(TransportError::Throttled {
            retry_after_millis: head.retry_after_millis().unwrap_or(0),
        }),
        // The provider's own trouble, not the account's.
        status @ 500..=599 => Err(TransportError::ServerError { status }),
        _ => Ok(Response {
            status: head.status,
            headers: head.headers,
            body,
        }),
    }
}

/// A failure reading the answer, after `received` bytes of it had arrived.
///
/// The request went out and no usable answer came back. D-85 moves an intent to
/// *Reconciling* on exactly this, rather than replaying it blindly. The [`Stage`] says where
/// it was lost (#284): before the first byte, a close is the far end hanging up and a read
/// timeout is the wait for an answer running out; any other failure — a TLS alert surfacing
/// as invalid data, say — is the read of the answer failing, as is anything after the first
/// byte, where the answer itself broke off.
fn unread(e: wire::WireError, received: u64) -> TransportError {
    use std::io::ErrorKind;
    let stage = match e {
        wire::WireError::TooLarge { limit_bytes } => {
            return TransportError::TooLarge { limit_bytes };
        }
        _ if received > 0 => Stage::Answer,
        // End of stream where the head should have begun: the far end closed.
        wire::WireError::Malformed(_) => Stage::Reset,
        wire::WireError::Io(kind) if closed(kind) => Stage::Reset,
        // A socket read timeout reports one or the other, by platform.
        wire::WireError::Io(ErrorKind::WouldBlock | ErrorKind::TimedOut) => Stage::FirstByte,
        wire::WireError::Io(_) => Stage::Answer,
    };
    TransportError::Unknown(stage)
}

/// Whether an I/O failure is the far end closing or resetting the connection.
const fn closed(kind: std::io::ErrorKind) -> bool {
    use std::io::ErrorKind;
    matches!(
        kind,
        ErrorKind::ConnectionReset
            | ErrorKind::ConnectionAborted
            | ErrorKind::BrokenPipe
            | ErrorKind::UnexpectedEof
            | ErrorKind::NotConnected
    )
}

/// A failure writing the request, as the transport reports it; `handshaking` is whether the
/// TLS handshake had yet to complete when it happened.
///
/// **A certificate the trust store refused is told apart** — FR-1's add flow names it, because
/// it is the one setup failure a person can do something about. The TLS handshake runs inside
/// the first write, so this is where it surfaces, as the TLS library's own error inside the
/// I/O error; nothing was sent, since the request follows the handshake. Every other failure
/// is D-85's unknown outcome: the request may have gone out, and no usable answer came back —
/// at the TLS stage where the handshake never finished, as a reset where the far end hung up,
/// and as a failed write otherwise (#284).
fn unanswered(e: &std::io::Error, handshaking: bool) -> TransportError {
    let tls = e
        .get_ref()
        .and_then(|inner| inner.downcast_ref::<rustls::Error>());
    match tls {
        Some(rustls::Error::InvalidCertificate(_)) => TransportError::Untrusted,
        _ if handshaking || tls.is_some() => TransportError::Unknown(Stage::Tls),
        _ if closed(e.kind()) => TransportError::Unknown(Stage::Reset),
        _ => TransportError::Unknown(Stage::Write),
    }
}

/// Whether a pooled attempt that failed with `error` is tried once more on a fresh connection.
///
/// Only an unknown outcome, and only for a request that may be reissued. Once: the fresh
/// attempt's failure is returned as it is, because a connection that failed when new says
/// something about the server rather than about the pool.
fn redial(request: &Request<'_>, error: &TransportError) -> bool {
    match error {
        // A held answer that broke off or never began ran out its hold, and a second hold on a
        // fresh connection would only double it (#176). A pooled connection the far end had
        // already closed is the pool's failure, not the hold's, and is redialled as any is.
        TransportError::Unknown(Stage::FirstByte | Stage::Answer) if request.held.is_some() => {
            false
        }
        TransportError::Unknown(_) => request.may_be_reissued(),
        _ => false,
    }
}

/// One exchange: over the `pooled` connection where there is one, and on a fresh one from
/// `connect` where there is none or where [`redial`] says the pooled attempt may be tried again.
///
/// Generic over the connection so the composed retry is tested without a socket (#284); the
/// transport's only caller passes its TLS connection, its dialler and one attempt over it.
fn reissuing<S, C>(
    state: &mut S,
    pooled: Option<C>,
    request: &Request<'_>,
    mut attempt: impl FnMut(&mut S, C) -> Result<Response, TransportError>,
    connect: impl FnOnce(&mut S) -> Result<C, TransportError>,
) -> Result<Response, TransportError> {
    if let Some(pooled) = pooled {
        match attempt(state, pooled) {
            Ok(response) => return Ok(response),
            Err(e) if !redial(request, &e) => return Err(e),
            Err(_) => {}
        }
    }
    let fresh = connect(state)?;
    attempt(state, fresh)
}

/// Undo a content coding, bounded.
///
/// **The decompressed length is capped at the same ceiling as the transfer.** A client that
/// bounded only what crossed the wire would have admitted a decompression bomb inside
/// NFR-39's limit, which is the failure `docs/limits.md` describes for every other bound it
/// holds: the sender chooses how much work the receiver does.
fn decode(head: &wire::Head, body: Vec<u8>, cap: u64) -> Result<Vec<u8>, TransportError> {
    let coding = head
        .get("content-encoding")
        .unwrap_or("")
        .to_ascii_lowercase();
    if coding.is_empty() || coding == "identity" {
        return Ok(body);
    }
    if coding != "gzip" {
        return Err(TransportError::Refused(format!(
            "the answer used a content coding Sift does not accept: `{coding}`"
        )));
    }
    let mut out = Vec::new();
    flate2::read::GzDecoder::new(body.as_slice())
        .take(cap + 1)
        .read_to_end(&mut out)
        .map_err(|_| TransportError::Unknown(Stage::Answer))?;
    if out.len() as u64 > cap {
        return Err(TransportError::TooLarge { limit_bytes: cap });
    }
    Ok(out)
}

impl Transport for Https {
    fn exchange(&mut self, request: &Request<'_>) -> Result<Response, TransportError> {
        let bytes = wire::serialize(
            &request.exchange.verb,
            &request.exchange.target,
            &self.authority(),
            &request.headers,
            request.body,
        );

        // A pooled connection may have been closed by the far end since it was last used,
        // and that failure is indistinguishable from one where the request was received.
        //
        // So the retry is conditional on **what the request does** rather than on the failure:
        // a GET — or a POST its caller declared replayable, a read carried over the one verb a
        // protocol has (#284) — may be reissued on a fresh connection because reissuing it
        // changes nothing, and any other POST may not, because the answer to "did the server
        // apply this?" is unknown and guessing at it is precisely what NFR-17 forbids. An
        // unknown POST becomes D-85's *Reconciling*, where the adapter establishes server
        // state before trying again.
        //
        // **What can be known before writing is checked before writing.** A server closes a
        // connection it has kept idle past its own timeout — the JMAP server #237 was seen
        // against did so within a minute, and the poll is a minute — and that close is
        // already on the socket when the next poll comes round. Writing a POST into it failed
        // every other poll as an unknown outcome, for a request the server never received.
        // A connection that has anything to say while no request is outstanding has either
        // closed or is out of step with this parser, and neither is one to send on.
        let pooled = self.connection.take().filter(|tls| quiet(&tls.sock.inner));
        reissuing(
            self,
            pooled,
            request,
            |https, tls| https.attempt(tls, &bytes, request.held),
            Self::connect,
        )
    }

    fn wire_bytes(&self) -> (u64, u64) {
        self.meter.totals()
    }
}

#[cfg(test)]
mod tests;
