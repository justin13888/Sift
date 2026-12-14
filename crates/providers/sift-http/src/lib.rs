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
//! on the address rather than the name. The one exception is a server the person typed in
//! themselves, built with [`Https::to_named_server`]; see [`resolve::Reach`] for why that is
//! not a host a sender can choose.

pub mod resolve;
pub mod wire;

use core::time::Duration;
use sift_foundation::limits::L13_FETCH_BYTES;
use sift_provider::transport::{Request, Response, Transport, TransportError};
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

/// The cryptography every connection is built from: *ring*, named explicitly rather than
/// left to whichever provider the process happens to have installed.
///
/// D-125: classical key exchange only. rustls deprecates *ring*'s provider because it has no
/// post-quantum hybrid group, and the provider that has one needs a C toolchain and CMake the
/// vendored Linux build cannot rely on. The deprecation is that note and nothing else — the
/// provider is not unsound — so it is admitted here, at its single call, and nowhere else.
/// `expect` rather than `allow`, so the day the note is lifted the lint says to remove this.
#[expect(
    deprecated,
    reason = "D-125 accepts classical key exchange; see deps/NOTES.md"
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
            reach: resolve::Reach::Public,
        })
    }

    /// Open a transport to a server the person typed in themselves, at the port they gave.
    ///
    /// **The only constructor that dials an address on the reader's own machine or network**,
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
        let name = rustls::pki_types::ServerName::try_from(self.host.clone())
            .map_err(|_| TransportError::Refused(format!("`{}` is not a host name", self.host)))?;
        let addresses =
            resolve::admissible_for(self.resolver.as_ref(), &self.host, self.port, self.reach)?;
        let tcp = addresses
            .iter()
            .find_map(|address| TcpStream::connect_timeout(address, IO_TIMEOUT).ok())
            .ok_or(TransportError::Unreachable)?;
        tcp.set_read_timeout(Some(IO_TIMEOUT))
            .and_then(|()| tcp.set_write_timeout(Some(IO_TIMEOUT)))
            .and_then(|()| tcp.set_nodelay(true))
            .map_err(|_| TransportError::Transient)?;
        let session = rustls::ClientConnection::new(self.config.clone(), name)
            .map_err(|e| TransportError::Refused(e.to_string()))?;
        Ok(rustls::StreamOwned::new(
            session,
            Counted {
                inner: tcp,
                meter: self.meter.clone(),
            },
        ))
    }

    /// One attempt over one connection. The caller decides whether a failure may be retried.
    fn attempt(&mut self, mut tls: Tls, bytes: &[u8]) -> Result<Response, TransportError> {
        tls.write_all(bytes)
            .and_then(|()| tls.flush())
            .map_err(|e| unanswered(&e))?;

        let mut incoming = wire::Incoming::new(tls);
        let head = incoming.head().map_err(from_wire)?;
        let framing = head.framing();
        let keep = head.keeps_alive();
        let body = incoming.body(framing, self.cap).map_err(from_wire)?;
        let body = decode(&head, body, self.cap)?;

        if keep {
            self.connection = incoming.into_source();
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
        let bytes =
            wire::serialize_accepting("GET", target, &self.authority(), headers, b"", "identity");
        let mut tls = self.connect()?;
        tls.write_all(&bytes)
            .and_then(|()| tls.flush())
            .map_err(|e| unanswered(&e))?;
        let mut incoming = wire::Incoming::new(tls);
        let head = incoming.head().map_err(from_wire)?;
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

fn from_wire(e: wire::WireError) -> TransportError {
    match e {
        wire::WireError::TooLarge { limit_bytes } => TransportError::TooLarge { limit_bytes },
        // The request went out and no usable answer came back. D-85 moves an intent to
        // *Reconciling* on exactly this, rather than replaying it blindly.
        wire::WireError::Io(_) | wire::WireError::Malformed(_) => TransportError::Unknown,
    }
}

/// An I/O failure on an established connection, as the transport reports it.
///
/// **A certificate the trust store refused is told apart** — FR-1's add flow names it, because
/// it is the one setup failure a person can do something about. The TLS handshake runs inside
/// the first write, so this is where it surfaces, as the TLS library's own error inside the
/// I/O error; nothing was sent, since the request follows the handshake. Every other failure
/// is D-85's unknown outcome: the request may have gone out, and no usable answer came back.
fn unanswered(e: &std::io::Error) -> TransportError {
    let tls = e
        .get_ref()
        .and_then(|inner| inner.downcast_ref::<rustls::Error>());
    match tls {
        Some(rustls::Error::InvalidCertificate(_)) => TransportError::Untrusted,
        _ => TransportError::Unknown,
    }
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
        .map_err(|_| TransportError::Unknown)?;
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
        // So the retry is conditional on the **verb** rather than on the failure: a GET may
        // be reissued on a fresh connection because reissuing it changes nothing, and a POST
        // may not, because the answer to "did the server apply this?" is unknown and
        // guessing at it is precisely what NFR-17 forbids. An unknown POST becomes D-85's
        // *Reconciling*, where the adapter establishes server state before trying again.
        //
        // **What can be known before writing is checked before writing.** A server closes a
        // connection it has kept idle past its own timeout — the JMAP server #237 was seen
        // against did so within a minute, and the poll is a minute — and that close is
        // already on the socket when the next poll comes round. Writing a POST into it failed
        // every other poll as an unknown outcome, for a request the server never received.
        // A connection that has anything to say while no request is outstanding has either
        // closed or is out of step with this parser, and neither is one to send on.
        let idempotent = matches!(request.exchange.verb.as_str(), "GET" | "HEAD");
        let pooled = self.connection.take().filter(|tls| quiet(&tls.sock.inner));
        if let Some(pooled) = pooled {
            match self.attempt(pooled, &bytes) {
                Ok(response) => return Ok(response),
                Err(e) if !idempotent || !matches!(e, TransportError::Unknown) => return Err(e),
                Err(_) => {}
            }
        }
        let fresh = self.connect()?;
        self.attempt(fresh, &bytes)
    }

    fn wire_bytes(&self) -> (u64, u64) {
        self.meter.totals()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_certificate_the_trust_store_refused_is_named_and_nothing_else_is() {
        // FR-1's add flow tells the person their server's certificate is not trusted, so the
        // handshake's verdict has to survive the I/O error it arrives inside.
        let refused = std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            rustls::Error::InvalidCertificate(rustls::CertificateError::UnknownIssuer),
        );
        assert_eq!(unanswered(&refused), TransportError::Untrusted);
        let expired = std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            rustls::Error::InvalidCertificate(rustls::CertificateError::Expired),
        );
        assert_eq!(unanswered(&expired), TransportError::Untrusted);
        // Any other TLS failure, or a plain I/O one, is still an unknown outcome.
        let alert =
            std::io::Error::new(std::io::ErrorKind::InvalidData, rustls::Error::DecryptError);
        assert_eq!(unanswered(&alert), TransportError::Unknown);
        let reset = std::io::Error::from(std::io::ErrorKind::ConnectionReset);
        assert_eq!(unanswered(&reset), TransportError::Unknown);
    }

    #[test]
    fn nothing_here_listens() {
        assert!(!opens_a_listening_socket());
    }

    #[test]
    fn the_trust_store_is_the_platforms() {
        // D-30: a bundled store silently breaks every account behind an inspection proxy,
        // with a certificate error the user cannot act on.
        assert!(!uses_a_bundled_root_store());
    }

    #[test]
    fn the_config_is_built_from_the_named_provider() {
        // #184: the provider is passed in rather than taken from the process default, so
        // what a connection negotiates cannot change with whatever else installed one.
        let https = Https::to("example.com").unwrap();
        let ring = crypto_provider();
        let ours = https.config.crypto_provider();
        assert_eq!(
            ours.cipher_suites
                .iter()
                .map(|s| s.suite())
                .collect::<Vec<_>>(),
            ring.cipher_suites
                .iter()
                .map(|s| s.suite())
                .collect::<Vec<_>>()
        );
        assert_eq!(
            ours.kx_groups.iter().map(|g| g.name()).collect::<Vec<_>>(),
            ring.kx_groups.iter().map(|g| g.name()).collect::<Vec<_>>()
        );
    }

    #[test]
    fn a_throttle_is_a_schedule_rather_than_an_answer() {
        let head = wire::parse_head(b"HTTP/1.1 429 Too Many\r\nretry-after: 12\r\n\r\n").unwrap();
        assert_eq!(
            answer(head, vec![]),
            Err(TransportError::Throttled {
                retry_after_millis: 12_000
            })
        );
    }

    #[test]
    fn a_throttle_with_no_stated_delay_still_goes_to_the_wheel() {
        // Zero means "the wheel's own backoff decides", which is L-24 — not "retry now".
        let head = wire::parse_head(b"HTTP/1.1 503 Busy\r\n\r\n").unwrap();
        assert_eq!(
            answer(head, vec![]),
            Err(TransportError::Throttled {
                retry_after_millis: 0
            })
        );
    }

    #[test]
    fn a_refusal_is_an_answer_the_adapter_reads() {
        // The distinction this whole return type exists for: 404 on a history cursor is a
        // recovery, and collapsing it into an error would make a routine delta look like a
        // broken account.
        let head = wire::parse_head(b"HTTP/1.1 404 Gone\r\n\r\n").unwrap();
        let got = answer(head, b"{}".to_vec()).unwrap();
        assert_eq!(got.status, 404);
    }

    #[test]
    fn a_gzipped_answer_is_decoded() {
        use flate2::{Compression, write::GzEncoder};
        let mut e = GzEncoder::new(Vec::new(), Compression::default());
        e.write_all(b"{\"ok\":true}").unwrap();
        let compressed = e.finish().unwrap();
        let head = wire::parse_head(b"HTTP/1.1 200 OK\r\ncontent-encoding: gzip\r\n\r\n").unwrap();
        assert_eq!(
            decode(&head, compressed, 1000).unwrap(),
            b"{\"ok\":true}".to_vec()
        );
    }

    #[test]
    fn a_decompression_bomb_is_refused_inside_the_fetch_ceiling() {
        // The failure a client that capped only the transfer would have admitted.
        use flate2::{Compression, write::GzEncoder};
        let mut e = GzEncoder::new(Vec::new(), Compression::best());
        e.write_all(&vec![0u8; 4 * 1024 * 1024]).unwrap();
        let compressed = e.finish().unwrap();
        assert!(
            (compressed.len() as u64) < 64 * 1024,
            "the bomb did not compress"
        );
        let head = wire::parse_head(b"HTTP/1.1 200 OK\r\ncontent-encoding: gzip\r\n\r\n").unwrap();
        assert_eq!(
            decode(&head, compressed, 64 * 1024),
            Err(TransportError::TooLarge {
                limit_bytes: 64 * 1024
            })
        );
    }

    #[test]
    fn a_content_coding_sift_does_not_accept_is_refused_rather_than_passed_through() {
        let head = wire::parse_head(b"HTTP/1.1 200 OK\r\ncontent-encoding: br\r\n\r\n").unwrap();
        assert!(matches!(
            decode(&head, vec![1, 2, 3], 1000),
            Err(TransportError::Refused(_))
        ));
    }

    #[test]
    fn an_answer_that_ends_mid_body_is_unknown_rather_than_transient() {
        // D-85's distinction: the request went out. Retrying it blindly is what NFR-17
        // forbids.
        assert_eq!(
            from_wire(wire::WireError::Malformed(
                "the answer ended inside its body"
            )),
            TransportError::Unknown
        );
    }

    /// A transport whose host resolves to `addresses`, and nothing else.
    fn resolving_to(addresses: &[&str]) -> Https {
        let mut https = Https::to("images.example.com").unwrap();
        https.resolver = Arc::new(resolve::Fixed(
            addresses.iter().map(|a| a.parse().unwrap()).collect(),
        ));
        https
    }

    #[test]
    fn a_public_name_that_resolves_to_the_readers_network_is_refused_before_any_connect() {
        // #163: the name passes every check made on its text, and the address it answers
        // with is the reader's router. Refused, not Transient — nothing was dialled, so no
        // connect ever timed out.
        for private in ["192.168.1.1", "::ffff:192.168.1.1", "127.0.0.1", "fe80::1"] {
            let mut https = resolving_to(&[private]);
            let got = https.get_streaming("/x.png", &[]);
            assert!(
                matches!(got, Err(TransportError::Inadmissible(_))),
                "{private}: {got:?}"
            );
            assert!(!https.is_connected());
            assert_eq!(https.meter().totals(), (0, 0), "{private} was written to");
        }
    }

    #[test]
    fn a_provider_exchange_is_held_to_the_same_rule() {
        let mut https = resolving_to(&["10.0.0.1"]);
        let got = https.exchange(&Request {
            exchange: sift_provider::transport::Exchange {
                verb: "GET".to_owned(),
                target: "/".to_owned(),
            },
            headers: vec![],
            body: b"",
        });
        assert!(
            matches!(got, Err(TransportError::Inadmissible(_))),
            "{got:?}"
        );
    }

    #[test]
    fn a_server_the_user_named_is_dialled_where_a_message_named_host_is_not() {
        // Both halves of the allowance, over the same private address: the transport built for
        // a server the person typed in gets past the address check (and then fails to connect,
        // because nothing in a test listens there), while the one every other caller builds is
        // refused before anything is dialled.
        let mut named = Https::to_named_server("mail.home.example", 1).unwrap();
        named.resolver = Arc::new(resolve::Fixed(vec!["127.0.0.1".parse().unwrap()]));
        let got = named.exchange(&Request::new("GET", "/.well-known/jmap"));
        assert_eq!(
            got,
            Err(TransportError::Unreachable),
            "the address was refused"
        );

        let mut message_named = resolving_to(&["127.0.0.1"]);
        let got = message_named.exchange(&Request::new("GET", "/.well-known/jmap"));
        assert!(
            matches!(got, Err(TransportError::Inadmissible(_))),
            "{got:?}"
        );
    }

    /// A socket whose peek answers as told, and which remembers the mode it was left in.
    struct Scripted {
        peek: fn() -> std::io::Result<usize>,
        switchable: bool,
        nonblocking: core::cell::Cell<bool>,
    }

    impl Scripted {
        fn answering(peek: fn() -> std::io::Result<usize>) -> Self {
            Self {
                peek,
                switchable: true,
                nonblocking: core::cell::Cell::new(false),
            }
        }
    }

    impl Probe for Scripted {
        fn set_nonblocking(&self, nonblocking: bool) -> std::io::Result<()> {
            if !self.switchable {
                return Err(std::io::ErrorKind::Unsupported.into());
            }
            self.nonblocking.set(nonblocking);
            Ok(())
        }
        fn peek(&self, _: &mut [u8]) -> std::io::Result<usize> {
            assert!(self.nonblocking.get(), "peeked while blocking");
            (self.peek)()
        }
    }

    #[test]
    fn an_idle_connection_with_nothing_to_say_is_reused() {
        let socket = Scripted::answering(|| Err(std::io::ErrorKind::WouldBlock.into()));
        assert!(quiet(&socket));
        assert!(
            !socket.nonblocking.get(),
            "left non-blocking for a read that must wait"
        );
    }

    #[test]
    fn a_connection_the_far_end_closed_while_idle_is_not_reused() {
        // #237: the server closed a connection it had kept idle, and the next poll's POST was
        // written into it and failed as an unknown outcome.
        let socket = Scripted::answering(|| Ok(0));
        assert!(!quiet(&socket));
        assert!(!socket.nonblocking.get());
    }

    #[test]
    fn a_connection_that_speaks_unasked_is_not_reused() {
        // A TLS close alert, or an answer to no request: either way the next answer read from
        // it would not be the next request's.
        assert!(!quiet(&Scripted::answering(|| Ok(1))));
        assert!(!quiet(&Scripted::answering(|| Err(
            std::io::ErrorKind::ConnectionReset.into()
        ))));
    }

    #[test]
    fn a_connection_whose_mode_cannot_be_switched_is_not_reused() {
        let mut socket = Scripted::answering(|| Err(std::io::ErrorKind::WouldBlock.into()));
        socket.switchable = false;
        assert!(!quiet(&socket));
    }

    #[test]
    fn a_server_error_keeps_its_status_for_the_log() {
        let head = wire::parse_head(b"HTTP/1.1 502 Bad Gateway\r\n\r\n").unwrap();
        assert_eq!(
            answer(head, vec![]),
            Err(TransportError::ServerError { status: 502 })
        );
    }

    #[test]
    fn a_port_other_than_the_default_is_named_in_the_host_header() {
        assert_eq!(
            Https::to_named_server("mail.home.example", 8443)
                .unwrap()
                .authority(),
            "mail.home.example:8443"
        );
        assert_eq!(
            Https::to_named_server("mail.home.example", 443)
                .unwrap()
                .authority(),
            "mail.home.example"
        );
        assert_eq!(
            Https::to_named_server("fd00::1", 8443).unwrap().authority(),
            "[fd00::1]:8443"
        );
    }

    #[test]
    fn the_default_ceiling_is_the_registered_limit() {
        // A number that drifts from docs/limits.md is the drift the register exists to stop.
        assert_eq!(L13_FETCH_BYTES, 25 * 1024 * 1024);
    }
}
