//! FR-28 — the account server's authentication verdict, read out of `Authentication-Results`.
//!
//! Sift does not verify a signature itself: the server that accepted the message already did,
//! at the moment it was delivered, against DNS as it stood then. What it concluded travels in
//! the `Authentication-Results` header it wrote (RFC 8601), and this reads that conclusion.
//!
//! # Whose header is believed
//!
//! **Anybody can write the header.** A sender who writes `dkim=pass header.d=bank.example`
//! into their own message has attested nothing, so a header is believed only where both hold:
//!
//! - its authserv-id is one the adapter names as the account's own server — RFC 8601 §5's
//!   rule, under which a receiving server removes any header claiming its own identifier; and
//! - it is the **topmost** `Authentication-Results` in the message. A receiving server adds its
//!   header above everything the message arrived with, so a sender's copy always sits below
//!   it, and a forged one bearing the right identifier is never the one read even where a
//!   server did not strip it.
//!
//! Anything else is no verdict at all, which D-11 reads as the strictest origin.
//!
//! **A server that names nobody** is read by its own, stronger rule: Exchange Online writes its
//! header with no authserv-id, and renames every header the message arrived with to
//! `Authentication-Results-Original`, so the only one left bearing the name is its own
//! ([`verdict_of_renaming_server`]).
//!
//! **Everything here is attacker-influenced** — the header's text below the server's own
//! identifier is assembled from what the sender's DNS and message said. Nothing fails: text
//! that does not parse is a method that did not pass. The parse is one linear pass per header.

/// What the account's server established about one message, in FR-28's three outcomes.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Verdict {
    /// The domain of a **passing** signature, lowercased. A failing signature is recorded as
    /// no signature, because it is the same signal.
    pub signing_domain: Option<String>,
    /// Whether the sender-policy check passed. `None` where the server reported none.
    pub sender_policy_pass: Option<bool>,
    /// Whether the policy-checked envelope sender aligned with the `From` domain. `None`
    /// where no sender-policy check was reported.
    pub alignment_pass: Option<bool>,
}

/// The verdict the account's own server wrote, out of a message's `Authentication-Results`
/// headers **in the order they appear in the message**.
///
/// `trusted` is every authserv-id the adapter knows as the account's server, compared without
/// regard to case. `from` is the `From` address, which alignment is measured against.
///
/// `None` where the topmost header is not the server's, or reports nothing it checked.
#[must_use]
pub fn verdict(headers: &[&str], trusted: &[&str], from: Option<&str>) -> Option<Verdict> {
    let topmost = Header::parse(headers.first()?)?;
    let id = topmost.authserv_id.as_deref()?;
    if !trusted.iter().any(|t| domain(t).is_some_and(|t| t == id)) {
        return None;
    }
    judge(&topmost, from)
}

/// The verdict of a server that **renames** every `Authentication-Results` a message arrives
/// with rather than naming itself in its own — Exchange Online, which writes its header with
/// no authserv-id and turns each earlier one into `Authentication-Results-Original`.
///
/// Under that rule the one header left with the name is the server's, so it is believed only
/// where it is the **only** one and carries **no** authserv-id: a second header means the
/// rename did not happen, and an identifier means the header is not in the server's shape.
/// Either is no verdict, which D-11 reads as the strictest origin.
#[must_use]
pub fn verdict_of_renaming_server(headers: &[&str], from: Option<&str>) -> Option<Verdict> {
    let [only] = headers else {
        return None;
    };
    let header = Header::parse(only)?;
    if header.authserv_id.is_some() {
        return None;
    }
    judge(&header, from)
}

/// What one believed header reports about a message from `from`.
fn judge(topmost: &Header, from: Option<&str>) -> Option<Verdict> {
    let from_domain = from
        .and_then(|f| f.rsplit_once('@'))
        .and_then(|(_, d)| domain(d));

    let passing: Vec<String> = topmost
        .results
        .iter()
        .filter(|r| r.method == "dkim" && r.result == "pass")
        .filter_map(|r| {
            r.property("header.d")
                .and_then(domain)
                .or_else(|| r.property("header.i").and_then(domain_of_identity))
        })
        .collect();
    // Any passing signature attests its own domain. Where several pass, the one that speaks
    // for the `From` domain is the one the message is about.
    let signing_domain = passing
        .iter()
        .find(|d| Some(*d) == from_domain.as_ref())
        .or_else(|| passing.first())
        .cloned();

    let spf = topmost.results.iter().find(|r| r.method == "spf");
    let sender_policy_pass = spf.map(|r| r.result == "pass");
    let alignment_pass = spf.map(|spf| {
        if spf.result != "pass" {
            return false;
        }
        let Some(from_domain) = from_domain.as_deref() else {
            return false;
        };
        let mail_from = spf.property("smtp.mailfrom").and_then(domain_of_identity);
        // Strict alignment: the checked envelope domain is the `From` domain itself.
        if mail_from.as_deref() == Some(from_domain) {
            return true;
        }
        // Relaxed alignment needs the public-suffix list, which the server has and Sift does
        // not carry. Where no signature passed, the server's own DMARC pass for this `From`
        // domain can only have come from an aligned sender-policy pass, so it says so.
        passing.is_empty()
            && topmost.results.iter().any(|r| {
                r.method == "dmarc"
                    && r.result == "pass"
                    && r.property("header.from").and_then(domain).as_deref() == Some(from_domain)
            })
    });

    if signing_domain.is_none() && sender_policy_pass.is_none() {
        return None;
    }
    Some(Verdict {
        signing_domain,
        sender_policy_pass,
        alignment_pass,
    })
}

/// One parsed header: whose it is, and what it reports.
struct Header {
    /// `None` where the header opens with a result rather than an identifier — the shape a
    /// renaming server writes.
    authserv_id: Option<String>,
    results: Vec<Outcome>,
}

/// One `method=result` with its properties.
struct Outcome {
    method: String,
    result: String,
    properties: Vec<(String, String)>,
}

impl Outcome {
    fn property(&self, name: &str) -> Option<&str> {
        self.properties
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.as_str())
    }
}

impl Header {
    fn parse(value: &str) -> Option<Self> {
        let text = without_comments(value);
        let mut segments = split_unquoted(&text, ';').into_iter();
        let first = segments.next()?;
        // `authserv-id [version]`: the identifier is the first word. An identifier is a token
        // or a quoted string, and a token cannot hold `=`, so a first segment that is a
        // `method=result` is a header written with no identifier at all — and is itself the
        // first result.
        let opens_with_result = split_unquoted(&tight_equals(&first), ' ')
            .iter()
            .find(|w| !w.is_empty())
            .is_some_and(|w| !w.starts_with('"') && w.contains('='));
        let (authserv_id, first_result) = if opens_with_result {
            (None, parse_result(&first))
        } else {
            let id = first
                .split_whitespace()
                .next()
                .map(unquote)
                .and_then(|id| domain(&id))?;
            (Some(id), None)
        };
        let results = first_result
            .into_iter()
            .chain(segments.filter_map(|s| parse_result(&s)))
            .collect();
        Some(Self {
            authserv_id,
            results,
        })
    }
}

/// `method[/version]=result [reason=…] ptype.property=value …`
fn parse_result(segment: &str) -> Option<Outcome> {
    let compact = tight_equals(segment);
    let mut words = split_unquoted(&compact, ' ')
        .into_iter()
        .filter(|w| !w.is_empty());
    let (method, result) = words.next()?.split_once('=').map(|(m, r)| {
        let method = m.split('/').next().unwrap_or(m).to_ascii_lowercase();
        (method, unquote(r).to_ascii_lowercase())
    })?;
    if method.is_empty() || result.is_empty() {
        return None;
    }
    let properties = words
        .filter_map(|w| {
            let (name, value) = w.split_once('=')?;
            Some((name.to_ascii_lowercase(), unquote(value)))
        })
        .collect();
    Some(Outcome {
        method,
        result,
        properties,
    })
}

/// The header with its comments removed, quoted strings kept intact and folding unfolded.
fn without_comments(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut depth = 0usize;
    let mut quoted = false;
    let mut escaped = false;
    for c in value.chars() {
        if escaped {
            if depth == 0 {
                out.push(c);
            }
            escaped = false;
            continue;
        }
        match c {
            '\\' if quoted || depth > 0 => {
                escaped = true;
                if depth == 0 {
                    out.push(c);
                }
            }
            '"' if depth == 0 => {
                quoted = !quoted;
                out.push(c);
            }
            '(' if !quoted => depth += 1,
            ')' if !quoted && depth > 0 => depth -= 1,
            _ if depth > 0 => {}
            '\r' | '\n' | '\t' => out.push(' '),
            _ => out.push(c),
        }
    }
    out
}

/// Whitespace around `=` removed, which RFC 8601 permits and some servers write.
fn tight_equals(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut pending_space = false;
    for c in value.chars() {
        if c == ' ' {
            pending_space = true;
            continue;
        }
        if pending_space && c != '=' && !out.ends_with('=') && !out.is_empty() {
            out.push(' ');
        }
        pending_space = false;
        out.push(c);
    }
    out
}

/// Split on `separator` wherever it is not inside a quoted string.
fn split_unquoted(value: &str, separator: char) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    let mut quoted = false;
    let mut escaped = false;
    for c in value.chars() {
        if escaped {
            current.push(c);
            escaped = false;
            continue;
        }
        match c {
            '\\' if quoted => {
                escaped = true;
                current.push(c);
            }
            '"' => {
                quoted = !quoted;
                current.push(c);
            }
            c if c == separator && !quoted => out.push(core::mem::take(&mut current)),
            _ => current.push(c),
        }
    }
    out.push(current);
    out
}

fn unquote(value: &str) -> String {
    let value = value.trim();
    let inner = value
        .strip_prefix('"')
        .and_then(|v| v.strip_suffix('"'))
        .unwrap_or(value);
    let mut out = String::with_capacity(inner.len());
    let mut escaped = false;
    for c in inner.chars() {
        if escaped || c != '\\' {
            out.push(c);
            escaped = false;
        } else {
            escaped = true;
        }
    }
    out
}

/// A domain as compared here: trimmed, without a trailing dot, lowercased, and plausibly a
/// domain at all.
fn domain(value: &str) -> Option<String> {
    let d = value.trim().trim_end_matches('.').to_ascii_lowercase();
    let well_formed = !d.is_empty()
        && d.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-' || b == b'_');
    well_formed.then_some(d)
}

/// The domain of an identity written as `local@domain`, `@domain`, or a bare domain.
fn domain_of_identity(value: &str) -> Option<String> {
    domain(value.rsplit_once('@').map_or(value, |(_, d)| d))
}

#[cfg(test)]
mod tests {
    use super::*;

    const GOOGLE: &[&str] = &["mx.google.com"];

    /// The shape Gmail writes: a signature reported by `header.i`, comments everywhere, folded.
    const GMAIL: &str = "mx.google.com;\r\n       dkim=pass header.i=@news.example header.s=s1 \
        header.b=AbC;\r\n       spf=pass (google.com: domain of bounce@news.example designates \
        192.0.2.1 as permitted sender) smtp.mailfrom=bounce@news.example;\r\n       \
        dmarc=pass (p=NONE sp=NONE dis=NONE) header.from=news.example";

    #[test]
    fn the_servers_own_header_yields_its_three_outcomes() {
        let v = verdict(&[GMAIL], GOOGLE, Some("letters@news.example")).expect("believed");
        assert_eq!(v.signing_domain.as_deref(), Some("news.example"));
        assert_eq!(v.sender_policy_pass, Some(true));
        assert_eq!(v.alignment_pass, Some(true));
    }

    #[test]
    fn a_header_bearing_another_identifier_attests_nothing() {
        let forged = "attacker.example; dkim=pass header.d=bank.example";
        assert_eq!(verdict(&[forged], GOOGLE, Some("a@bank.example")), None);
    }

    #[test]
    fn only_the_topmost_header_is_read() {
        // The sender wrote a header with the right identifier; the server's own sits above it
        // and reports a failure. The failure is what counts.
        let server = "mx.google.com; dkim=fail header.d=bank.example; spf=softfail \
                      smtp.mailfrom=x@attacker.example";
        let sender = "mx.google.com; dkim=pass header.d=bank.example; spf=pass \
                      smtp.mailfrom=a@bank.example";
        let v = verdict(&[server, sender], GOOGLE, Some("a@bank.example")).expect("believed");
        assert_eq!(v.signing_domain, None);
        assert_eq!(v.sender_policy_pass, Some(false));
        assert_eq!(v.alignment_pass, Some(false));
        // And where the server's sits below a sender's, nothing is believed at all.
        let above = "attacker.example; dkim=pass header.d=bank.example";
        assert_eq!(verdict(&[above, server], GOOGLE, None), None);
    }

    #[test]
    fn a_failing_signature_is_no_signature_and_the_aligned_one_is_preferred() {
        let h = "mx.google.com; dkim=fail header.d=bank.example; dkim=pass header.d=esp.example; \
                 dkim=pass header.d=shop.example";
        let v = verdict(&[h], GOOGLE, Some("x@shop.example")).expect("believed");
        assert_eq!(v.signing_domain.as_deref(), Some("shop.example"));
        let v = verdict(&[h], GOOGLE, Some("x@other.example")).expect("believed");
        assert_eq!(v.signing_domain.as_deref(), Some("esp.example"));
        assert_eq!(v.sender_policy_pass, None);
        assert_eq!(v.alignment_pass, None);
    }

    #[test]
    fn a_policy_pass_for_another_domain_does_not_align() {
        let h = "mx.google.com; spf=pass smtp.mailfrom=bounce@esp.example; dmarc=fail \
                 header.from=shop.example";
        let v = verdict(&[h], GOOGLE, Some("x@shop.example")).expect("believed");
        assert_eq!(v.sender_policy_pass, Some(true));
        assert_eq!(v.alignment_pass, Some(false));
    }

    #[test]
    fn the_servers_dmarc_pass_stands_for_relaxed_alignment_only_without_a_signature() {
        let h = "mx.google.com; spf=pass smtp.mailfrom=b@bounce.shop.example; dmarc=pass \
                 header.from=shop.example";
        let v = verdict(&[h], GOOGLE, Some("x@shop.example")).expect("believed");
        assert_eq!(v.alignment_pass, Some(true));
        // With a passing signature the DMARC pass may be the signature's, so it says nothing
        // about the policy check — and priority 1 resolves the origin either way.
        let signed = format!("{h}; dkim=pass header.d=esp.example");
        let v = verdict(&[&signed], GOOGLE, Some("x@shop.example")).expect("believed");
        assert_eq!(v.alignment_pass, Some(false));
    }

    #[test]
    fn quoting_spacing_case_and_versions_are_read_as_written() {
        let h = "\"MX.Google.com\" 1; DKIM/1 = pass header.d = \"Shop.Example.\" ; \
                 SPF=Pass smtp.mailfrom=\"x@shop.example\"";
        let v = verdict(&[h], GOOGLE, Some("x@shop.example")).expect("believed");
        assert_eq!(v.signing_domain.as_deref(), Some("shop.example"));
        assert_eq!(v.alignment_pass, Some(true));
    }

    #[test]
    fn a_server_that_checked_nothing_reports_nothing() {
        assert_eq!(verdict(&["mx.google.com; none"], GOOGLE, None), None);
        assert_eq!(verdict(&[], GOOGLE, None), None);
        assert_eq!(verdict(&[";;;==("], GOOGLE, None), None);
        assert_eq!(verdict(&[GMAIL], &[], None), None);
    }

    /// The shape Exchange Online writes: no authserv-id, comments after each result, and no
    /// space after some of the separators.
    const EXCHANGE: &str = "spf=pass (sender IP is 192.0.2.1)\r\n smtp.mailfrom=news.example; \
        dkim=pass (signature was verified)\r\n header.d=news.example;dmarc=pass action=none\r\n \
        header.from=news.example;compauth=pass reason=100";

    #[test]
    fn a_renaming_servers_only_header_yields_its_three_outcomes() {
        let v = verdict_of_renaming_server(&[EXCHANGE], Some("letters@news.example"))
            .expect("believed");
        assert_eq!(v.signing_domain.as_deref(), Some("news.example"));
        assert_eq!(v.sender_policy_pass, Some(true));
        assert_eq!(v.alignment_pass, Some(true));
    }

    #[test]
    fn a_renaming_server_is_believed_only_for_a_sole_header_with_no_identifier() {
        // Two headers bearing the name: the rename did not happen, so neither is the server's.
        let sender = "spf=pass smtp.mailfrom=bank.example; dkim=pass header.d=bank.example";
        assert_eq!(
            verdict_of_renaming_server(&[EXCHANGE, sender], Some("a@bank.example")),
            None
        );
        assert_eq!(
            verdict_of_renaming_server(&[sender, EXCHANGE], Some("a@bank.example")),
            None
        );
        // A header naming a server is not in the renaming server's shape, whoever it names.
        let named = "mx.example; dkim=pass header.d=bank.example";
        assert_eq!(verdict_of_renaming_server(&[named], None), None);
        assert_eq!(verdict_of_renaming_server(&[], None), None);
        // And the identifying rule never believes a header that names nobody.
        assert_eq!(verdict(&[EXCHANGE], GOOGLE, Some("x@news.example")), None);
    }

    #[test]
    fn a_renaming_servers_failures_are_read_as_failures() {
        let h = "spf=fail (sender IP is 192.0.2.1) smtp.mailfrom=attacker.example; dkim=none \
                 (message not signed) header.d=none;dmarc=fail action=quarantine \
                 header.from=bank.example;compauth=fail reason=000";
        let v = verdict_of_renaming_server(&[h], Some("a@bank.example")).expect("believed");
        assert_eq!(v.signing_domain, None);
        assert_eq!(v.sender_policy_pass, Some(false));
        assert_eq!(v.alignment_pass, Some(false));
    }

    #[test]
    fn a_comment_cannot_smuggle_a_result_and_a_quoted_semicolon_cannot_split_one() {
        let h = "mx.google.com; spf=fail (dkim=pass header.d=bank.example) \
                 smtp.mailfrom=\"a;dkim=pass header.d=bank.example\"";
        let v = verdict(&[h], GOOGLE, Some("a@bank.example")).expect("believed");
        assert_eq!(v.signing_domain, None);
        assert_eq!(v.sender_policy_pass, Some(false));
    }
}
