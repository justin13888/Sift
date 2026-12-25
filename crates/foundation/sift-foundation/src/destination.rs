//! FR-42, D-138 — where an address offered for unsubscribing really goes.
//!
//! One rule, asked twice: of the address a message's header declares, before it is stored, and
//! of whatever address is about to be offered, which may be the body's link or what a click
//! wrapper held. It sits below both because neither layer that asks it may reach the other.
//!
//! **An address with two readings is refused, not repaired.** The person is told one host and
//! the browser parses the address itself, so the only safe address is one no parser could read
//! as naming a different host.

/// Where an address goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reach {
    /// The host, without its port, as the address writes it. Not a display form: a punycode
    /// label is still in its wire form.
    pub host: String,
    pub scheme: Scheme,
}

/// The three schemes an unsubscribe destination may have.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scheme {
    Https,
    /// Not encrypted, which a confirmation has to say.
    Http,
    Mailto,
}

/// Where `address` goes, or `None` where Sift will not offer it: another scheme, no host, or a
/// host two parsers could disagree about.
#[must_use]
pub fn reach(address: &str) -> Option<Reach> {
    // A browser reads a backslash as a slash and drops a control character, and either moves
    // where the host ends.
    if address.chars().any(|c| c == '\\' || c.is_control()) {
        return None;
    }
    let (scheme, rest) = address.split_once(':')?;
    let scheme = match scheme.to_ascii_lowercase().as_str() {
        "https" => Scheme::Https,
        "http" => Scheme::Http,
        "mailto" => Scheme::Mailto,
        _ => return None,
    };
    let host = if scheme == Scheme::Mailto {
        only_recipient(rest)?
    } else {
        // A user name before the host is part of the authority, and is refused below by its `@`.
        without_port(rest.strip_prefix("//")?.split(['/', '?', '#']).next()?)?
    };
    let plain = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_');
    let named = match host.strip_prefix('[').and_then(|h| h.strip_suffix(']')) {
        Some(v6) => v6.contains(':') && v6.bytes().all(|b| plain(b) || b == b':'),
        None => host.bytes().any(|b| b.is_ascii_alphanumeric()) && host.bytes().all(plain),
    };
    named.then(|| Reach {
        host: host.to_owned(),
        scheme,
    })
}

/// An authority's host, where what follows it is a port or nothing.
fn without_port(authority: &str) -> Option<&str> {
    let after_v6 = authority.rfind(']').map_or(0, |at| at + 1);
    let Some(colon) = authority[after_v6..].find(':') else {
        return Some(authority);
    };
    let (host, port) = authority.split_at(after_v6 + colon);
    port[1..]
        .bytes()
        .all(|b| b.is_ascii_digit())
        .then_some(host)
}

/// How many times a `mailto:`'s fields are decoded to see what they could be read as. Escaping
/// something once is ordinary and twice is a mistake; past this it is hiding something.
const DECODES: usize = 3;

/// The domain of a `mailto:`'s one recipient. More than one, in the address or in a field that
/// adds them, is a message to somebody the host shown does not name.
///
/// **The mailbox is held to the characters a mailbox needs**, not checked for the ones that
/// split it: a separator, an angle bracket, a second `@` and an escape that could decode to any
/// of them all fall outside the set, whatever the digits' case and however often it is escaped.
/// So does a fragment, which a mail application may read as part of the address.
fn only_recipient(rest: &str) -> Option<&str> {
    if rest.contains('#') {
        return None;
    }
    let (recipient, fields) = rest.split_once('?').unwrap_or((rest, ""));
    let (mailbox, host) = recipient.split_once('@')?;
    let plain =
        |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'=' | b'-' | b'_' | b'.' | b'~');
    (!mailbox.is_empty() && mailbox.bytes().all(plain) && add_nobody(fields)).then_some(host)
}

/// Whether a `mailto:`'s fields only fill in the message: a subject and a body, by those names,
/// however many times a mail application decodes them before it splits them.
fn add_nobody(fields: &str) -> bool {
    let mut read = fields.as_bytes().to_vec();
    for _ in 0..=DECODES {
        if !read.split(|&b| b == b'&').all(only_fills_in) {
            return false;
        }
        let decoded = unescaped(&read);
        if decoded == read {
            return true;
        }
        read = decoded;
    }
    false
}

/// Whether one field is a subject, a body or nothing. A line break in a subject ends that header
/// and starts another, which could name a recipient; in a body it is only a line break.
fn only_fills_in(field: &[u8]) -> bool {
    let at = field.iter().position(|&b| b == b'=');
    let (name, value) = field.split_at(at.unwrap_or(field.len()));
    name.eq_ignore_ascii_case(b"body")
        || (name.eq_ignore_ascii_case(b"subject") && !value.iter().any(u8::is_ascii_control))
        || field.is_empty()
}

/// `text` with each percent escape replaced by its byte, once. An escape that is not one stays.
fn unescaped(text: &[u8]) -> Vec<u8> {
    let digit = |at: usize| {
        let value = char::from(*text.get(at)?).to_digit(16)?;
        u8::try_from(value).ok()
    };
    let mut out = Vec::with_capacity(text.len());
    let mut at = 0;
    while let Some(&byte) = text.get(at) {
        if byte == b'%'
            && let (Some(high), Some(low)) = (digit(at + 1), digit(at + 2))
        {
            out.push(high << 4 | low);
            at += 3;
        } else {
            out.push(byte);
            at += 1;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_host_is_the_one_the_browser_will_reach() {
        for (address, host, scheme) in [
            ("https://list.test/u?a=b@c.test", "list.test", Scheme::Https),
            ("HTTPS://List.test", "List.test", Scheme::Https),
            ("http://list.test:8080/u", "list.test", Scheme::Http),
            ("https://list.test?u", "list.test", Scheme::Https),
            ("https://list.test#u", "list.test", Scheme::Https),
            (
                "https://[2001:db8::1]:8443/u",
                "[2001:db8::1]",
                Scheme::Https,
            ),
            (
                "https://xn--80ak6aa92e.test/u",
                "xn--80ak6aa92e.test",
                Scheme::Https,
            ),
            (
                "mailto:leave@list.test?subject=stop",
                "list.test",
                Scheme::Mailto,
            ),
        ] {
            let host = host.to_owned();
            assert_eq!(reach(address), Some(Reach { host, scheme }), "{address}");
        }
    }

    #[test]
    fn another_scheme_or_a_host_with_two_readings_goes_nowhere() {
        for refused in [
            "",
            "list.test/unsubscribe",
            "tel:+15550100",
            "javascript://list.test/u",
            "file://list.test/u",
            "https:list.test/u",
            "https:///u",
            "https://",
            "https://:8443/u",
            "https://.../u",
            "https://list.test:80x/u",
            "https://bank.test@evil.test/u",
            "https://bank.test:pw@evil.test/u",
            "https://bank.test%40evil.test/u",
            "https://evil.test\\@bank.test/u",
            "https://evil.test\t/u",
            "https://b\u{0430}nk.test/u",
            "https://bank.test\u{202E}/u",
            "https://[::1]evil.test/u",
            "https://[evil.test]/u",
            "mailto:",
            "mailto:leave",
            "mailto:leave@",
            "mailto:@list.test",
            "mailto:leave@list.test,victim@bank.test",
            "mailto:leave@list.test%2Cvictim@bank.test",
            "mailto:victim%40bank.test%2Cleave@list.test",
            "mailto:leave@list.test?cc=victim@bank.test",
            "mailto:leave@list.test?subject=x&BCC=victim@bank.test",
            "mailto:leave@list.test?%74o=victim@bank.test",
        ] {
            assert_eq!(reach(refused), None, "{refused:?}");
        }
    }

    #[test]
    fn a_mail_address_a_list_really_uses_is_offered() {
        for address in [
            "mailto:leave+9f2c=ann_b-c.d~e@list.test",
            "mailto:leave@list.test?subject=unsubscribe%20me%3A9f%3D",
            "mailto:leave@list.test?Subject=stop&body=Please%0D%0Aremove%20me",
            "mailto:leave@list.test?subject=100%25",
            "mailto:leave@list.test?subject=100%",
            "mailto:leave@list.test?",
        ] {
            assert_eq!(
                reach(address).map(|r| r.host).as_deref(),
                Some("list.test"),
                "{address}"
            );
        }
    }

    #[test]
    fn a_mail_address_that_decodes_to_another_recipient_goes_nowhere() {
        for refused in [
            // The mailbox: another `@`, brackets, separators, a line break.
            "mailto:x%3Cvictim%40bank.test%3E@list.test",
            "mailto:x%3cvictim%40bank.test%3e@list.test",
            "mailto:victim%40bank.test%3Bleave@list.test",
            "mailto:victim%40bank.test%3bleave@list.test",
            "mailto:victim%40bank.test@list.test",
            "mailto:victim%2540bank.test%252Cleave@list.test",
            "mailto:victim%40bank.test%0D%0Aleave@list.test",
            "mailto:x<victim@bank.test>@list.test",
            "mailto:leave;victim@list.test",
            "mailto:bank.test!victim@list.test",
            "mailto://leave@list.test",
            // The host.
            "mailto:leave@list.test%2cvictim@bank.test",
            "mailto:leave@list.test%252Cvictim%2540bank.test",
            "mailto:leave@list.test%3Bvictim%40bank.test",
            "mailto:leave@list.test;victim@bank.test",
            // The fields: a name spelled out, escaped, or freed by decoding.
            "mailto:leave@list.test?to=victim@bank.test",
            "mailto:leave@list.test?%63c=victim@bank.test",
            "mailto:leave@list.test?%2563c=victim@bank.test",
            "mailto:leave@list.test?resent-to=victim@bank.test",
            "mailto:leave@list.test?subject=x&amp;cc=victim@bank.test",
            "mailto:leave@list.test?subject=x%26cc=victim@bank.test",
            "mailto:leave@list.test?subject=x%2526bcc%253Dvictim@bank.test",
            "mailto:leave@list.test?subject=x%0D%0ABcc:victim@bank.test",
            "mailto:leave@list.test?subject=x%0d%0abcc:victim@bank.test",
            "mailto:leave@list.test?subject=x%250ABcc:victim@bank.test",
            "mailto:leave@list.test?subject=x%2525252526cc=victim@bank.test",
            // A fragment, which would hide what follows it.
            "mailto:leave@list.test#,victim@bank.test",
            "mailto:leave@list.test?subject=x#&cc=victim@bank.test",
        ] {
            assert_eq!(reach(refused), None, "{refused:?}");
        }
    }
}
