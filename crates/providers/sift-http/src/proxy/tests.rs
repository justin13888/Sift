//! D-135's tests, over socket pairs: a dialler answers for every address, and nothing listens
//! (NFR-24).

use super::*;
use crate::resolve::Resolve;
use crate::tests::Unproven;
use sift_provider::transport::{Request, Transport as _};
use std::os::fd::OwnedFd;
use std::os::unix::net::UnixStream;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};

const PROXY: &str = "127.0.0.1:1080";
const TARGET: &str = "93.184.216.34:443";

type Far = Box<dyn Fn(SocketAddr, UnixStream) + Send + Sync>;

/// A network of one's own: every name answered from a list, every dial recorded, and each
/// connection's far end handed to a function on its own thread.
struct Net {
    asked: Mutex<Vec<String>>,
    dialled: Mutex<Vec<SocketAddr>>,
    far: Option<Arc<Far>>,
}

impl Net {
    fn answering(far: impl Fn(SocketAddr, UnixStream) + Send + Sync + 'static) -> Arc<Self> {
        Arc::new(Self {
            asked: Mutex::default(),
            dialled: Mutex::default(),
            far: Some(Arc::new(Box::new(far))),
        })
    }

    fn down() -> Arc<Self> {
        Arc::new(Self {
            asked: Mutex::default(),
            dialled: Mutex::default(),
            far: None,
        })
    }

    fn asked(&self) -> Vec<String> {
        self.asked.lock().unwrap().clone()
    }

    fn dialled(&self) -> Vec<String> {
        let dialled = self.dialled.lock().unwrap();
        dialled.iter().map(ToString::to_string).collect()
    }
}

impl Resolve for Net {
    fn resolve(&self, host: &str, port: u16) -> std::io::Result<Vec<SocketAddr>> {
        self.asked.lock().unwrap().push(host.to_owned());
        let ip = match host {
            "proxy.home.example" | "127.0.0.1" => "127.0.0.1",
            _ => "93.184.216.34",
        };
        Ok(vec![SocketAddr::new(ip.parse().unwrap(), port)])
    }
}

impl Dial for Net {
    fn dial(&self, address: &SocketAddr) -> std::io::Result<TcpStream> {
        self.dialled.lock().unwrap().push(*address);
        let far = self
            .far
            .clone()
            .ok_or(std::io::ErrorKind::ConnectionRefused)?;
        let (near, there) = UnixStream::pair()?;
        let address = *address;
        std::thread::spawn(move || far(address, there));
        Ok(TcpStream::from(OwnedFd::from(near)))
    }
}

/// Trusts whatever it is shown, so an exchange can be read end to end in memory. What the real
/// verifier decides is the platform's, and not what these tests are about.
#[derive(Debug)]
struct Trusting;

impl rustls::client::danger::ServerCertVerifier for Trusting {
    fn verify_server_cert(
        &self,
        _: &rustls::pki_types::CertificateDer<'_>,
        _: &[rustls::pki_types::CertificateDer<'_>],
        _: &rustls::pki_types::ServerName<'_>,
        _: &[u8],
        _: rustls::pki_types::UnixTime,
    ) -> Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
        Ok(rustls::client::danger::ServerCertVerified::assertion())
    }
    fn verify_tls12_signature(
        &self,
        _: &[u8],
        _: &rustls::pki_types::CertificateDer<'_>,
        _: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        Ok(rustls::client::danger::HandshakeSignatureValid::assertion())
    }
    fn verify_tls13_signature(
        &self,
        _: &[u8],
        _: &rustls::pki_types::CertificateDer<'_>,
        _: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        Ok(rustls::client::danger::HandshakeSignatureValid::assertion())
    }
    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        vec![rustls::SignatureScheme::ECDSA_NISTP256_SHA256]
    }
}

fn transport(net: &Arc<Net>) -> Https {
    let mut https = Https::to("images.example.com")
        .unwrap()
        .over(net.clone(), net.clone());
    https.config = Arc::new(
        rustls::ClientConfig::builder_with_provider(Arc::new(crate::crypto_provider()))
            .with_safe_default_protocol_versions()
            .unwrap()
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(Trusting))
            .with_no_client_auth(),
    );
    https
}

/// Read up to and including `end`, one byte at a time.
fn until(stream: &mut impl Read, end: &[u8]) -> Vec<u8> {
    let mut seen = Vec::new();
    let mut byte = [0u8; 1];
    while !seen.ends_with(end) && stream.read(&mut byte).is_ok_and(|n| n == 1) {
        seen.push(byte[0]);
    }
    seen
}

fn exactly(stream: &mut impl Read, len: usize) -> Vec<u8> {
    let mut seen = vec![0; len];
    stream.read_exact(&mut seen).unwrap();
    seen
}

/// The image's own server, beyond the tunnel: one request over TLS, reported, and answered.
fn serve_image(stream: UnixStream, requests: &Sender<Vec<u8>>) {
    let config = rustls::ServerConfig::builder_with_provider(Arc::new(crate::crypto_provider()))
        .with_protocol_versions(&[&rustls::version::TLS13])
        .unwrap()
        .with_no_client_auth()
        .with_cert_resolver(Arc::new(Unproven));
    let session = rustls::ServerConnection::new(Arc::new(config)).unwrap();
    let mut tls = rustls::StreamOwned::new(session, stream);
    let request = until(&mut tls, b"\r\n\r\n");
    let _ = tls.write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 5\r\n\r\nimage");
    let _ = tls.flush();
    requests.send(request).unwrap();
}

/// A SOCKS5 proxy that wants no login and opens the tunnel, reporting the request it was sent.
fn socks_proxy(asked: &Sender<Vec<u8>>, requests: &Sender<Vec<u8>>, mut stream: UnixStream) {
    let mut seen = exactly(&mut stream, 3);
    stream.write_all(&[5, 0]).unwrap();
    let head = exactly(&mut stream, 5);
    let rest = exactly(&mut stream, usize::from(head[4]) + 2);
    seen.extend(head);
    seen.extend(rest);
    asked.send(seen).unwrap();
    stream
        .write_all(&[5, 0, 0, 1, 10, 0, 0, 1, 0x1f, 0x90])
        .unwrap();
    serve_image(stream, requests);
}

fn headers() -> [(String, String); 2] {
    [
        ("accept".to_owned(), "image/png".to_owned()),
        ("user-agent".to_owned(), "Mozilla/5.0".to_owned()),
    ]
}

fn body(streamed: Result<Streamed, Failure>) -> String {
    let mut out = String::new();
    streamed
        .expect("a stream")
        .read_to_string(&mut out)
        .unwrap();
    out
}

fn channels() -> (Sender<Vec<u8>>, Receiver<Vec<u8>>) {
    channel()
}

#[test]
fn a_fetch_through_socks5_reaches_only_the_proxy_and_names_the_host_to_it() {
    let (asked, proxy_saw) = channels();
    let (requests, server_saw) = channels();
    let net = Net::answering(move |_, stream| socks_proxy(&asked, &requests, stream));
    let proxy = Proxy::parse("socks5://proxy.home.example:1080").unwrap();

    let got = transport(&net).get_streaming_through(&proxy, None, "/a.png", &headers());
    assert_eq!(body(got), "image");

    assert_eq!(net.dialled(), [PROXY], "something else was connected to");
    assert_eq!(
        net.asked(),
        ["proxy.home.example"],
        "the image host was looked up on this machine"
    );
    let mut wanted = vec![5, 1, 0, 5, 1, 0, 3, 18];
    wanted.extend_from_slice(b"images.example.com");
    wanted.extend_from_slice(&443u16.to_be_bytes());
    assert_eq!(proxy_saw.recv().unwrap(), wanted);

    let request = String::from_utf8(server_saw.recv().unwrap()).unwrap();
    assert!(request.starts_with("GET /a.png HTTP/1.1\r\n"), "{request}");
    let mut names: Vec<String> = request
        .lines()
        .skip(1)
        .filter_map(|l| l.split_once(':'))
        .map(|(name, _)| name.to_ascii_lowercase())
        .collect();
    names.sort();
    assert_eq!(
        names,
        [
            "accept",
            "accept-encoding",
            "connection",
            "host",
            "user-agent"
        ],
        "no cookie, no referrer, and nothing the proxy added"
    );
    assert!(!request.to_ascii_lowercase().contains("sift"));
}

#[test]
fn a_fetch_through_connect_carries_the_login_to_the_proxy_and_no_further() {
    let (asked, proxy_saw) = channels();
    let (requests, server_saw) = channels();
    let net = Net::answering(move |_, mut stream| {
        asked.send(until(&mut stream, b"\r\n\r\n")).unwrap();
        stream
            .write_all(b"HTTP/1.1 200 Connection established\r\nvia: 1.1 p\r\n\r\n")
            .unwrap();
        serve_image(stream, &requests);
    });
    let proxy = Proxy::parse("http://127.0.0.1:1080").unwrap();
    let login = Login::new("someone", "pass:word~~?").unwrap();

    let got = transport(&net).get_streaming_through(&proxy, Some(&login), "/a.png", &headers());
    assert_eq!(body(got), "image");

    assert_eq!(net.dialled(), [PROXY]);
    assert_eq!(
        String::from_utf8(proxy_saw.recv().unwrap()).unwrap(),
        "CONNECT images.example.com:443 HTTP/1.1\r\n\
         host: images.example.com:443\r\n\
         proxy-authorization: Basic c29tZW9uZTpwYXNzOndvcmR+fj8=\r\n\r\n"
    );
    let request = String::from_utf8(server_saw.recv().unwrap()).unwrap();
    assert!(!request.contains("Basic") && !request.contains("proxy"));
}

#[test]
fn a_socks5_login_is_sent_when_the_proxy_picks_it_and_its_refusal_is_named() {
    let proxy = Proxy::parse("socks5://127.0.0.1:1080").unwrap();
    let login = Login::new("someone", "secret").unwrap();
    let (said, proxy_saw) = channels();
    let refusing = Net::answering(move |_, mut stream| {
        let mut seen = exactly(&mut stream, 4);
        stream.write_all(&[5, 2]).unwrap();
        seen.extend(exactly(&mut stream, 2 + 7 + 1 + 6));
        said.send(seen).unwrap();
        stream.write_all(&[1, 1]).unwrap();
    });
    let got = transport(&refusing).get_streaming_through(&proxy, Some(&login), "/", &[]);
    assert_eq!(got.err(), Some(Failure::Proxy(Fault::Login)));
    assert_eq!(
        proxy_saw.recv().unwrap(),
        b"\x05\x02\x00\x02\x01\x07someone\x06secret"
    );

    // A proxy that wants a login where none is saved.
    let wanting = Net::answering(|_, mut stream| {
        exactly(&mut stream, 3);
        stream.write_all(&[5, 0xff]).unwrap();
    });
    let got = transport(&wanting).get_streaming_through(&proxy, None, "/", &[]);
    assert_eq!(got.err(), Some(Failure::Proxy(Fault::Login)));
}

#[test]
fn a_proxy_that_is_down_is_a_failure_and_nothing_else_is_tried() {
    for address in ["socks5://127.0.0.1:1080", "http://127.0.0.1:1080"] {
        let proxy = Proxy::parse(address).unwrap();
        let net = Net::down();
        let got = transport(&net).get_streaming_through(&proxy, None, "/", &[]);
        assert_eq!(got.err(), Some(Failure::Proxy(Fault::Unreachable)));
        assert_eq!(net.dialled(), [PROXY], "a direct connection was attempted");

        // One that accepts and says nothing is as good as down.
        let silent = Net::answering(|_, stream| drop(stream));
        let got = transport(&silent).get_streaming_through(&proxy, None, "/", &[]);
        assert_eq!(got.err(), Some(Failure::Proxy(Fault::Unreachable)));
        assert_eq!(silent.dialled(), [PROXY]);
    }
}

/// Hands out connections whose far end is already gone.
struct HungUp;

impl Dial for HungUp {
    fn dial(&self, _: &SocketAddr) -> std::io::Result<TcpStream> {
        let (near, far) = UnixStream::pair()?;
        drop(far);
        Ok(TcpStream::from(OwnedFd::from(near)))
    }
}

#[test]
fn a_proxy_gone_before_its_first_byte_is_blamed_on_the_proxy() {
    // Some platforms refuse to set a timeout on a socket whose peer has closed, so this fails
    // before a word is said rather than while waiting for the first answer.
    for address in ["socks5://127.0.0.1:1080", "http://127.0.0.1:1080"] {
        let proxy = Proxy::parse(address).unwrap();
        let mut https = transport(&Net::down()).over(Arc::new(HungUp), Net::down());
        let got = https.get_streaming_through(&proxy, None, "/", &[]);
        assert_eq!(got.err(), Some(Failure::Proxy(Fault::Unreachable)));
    }
}

#[test]
fn what_the_proxy_answers_says_whose_failure_it_was() {
    let connect = |status: &'static str| {
        let net = Net::answering(move |_, mut stream| {
            until(&mut stream, b"\r\n\r\n");
            let _ = stream.write_all(status.as_bytes());
        });
        let proxy = Proxy::parse("http://127.0.0.1:1080").unwrap();
        transport(&net)
            .get_streaming_through(&proxy, None, "/", &[])
            .err()
    };
    let far = Some(Failure::Target(TransportError::Unreachable));
    assert_eq!(connect("HTTP/1.1 502 Bad Gateway\r\n\r\n"), far);
    assert_eq!(connect("HTTP/1.1 504 Gateway Timeout\r\n\r\n"), far);
    assert_eq!(
        connect("HTTP/1.1 407 Proxy Authentication Required\r\n\r\n"),
        Some(Failure::Proxy(Fault::Login))
    );
    assert_eq!(
        connect("HTTP/1.1 403 Forbidden\r\n\r\n"),
        Some(Failure::Proxy(Fault::Refused))
    );
    assert_eq!(
        connect("SSH-2.0-something\r\n\r\n"),
        Some(Failure::Proxy(Fault::Refused)),
        "not an HTTP proxy at all"
    );

    let socks = |reply: u8| {
        let net = Net::answering(move |_, mut stream| {
            exactly(&mut stream, 3);
            stream.write_all(&[5, 0]).unwrap();
            exactly(&mut stream, 5 + 18 + 2);
            let _ = stream.write_all(&[5, reply, 0, 1, 0, 0, 0, 0, 0, 0]);
        });
        let proxy = Proxy::parse("socks5://127.0.0.1:1080").unwrap();
        transport(&net)
            .get_streaming_through(&proxy, None, "/", &[])
            .err()
    };
    for unreachable in 3..=6 {
        assert_eq!(socks(unreachable), far, "{unreachable}");
    }
    for refused in [1, 2, 7, 8] {
        assert_eq!(socks(refused), Some(Failure::Proxy(Fault::Refused)));
    }
}

#[test]
fn a_head_that_never_ends_is_refused_at_its_bound() {
    let net = Net::answering(|_, mut stream| {
        until(&mut stream, b"\r\n\r\n");
        let _ = stream.write_all(&vec![b'a'; HEAD_BOUND * 2]);
    });
    let proxy = Proxy::parse("http://127.0.0.1:1080").unwrap();
    let got = transport(&net).get_streaming_through(&proxy, None, "/", &[]);
    assert_eq!(got.err(), Some(Failure::Proxy(Fault::Refused)));
}

#[test]
fn an_exchange_goes_to_its_own_host_even_on_a_transport_that_just_used_a_proxy() {
    // Every provider request and every token request is an exchange. Nothing about a proxied
    // fetch is left behind for one to pick up.
    let (asked, _proxy_saw) = channels();
    let (requests, _server_saw) = channels();
    let net = Net::answering(move |address, stream| {
        if address.to_string() == PROXY {
            socks_proxy(&asked, &requests, stream);
        } else {
            serve_image(stream, &requests);
        }
    });
    let mut https = transport(&net);
    let proxy = Proxy::parse("socks5://127.0.0.1:1080").unwrap();
    body(https.get_streaming_through(&proxy, None, "/a.png", &headers()));

    let answer = https.exchange(&Request::new("GET", "/mail")).unwrap();
    assert_eq!(answer.body, b"image");
    assert_eq!(net.dialled(), [PROXY, TARGET]);
}

#[test]
fn an_address_literal_is_never_handed_to_a_proxy() {
    let net = Net::down();
    let mut https = Https::to("192.168.1.1")
        .unwrap()
        .over(net.clone(), net.clone());
    let proxy = Proxy::parse("socks5://127.0.0.1:1080").unwrap();
    let got = https.get_streaming_through(&proxy, None, "/", &[]);
    assert!(
        matches!(got, Err(Failure::Target(TransportError::Inadmissible(_)))),
        "{got:?}"
    );
    assert!(net.dialled().is_empty());
}

#[test]
fn an_address_is_read_in_its_two_forms_and_written_in_one() {
    for (typed, kept) in [
        ("socks5://127.0.0.1:9050", "socks5://127.0.0.1:9050"),
        (
            " SOCKS5://Proxy.Example:1080/ ",
            "socks5://proxy.example:1080",
        ),
        ("http://proxy.example:3128", "http://proxy.example:3128"),
        ("http://[FD00::1]:3128", "http://[fd00::1]:3128"),
        ("socks5://localhost:1080", "socks5://localhost:1080"),
    ] {
        assert_eq!(Proxy::parse(typed).map(|p| p.to_string()), Ok(kept.into()));
    }
    for wrong in [
        "",
        "127.0.0.1:1080",
        "socks4://127.0.0.1:1080",
        "https://proxy.example:443",
        "socks5://proxy.example",
        "socks5://proxy.example:0",
        "socks5://proxy.example:70000",
        "socks5://proxy.example:+80",
        "socks5://:1080",
        "http://proxy.example:80/path",
        "http://proxy example:80",
        "http://proxy.example\r\nx:80",
        "http://fd00::1:3128",
        "http://[nonsense]:3128",
        "socks5://someone:secret@proxy.example:1080",
    ] {
        assert!(Proxy::parse(wrong).is_err(), "`{wrong}` was accepted");
    }
}

#[test]
fn a_login_is_not_shown_and_one_that_cannot_be_sent_is_refused() {
    let login = Login::new("someone", "secret").unwrap();
    assert_eq!(format!("{login:?}"), "Login");
    let long = "x".repeat(256);
    for (user, password) in [
        ("", "secret"),
        ("someone", ""),
        ("some:one", "secret"),
        ("someone", "sec\r\nret"),
        (long.as_str(), "secret"),
    ] {
        assert!(Login::new(user, password).is_err());
    }
}
