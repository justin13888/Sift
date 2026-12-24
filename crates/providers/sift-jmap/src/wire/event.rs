//! The change stream: the address it is asked for at, and what it answered (#176).
//!
//! The protocol's push is a server-sent event stream at an address the session names. Sift
//! asks for it **closing after the first change and sending no keep-alive**:
//!
//! - *closing after the first change* (`closeafter=state`), because the transport reads an
//!   answer whole, and an answer that ends when something changes is one it can read whole;
//! - *no keep-alive* (`ping=0`), because NFR-11 counts a socket wake as a wakeup, and a ping
//!   every few seconds per account would spend the whole application's budget on saying
//!   nothing. How long the stream is held without one is L-40.
//!
//! The answer is read only for whether a change was reported — **never for what changed**:
//! the delta is the one path by which change is applied, and the stream is its doorbell.

/// The data types whose changes ring. Mail is the only one the delta reads.
pub const EVENT_TYPES: &str = "Email";

/// The event-source address, with the session's template filled in as this adapter asks for
/// it: mail changes only, closed after the first, with no keep-alive.
///
/// The template's three variables are the protocol's; any other text in it is kept as the
/// server wrote it. Every value filled in is plain ASCII that needs no escaping.
#[must_use]
pub fn event_target(template: &str) -> String {
    template
        .replace("{types}", EVENT_TYPES)
        .replace("{closeafter}", "state")
        .replace("{ping}", "0")
}

/// Whether a stream's answer reported a change: an event of the `state` type, carrying data.
///
/// Read as server-sent events — fields by line, events by blank line, lines ending in any of
/// the three line endings the format allows — and **nothing in the data is read**: what
/// changed is the delta's to find. A `ping` event or an event of any other type is not a
/// change.
///
/// An event the stream closed on before its blank line counts, where the format would discard
/// it: a server closing straight after the change it was asked to close after is saying that
/// something changed, and reading it so costs one delta, where not reading it so costs the
/// change until the next poll.
#[must_use]
pub fn rang(body: &[u8]) -> bool {
    let text = String::from_utf8_lossy(body).replace("\r\n", "\n");
    let mut kind = String::new();
    let mut data = false;
    for line in text.split(['\n', '\r']) {
        if line.is_empty() {
            // The end of an event; the next begins with no type and no data.
            if data && kind == "state" {
                return true;
            }
            kind.clear();
            data = false;
            continue;
        }
        let (field, value) = line.split_once(':').unwrap_or((line, ""));
        let value = value.strip_prefix(' ').unwrap_or(value);
        match field {
            "event" => value.clone_into(&mut kind),
            "data" => data = true,
            _ => {}
        }
    }
    data && kind == "state"
}
