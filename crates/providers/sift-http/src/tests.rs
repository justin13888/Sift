//! The HTTPS transport's tests.

use super::*;

#[test]
fn a_certificate_the_trust_store_refused_is_named_and_nothing_else_is() {
    // FR-1's add flow tells the person their server's certificate is not trusted, so the
    // handshake's verdict has to survive the I/O error it arrives inside.
    let refused = std::io::Error::new(
        std::io::ErrorKind::InvalidData,
        rustls::Error::InvalidCertificate(rustls::CertificateError::UnknownIssuer),
    );
    assert_eq!(unanswered(&refused, true), TransportError::Untrusted);
    let expired = std::io::Error::new(
        std::io::ErrorKind::InvalidData,
        rustls::Error::InvalidCertificate(rustls::CertificateError::Expired),
    );
    assert_eq!(unanswered(&expired, true), TransportError::Untrusted);
    // Any other TLS failure, or a plain I/O one, is still an unknown outcome.
    let alert = std::io::Error::new(std::io::ErrorKind::InvalidData, rustls::Error::DecryptError);
    assert_eq!(
        unanswered(&alert, false),
        TransportError::Unknown(Stage::Tls)
    );
    let reset = std::io::Error::from(std::io::ErrorKind::ConnectionReset);
    assert_eq!(
        unanswered(&reset, false),
        TransportError::Unknown(Stage::Reset)
    );
}

#[test]
fn a_failed_write_names_the_stage_it_failed_at() {
    // #284: `no_answer` alone could not tell a handshake the far end refused from a pooled
    // connection it had closed.
    use std::io::{Error, ErrorKind};
    // The far end hanging up mid-handshake is the handshake failing, not a reset.
    assert_eq!(
        unanswered(&Error::from(ErrorKind::UnexpectedEof), true),
        TransportError::Unknown(Stage::Tls)
    );
    for kind in [
        ErrorKind::ConnectionReset,
        ErrorKind::ConnectionAborted,
        ErrorKind::BrokenPipe,
        ErrorKind::UnexpectedEof,
    ] {
        assert_eq!(
            unanswered(&Error::from(kind), false),
            TransportError::Unknown(Stage::Reset),
            "{kind:?}"
        );
    }
    assert_eq!(
        unanswered(&Error::from(ErrorKind::TimedOut), false),
        TransportError::Unknown(Stage::Write)
    );
}

#[test]
fn a_pooled_connection_that_lost_a_read_is_redialled_and_one_that_lost_a_write_is_not() {
    // #284: a read-only JMAP call is a POST, and a pooled connection the server had closed
    // failed it with no answer every poll.
    let reset = TransportError::Unknown(Stage::Reset);
    let read = Request::new("POST", "/jmap").replayable(true);
    let write = Request::new("POST", "/jmap");
    assert!(redial(&read, &reset));
    assert!(redial(&Request::new("GET", "/x"), &reset));
    assert!(!redial(&write, &reset), "NFR-17: a write is reconciled");
    // An answer, or a failure that is not an unknown outcome, is never redialled.
    assert!(!redial(&read, &TransportError::Untrusted));
    assert!(!redial(&read, &TransportError::ServerError { status: 502 }));
}

#[test]
fn a_held_answer_that_ran_out_its_hold_is_not_redialled() {
    // #176: a change stream that said nothing for the whole hold is not held again on a fresh
    // connection — that would double the hold. A pooled connection already closed is still
    // the pool's failure, and is redialled.
    let held = Request::new("GET", "/events").held(core::time::Duration::from_secs(60));
    assert!(!redial(&held, &TransportError::Unknown(Stage::FirstByte)));
    assert!(!redial(&held, &TransportError::Unknown(Stage::Answer)));
    assert!(redial(&held, &TransportError::Unknown(Stage::Reset)));
    // An ordinary read is redialled after either.
    let read = Request::new("GET", "/x");
    assert!(redial(&read, &TransportError::Unknown(Stage::FirstByte)));
    assert!(redial(&read, &TransportError::Unknown(Stage::Answer)));
}

/// Drive [`reissuing`] with a pooled connection that loses its exchange as `lost`, and a fresh
/// one that answers as `fresh`; return the outcome and every step taken, in order.
fn reissue(
    request: &Request<'_>,
    lost: TransportError,
    fresh: Result<Response, TransportError>,
) -> (Result<Response, TransportError>, Vec<&'static str>) {
    let mut steps = Vec::new();
    let got = reissuing(
        &mut steps,
        Some("pooled"),
        request,
        |steps, connection| {
            steps.push(connection);
            if connection == "pooled" {
                Err(lost.clone())
            } else {
                fresh.clone()
            }
        },
        |steps| {
            steps.push("dial");
            Ok("fresh")
        },
    );
    (got, steps)
}

#[test]
fn a_read_only_post_lost_on_a_pooled_connection_is_sent_once_more_on_a_fresh_one() {
    // #284, composed: the JMAP adapter declares a read-only call replayable, and the transport
    // reissues exactly that once, on a fresh connection, after a pooled unknown outcome.
    let reset = TransportError::Unknown(Stage::Reset);
    let read = Request::new("POST", "/jmap").replayable(true);
    let (got, steps) = reissue(&read, reset.clone(), Ok(Response::ok(b"{}")));
    assert_eq!(got.map(|r| r.status), Ok(200));
    assert_eq!(steps, ["pooled", "dial", "fresh"]);

    // Once: a fresh connection's failure is returned as it is.
    let (got, steps) = reissue(&read, reset.clone(), Err(reset.clone()));
    assert_eq!(got.map(|r| r.status), Err(reset.clone()));
    assert_eq!(steps, ["pooled", "dial", "fresh"]);

    // A write is never sent twice (NFR-17): its unknown outcome is the caller's to reconcile.
    let write = Request::new("POST", "/jmap");
    let (got, steps) = reissue(&write, reset.clone(), Ok(Response::ok(b"{}")));
    assert_eq!(got.map(|r| r.status), Err(reset));
    assert_eq!(steps, ["pooled"]);

    // With nothing pooled, the request goes out once on a fresh connection, whatever it is.
    let mut steps = Vec::new();
    let got = reissuing(
        &mut steps,
        None,
        &write,
        |steps: &mut Vec<&str>, connection| {
            steps.push(connection);
            Ok(Response::ok(b"{}"))
        },
        |steps| {
            steps.push("dial");
            Ok("fresh")
        },
    );
    assert_eq!(got.map(|r| r.status), Ok(200));
    assert_eq!(steps, ["dial", "fresh"]);
}

#[test]
fn a_failed_read_names_the_stage_it_failed_at() {
    use std::io::ErrorKind;
    // Nothing arrived, and the stream ended or was reset: the far end closed.
    assert_eq!(
        unread(
            wire::WireError::Malformed("the answer ended inside its headers"),
            0
        ),
        TransportError::Unknown(Stage::Reset)
    );
    assert_eq!(
        unread(wire::WireError::Io(ErrorKind::ConnectionReset), 0),
        TransportError::Unknown(Stage::Reset)
    );
    // Nothing arrived before the read gave up waiting.
    assert_eq!(
        unread(wire::WireError::Io(ErrorKind::WouldBlock), 0),
        TransportError::Unknown(Stage::FirstByte)
    );
    assert_eq!(
        unread(wire::WireError::Io(ErrorKind::TimedOut), 0),
        TransportError::Unknown(Stage::FirstByte)
    );
    // Nothing arrived and the read failed some other way — a TLS alert surfaces as invalid
    // data. That is not a timeout, so it is not told as one (#284).
    assert_eq!(
        unread(wire::WireError::Io(ErrorKind::InvalidData), 0),
        TransportError::Unknown(Stage::Answer)
    );
    // Something arrived, and then it stopped: the answer broke off, however it ended.
    assert_eq!(
        unread(wire::WireError::Io(ErrorKind::ConnectionReset), 12),
        TransportError::Unknown(Stage::Answer)
    );
    assert_eq!(
        unread(wire::WireError::TooLarge { limit_bytes: 7 }, 12),
        TransportError::TooLarge { limit_bytes: 7 }
    );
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
    let named = crypto_provider();
    let ours = https.config.crypto_provider();
    assert_eq!(
        ours.cipher_suites
            .iter()
            .map(|s| s.suite())
            .collect::<Vec<_>>(),
        named
            .cipher_suites
            .iter()
            .map(|s| s.suite())
            .collect::<Vec<_>>()
    );
    assert_eq!(
        ours.kx_groups.iter().map(|g| g.name()).collect::<Vec<_>>(),
        named.kx_groups.iter().map(|g| g.name()).collect::<Vec<_>>()
    );
}

/// A key that signs nothing: enough for a server to answer with, since the client refuses the
/// certificate beside it before any signature is looked at.
#[derive(Debug)]
struct Unsigned;

impl rustls::sign::SigningKey for Unsigned {
    fn choose_scheme(
        &self,
        _: &[rustls::SignatureScheme],
    ) -> Option<Box<dyn rustls::sign::Signer>> {
        Some(Box::new(Self))
    }
    fn algorithm(&self) -> rustls::SignatureAlgorithm {
        rustls::SignatureAlgorithm::ECDSA
    }
}

impl rustls::sign::Signer for Unsigned {
    fn sign(&self, _: &[u8]) -> Result<Vec<u8>, rustls::Error> {
        Ok(vec![0])
    }
    fn scheme(&self) -> rustls::SignatureScheme {
        rustls::SignatureScheme::ECDSA_NISTP256_SHA256
    }
}

#[derive(Debug)]
pub(crate) struct Unproven;

impl rustls::server::ResolvesServerCert for Unproven {
    fn resolve(
        &self,
        _: rustls::server::ClientHello<'_>,
    ) -> Option<Arc<rustls::sign::CertifiedKey>> {
        Some(Arc::new(rustls::sign::CertifiedKey::new(
            vec![vec![0].into()],
            Arc::new(Unsigned),
        )))
    }
}

/// Greet, in memory, a TLS 1.3 server that accepts only `groups`, with the configuration every
/// connection uses. Returns the group agreed on and whether it took a second round trip, or
/// `None` where the server refused the greeting.
fn agreed(groups: &[rustls::NamedGroup]) -> Option<(rustls::NamedGroup, bool)> {
    let mut provider = crypto_provider();
    provider.kx_groups.retain(|g| groups.contains(&g.name()));
    assert_eq!(provider.kx_groups.len(), groups.len(), "a group is missing");
    let config = rustls::ServerConfig::builder_with_provider(Arc::new(provider))
        .with_protocol_versions(&[&rustls::version::TLS13])
        .unwrap()
        .with_no_client_auth()
        .with_cert_resolver(Arc::new(Unproven));
    let mut server = rustls::ServerConnection::new(Arc::new(config)).unwrap();
    let ours = Https::to("example.com").unwrap().config;
    let mut client =
        rustls::ClientConnection::new(ours, "example.com".try_into().unwrap()).unwrap();

    // Two flights each way cover a retried greeting; the client stops at the certificate.
    for _ in 0..2 {
        let mut wire = Vec::new();
        client.write_tls(&mut wire).unwrap();
        server.read_tls(&mut wire.as_slice()).unwrap();
        server.process_new_packets().ok()?;
        let mut wire = Vec::new();
        server.write_tls(&mut wire).unwrap();
        client.read_tls(&mut wire.as_slice()).unwrap();
        let read = client.process_new_packets();
        if let Some(group) = client.negotiated_key_exchange_group() {
            // The certificate arrives encrypted under the agreed secret, so a verdict on it is
            // both ends having derived the same one.
            assert!(
                matches!(read, Err(rustls::Error::InvalidCertificate(_))),
                "{read:?}"
            );
            let retried =
                client.handshake_kind() == Some(rustls::HandshakeKind::FullWithHelloRetryRequest);
            return Some((group.name(), retried));
        }
    }
    None
}

#[cfg(target_os = "macos")]
#[test]
fn a_server_that_accepts_only_a_hybrid_group_is_reached_in_one_round_trip() {
    // #333, D-125: such a server refused every greeting Sift made.
    use rustls::NamedGroup::X25519MLKEM768;
    assert_eq!(agreed(&[X25519MLKEM768]), Some((X25519MLKEM768, false)));
}

#[test]
fn a_server_with_only_a_classical_group_is_still_reached() {
    // D-125: the hybrid group is offered beside the classical ones, never instead of them.
    use rustls::NamedGroup::{X25519, secp256r1, secp384r1};
    for group in [X25519, secp256r1, secp384r1] {
        assert_eq!(agreed(&[group]).map(|(g, _)| g), Some(group));
    }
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
        unread(
            wire::WireError::Malformed("the answer ended inside its body"),
            40
        ),
        TransportError::Unknown(Stage::Answer)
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
        replayable: false,
        held: None,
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

/// A socket that records every read timeout it is given, and refuses them where told.
#[derive(Default)]
struct Timed {
    set: core::cell::RefCell<Vec<Option<Duration>>>,
    refusing: bool,
}

impl Paced for Timed {
    fn set_read_timeout(&self, timeout: Option<Duration>) -> std::io::Result<()> {
        if self.refusing {
            return Err(std::io::ErrorKind::InvalidInput.into());
        }
        self.set.borrow_mut().push(timeout);
        Ok(())
    }
}

#[test]
fn a_held_answer_is_read_under_its_hold_and_pooled_only_with_the_io_timeout_back() {
    // #176: the stream's answer is withheld for up to its hold, never cut at 30 seconds.
    let socket = Timed::default();
    let hold = Duration::from_secs(29 * 60);
    assert_eq!(hold_reads(&socket, Some(hold)), Ok(Some(hold)));
    assert_eq!(*socket.set.borrow(), [Some(hold)]);
    assert!(release(&socket, Some(hold)));
    assert_eq!(
        *socket.set.borrow(),
        [Some(hold), Some(IO_TIMEOUT)],
        "pooled with the hold still on it, so the next ordinary read could wait half an hour"
    );
}

#[test]
fn an_unheld_answer_leaves_the_socket_alone() {
    let socket = Timed::default();
    assert_eq!(hold_reads(&socket, None), Ok(None));
    assert!(release(&socket, None));
    assert!(socket.set.borrow().is_empty());
}

#[test]
fn a_zero_hold_is_no_hold_rather_than_an_unbounded_wait() {
    let socket = Timed::default();
    assert_eq!(hold_reads(&socket, Some(Duration::ZERO)), Ok(None));
    assert!(socket.set.borrow().is_empty());
}

#[test]
fn a_socket_that_will_not_take_or_give_back_the_hold_is_not_used() {
    let socket = Timed {
        refusing: true,
        ..Timed::default()
    };
    let hold = Duration::from_secs(60);
    assert_eq!(
        hold_reads(&socket, Some(hold)),
        Err(TransportError::Transient),
        "read under the I/O timeout, the stream would be lost every half minute"
    );
    assert!(
        !release(&socket, Some(hold)),
        "a socket still under its hold was pooled for an ordinary request"
    );
    // With no hold there is nothing to restore, so a socket's refusal is not asked.
    assert!(release(&socket, None));
}

impl Severable for std::os::unix::net::UnixStream {
    fn severer(&self) -> std::io::Result<Sever> {
        let socket = self.try_clone()?;
        Ok(Box::new(move || {
            let _ = socket.shutdown(std::net::Shutdown::Both);
        }))
    }
}

#[test]
fn a_hang_up_ends_a_read_blocked_on_the_line() {
    // #327: a held stream's read is ended from another thread, not waited out for L-40.
    let (near, _far) = std::os::unix::net::UnixStream::pair().expect("a socket pair");
    let hold = Duration::from_secs(60);
    near.set_read_timeout(Some(hold)).expect("a read timeout");
    let line = Hangup::new();
    let on = on_the_line(Some(&line), &near).expect("a fresh line takes the connection");
    assert!(on.is_some());
    let started = std::time::Instant::now();
    let there = line.clone();
    let hanging = std::thread::spawn(move || there.hang_up());
    let read = (&near).read(&mut [0_u8; 1]);
    hanging.join().expect("the hanging-up thread");
    assert!(
        matches!(read, Ok(0) | Err(_)),
        "a severed read handed back bytes"
    );
    assert!(
        started.elapsed() < hold / 2,
        "the read waited out its hold rather than ending at the hang-up"
    );
}

#[test]
fn a_line_hung_up_refuses_the_connection_and_no_line_is_no_change() {
    let (near, _far) = std::os::unix::net::UnixStream::pair().expect("a socket pair");
    let line = Hangup::new();
    line.hang_up();
    assert_eq!(
        on_the_line(Some(&line), &near).map(|on| on.is_some()),
        Err(TransportError::Transient)
    );
    assert_eq!(on_the_line(None, &near).map(|on| on.is_some()), Ok(false));
    // The refused connection was not severed: it is the caller's to drop.
    (&near).write_all(b"x").expect("the socket still writes");
}

#[test]
fn nothing_is_dialled_once_the_line_in_scope_is_hung_up() {
    let line = Hangup::new();
    line.hang_up();
    let mut https = Https::to_named_server("mail.home.example", 443).expect("a transport");
    let dialled = line.within(|| https.connect().map(|_| ()));
    assert_eq!(dialled, Err(TransportError::Transient));
}

#[test]
fn the_default_ceiling_is_the_registered_limit() {
    // A number that drifts from docs/limits.md is the drift the register exists to stop.
    assert_eq!(L13_FETCH_BYTES, 25 * 1024 * 1024);
}
