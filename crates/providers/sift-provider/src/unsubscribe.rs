//! FR-42 — the destination a message declares in its `List-Unsubscribe` header (RFC 2369).
//!
//! **Read, and nothing else.** An adapter hands the header's text here and one destination
//! comes back, to be shown and, on confirmation, handed to the browser or the mail
//! application. Nothing here or above it requests the address, resolves its host or composes
//! the message it names, and the one-click form (RFC 8058) is not read at all: its companion
//! header only says that a request would be accepted, and Sift makes none.
//!
//! # Which destination
//!
//! The first `https` one; where there is none, the first the sender listed, which RFC 2369
//! makes its preferred one.
//!
//! **Everything here is the sender's.** The header is bounded before it is read ([`L-50`],
//! [`L-51`]), only three schemes are accepted, and an address whose host could be read two ways
//! is dropped rather than repaired. Text that does not parse declares nothing, which leaves the
//! reader what the body offers.
//!
//! [`L-50`]: L50_UNSUBSCRIBE_HEADER_BYTES
//! [`L-51`]: L51_UNSUBSCRIBE_ENTRIES

use core::fmt;

use sift_foundation::limits::{L50_UNSUBSCRIBE_HEADER_BYTES, L51_UNSUBSCRIBE_ENTRIES};

/// One accepted destination: an `https`, `http` or `mailto` address, printable ASCII, its
/// scheme lowercase.
///
/// **Its `Debug` prints none of it.** The address carries a token that names the recipient, so
/// it must not reach a log or a crash report by way of a value that merely contains it.
#[derive(Clone, PartialEq, Eq)]
pub struct Destination(String);

impl Destination {
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Destination {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Destination(redacted)")
    }
}

/// What a read said about a message's `List-Unsubscribe` header, **including whether it
/// asked** — the distinction [`AuthenticationReport`](crate::adapter::AuthenticationReport)
/// makes, for the same reason: a refetch that did not ask must not erase what one that did
/// found.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum UnsubscribeReport {
    /// The read did not ask for the header. It says nothing about one already held.
    #[default]
    Unasked,
    /// The read asked. `None` is "the message declares nowhere Sift will offer".
    Reported(Option<Destination>),
}

impl UnsubscribeReport {
    /// The destination, where one was asked for and accepted.
    #[must_use]
    pub const fn destination(&self) -> Option<&Destination> {
        match self {
            Self::Reported(Some(destination)) => Some(destination),
            Self::Reported(None) | Self::Unasked => None,
        }
    }
}

/// The destination a message's `List-Unsubscribe` headers declare, in the order it carries
/// them.
///
/// RFC 2369 allows one header. A message carrying several is read as though their entries were
/// one list, within one bound.
#[must_use]
pub fn declared(headers: &[&str]) -> Option<Destination> {
    let most = usize::try_from(L51_UNSUBSCRIBE_ENTRIES).unwrap_or(usize::MAX);
    let mut first = None;
    for entry in headers.iter().flat_map(|h| Entries::of(h)).take(most) {
        let Some(destination) = accept(entry) else {
            continue;
        };
        if destination.0.starts_with("https:") {
            return Some(destination);
        }
        first.get_or_insert(destination);
    }
    first
}

/// The bracketed addresses of one header, as RFC 2369 lists them: separated by commas, with
/// comments between them ignored. **Anything else ends the list**, which is the RFC's rule and
/// the reason a header that does not open with a bracket declares nothing.
struct Entries<'a> {
    rest: &'a str,
}

impl<'a> Entries<'a> {
    /// A header past L-50 has no entries: a list cut short could end inside an address.
    fn of(header: &'a str) -> Self {
        let within = u64::try_from(header.len()).is_ok_and(|n| n <= L50_UNSUBSCRIBE_HEADER_BYTES);
        Self {
            rest: if within { header } else { "" },
        }
    }
}

impl<'a> Iterator for Entries<'a> {
    type Item = &'a str;

    fn next(&mut self) -> Option<&'a str> {
        let rest = core::mem::take(&mut self.rest);
        let (entry, after) = past_comments(rest).strip_prefix('<')?.split_once('>')?;
        if let Some(more) = past_comments(after).strip_prefix(',') {
            self.rest = more;
        }
        Some(entry)
    }
}

/// `text` from its first character that is neither whitespace nor inside a comment. A comment
/// that never closes takes the rest with it.
fn past_comments(text: &str) -> &str {
    let mut depth = 0_usize;
    let mut escaped = false;
    for (at, c) in text.char_indices() {
        match c {
            _ if escaped => escaped = false,
            '\\' if depth > 0 => escaped = true,
            '(' => depth += 1,
            ')' if depth > 0 => depth -= 1,
            _ if depth > 0 || c.is_ascii_whitespace() => {}
            _ => return &text[at..],
        }
    }
    ""
}

/// One bracketed address, where Sift will offer it.
///
/// Whitespace inside the brackets is folding, and is removed. What is left must be printable
/// ASCII, as a URI is: a control character, a bidirectional override or a homograph host written
/// raw is not repaired, because the browser and the reader could repair it differently. A
/// backslash is refused for the same reason — a browser reads it as a slash.
fn accept(entry: &str) -> Option<Destination> {
    let address: String = entry.chars().filter(|c| !c.is_ascii_whitespace()).collect();
    if !address.bytes().all(|b| b.is_ascii_graphic() && b != b'\\') {
        return None;
    }
    let (scheme, rest) = address.split_once(':')?;
    let scheme = scheme.to_ascii_lowercase();
    let host = match scheme.as_str() {
        "https" | "http" => {
            let authority = rest.strip_prefix("//")?;
            authority.split(['/', '?', '#']).next()?
        }
        // One recipient: a list of them is a message to somebody the confirmation does not name.
        "mailto" => {
            let recipient = rest.split(['?', '#']).next()?;
            let (mailbox, host) = recipient.split_once('@')?;
            if mailbox.is_empty() || mailbox.contains(',') {
                return None;
            }
            host
        }
        _ => return None,
    };
    // No user name before the host, and nothing escaped inside it: each is a way to show one
    // host and reach another.
    let plain = !host.is_empty()
        && host.bytes().all(|b| {
            b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b':' | b'[' | b']')
        });
    plain.then(|| Destination(format!("{scheme}:{rest}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(header: &str) -> Option<String> {
        declared(&[header]).map(|d| d.as_str().to_owned())
    }

    #[test]
    fn an_https_destination_is_preferred_wherever_it_is_listed() {
        assert_eq!(
            read("<mailto:leave@list.test?subject=stop>, <https://list.test/u/9f2c>").as_deref(),
            Some("https://list.test/u/9f2c")
        );
        assert_eq!(
            read("<http://list.test/u>, <https://list.test/u>").as_deref(),
            Some("https://list.test/u")
        );
        // Without one, the sender's own order decides.
        assert_eq!(
            read("<mailto:leave@list.test>,<http://list.test/u>").as_deref(),
            Some("mailto:leave@list.test")
        );
        assert_eq!(
            read("<http://list.test/u>,<mailto:leave@list.test>").as_deref(),
            Some("http://list.test/u")
        );
    }

    #[test]
    fn folding_comments_and_the_scheme_s_case_do_not_hide_a_destination() {
        assert_eq!(
            read(" (use this \\) one)\r\n <HTTPS://List.test/u/\r\n 9f2c?a=1,2> (or write)")
                .as_deref(),
            Some("https://List.test/u/9f2c?a=1,2")
        );
        // Two headers are one list.
        assert_eq!(
            declared(&["<mailto:leave@list.test>", "<https://list.test/u>"])
                .expect("declared")
                .as_str(),
            "https://list.test/u"
        );
    }

    #[test]
    fn only_three_schemes_are_accepted() {
        for scheme in ["javascript", "file", "data", "tel", "ftp", "sms", "x-apple"] {
            assert_eq!(read(&format!("<{scheme}://list.test/u>")), None, "{scheme}");
        }
        assert_eq!(read("<tel:+15550100>"), None);
        assert_eq!(read("<javascript:alert(1)>"), None);
        // One refused entry does not take the next with it.
        assert_eq!(
            read("<javascript:alert(1)>, <http://list.test/u>").as_deref(),
            Some("http://list.test/u")
        );
    }

    #[test]
    fn an_address_whose_host_can_be_read_two_ways_is_dropped() {
        for hostile in [
            "https://bank.test@evil.test/u",
            "https://bank.test%40evil.test/u",
            "https://evil.test\\@bank.test/u",
            "https:evil.test/u",
            "https:///u",
            "https://",
            "https://b\u{0430}nk.test/u",
            "https://bank.test/\u{202E}u",
            "https://bank.test/\u{0000}u",
            "mailto:",
            "mailto:@list.test",
            "mailto:leave",
            "mailto:leave@",
            "mailto:leave@list.test,victim@bank.test",
            "mailto:leave,victim@bank.test",
        ] {
            assert_eq!(read(&format!("<{hostile}>")), None, "{hostile:?}");
        }
    }

    #[test]
    fn a_malformed_header_declares_nothing_and_panics_at_nothing() {
        for malformed in [
            "",
            " ",
            "https://list.test/u",
            "<https://list.test/u",
            "https://list.test/u>",
            "NO",
            "(never closed <https://list.test/u>",
            "<>",
            "<<https://list.test/u>",
            "é<https://list.test/u>",
            ",<https://list.test/u>",
        ] {
            assert_eq!(read(malformed), None, "{malformed:?}");
        }
        // What follows an entry without a comma is not read.
        assert_eq!(
            read("<mailto:leave@list.test> junk, <https://list.test/u>").as_deref(),
            Some("mailto:leave@list.test")
        );
    }

    #[test]
    fn the_length_and_the_number_of_entries_are_bounded() {
        let limit = usize::try_from(L50_UNSUBSCRIBE_HEADER_BYTES).expect("fits");
        let filled = |len: usize| {
            let (open, close) = ("<https://list.test/", ">");
            format!(
                "{open}{}{close}",
                "a".repeat(len - open.len() - close.len())
            )
        };
        assert!(read(&filled(limit)).is_some());
        assert_eq!(read(&filled(limit + 1)), None, "refused whole, not cut");

        let most = usize::try_from(L51_UNSUBSCRIBE_ENTRIES).expect("fits");
        let after = |n: usize| format!("{}<https://list.test/u>", "<tel:1>,".repeat(n));
        assert!(read(&after(most - 1)).is_some());
        assert_eq!(read(&after(most)), None);
        // Across headers too, so a message cannot buy more by repeating the header.
        let one = "<tel:1>";
        let mut headers = vec![one; most];
        headers.push("<https://list.test/u>");
        assert_eq!(declared(&headers), None);
    }

    #[test]
    fn a_destination_never_prints_itself() {
        let report = UnsubscribeReport::Reported(declared(&["<https://list.test/u/9f2c>"]));
        let printed = format!("{report:?}");
        assert!(
            !printed.contains("9f2c") && !printed.contains("list.test"),
            "{printed}"
        );
    }
}
