//! Method calls batched into one request, and the answers they come back as.

use super::*;

/// One method call: its name, its arguments, and the tag its answer comes back under.
#[must_use]
pub fn call(method: &str, arguments: Value, tag: &str) -> Value {
    json!([method, arguments, tag])
}

/// A request body carrying `calls`, declaring [`USING`] and nothing else.
#[must_use]
pub fn request_body(calls: &[Value]) -> Vec<u8> {
    serde_json::to_vec(&json!({ "using": USING, "methodCalls": calls })).unwrap_or_default()
}

/// Whether every call in `calls` is one of the protocol's standard reads — `/get`,
/// `/changes`, `/query`, `/queryChanges` — so that the request carrying them changes nothing
/// on the server and may be sent again after an attempt whose outcome is unknown (#284).
///
/// A list of what reads, rather than of what writes: a method this does not know is treated
/// as a write, which is the side NFR-17 needs a mistake to fall on.
#[must_use]
pub fn reads_only(calls: &[Value]) -> bool {
    calls.iter().all(|c| {
        c.get(0).and_then(Value::as_str).is_some_and(|method| {
            method.rsplit_once('/').is_some_and(|(_, verb)| {
                matches!(verb, "get" | "changes" | "query" | "queryChanges")
            })
        })
    })
}

/// A back-reference to a path in an earlier call's answer — the property that lets several
/// dependent calls share one round trip.
#[must_use]
pub fn back_reference(tag: &str, method: &str, path: &str) -> Value {
    json!({ "resultOf": tag, "name": method, "path": path })
}

/// The answers to one request.
#[derive(Debug, Clone, PartialEq)]
pub struct Answers {
    calls: Vec<(String, Value, String)>,
    /// The session state the server answered under.
    pub session_state: Option<String>,
}

impl Answers {
    /// The arguments of the answer tagged `tag`, which must be `method`'s.
    ///
    /// # Errors
    /// [`Refusal::CursorInvalidated`] where the answer is the error a stale state produces;
    /// [`Refusal::Method`] for any other method error; and [`Refusal::Malformed`] where no
    /// answer carries the tag or the one that does is for another method.
    pub fn of(&self, tag: &str, method: &str) -> Result<&Value, Refusal> {
        let (name, arguments, _) = self
            .calls
            .iter()
            .find(|(_, _, t)| t == tag)
            .ok_or(Refusal::Malformed("a method call went unanswered"))?;
        if name == "error" {
            let kind = arguments
                .get("type")
                .and_then(Value::as_str)
                .unwrap_or("unknown");
            return Err(if kind == "cannotCalculateChanges" {
                Refusal::CursorInvalidated
            } else {
                Refusal::Method {
                    kind: kind.to_owned(),
                }
            });
        }
        if name != method {
            return Err(Refusal::Malformed("a method call was answered by another"));
        }
        Ok(arguments)
    }

    /// Append the answers to a later request, for calls the server's `maxCallsInRequest`
    /// split across more than one. The session state is the later one's.
    pub fn extend(&mut self, later: Self) {
        self.calls.extend(later.calls);
        if later.session_state.is_some() {
            self.session_state = later.session_state;
        }
    }
}

/// Read a request's answers.
///
/// # Errors
/// [`Refusal::Malformed`] where the body is not a JMAP response.
pub fn parse_answers(body: &[u8]) -> Result<Answers, Refusal> {
    let value: Value =
        serde_json::from_slice(body).map_err(|_| Refusal::Malformed("the answer is not JSON"))?;
    let responses = value
        .get("methodResponses")
        .and_then(Value::as_array)
        .ok_or(Refusal::Malformed("the answer carries no method responses"))?;
    let calls = responses
        .iter()
        .filter_map(|r| {
            let r = r.as_array()?;
            Some((
                r.first()?.as_str()?.to_owned(),
                r.get(1)?.clone(),
                r.get(2)?.as_str()?.to_owned(),
            ))
        })
        .collect();
    Ok(Answers {
        calls,
        session_state: value
            .get("sessionState")
            .and_then(Value::as_str)
            .map(str::to_owned),
    })
}

/// A string-valued field of an object.
pub(super) fn text(value: &Value, key: &str) -> Option<String> {
    value.get(key).and_then(Value::as_str).map(str::to_owned)
}

/// A list of identifiers.
#[must_use]
pub fn ids(value: &Value, key: &str) -> Vec<String> {
    value
        .get(key)
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

/// The state string an answer carries.
///
/// # Errors
/// [`Refusal::Malformed`] where there is none.
pub fn state_of(arguments: &Value) -> Result<String, Refusal> {
    text(arguments, "state").ok_or(Refusal::Malformed("the answer carried no state"))
}
