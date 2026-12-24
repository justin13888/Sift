//! Search: FR-21's terms as one server-side filter.

use super::*;

/// Translate FR-20's terms into a filter. Text is carried as a string value, never spliced
/// into a query language, so nothing typed can become an operator.
///
/// `mailboxes` resolves a location: a term matches a mailbox by its role or its name, case
/// insensitively. A location that names no mailbox resolves to `None`, which the caller reads
/// as a search that can match nothing.
#[must_use]
pub fn search_filter(terms: &[SearchTerm], mailboxes: &[Mailbox]) -> Option<Value> {
    let mut conditions = Vec::with_capacity(terms.len());
    for term in terms {
        conditions.push(match term {
            SearchTerm::Word(w) => json!({ "text": w }),
            SearchTerm::Phrase(p) => json!({ "text": format!("\"{}\"", p.replace('"', "")) }),
            SearchTerm::Sender(s) => json!({ "from": s }),
            SearchTerm::Recipient(r) => json!({
                "operator": "OR",
                "conditions": [{ "to": r }, { "cc": r }, { "bcc": r }],
            }),
            SearchTerm::Subject(s) => json!({ "subject": s }),
            SearchTerm::HasAttachment(b) => json!({ "hasAttachment": b }),
            SearchTerm::Unread(true) => json!({ "notKeyword": SEEN }),
            SearchTerm::Unread(false) => json!({ "hasKeyword": SEEN }),
            SearchTerm::Before(ms) => json!({ "before": utc_date(*ms) }),
            // The protocol's `after` is inclusive; the term is strict.
            SearchTerm::After(ms) => json!({ "after": utc_date(ms.saturating_add(1)) }),
            SearchTerm::Location(name) => {
                let matched: Vec<Value> = mailboxes
                    .iter()
                    .filter(|m| {
                        m.name.eq_ignore_ascii_case(name)
                            || m.role.as_deref().is_some_and(|r| {
                                r.eq_ignore_ascii_case(name)
                                    || (r.eq_ignore_ascii_case("junk")
                                        && name.eq_ignore_ascii_case("spam"))
                            })
                    })
                    .map(|m| json!({ "inMailbox": m.id }))
                    .collect();
                match matched.len() {
                    0 => return None,
                    1 => matched.into_iter().next().unwrap_or(Value::Null),
                    _ => json!({ "operator": "OR", "conditions": matched }),
                }
            }
        });
    }
    Some(json!({ "operator": "AND", "conditions": conditions }))
}

/// A server-side search for at most `limit` identifiers.
#[must_use]
pub fn search_call(account: &str, filter: Value, limit: u64) -> Value {
    call(
        "Email/query",
        json!({
            "accountId": account,
            "filter": filter,
            "sort": newest_first(),
            "limit": limit,
            "calculateTotal": false,
        }),
        "q",
    )
}
