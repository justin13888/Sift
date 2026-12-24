//! D-65's replay, keyed on what was asked.

use super::*;

/// The fixture key for one exchange: the path, and for a request with a JSON body, a digest of
/// that body in canonical form.
///
/// **Why the body is in the key here and nowhere else.** Every API call this protocol makes is
/// a `POST` to one address, so a key of verb and path would identify nothing: the replay would
/// answer in whatever order the fixtures were queued, and an adapter that changed what it asked
/// for would still be answered. Keyed on the body, a recorded answer is returned only to the
/// request it was recorded for — which is how the corpus asserts on *requests* rather than on
/// responses.
///
/// Canonical means parsed and re-serialized, with object keys sorted: two bodies that differ
/// only in key order or whitespace are the same request.
#[must_use]
pub fn fixture_target(path: &str, body: &[u8]) -> String {
    match serde_json::from_slice::<Value>(body) {
        Ok(value) => format!("{path}#{:016x}", fnv1a(value.to_string().as_bytes())),
        Err(_) => path.to_owned(),
    }
}

/// FNV-1a, 64-bit: a fixture key, not a security property.
fn fnv1a(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    hash
}

/// A transport that keys each `POST` on its body before handing it to the one underneath.
///
/// Wraps a [`Replay`] so that recorded exchanges answer only the request they were recorded
/// for. It changes nothing about what is sent; the key is a fixture's, and a real transport is
/// never wrapped in one.
#[derive(Debug, Default)]
pub struct Keyed<T>(pub T);

impl<T: Transport> Transport for Keyed<T> {
    fn exchange(&mut self, request: &Request<'_>) -> Result<Response, TransportError> {
        if request.exchange.verb != "POST" {
            return self.0.exchange(request);
        }
        let mut keyed = request.clone();
        keyed.exchange.target = fixture_target(&request.exchange.target, request.body);
        self.0.exchange(&keyed)
    }

    fn wire_bytes(&self) -> (u64, u64) {
        self.0.wire_bytes()
    }
}

/// Queue one recorded API exchange: a fixture holding the `request` that was sent and the
/// `response` that came back, answered only to that request.
///
/// # Errors
/// Where the fixture is not an object carrying both.
pub fn record(replay: &mut Replay, api: &str, fixture: &[u8]) -> Result<(), &'static str> {
    let value: Value = serde_json::from_slice(fixture).map_err(|_| "the fixture is not JSON")?;
    let request = value.get("request").ok_or("the fixture has no request")?;
    let response = value.get("response").ok_or("the fixture has no response")?;
    let body = serde_json::to_vec(request).map_err(|_| "the request did not serialize")?;
    let answer = serde_json::to_vec(response).map_err(|_| "the response did not serialize")?;
    replay.on("POST", &fixture_target(api, &body), &answer);
    Ok(())
}
