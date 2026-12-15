//! Answers: how a refusal is read, and the JSON every answer is parsed from.

use super::*;

pub(super) fn json(bytes: &[u8]) -> Result<serde_json::Value, Refusal> {
    serde_json::from_slice(bytes).map_err(|_| Refusal::Malformed("the answer was not JSON"))
}

/// Read the provider's own error document.
///
/// D-88's classifier turns on this distinction: a **well-formed** provider error is
/// authoritative, and anything that does not parse as one is evidence about the network
/// rather than about the account. A captive portal's sign-in page arrives here.
#[must_use]
pub fn refusal(status: u16, body: &[u8]) -> Refusal {
    let document = serde_json::from_slice::<serde_json::Value>(body).ok();
    let error = document.as_ref().and_then(|v| v.get("error"));
    let message = error
        .and_then(|e| e.get("message"))
        .and_then(|m| m.as_str().map(str::to_owned))
        .unwrap_or_else(|| "the provider refused and did not say why".to_owned());
    let denial = error.and_then(machine_reason).map(denial_of);
    Refusal::Denied {
        status,
        message,
        denial,
    }
}

/// The provider's machine-readable reason for a refusal, where its error document has one.
///
/// Two places carry it. The structured error detail — the entry in `details` whose type is
/// the RPC error-info record — is the current form and the more specific, so it is read
/// first; the older `errors` list's first `reason` is the fallback. The free-text `message`
/// beside them is never read for this: it is prose, and it names the project.
fn machine_reason(error: &serde_json::Value) -> Option<&str> {
    let info = array(error, "details")
        .iter()
        .filter(|d| {
            d.get("@type")
                .and_then(serde_json::Value::as_str)
                .is_some_and(|t| t.ends_with("google.rpc.ErrorInfo"))
        })
        .find_map(|d| d.get("reason").and_then(serde_json::Value::as_str));
    info.or_else(|| {
        array(error, "errors")
            .first()
            .and_then(|e| e.get("reason"))
            .and_then(serde_json::Value::as_str)
    })
    .filter(|r| !r.is_empty())
}

/// A machine reason, matched against [`Denial`]'s closed table. Anything the table does not
/// hold is [`Denial::Other`]: the string itself goes no further than this function.
fn denial_of(reason: &str) -> Denial {
    match reason {
        // The API is not enabled in the project the OAuth client belongs to.
        "SERVICE_DISABLED" | "API_DISABLED" | "accessNotConfigured" => Denial::ServiceDisabled,
        // A permission was left unticked on the granular consent screen.
        "ACCESS_TOKEN_SCOPE_INSUFFICIENT" | "insufficientPermissions" => Denial::ScopeInsufficient,
        "RATE_LIMIT_EXCEEDED" | "rateLimitExceeded" | "userRateLimitExceeded" => {
            Denial::RateLimited
        }
        _ => Denial::Other,
    }
}
