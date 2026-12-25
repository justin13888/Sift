//! The part of the response grammar a sign-in needs, over bytes from a server that is not
//! trusted yet.
//!
//! Nothing the server says is kept: a line is reduced to its status, its response code and the
//! capabilities it lists, and its free text goes no further than this module.

use sift_foundation::limits::{L54_SIGN_IN_LINE_BYTES, L55_SIGN_IN_LINES};

/// Bytes received and not yet read as lines, within L-54 and L-55.
#[derive(Default)]
pub(super) struct Lines {
    buffer: Vec<u8>,
    read: u64,
}

/// A line past a bound, or one that does not end as the protocol says.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Unreadable;

impl Lines {
    pub(super) fn push(&mut self, bytes: &[u8]) {
        self.buffer.extend_from_slice(bytes);
    }

    /// Forget what has arrived. What was read before a TLS handshake was written by anybody.
    pub(super) fn discard(&mut self) {
        self.buffer.clear();
    }

    /// What arrived after the last line that was read.
    pub(super) fn take(&mut self) -> Vec<u8> {
        core::mem::take(&mut self.buffer)
    }

    /// The next whole line without its ending, or `None` until there is one.
    pub(super) fn next(&mut self) -> Result<Option<String>, Unreadable> {
        let end = self.buffer.iter().position(|b| *b == b'\n');
        let length = end.map_or(self.buffer.len(), |at| at + 1);
        if length as u64 > L54_SIGN_IN_LINE_BYTES {
            return Err(Unreadable);
        }
        let Some(end) = end else {
            return Ok(None);
        };
        self.read += 1;
        if self.read > L55_SIGN_IN_LINES {
            return Err(Unreadable);
        }
        let line: Vec<u8> = self.buffer.drain(..=end).collect();
        let line = line.strip_suffix(b"\r\n").ok_or(Unreadable)?;
        Ok(Some(String::from_utf8_lossy(line).into_owned()))
    }
}

/// What a server says it can do, as far as signing in goes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Offer {
    pub(super) starttls: bool,
    pub(super) login_disabled: bool,
    /// Whether the first response may go on the command's own line.
    pub(super) initial_response: bool,
    pub(super) scram: bool,
    pub(super) scram_plus: bool,
    pub(super) plain: bool,
    pub(super) oauthbearer: bool,
    pub(super) xoauth2: bool,
}

impl Offer {
    fn read(list: &str) -> Self {
        let has = |name: &str| list.split(' ').any(|c| c.eq_ignore_ascii_case(name));
        Self {
            starttls: has("STARTTLS"),
            login_disabled: has("LOGINDISABLED"),
            initial_response: has("SASL-IR"),
            scram: has("AUTH=SCRAM-SHA-256"),
            scram_plus: has("AUTH=SCRAM-SHA-256-PLUS"),
            plain: has("AUTH=PLAIN"),
            oauthbearer: has("AUTH=OAUTHBEARER"),
            xoauth2: has("AUTH=XOAUTH2"),
        }
    }
}

/// The machine-readable part of a status response, where it has one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Code {
    None,
    Capability(Offer),
    /// Its name, in capitals.
    Named(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Status {
    Ok,
    No,
    Bad,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Reply {
    /// The server asks for the rest of a command, or sends a challenge.
    Prompt(String),
    Greeting(Code),
    Preauthenticated,
    Goodbye,
    Capabilities(Offer),
    /// Untagged, legal here, and no answer to anything.
    Aside,
    /// The answer to the command under `tag`.
    Answer(Status, Code),
}

/// Read one line. `None` is a line that is not a response, or an answer to a command nobody
/// sent.
pub(super) fn read(line: &str, tag: &str) -> Option<Reply> {
    if let Some(rest) = line.strip_prefix('+') {
        let challenge = rest.strip_prefix(' ').unwrap_or(rest);
        return Some(Reply::Prompt(challenge.to_owned()));
    }
    let (first, rest) = line.split_once(' ')?;
    let (word, text) = rest.split_once(' ').unwrap_or((rest, ""));
    let word = word.to_ascii_uppercase();
    if first == "*" {
        return Some(match word.as_str() {
            "OK" => Reply::Greeting(code(text)),
            "PREAUTH" => Reply::Preauthenticated,
            "BYE" => Reply::Goodbye,
            "CAPABILITY" => Reply::Capabilities(Offer::read(text)),
            _ => Reply::Aside,
        });
    }
    if first != tag {
        return None;
    }
    let status = match word.as_str() {
        "OK" => Status::Ok,
        "NO" => Status::No,
        "BAD" => Status::Bad,
        _ => return None,
    };
    Some(Reply::Answer(status, code(text)))
}

fn code(text: &str) -> Code {
    let Some((inside, _)) = text.strip_prefix('[').and_then(|t| t.split_once(']')) else {
        return Code::None;
    };
    let (name, arguments) = inside.split_once(' ').unwrap_or((inside, ""));
    let name = name.to_ascii_uppercase();
    if name == "CAPABILITY" {
        Code::Capability(Offer::read(arguments))
    } else {
        Code::Named(name)
    }
}
