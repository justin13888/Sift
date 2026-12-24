//! D-81 — what enters the index, when, and how it is tokenized.

use sift_foundation::normalize;

/// When a field is indexed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    /// Envelope fields, at ingest. Every message has these.
    Ingest,
    /// Body text, at **first fetch**.
    ///
    /// The consequence is stated rather than hidden: local search covers every message's
    /// envelope and **only the bodies the user has read**, so local search quality varies
    /// with reading habits in a way users will not predict. FR-21's server-side fallback is
    /// how a query reaches the body text of mail nobody has opened.
    FirstFetch,
}

/// A token, and the script class that decides how it was produced.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Token {
    pub text: String,
    /// True where the token came from the trigram index rather than word segmentation.
    pub trigram: bool,
}

/// Whether a character belongs to a script word segmentation cannot segment.
///
/// D-81 makes the trigram index **required rather than conditional**, and this is why:
/// Chinese, Japanese and Thai do not put spaces between words, so a word-segmenting
/// tokenizer produces one enormous token per run and the text becomes unsearchable. A
/// conditional index would mean those users discover the feature does not work for them.
fn needs_trigrams(c: char) -> bool {
    matches!(u32::from(c),
        0x2E80..=0x9FFF      // CJK radicals through unified ideographs
        | 0xAC00..=0xD7AF    // Hangul syllables
        | 0xF900..=0xFAFF    // CJK compatibility ideographs
        | 0x0E00..=0x0E7F    // Thai
        | 0x1780..=0x17FF    // Khmer
        | 0x0E80..=0x0EFF    // Lao
    )
}

/// Which reading of text [`tokenize_spanned`] gives — D-80's reindex, made detectable.
///
/// The engine stores the tokens a document produced when it was **written**, and reads every
/// query with the build that is **running**. A change to how text is read — the segmentation,
/// the trigram scripts, [`fold`], or the normalization form — therefore leaves every existing
/// entry matched one way and every query read another: matches that should exist and do not,
/// with no error anywhere. The store records this number beside its index and rebuilds the
/// index from its own stored text when the two differ (D-80, D-81).
///
/// **Bumped with any change to what [`tokenize_spanned`] returns**, including a change that
/// arrives through [`normalize::for_index`]. A test pins the tokenizer's output for a fixed
/// sample to this number, so such a change fails until it is bumped.
pub const TOKENIZER_VERSION: u32 = 1;

/// Tokenize text for the index.
///
/// Three properties D-81 fixes, each with a consequence:
///
/// - **Unicode word segmentation**, so `don't` is one token and `a,b` is two.
/// - **Diacritic folding**, so a search for `cafe` finds `café`. Real mail is written both
///   ways by the same person.
/// - **A fixed normalization form, the same one NFR-54 applies.** That coupling is asserted
///   by test rather than assumed, because two forms would mean the indexed text and the
///   displayed text were different strings that happened to look alike.
#[must_use]
pub fn tokenize(text: &str) -> Vec<Token> {
    tokenize_spanned(text).into_iter().map(|(t, _)| t).collect()
}

/// [`tokenize`], with the byte range each token was read from.
///
/// This is the one tokenizer the store's full-text table runs, over documents and queries
/// alike — so what is indexed and what is asked for cannot be two different readings of the
/// same text. The ranges are into the **normalized** form of `text`; they are exact where
/// `text` is already in that form, which is how ingest writes it.
#[must_use]
pub fn tokenize_spanned(text: &str) -> Vec<(Token, core::ops::Range<usize>)> {
    let normalized = normalize::for_index(text);
    let mut out = Vec::new();
    // Where the word being read began, and the run of unsegmentable characters with the byte
    // offset of each.
    let mut word: Option<usize> = None;
    let mut run: Vec<(usize, char)> = Vec::new();

    let flush_word = |start: Option<usize>, end: usize, out: &mut Vec<_>| {
        if let Some(start) = start {
            out.push((
                Token {
                    text: fold(&normalized[start..end]),
                    trigram: false,
                },
                start..end,
            ));
        }
    };

    for (i, c) in normalized.char_indices() {
        if needs_trigrams(c) {
            flush_word(word.take(), i, &mut out);
            run.push((i, c));
            continue;
        }
        if !run.is_empty() {
            trigrams(&run, i, &mut out);
            run.clear();
        }
        if c.is_alphanumeric() || c == '\'' || c == '_' {
            word.get_or_insert(i);
        } else {
            flush_word(word.take(), i, &mut out);
        }
    }
    flush_word(word.take(), normalized.len(), &mut out);
    if !run.is_empty() {
        trigrams(&run, normalized.len(), &mut out);
    }
    out
}

/// Overlapping three-character windows, scoped to the text that needs them.
///
/// D-81 scopes the trigram index to the scripts that need it rather than applying it
/// everywhere, because trigramming Latin text would multiply the index size for no gain —
/// and NFR-52's budget has to absorb whatever this produces.
///
/// `run` is each character with its byte offset, and `end` is where the run stops.
fn trigrams(run: &[(usize, char)], end: usize, out: &mut Vec<(Token, core::ops::Range<usize>)>) {
    let Some(&(first, _)) = run.first() else {
        return;
    };
    if run.len() < 3 {
        out.push((
            Token {
                text: run.iter().map(|(_, c)| c).collect(),
                trigram: true,
            },
            first..end,
        ));
        return;
    }
    for (k, window) in run.windows(3).enumerate() {
        let stop = run.get(k + 3).map_or(end, |(offset, _)| *offset);
        out.push((
            Token {
                text: window.iter().map(|(_, c)| c).collect(),
                trigram: true,
            },
            window[0].0..stop,
        ));
    }
}

/// Fold diacritics and case.
fn fold(word: &str) -> String {
    use unicode_normalization::UnicodeNormalization;
    word.nfd()
        .filter(|c| !matches!(u32::from(*c), 0x0300..=0x036F))
        .collect::<String>()
        .to_lowercase()
}

/// What is indexed for one message.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Document {
    pub subject: Vec<Token>,
    pub sender: Vec<Token>,
    pub recipients: Vec<Token>,
    /// Extracted **after sanitization**, from the tree the pipeline already produced —
    /// "what is searchable is what was renderable". Indexing raw markup would make every
    /// message match a search for `div`.
    pub body: Vec<Token>,
    /// Attachment filenames are indexed. Folder and tag names are **not**: FR-20's
    /// structured operators address those, and indexing them as free text would mean a
    /// search for `inbox` matched every message in it.
    pub attachment_names: Vec<Token>,
}

impl Document {
    /// Index the envelope. Every message gets this.
    #[must_use]
    pub fn at_ingest(
        subject: &str,
        sender: &str,
        recipients: &str,
        attachments: &[String],
    ) -> Self {
        Self {
            subject: tokenize(subject),
            sender: tokenize(sender),
            recipients: tokenize(recipients),
            body: Vec::new(),
            attachment_names: attachments.iter().flat_map(|a| tokenize(a)).collect(),
        }
    }

    /// Add body text at first fetch.
    ///
    /// Re-run if the body is fetched again after eviction, which is the case that makes the
    /// content-storing choice pay for itself.
    pub fn add_body(&mut self, extracted_text: &str) {
        self.body = tokenize(extracted_text);
    }

    #[must_use]
    pub fn has_body(&self) -> bool {
        !self.body.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(tokens: &[Token]) -> Vec<String> {
        tokens.iter().map(|t| t.text.clone()).collect()
    }

    #[test]
    fn words_are_segmented_and_folded() {
        assert_eq!(texts(&tokenize("Hello, World!")), vec!["hello", "world"]);
        assert_eq!(texts(&tokenize("don't stop")), vec!["don't", "stop"]);
    }

    #[test]
    fn a_search_for_cafe_finds_cafe_with_an_accent() {
        // Real mail is written both ways by the same person.
        assert_eq!(texts(&tokenize("café")), texts(&tokenize("cafe")));
        assert_eq!(texts(&tokenize("naïve")), texts(&tokenize("naive")));
    }

    #[test]
    fn unsegmentable_scripts_get_trigrams() {
        // Required rather than conditional: a word-segmenting tokenizer produces one
        // enormous token per run for these, and the text becomes unsearchable.
        let tokens = tokenize("日本語のテキスト");
        assert!(tokens.iter().all(|t| t.trigram), "CJK was word-segmented");
        assert!(tokens.len() > 3, "the run was not broken up: {tokens:?}");
    }

    #[test]
    fn trigrams_are_scoped_to_the_text_that_needs_them() {
        // Trigramming Latin text would multiply the index size for no gain, and NFR-52's
        // budget has to absorb whatever this produces.
        let tokens = tokenize("hello 日本 world");
        assert!(
            tokens.iter().any(|t| !t.trigram),
            "Latin text was trigrammed"
        );
        assert!(tokens.iter().any(|t| t.trigram), "CJK text was not");
    }

    #[test]
    fn a_short_unsegmentable_run_is_one_token() {
        let tokens = tokenize("日本");
        assert_eq!(tokens.len(), 1);
        assert!(tokens[0].trigram);
    }

    #[test]
    fn the_index_form_is_the_one_nfr54_applies() {
        // D-81: "the coupling must be asserted by test rather than assumed". Two forms would
        // mean the indexed text and the displayed text were different strings that happened
        // to look alike.
        for raw in [
            "e\u{0301}clair",
            "\u{200F}שלום",
            "plain",
            "ＦＵＬＬＷＩＤＴＨ",
        ] {
            assert!(
                normalize::agrees(raw),
                "display and index disagree about {raw:?}"
            );
        }
    }

    #[test]
    fn envelope_fields_are_indexed_at_ingest_and_body_is_not() {
        let d = Document::at_ingest(
            "Quarterly report",
            "a@b.test",
            "c@d.test",
            &["chart.png".into()],
        );
        assert!(!d.subject.is_empty());
        assert!(!d.attachment_names.is_empty());
        assert!(
            !d.has_body(),
            "body was indexed before the message was read"
        );
    }

    #[test]
    fn body_text_arrives_at_first_fetch_and_can_arrive_again() {
        // Re-indexed if the body is fetched again after eviction — the case that makes the
        // content-storing choice pay for itself.
        let mut d = Document::at_ingest("s", "a", "b", &[]);
        d.add_body("the quarterly figures");
        assert!(d.has_body());
        d.add_body("the quarterly figures");
        assert!(d.has_body());
    }

    #[test]
    fn every_span_names_the_text_its_token_was_read_from() {
        // The store's table reports these to the engine, so a span that ran past the text or
        // split a character would be a fault inside the database rather than a wrong answer.
        let text = "Déjà vu — 日本語のテキスト, don't";
        let normalized = normalize::for_index(text);
        let spanned = tokenize_spanned(text);
        assert_eq!(
            spanned.iter().map(|(t, _)| t.clone()).collect::<Vec<_>>(),
            tokenize(text)
        );
        for (token, span) in &spanned {
            let source = &normalized[span.clone()];
            if token.trigram {
                assert!(source.starts_with(&token.text), "{token:?} from {source:?}");
            } else {
                assert_eq!(fold(source), token.text);
            }
        }
    }

    /// Text reaching every path the tokenizer has: segmentation, apostrophes and underscores,
    /// digits, folding in both normalization forms, case, a compatibility form, punctuation,
    /// and each script the trigram index covers, in runs short and long.
    const PINNED_SAMPLE: &str = "Déjà vu — CAFÉ cafe\u{0301}, don't stop_here 42 ＦＵＬＬ \
                                 日本語のテキスト 日本 한국어입니다 ภาษาไทย ភាសា ພາສາ naïve!";

    /// The fingerprint of [`tokenize_spanned`]'s output for [`PINNED_SAMPLE`], per
    /// [`TOKENIZER_VERSION`]. A version is never re-pinned: a new reading is a new row.
    const PINNED: &[(u32, u64)] = &[(1, 0x6b09_0289_82ca_b661)];

    /// FNV-1a over every token's text, its kind, and its span — stable across builds and
    /// platforms, which a standard-library hasher does not promise.
    fn fingerprint(tokens: &[(Token, core::ops::Range<usize>)]) -> u64 {
        let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
        let mut feed = |bytes: &[u8]| {
            for byte in bytes {
                hash ^= u64::from(*byte);
                hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
            }
        };
        for (token, span) in tokens {
            feed(token.text.as_bytes());
            feed(&[0xff, u8::from(token.trigram)]);
            feed(&(span.start as u64).to_le_bytes());
            feed(&(span.end as u64).to_le_bytes());
        }
        hash
    }

    #[test]
    fn a_change_to_the_reading_of_text_bumps_the_tokenizer_version() {
        // D-80: a stored index read by a different tokenizer degrades silently. The version
        // is what lets the store notice and rebuild, so it must move whenever the output does.
        let actual = fingerprint(&tokenize_spanned(PINNED_SAMPLE));
        let pinned = PINNED
            .iter()
            .find_map(|&(version, print)| (version == TOKENIZER_VERSION).then_some(print));
        assert_eq!(
            pinned,
            Some(actual),
            "the tokenizer's output changed: bump TOKENIZER_VERSION and pin \
             ({}, {actual:#x}) as a new row",
            TOKENIZER_VERSION + u32::from(pinned.is_some()),
        );
    }

    #[test]
    fn hostile_text_does_not_panic_the_tokenizer() {
        for text in [
            "",
            "\u{0000}",
            &"a".repeat(100_000),
            "\u{202E}",
            "🇬🇧🇬🇧",
            "\u{FFFD}",
        ] {
            let _ = tokenize(text);
        }
    }
}
