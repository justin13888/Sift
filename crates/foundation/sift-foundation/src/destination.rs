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

/// The domain of a `mailto:`'s one recipient. More than one — in the address, or in a field that
/// adds them — is a message to somebody the host shown does not name.
fn only_recipient(rest: &str) -> Option<&str> {
    let rest = rest.split('#').next()?;
    let (recipient, fields) = rest.split_once('?').unwrap_or((rest, ""));
    let (mailbox, host) = recipient.split_once('@')?;
    let listed = mailbox.contains(',') || mailbox.to_ascii_lowercase().contains("%2c");
    let adds = fields.split('&').any(|field| {
        let name = field.split('=').next().unwrap_or("").to_ascii_lowercase();
        // A name with an escape in it is a name written so as not to be recognised.
        matches!(name.as_str(), "to" | "cc" | "bcc") || name.contains('%')
    });
    (!mailbox.is_empty() && !listed && !adds).then_some(host)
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
}
