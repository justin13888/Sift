//! Stage 5's rewrite: every internal-scheme address the sanitizer wrote, addressed under the
//! capability token of the document about to render it.
//!
//! Stage 3 writes `sift-resource:/N` — view-independent, so a sanitized document carries no
//! token that could outlive a view. The broker parses only `sift-resource://TOKEN/N`, so a
//! document handed to a body view with stage 3's addresses still in it asks for nothing the
//! broker can name: every request is an unknown address, and no image loads whatever the
//! reader allowed (#279). Registering the positions with the broker is half of binding; this is
//! the other half.
//!
//! **Only an attribute value that is exactly a placeholder is rewritten**, and only for a
//! position the document has. The serializer writes every attribute value in double quotes and
//! escapes a quote inside one, so `="sift-resource:/N"` is an attribute boundary and never part
//! of a value. A sender's text that happens to spell the same bytes would be rewritten too, and
//! that is inert: text fetches nothing, and the token is already in every address the document
//! carries.

use sift_broker::token::{Address, Token};

/// `html` with each placeholder for positions `0..positions` addressed under `token`.
pub(crate) fn bind(html: &str, token: &Token, positions: usize) -> String {
    let needle = format!("=\"{}:/", sift_foundation::identifiers::INTERNAL_SCHEME);
    let mut out = String::with_capacity(html.len() + positions * (token.as_str().len() + 2));
    let mut rest = html;
    while let Some(at) = rest.find(&needle) {
        let after = &rest[at + needle.len()..];
        let digits = after.bytes().take_while(u8::is_ascii_digit).count();
        let index = after[..digits]
            .parse::<usize>()
            .ok()
            .filter(|i| *i < positions && after[digits..].starts_with('"'));
        out.push_str(&rest[..at]);
        match index {
            Some(position) => {
                let address = Address {
                    token: token.clone(),
                    position,
                };
                out.push_str("=\"");
                out.push_str(&address.to_url());
                rest = &after[digits..];
            }
            None => {
                out.push_str(&needle);
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use sift_broker::broker::Broker;

    fn token() -> Token {
        Broker::new().open_document(sift_block::origin::Origin::Null, Vec::new())
    }

    #[test]
    fn each_placeholder_becomes_an_address_the_broker_parses_back_to_its_position() {
        let token = token();
        let html = r#"<img src="sift-resource:/0"><td background="sift-resource:/1"></td>"#;
        let bound = bind(html, &token, 2);
        assert!(!bound.contains(r#""sift-resource:/0""#), "{bound}");
        for position in 0..2 {
            let url = Address {
                token: token.clone(),
                position,
            }
            .to_url();
            assert!(bound.contains(&format!("=\"{url}\"")), "{bound}");
            let parsed = Address::parse(&url).expect("parses");
            assert_eq!((parsed.token, parsed.position), (token.clone(), position));
        }
    }

    #[test]
    fn nothing_but_an_exact_placeholder_for_a_position_the_document_has_is_touched() {
        let token = token();
        for html in [
            r#"<img src="sift-resource:/7">"#,
            r#"<img src="sift-resource:/0x">"#,
            r#"<img src="sift-resource:/">"#,
            r#"<a href="https://example.test/sift-resource:/0">x</a>"#,
            "<p>sift-resource:/0</p>",
            "<p>no address at all</p>",
        ] {
            assert_eq!(bind(html, &token, 1), html);
        }
    }
}
