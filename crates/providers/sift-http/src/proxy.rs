//! D-135 — a remote image fetched through a proxy the person set.
//!
//! # One call, and nothing else can take it
//!
//! [`Https::get_streaming_through`] is the only way through a proxy, and the transport holds no
//! proxy between calls: [`Transport::exchange`](sift_provider::transport::Transport), which
//! every provider request and every token request goes through, has no parameter one could
//! arrive by and no field one could be left in. So mail is not kept off the proxy by a check
//! that could be forgotten.
//!
//! # The proxy resolves the name
//!
//! The target's name is handed to the proxy as text and is never looked up here, because a
//! lookup is itself a disclosure: the reader's own resolver would learn every image host the
//! proxy was set up to hide. What that costs is [`resolve`]'s check on the target's address —
//! this machine never learns the address — so whether a name may lead to a private one is then
//! the proxy's to decide, on the proxy's network rather than the reader's.
//!
//! The proxy's own address **is** resolved here, and may be on the reader's machine or
//! network: that is where a person runs one, and no message can name it.
//!
//! # No way round it
//!
//! Every failure is an error. There is no direct attempt after a failed one, because the
//! moment the proxy is down is exactly when a fallback would tell the sender the reader's
//! address.

use super::{Counted, Https, IO_TIMEOUT, Streamed, Tls, resolve};
use sift_provider::oauth::base64url;
use sift_provider::transport::TransportError;
use std::io::{Read, Write};
use std::net::{IpAddr, SocketAddr, TcpStream};
use std::time::Instant;

/// Opens a connection to one address.
///
/// Injectable, as [`resolve::Resolve`] is, so a test can answer for the far end without a
/// listening socket, which NFR-24 forbids even there. [`System`] is the one Sift ships.
pub trait Dial: Send + Sync {
    /// # Errors
    /// Where no connection could be made.
    fn dial(&self, address: &SocketAddr) -> std::io::Result<TcpStream>;
}

/// The platform's own connect, under the I/O timeout.
#[derive(Debug, Clone, Copy, Default)]
pub struct System;

impl Dial for System {
    fn dial(&self, address: &SocketAddr) -> std::io::Result<TcpStream> {
        let tcp = TcpStream::connect_timeout(address, IO_TIMEOUT)?;
        tcp.set_nodelay(true)?;
        Ok(tcp)
    }
}

/// How a proxy is asked for a tunnel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Protocol {
    /// SOCKS version 5, with the target named rather than resolved.
    Socks5,
    /// An HTTP proxy's `CONNECT`.
    Connect,
}

/// The proxy a person set. Its address and nothing secret: a login is a [`Login`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Proxy {
    protocol: Protocol,
    host: String,
    port: u16,
}

impl Proxy {
    /// Read an address: `socks5://host:port` or `http://host:port`.
    ///
    /// The port is required, because the two kinds have no default that every proxy keeps, and
    /// a guess would be a connection to something else on that host.
    ///
    /// # Errors
    /// What is wrong with it, in words a settings surface can show. **A login in the address is
    /// refused**: the address is stored as a setting, and a login may only be in the credential
    /// store (NFR-23).
    pub fn parse(text: &str) -> Result<Self, &'static str> {
        const SHAPE: &str = "a proxy is written as socks5://host:port or http://host:port";
        let (scheme, rest) = text.trim().split_once("://").ok_or(SHAPE)?;
        let protocol = match scheme.to_ascii_lowercase().as_str() {
            "socks5" => Protocol::Socks5,
            "http" => Protocol::Connect,
            _ => return Err(SHAPE),
        };
        if rest.contains('@') {
            return Err("a proxy's login is entered on its own, never in its address");
        }
        let rest = rest.strip_suffix('/').unwrap_or(rest);
        let (host, port) = rest.rsplit_once(':').ok_or(SHAPE)?;
        let port = Some(port)
            .filter(|p| p.bytes().all(|b| b.is_ascii_digit()))
            .and_then(|p| p.parse::<u16>().ok())
            .filter(|p| *p != 0)
            .ok_or(SHAPE)?;
        let host = match host.strip_prefix('[').and_then(|h| h.strip_suffix(']')) {
            Some(literal) => literal
                .parse::<std::net::Ipv6Addr>()
                .map_err(|_| SHAPE)?
                .to_string(),
            None if !host.is_empty()
                && host
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_')) =>
            {
                host.to_ascii_lowercase()
            }
            None => return Err(SHAPE),
        };
        Ok(Self {
            protocol,
            host,
            port,
        })
    }

    #[must_use]
    pub const fn protocol(&self) -> Protocol {
        self.protocol
    }
}

/// The address as [`Proxy::parse`] reads it, in one spelling — so two spellings of one proxy
/// compare equal and a login kept for it is recognised.
impl core::fmt::Display for Proxy {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        let scheme = match self.protocol {
            Protocol::Socks5 => "socks5",
            Protocol::Connect => "http",
        };
        if self.host.contains(':') {
            write!(f, "{scheme}://[{}]:{}", self.host, self.port)
        } else {
            write!(f, "{scheme}://{}:{}", self.host, self.port)
        }
    }
}

/// A user name and password for a proxy. Never shown by `Debug`, so never in a log.
#[derive(Clone, PartialEq, Eq)]
pub struct Login {
    user: String,
    password: String,
}

impl core::fmt::Debug for Login {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("Login")
    }
}

impl Login {
    /// # Errors
    /// The two cannot be sent: SOCKS5 carries each as one to 255 bytes, and HTTP separates them
    /// with a colon and ends a header at a line break. One rule for both kinds, so changing a
    /// proxy's kind never makes a saved login unusable.
    pub fn new(user: &str, password: &str) -> Result<Self, &'static str> {
        let fits = |s: &str| (1..=255).contains(&s.len()) && !s.chars().any(char::is_control);
        if !fits(user) || !fits(password) {
            return Err("a proxy's user name and password are each 1 to 255 plain characters");
        }
        if user.contains(':') {
            return Err("a proxy's user name cannot contain a colon");
        }
        Ok(Self {
            user: user.to_owned(),
            password: password.to_owned(),
        })
    }

    #[must_use]
    pub fn user(&self) -> &str {
        &self.user
    }

    #[must_use]
    pub fn password(&self) -> &str {
        &self.password
    }
}

/// What went wrong with the proxy itself, as opposed to with what lay beyond it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fault {
    /// No connection to it, or it went quiet or away before the tunnel was open.
    Unreachable,
    /// It wants a login, or refused the one given.
    Login,
    /// It answered and would not open the tunnel, or it is not a proxy of the kind set.
    Refused,
}

/// Why a fetch through a proxy brought nothing back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Failure {
    Proxy(Fault),
    /// The proxy did its part; the image's own server did not.
    Target(TransportError),
}

impl From<Fault> for Failure {
    fn from(fault: Fault) -> Self {
        Self::Proxy(fault)
    }
}

impl From<TransportError> for Failure {
    fn from(error: TransportError) -> Self {
        Self::Target(error)
    }
}

impl Https {
    /// [`Https::get_streaming`], through `proxy` and never any other way.
    ///
    /// The tunnel carries TLS to the target end to end, verified as every connection's is, so
    /// the proxy learns the host asked for and how much came back and not which image.
    ///
    /// # Errors
    /// [`Failure::Proxy`] where the proxy could not be reached or would not serve, and
    /// [`Failure::Target`] where it did and the far end failed. Neither is followed by a direct
    /// attempt.
    pub fn get_streaming_through(
        &mut self,
        proxy: &Proxy,
        login: Option<&Login>,
        target: &str,
        headers: &[(String, String)],
    ) -> Result<Streamed, Failure> {
        let tls = self.connect_through(proxy, login)?;
        Ok(self.stream_over(tls, target, headers)?)
    }

    fn connect_through(&self, proxy: &Proxy, login: Option<&Login>) -> Result<Tls, Failure> {
        // Asked only for a host by name: an address literal is refused where the message's
        // address is read, and is refused here too rather than passed on for the proxy to dial.
        if self.host.parse::<IpAddr>().is_ok() {
            return Err(TransportError::Inadmissible(format!(
                "`{}` is an address rather than a name",
                self.host
            ))
            .into());
        }
        let addresses = resolve::admissible_for(
            self.resolver.as_ref(),
            &proxy.host,
            proxy.port,
            resolve::Reach::NamedByTheUser,
        )
        .map_err(|_| Fault::Unreachable)?;
        let tcp = addresses
            .iter()
            .find_map(|address| self.dialler.dial(address).ok())
            .ok_or(Fault::Unreachable)?;
        // A proxy that hangs up straight after accepting can do it before the timeouts are set,
        // and a socket whose peer is gone may refuse them. That is the proxy, not the target.
        let mut socket = self.counted(tcp).map_err(|_| Fault::Unreachable)?;
        let until = Instant::now() + IO_TIMEOUT;
        match proxy.protocol {
            Protocol::Socks5 => socks5(&mut socket, &self.host, self.port, login, until)?,
            Protocol::Connect => connect(&mut socket, &self.host, self.port, login, until)?,
        }
        Ok(self.greet(socket)?)
    }
}

impl Counted {
    fn ask(&mut self, bytes: &[u8]) -> Result<(), Fault> {
        self.write_all(bytes)
            .and_then(|()| self.flush())
            .map_err(|_| Fault::Unreachable)
    }

    /// Exactly `N` bytes, or the proxy has stopped answering. `until` bounds the whole
    /// conversation, because a socket's own timeout is spent afresh by every byte that trickles
    /// in.
    fn answer<const N: usize>(&mut self, until: Instant) -> Result<[u8; N], Fault> {
        let mut out = [0u8; N];
        let mut have = 0;
        while have < N {
            if Instant::now() >= until {
                return Err(Fault::Unreachable);
            }
            match self.read(&mut out[have..]) {
                Ok(0) => return Err(Fault::Unreachable),
                Ok(n) => have += n,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(_) => return Err(Fault::Unreachable),
            }
        }
        Ok(out)
    }
}

/// SOCKS5's greeting, its login where the proxy picks one, and the request for `host` by name.
fn socks5(
    socket: &mut Counted,
    host: &str,
    port: u16,
    login: Option<&Login>,
    until: Instant,
) -> Result<(), Failure> {
    const NONE: u8 = 0;
    const PASSWORD: u8 = 2;
    socket.ask(if login.is_some() {
        &[5, 2, NONE, PASSWORD]
    } else {
        &[5, 1, NONE]
    })?;
    match (socket.answer::<2>(until)?, login) {
        ([5, NONE], _) => {}
        ([5, PASSWORD], Some(login)) => {
            let mut message = vec![1, length(&login.user)?];
            message.extend_from_slice(login.user.as_bytes());
            message.push(length(&login.password)?);
            message.extend_from_slice(login.password.as_bytes());
            socket.ask(&message)?;
            if socket.answer::<2>(until)?[1] != 0 {
                return Err(Fault::Login.into());
            }
        }
        ([5, 0xff], _) => return Err(Fault::Login.into()),
        _ => return Err(Fault::Refused.into()),
    }

    // Version, connect, reserved, and a name rather than an address.
    let mut request = vec![5, 1, 0, 3, length(host)?];
    request.extend_from_slice(host.as_bytes());
    request.extend_from_slice(&port.to_be_bytes());
    socket.ask(&request)?;
    let [version, reply, _, kind] = socket.answer::<4>(until)?;
    match (version, reply) {
        (5, 0) => {}
        // The network or the host is unreachable, the connection was refused, or it timed out:
        // the proxy is fine and the image's server is not.
        (5, 3..=6) => return Err(TransportError::Unreachable.into()),
        _ => return Err(Fault::Refused.into()),
    }
    // The address the proxy bound, which nothing here needs; read past, so the next byte is the
    // target's.
    let bound = match kind {
        1 => 4,
        3 => usize::from(socket.answer::<1>(until)?[0]),
        4 => 16,
        _ => return Err(Fault::Refused.into()),
    };
    for _ in 0..bound + 2 {
        socket.answer::<1>(until)?;
    }
    Ok(())
}

fn length(text: &str) -> Result<u8, Fault> {
    u8::try_from(text.len()).map_err(|_| Fault::Refused)
}

/// The most of a proxy's answer that is read looking for its end.
const HEAD_BOUND: usize = 8 * 1024;

/// An HTTP proxy's `CONNECT`, answered with a head and then the tunnel.
fn connect(
    socket: &mut Counted,
    host: &str,
    port: u16,
    login: Option<&Login>,
    until: Instant,
) -> Result<(), Failure> {
    let mut request = format!("CONNECT {host}:{port} HTTP/1.1\r\nhost: {host}:{port}\r\n");
    if let Some(login) = login {
        request.push_str("proxy-authorization: Basic ");
        request.push_str(&base64(
            format!("{}:{}", login.user, login.password).as_bytes(),
        ));
        request.push_str("\r\n");
    }
    request.push_str("\r\n");
    socket.ask(request.as_bytes())?;

    // One byte at a time: whatever follows the head is the target's, and reading past it here
    // would lose it.
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n\r\n") {
        if head.len() == HEAD_BOUND {
            return Err(Fault::Refused.into());
        }
        head.extend_from_slice(&socket.answer::<1>(until)?);
    }
    let status = head
        .strip_prefix(b"HTTP/1.")
        .and_then(|rest| rest.get(2..5))
        .and_then(|digits| core::str::from_utf8(digits).ok())
        .and_then(|digits| digits.parse::<u16>().ok());
    match status {
        Some(200..=299) => Ok(()),
        Some(407) => Err(Fault::Login.into()),
        // A gateway that failed, or waited too long for, what lies beyond it.
        Some(502 | 504) => Err(TransportError::Unreachable.into()),
        _ => Err(Fault::Refused.into()),
    }
}

/// The standard alphabet, padded, which is what Basic authentication carries.
fn base64(bytes: &[u8]) -> String {
    let mut out = base64url(bytes).replace('-', "+").replace('_', "/");
    while !out.len().is_multiple_of(4) {
        out.push('=');
    }
    out
}

#[cfg(test)]
mod tests;
