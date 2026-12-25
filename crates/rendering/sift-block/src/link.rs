//! FR-30, FR-42 — presenting a destination honestly, and never following it.
//!
//! # Navigation never happens in place
//!
//! Every navigation attempt from the body view is intercepted, and the document that renders
//! a message renders **only** that message. This is part of N-1: a body view that could
//! navigate would have a network capability by another name.
//!
//! On an intercepted navigation Sift shows the **real resolved destination** and opens it in
//! the system browser only on explicit confirmation.
//!
//! # Showing the raw string is not enough, and a naive decoding is worse
//!
//! Two attacks make a URL render as one domain and resolve to another: internationalized
//! homographs, and bidirectional controls that reverse the visible order of a URL's
//! components. So the displayed form is punycode-decoded **and** bidi-stripped — and the
//! order matters, because decoding without stripping produces a string that looks even more
//! convincing than the raw one.

use sift_foundation::normalize;

/// A destination, as it will be shown. Its `Debug` prints no address: one in a message can carry
/// a token that names its recipient, and a log or a panic can print this.
#[derive(Clone, PartialEq, Eq)]
pub struct Destination {
    /// What the user is shown. Safe to render in native chrome.
    pub display: String,
    /// The address that will actually be opened.
    pub resolved: String,
    /// The wrapper, where one was unwrapped. FR-30 keeps it **available on request**.
    pub wrapper: Option<String>,
    /// Whether the destination is a `mailto:`.
    ///
    /// FR-42: shown and **reported as requiring a mail handler**, exactly as FR-41's absent
    /// handler case — never silently omitted, because omitting it means the user cannot
    /// unsubscribe and does not know why.
    pub needs_a_mail_handler: bool,
}

impl core::fmt::Debug for Destination {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Destination")
            .field("wrapped", &self.wrapper.is_some())
            .field("needs_a_mail_handler", &self.needs_a_mail_handler)
            .finish_non_exhaustive()
    }
}

/// The display form of a host: each punycode label marked, whatever case its prefix is in.
#[must_use]
pub fn display_host(host: &str) -> String {
    host.split('.')
        .map(|l| decode_punycode_label(l).unwrap_or_else(|| l.to_owned()))
        .collect::<Vec<_>>()
        .join(".")
}

/// Whether a host is punycode and needs decoding for display.
fn decode_punycode_label(label: &str) -> Option<String> {
    // Only the shape matters here: a label starting with the ACE prefix is one whose
    // displayed form differs from its wire form, which is the property the display rule is
    // about. Full decoding belongs with the platform's IDN support; what must never happen
    // is showing the wire form as though it were the display form, or the reverse.
    let (prefix, rest) = label.split_at_checked(4)?;
    prefix
        .eq_ignore_ascii_case("xn--")
        .then(|| format!("[{rest}]"))
}

/// The display form of a URL.
///
/// Bidi controls are **removed** here rather than isolated, which is the opposite of what
/// NFR-54 does for a display name — and the difference is deliberate. A display name is
/// prose, where a right-to-left run is legitimate content. A URL is a structured identifier
/// whose component order carries meaning, and a control that reverses that order has no
/// legitimate use in one.
#[must_use]
pub fn display_form(url: &str) -> String {
    let stripped: String = url
        .chars()
        .filter(|c| {
            !matches!(u32::from(*c),
                0x061C | 0x200E | 0x200F | 0x202A..=0x202E | 0x2066..=0x2069)
        })
        .collect();

    let normalized = normalize::for_index(&stripped);
    let Some((scheme, rest)) = normalized.split_once("://") else {
        return normalized;
    };
    let (host, path) = rest.split_once('/').map_or((rest, ""), |(h, p)| (h, p));
    let host = display_host(host);
    if path.is_empty() {
        format!("{scheme}://{host}")
    } else {
        format!("{scheme}://{host}/{path}")
    }
}

/// FR-30 — unwrap a click tracker.
///
/// **Recovered locally or not at all.** Following the redirect to find out where it goes
/// *is* the tracking event, so a wrapper whose destination is not recoverable from its own
/// text is reported as unrecoverable rather than resolved.
///
/// Where it is recoverable, tracking parameters are stripped **using the removal rules the
/// filter lists already carry** rather than a bespoke list — a second list would drift from
/// the first, and the first is maintained by people who do nothing else.
#[must_use]
pub fn unwrap(url: &str, parameter_removals: &[Removal]) -> Destination {
    let needs_a_mail_handler = url.trim_start().to_ascii_lowercase().starts_with("mailto:");

    // A wrapper carries its destination as a parameter. Anything else needs a request to
    // resolve, and Sift does not make one. A `mailto:` wraps nothing — its parameters are the
    // message it composes — and a wrapper that holds another scheme redirects no browser there.
    let web = |v: &str| {
        let v = v.to_ascii_lowercase();
        v.starts_with("https://") || v.starts_with("http://")
    };
    let embedded = url
        .split(['?', '&'])
        .skip(if needs_a_mail_handler { usize::MAX } else { 1 })
        .filter_map(|p| p.split_once('='))
        .filter(|(k, _)| {
            matches!(
                k.to_ascii_lowercase().as_str(),
                "url" | "u" | "target" | "redirect" | "dest"
            )
        })
        .map(|(_, v)| percent_decode(v))
        .find(|v| web(v));

    let (resolved, wrapper) = match embedded {
        Some(destination) => (
            strip_parameters(&destination, parameter_removals),
            Some(url.to_owned()),
        ),
        None => (strip_parameters(url, parameter_removals), None),
    };

    Destination {
        display: display_form(&resolved),
        resolved,
        wrapper,
        needs_a_mail_handler,
    }
}

/// One parameter-removal rule, as a filter list carries it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Removal {
    /// `$removeparam=NAME`: the parameter with exactly this name, compared without case.
    Name(String),
    /// `$removeparam=/^PREFIX/`: every parameter whose name starts with this prefix, which is
    /// how a list says `utm_*` without listing every campaign field anybody ever invented.
    Prefix(String),
}

impl Removal {
    fn matches(&self, name: &str) -> bool {
        match self {
            Self::Name(n) => n.eq_ignore_ascii_case(name),
            Self::Prefix(p) => name
                .get(..p.len())
                .is_some_and(|head| head.eq_ignore_ascii_case(p)),
        }
    }
}

/// The parameter-removal rules a uBlock-syntax list carries.
///
/// **Only the subset that holds everywhere is taken**: a generic rule (no address pattern
/// before the `$`, or `*`) with no option besides `removeparam`, whose value is a literal
/// name or a regular expression of the one shape `/^literal/`. A rule scoped to a host, a
/// request type, or an arbitrary expression is skipped rather than approximated — dropping a
/// parameter the rule did not name could break the destination, and keeping one it did name
/// costs only the stripping that rule would have done.
#[must_use]
pub fn removals_from(list: &str) -> Vec<Removal> {
    list.lines().filter_map(removal_of).collect()
}

fn removal_of(line: &str) -> Option<Removal> {
    let line = line.trim();
    if line.starts_with('!') || line.starts_with("@@") || line.contains("##") {
        return None;
    }
    let (pattern, options) = line.split_once('$')?;
    if !(pattern.is_empty() || pattern == "*") {
        return None;
    }
    let value = options.strip_prefix("removeparam=")?;
    if value.contains(',') {
        return None;
    }
    let literal = |s: &str| {
        !s.is_empty()
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
    };
    if let Some(prefix) = value.strip_prefix("/^").and_then(|v| v.strip_suffix('/')) {
        return literal(prefix).then(|| Removal::Prefix(prefix.to_owned()));
    }
    literal(value).then(|| Removal::Name(value.to_owned()))
}

/// The removal rules every bundled list carries, parsed once.
///
/// D-111 puts every list in the binary, so these are fixed for the life of the process: a
/// few dozen short strings, held for as long as a link may be shown or an image fetched.
/// Read from the lists this build's engine parses — EasyList and EasyPrivacy among them where
/// the build carries those — so the two never drift. The published EasyList and EasyPrivacy
/// carry no removal rule today, and a list with none is not walked line by line.
#[must_use]
pub fn bundled_removals() -> &'static [Removal] {
    static BUNDLED: std::sync::OnceLock<Vec<Removal>> = std::sync::OnceLock::new();
    BUNDLED.get_or_init(|| removals_in(crate::engine::bundled_lists()))
}

/// Every removal rule `lists` carry, in their order.
fn removals_in(lists: &[&str]) -> Vec<Removal> {
    lists
        .iter()
        .filter(|list| list.contains("removeparam="))
        .flat_map(|list| removals_from(list))
        .collect()
}

/// Remove tracking parameters from an `http`/`https` address.
///
/// Used for a destination a person is shown and may open, and for an address the broker
/// fetches: a parameter whose only purpose is telling a sender which message brought the
/// reader is no less a disclosure when an image request carries it. Any other scheme is
/// returned as it is — a `mailto:`'s query is the message it composes. The fragment never
/// leaves the machine and is kept.
#[must_use]
pub fn strip_parameters(url: &str, removals: &[Removal]) -> String {
    let lower = url
        .trim_start()
        .get(..8)
        .unwrap_or(url)
        .to_ascii_lowercase();
    if !(lower.starts_with("https://") || lower.starts_with("http://")) || removals.is_empty() {
        return url.to_owned();
    }
    let (address, fragment) = url
        .split_once('#')
        .map_or((url, None), |(a, f)| (a, Some(f)));
    let Some((base, query)) = address.split_once('?') else {
        return url.to_owned();
    };
    let kept: Vec<&str> = query
        .split('&')
        .filter(|p| {
            let name = p.split('=').next().unwrap_or("");
            !p.is_empty() && !removals.iter().any(|r| r.matches(name))
        })
        .collect();
    let mut out = base.to_owned();
    if !kept.is_empty() {
        out.push('?');
        out.push_str(&kept.join("&"));
    }
    if let Some(fragment) = fragment {
        out.push('#');
        out.push_str(fragment);
    }
    out
}

fn percent_decode(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            // `get`, because the two bytes may end inside a character the sender put there, and
            // a slice that panicked would print the address.
            && let Some(hex) = value.get(i + 1..i + 3)
            && let Ok(b) = u8::from_str_radix(hex, 16)
        {
            out.push(b);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// FR-42 — whether Sift issues an unsubscribe request itself.
///
/// **Never, by any method.** Two independent reasons, and either alone would be enough. The
/// historical form is a message, which the no-send constraint forbids outright. The modern
/// form is an HTTP request, which would be **egress from outside the resource broker** —
/// falsifying the completeness of the privacy egress table — carrying a high-entropy
/// per-recipient token, which is the same signal FR-29 treats as evidence of tracking.
///
/// So Sift displays the destination and opens it in the system browser on confirmation.
#[must_use]
pub const fn issues_unsubscribe_requests() -> bool {
    false
}

/// Whether a wrapper is resolved by fetching it.
///
/// **No.** Following the redirect is the tracking event.
#[must_use]
pub const fn resolves_wrappers_by_fetching() -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    fn removals() -> Vec<Removal> {
        removals_from(
            "$removeparam=/^utm_/\n\
             $removeparam=fbclid\n",
        )
    }

    #[test]
    fn only_the_generic_literal_subset_of_removeparam_is_taken() {
        let list = "! a comment $removeparam=nope\n\
                    $removeparam=mc_eid\n\
                    *$removeparam=gclid\n\
                    $removeparam=/^utm_/\n\
                    ||shop.test^$removeparam=ref\n\
                    $removeparam=sid,doc\n\
                    $removeparam=/ref[0-9]+/\n\
                    @@$removeparam=keep\n\
                    ||tracker.test^\n";
        assert_eq!(
            removals_from(list),
            vec![
                Removal::Name("mc_eid".to_owned()),
                Removal::Name("gclid".to_owned()),
                Removal::Prefix("utm_".to_owned()),
            ]
        );
    }

    #[test]
    fn a_prefix_rule_strips_every_campaign_field_and_nothing_merely_alike() {
        let s = strip_parameters(
            "https://shop.test/item?UTM_Source=a&utm_content=b&utm=c&xutm_d=e&id=7",
            &removals(),
        );
        assert_eq!(s, "https://shop.test/item?utm=c&xutm_d=e&id=7");
    }

    #[test]
    fn the_fragment_is_kept_and_not_mistaken_for_a_parameter() {
        let s = strip_parameters(
            "https://shop.test/item?id=7&utm_source=mail#reviews",
            &removals(),
        );
        assert_eq!(s, "https://shop.test/item?id=7#reviews");
        let s = strip_parameters("https://shop.test/item?fbclid=1#top", &removals());
        assert_eq!(s, "https://shop.test/item#top");
    }

    #[test]
    fn a_mailto_query_is_the_message_it_composes_and_is_left_alone() {
        let url = "mailto:list@list.test?subject=stop&utm_source=mail";
        assert_eq!(strip_parameters(url, &removals()), url);
    }

    #[test]
    fn the_bundled_list_carries_the_common_tracking_parameters() {
        // #286: the parity subset. Each is a parameter whose only purpose is telling the
        // sender, or an advertising network, which message or campaign brought the reader.
        let s = strip_parameters(
            "https://shop.test/item?id=7&utm_source=a&utm_campaign=b&mc_eid=c&mc_cid=d\
             &fbclid=e&gclid=f&msclkid=g&_hsenc=h&mkt_tok=i",
            bundled_removals(),
        );
        assert_eq!(s, "https://shop.test/item?id=7");
    }

    #[test]
    fn every_bundled_lists_removal_rules_join() {
        // FR-30: a list vendored beside the email list contributes its rules, not only the
        // email list — and one with none contributes nothing.
        let joined = removals_in(&["$removeparam=a", "||tracker.test^", "$removeparam=/^b_/"]);
        assert_eq!(
            joined,
            vec![Removal::Name("a".into()), Removal::Prefix("b_".into())]
        );
    }

    #[test]
    fn a_wrapped_destination_is_recovered_from_the_wrapper_itself() {
        let d = unwrap(
            "https://click.test/redirect?u=https%3A%2F%2Freal.test%2Farticle&id=abc",
            &removals(),
        );
        assert_eq!(d.resolved, "https://real.test/article");
        assert_eq!(
            d.wrapper.as_deref(),
            Some("https://click.test/redirect?u=https%3A%2F%2Freal.test%2Farticle&id=abc")
        );
    }

    #[test]
    fn a_mailto_and_a_wrapper_of_another_scheme_are_not_unwrapped() {
        for address in [
            "mailto:leave@list.test?url=https%3A%2F%2Felsewhere.test",
            "https://click.test/r?url=file%3A%2F%2F%2Fetc",
            "https://click.test/r?url=x%3Ahttps%3A%2F%2Felsewhere.test",
        ] {
            let d = unwrap(address, &removals());
            assert_eq!((d.resolved.as_str(), d.wrapper), (address, None));
        }
    }

    #[test]
    fn a_wrapper_whose_destination_is_not_in_it_is_left_alone() {
        // Following the redirect to find out where it goes **is** the tracking event.
        let d = unwrap("https://click.test/x/9f3a2b", &removals());
        assert_eq!(d.resolved, "https://click.test/x/9f3a2b");
        assert!(d.wrapper.is_none(), "a destination was invented");
        assert!(!resolves_wrappers_by_fetching());
    }

    #[test]
    fn tracking_parameters_are_stripped_using_the_lists_own_rules() {
        // A bespoke list would drift from the filter lists, which are maintained by people
        // who do nothing else.
        let d = unwrap(
            "https://shop.test/item?id=7&utm_source=mail&fbclid=xyz",
            &removals(),
        );
        assert_eq!(d.resolved, "https://shop.test/item?id=7");
    }

    #[test]
    fn stripping_every_parameter_leaves_no_dangling_question_mark() {
        let d = unwrap("https://shop.test/item?utm_source=mail", &removals());
        assert_eq!(d.resolved, "https://shop.test/item");
    }

    #[test]
    fn bidi_controls_are_removed_from_a_url() {
        // The opposite of what NFR-54 does for a display name, deliberately: a display name
        // is prose where a right-to-left run is legitimate content, and a URL is a structured
        // identifier whose component order carries meaning.
        let hostile = "https://ex\u{202E}moc.live\u{202C}ample.test/";
        let shown = display_form(hostile);
        assert!(
            !shown.contains('\u{202E}'),
            "an override survived into native chrome"
        );
        assert!(!shown.contains('\u{202C}'));
    }

    #[test]
    fn a_punycode_host_is_not_shown_as_though_it_were_its_display_form() {
        // Showing the wire form as the display form, or the reverse, is what makes a
        // homograph convincing.
        let shown = display_form("https://xn--80ak6aa92e.test/path");
        assert_ne!(shown, "https://xn--80ak6aa92e.test/path");
        assert!(shown.contains("[80ak6aa92e]"), "{shown}");
        // A browser reads the prefix in any case.
        assert_eq!(display_host("a.XN--80ak6aa92e.test"), "a.[80ak6aa92e].test");
    }

    #[test]
    fn an_ordinary_url_survives_display_unchanged() {
        assert_eq!(
            display_form("https://example.test/a/b"),
            "https://example.test/a/b"
        );
    }

    #[test]
    fn a_mailto_destination_is_shown_and_reported_rather_than_omitted() {
        // FR-42: exactly as FR-41's absent-handler case. Omitting it means the user cannot
        // unsubscribe and does not know why.
        let d = unwrap("mailto:unsubscribe@list.test?subject=stop", &removals());
        assert!(d.needs_a_mail_handler);
        assert!(!d.display.is_empty());
    }

    #[test]
    fn sift_never_issues_an_unsubscribe_request() {
        // Either reason alone would be enough: the historical form is a message the no-send
        // constraint forbids, and the modern form is egress from outside the broker carrying
        // a per-recipient token.
        assert!(!issues_unsubscribe_requests());
    }

    #[test]
    fn hostile_urls_do_not_panic_the_display_path() {
        for url in [
            "",
            "://",
            "https://",
            "https://a",
            "%%%",
            "https://click.test/r?u=%\u{e9}%2\u{e9}%",
            "\u{0000}",
            &"a".repeat(10_000),
        ] {
            let _ = display_form(url);
            let _ = unwrap(url, &removals());
        }
    }
}
