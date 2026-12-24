//! The batch envelope.

use super::*;

/// One request inside a batch.
#[derive(Debug, Clone, PartialEq)]
pub struct BatchRequest {
    pub method: &'static str,
    /// Relative to the version root.
    pub url: String,
    pub body: Option<serde_json::Value>,
    pub prefer: Option<String>,
}

impl BatchRequest {
    #[must_use]
    pub fn get(url: String) -> Self {
        Self {
            method: "GET",
            url,
            body: None,
            prefer: None,
        }
    }

    #[must_use]
    pub fn with_body(method: &'static str, url: String, body: serde_json::Value) -> Self {
        Self {
            method,
            url,
            body: Some(body),
            prefer: None,
        }
    }
}

/// The body of a batch: one request per element, **identified by its index**.
///
/// The provider answers a batch in whatever order it finished the work, so the index is the
/// only thing that ties an answer back to what asked for it.
#[must_use]
pub fn batch_body(requests: &[BatchRequest]) -> Vec<u8> {
    let items: Vec<serde_json::Value> = requests
        .iter()
        .enumerate()
        .map(|(index, request)| {
            let mut item = serde_json::Map::new();
            item.insert("id".into(), serde_json::Value::from(index.to_string()));
            item.insert("method".into(), serde_json::Value::from(request.method));
            item.insert("url".into(), serde_json::Value::from(request.url.clone()));
            let mut headers = serde_json::Map::new();
            if let Some(body) = &request.body {
                item.insert("body".into(), body.clone());
                headers.insert(
                    "Content-Type".into(),
                    serde_json::Value::from("application/json"),
                );
            }
            if let Some(prefer) = &request.prefer {
                headers.insert("Prefer".into(), serde_json::Value::from(prefer.clone()));
            }
            if !headers.is_empty() {
                item.insert("headers".into(), serde_json::Value::Object(headers));
            }
            serde_json::Value::Object(item)
        })
        .collect();
    serde_json::to_vec(&serde_json::json!({ "requests": items })).unwrap_or_default()
}

/// One answer inside a batch.
#[derive(Debug, Clone, PartialEq)]
pub struct BatchItem {
    /// The index of the request this answers.
    pub index: usize,
    pub status: u16,
    /// The element's own `Retry-After`, in milliseconds. A batch is throttled per element.
    pub retry_after_millis: Option<u64>,
    pub body: serde_json::Value,
}

/// Read a batch answer. **Per element, never for the batch**: a batch that half-succeeds is
/// normal, and the envelope's own status says only that the envelope was read.
///
/// An element whose identifier is not an index this adapter issued is dropped: an answer to a
/// question nobody asked is not something to believe.
///
/// # Errors
/// [`Refusal::Malformed`] where the answer is not a batch answer.
pub fn parse_batch(body: &[u8], asked: usize) -> Result<Vec<BatchItem>, Refusal> {
    let value = json(body)?;
    let items = value
        .get("responses")
        .and_then(|r| r.as_array())
        .ok_or(Refusal::Malformed("the batch answer carried no responses"))?;
    Ok(items
        .iter()
        .filter_map(|item| {
            let index = item.get("id")?.as_str()?.parse::<usize>().ok()?;
            if index >= asked {
                return None;
            }
            let status = u16::try_from(item.get("status")?.as_u64()?).ok()?;
            let retry_after_millis = item
                .get("headers")
                .and_then(|h| h.as_object())
                .and_then(|h| {
                    h.iter()
                        .find(|(k, _)| k.eq_ignore_ascii_case("retry-after"))
                        .map(|(_, v)| v)
                })
                .and_then(|v| {
                    v.as_u64()
                        .or_else(|| v.as_str().and_then(|s| s.trim().parse().ok()))
                })
                .and_then(|seconds: u64| seconds.checked_mul(1000));
            Some(BatchItem {
                index,
                status,
                retry_after_millis,
                body: item.get("body").cloned().unwrap_or_default(),
            })
        })
        .collect())
}
