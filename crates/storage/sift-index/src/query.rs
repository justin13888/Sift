//! FR-20 — structured search operators.
//!
//! The grammar must support **at minimum** sender, recipient, subject, attachment presence,
//! unread state, location, before and after dates, and quoted phrases. FR-21's server-side
//! fallback translates the same operators into what a provider will accept, which is why
//! D-20's phase assignment puts the two together: splitting them would mean specifying the
//! operators twice.

/// One term of a query.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Term {
    /// Free text, matched across every indexed field.
    Word(String),
    /// A quoted phrase. Adjacency matters, which is what makes this different from the
    /// words it contains.
    Phrase(String),
    Sender(String),
    Recipient(String),
    Subject(String),
    HasAttachment(bool),
    Unread(bool),
    /// A folder, by its semantic kind or its display name.
    Location(String),
    /// Milliseconds since the epoch.
    Before(u64),
    After(u64),
    /// A term whose operator this build does not know.
    ///
    /// Kept as free text rather than dropped: `foo:bar` in a subject is something somebody
    /// might genuinely be searching for, and discarding it would silently return the wrong
    /// results rather than none.
    Unknown(String),
}

/// A parsed query.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Query {
    pub terms: Vec<Term>,
}

impl Query {
    /// Parse a query string.
    ///
    /// Never fails. A search box that rejected input would leave the user with no results
    /// and no way to tell why, and FR-19 requires results **as the user types** — most of
    /// which are therefore mid-word and syntactically incomplete by definition.
    #[must_use]
    pub fn parse(input: &str) -> Self {
        Self {
            terms: tokens(input).map(|(_, token)| parse_term(token)).collect(),
        }
    }

    /// Whether the query says anything about relevance.
    ///
    /// D-79: where a query carries no relevance signal, order falls back to D-55's list
    /// order — because ranking a pure-metadata filter by a made-up score would be inventing
    /// an order rather than reporting one.
    #[must_use]
    pub fn carries_a_relevance_signal(&self) -> bool {
        self.terms.iter().any(|t| {
            matches!(
                t,
                Term::Word(_) | Term::Phrase(_) | Term::Subject(_) | Term::Unknown(_)
            )
        })
    }

    /// The terms a server-side search must be able to express — FR-21.
    ///
    /// What an account can delegate is a declared capability; this is what would be asked.
    #[must_use]
    pub fn delegable(&self) -> Vec<&Term> {
        self.terms
            .iter()
            .filter(|t| !matches!(t, Term::Unknown(_)))
            .collect()
    }
}

/// What an operator's value is drawn from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Values {
    /// Any text — a name, an address, a word.
    Text,
    /// Exactly these words, and anything else is not understood.
    OneOf(&'static [&'static str]),
    /// One date, as `YYYY-MM-DD` and nothing else — see [`parse_date`].
    Date,
    /// A folder, by its semantic role or its display name — FR-5.
    Folder,
}

/// What an operator asks about. Two operator names may ask the same thing: `sender:` is
/// `from:` spelled out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Field {
    Sender,
    Recipient,
    Subject,
    Has,
    Is,
    Location,
    Before,
    After,
}

impl Field {
    /// What this field's value is drawn from. The parser accepts exactly these, and the tests
    /// below hold the two together.
    #[must_use]
    pub const fn values(self) -> Values {
        match self {
            Self::Sender | Self::Recipient | Self::Subject => Values::Text,
            Self::Has => Values::OneOf(&["attachment"]),
            Self::Is => Values::OneOf(&["unread", "read"]),
            Self::Location => Values::Folder,
            Self::Before | Self::After => Values::Date,
        }
    }

    /// The field an operator name asks about, in any case.
    #[must_use]
    pub fn named(name: &str) -> Option<Self> {
        OPERATORS
            .iter()
            .find(|o| o.name.eq_ignore_ascii_case(name))
            .map(|o| o.field)
    }
}

/// One operator name the grammar accepts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Operator {
    /// The name, without its colon.
    pub name: &'static str,
    pub field: Field,
    /// Whether this is the name to offer. An alias is accepted where typed and not offered,
    /// because offering two names for one question is noise in a completion list.
    pub canonical: bool,
}

/// FR-20's vocabulary: every operator name the parser accepts, canonical names first in the
/// order a person is likely to reach for them.
///
/// **This is the grammar, not a copy of it.** [`Query::parse`] looks an operator up here, so
/// a shell that completes from this table cannot offer a name the parser would read as text.
pub const OPERATORS: &[Operator] = &[
    Operator {
        name: "from",
        field: Field::Sender,
        canonical: true,
    },
    Operator {
        name: "to",
        field: Field::Recipient,
        canonical: true,
    },
    Operator {
        name: "subject",
        field: Field::Subject,
        canonical: true,
    },
    Operator {
        name: "has",
        field: Field::Has,
        canonical: true,
    },
    Operator {
        name: "is",
        field: Field::Is,
        canonical: true,
    },
    Operator {
        name: "in",
        field: Field::Location,
        canonical: true,
    },
    Operator {
        name: "before",
        field: Field::Before,
        canonical: true,
    },
    Operator {
        name: "after",
        field: Field::After,
        canonical: true,
    },
    Operator {
        name: "sender",
        field: Field::Sender,
        canonical: false,
    },
    Operator {
        name: "recipient",
        field: Field::Recipient,
        canonical: false,
    },
    Operator {
        name: "folder",
        field: Field::Location,
        canonical: false,
    },
];

/// How one token of a query was read — what [`check`] reports.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reading {
    /// A word, searched for everywhere.
    Text,
    /// A quoted phrase.
    Phrase,
    /// An operator and a value it accepts.
    Operator,
    /// An operator with nothing after the colon: a query being typed, searched as the word.
    NeedsValue,
    /// `name:value` where `name` is not an operator, searched as text.
    UnknownOperator,
    /// An operator whose value it does not accept — `is:flagged`, `before:yesterday` —
    /// searched as text.
    UnacceptedValue,
    /// A quote with no closing quote: the words after it are searched as words, not as a
    /// phrase.
    UnclosedQuote,
}

/// One token of a query, where it sits in what was typed, and how it was read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TokenCheck {
    /// Byte offset of the token in the input.
    pub start: usize,
    /// Its length in bytes.
    pub len: usize,
    pub reading: Reading,
    /// For [`Reading::UnknownOperator`], the operator name it is probably a typo of; for
    /// [`Reading::UnacceptedValue`], the accepted value it is probably a typo of. A word of
    /// the grammar, never of prose, so a shell may show it as it is.
    pub suggestion: Option<&'static str>,
}

/// How each token of `input` was read.
///
/// The search itself never fails ([`Query::parse`]), and a term it does not understand is
/// searched as text. That is right for the results and wrong for the person typing: `form:`
/// is a plausible typo for `from:`, and a search that quietly read it as a word looks exactly
/// like one that found nothing. This is the other half — what a shell shows **as the query is
/// typed**, before anything is run.
#[must_use]
pub fn check(input: &str) -> Vec<TokenCheck> {
    tokens(input)
        .map(|(start, token)| {
            let (reading, suggestion) = read(token);
            TokenCheck {
                start,
                len: token.len(),
                reading,
                suggestion,
            }
        })
        .collect()
}

fn read(token: &str) -> (Reading, Option<&'static str>) {
    if token.matches('"').count() % 2 == 1 {
        return (Reading::UnclosedQuote, None);
    }
    match parse_term(token) {
        Term::Phrase(_) => (Reading::Phrase, None),
        Term::Word(_) => match token.split_once(':') {
            Some((name, _)) if Field::named(name).is_some() => (Reading::NeedsValue, None),
            _ => (Reading::Text, None),
        },
        Term::Unknown(_) => {
            let (name, value) = token.split_once(':').unwrap_or((token, ""));
            match Field::named(name) {
                Some(field) => {
                    let suggestion = match field.values() {
                        Values::OneOf(values) => {
                            nearest(value.trim_matches('"'), values.iter().copied())
                        }
                        _ => None,
                    };
                    (Reading::UnacceptedValue, suggestion)
                }
                None => (
                    Reading::UnknownOperator,
                    nearest(name, OPERATORS.iter().map(|o| o.name)),
                ),
            }
        }
        _ => (Reading::Operator, None),
    }
}

/// The candidate `typed` is most plausibly a typo of: one that starts with it, or failing
/// that one within two edits of it. `None` where nothing is that close, because a far-fetched
/// suggestion is worse than none.
fn nearest(
    typed: &str,
    candidates: impl Iterator<Item = &'static str> + Clone,
) -> Option<&'static str> {
    let typed = typed.to_ascii_lowercase();
    if typed.is_empty() {
        return None;
    }
    if let Some(found) = candidates.clone().find(|c| c.starts_with(&typed)) {
        return Some(found);
    }
    candidates
        .map(|c| (edits(&typed, c), c))
        .filter(|(d, _)| *d <= 2)
        .min_by_key(|(d, _)| *d)
        .map(|(_, c)| c)
}

/// Optimal-string-alignment distance: insertions, deletions, substitutions and adjacent
/// transpositions — `form` is one edit from `from`, which is the typo this is for.
fn edits(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let mut d = vec![vec![0usize; b.len() + 1]; a.len() + 1];
    for (i, row) in d.iter_mut().enumerate() {
        row[0] = i;
    }
    for (j, cell) in d[0].iter_mut().enumerate() {
        *cell = j;
    }
    for i in 1..=a.len() {
        for j in 1..=b.len() {
            let cost = usize::from(a[i - 1] != b[j - 1]);
            let mut best = (d[i - 1][j] + 1)
                .min(d[i][j - 1] + 1)
                .min(d[i - 1][j - 1] + cost);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                best = best.min(d[i - 2][j - 2] + 1);
            }
            d[i][j] = best;
        }
    }
    d[a.len()][b.len()]
}

/// One column of the store's full-text table — D-81's fields, one per column.
///
/// A column rather than one concatenated field, because FR-20's operators address fields
/// (`from:` searches the sender and nothing else) and D-79 ranks on which field matched.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Column {
    Subject,
    Sender,
    Recipients,
    /// The provider's preview of the body, which arrives with the envelope. Indexed at ingest
    /// so that a message nobody has opened is still findable by the words its preview shows.
    Snippet,
    /// Extracted text, at first fetch — D-81.
    Body,
    /// Attachment filenames, at first fetch, which is when the structure naming them arrives.
    Attachments,
}

impl Column {
    /// Every column, in the table's order.
    pub const ALL: &'static [Self] = &[
        Self::Subject,
        Self::Sender,
        Self::Recipients,
        Self::Snippet,
        Self::Body,
        Self::Attachments,
    ];

    /// The column's name in the table.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Subject => "subject",
            Self::Sender => "sender",
            Self::Recipients => "recipients",
            Self::Snippet => "snippet",
            Self::Body => "body",
            Self::Attachments => "attachments",
        }
    }
}

/// What a text-bearing term asks the index for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TextScope<'a> {
    /// The text, exactly as the query carries it. The index's own tokenizer reads it, so the
    /// query and the documents it is matched against are tokenized by the same code.
    pub text: &'a str,
    pub columns: &'static [Column],
    /// Whether the last token may be the start of a longer one.
    ///
    /// True for everything but a quoted phrase: FR-19 searches **as the user types**, so the
    /// last word of most queries is a word being typed, and a search for `quar` that found
    /// nothing until `quarterly` was complete would be a search box that did not work.
    pub prefix: bool,
}

impl Term {
    /// The text this term is matched against and the columns it searches, or `None` for a
    /// term that is a predicate on the message rather than a question for the index.
    #[must_use]
    pub fn text_scope(&self) -> Option<TextScope<'_>> {
        let scope = |text, columns, prefix| {
            Some(TextScope {
                text,
                columns,
                prefix,
            })
        };
        match self {
            // An unknown operator is text, matched everywhere rather than dropped.
            Self::Word(t) | Self::Unknown(t) => scope(t, Column::ALL, true),
            // A quoted phrase is complete by construction: the closing quote says so.
            Self::Phrase(t) => scope(t, Column::ALL, false),
            Self::Sender(t) => scope(t, &[Column::Sender], true),
            Self::Recipient(t) => scope(t, &[Column::Recipients], true),
            Self::Subject(t) => scope(t, &[Column::Subject], true),
            Self::HasAttachment(_)
            | Self::Unread(_)
            | Self::Location(_)
            | Self::Before(_)
            | Self::After(_) => None,
        }
    }
}

impl TextScope<'_> {
    /// Whether the text holds anything the tokenizer keeps.
    ///
    /// A term of punctuation alone asks nothing of the index, and is satisfied rather than
    /// unsatisfiable: `from:` followed by a stray character mid-typing should not empty the
    /// result list.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        crate::ingest::tokenize(self.text).is_empty()
    }

    /// The match expression for this scope over `columns`, which must be a subset of the
    /// scope's own.
    ///
    /// The text is quoted as one phrase, so nothing a person types can be read as the
    /// index's own query syntax: a `-`, an `OR`, a `NEAR` or a bracket in a search is text.
    /// The one character that means something inside the quotes is the quote itself, and it
    /// is doubled, which is the syntax's own escape.
    ///
    /// Every column is asked for by naming none. The index does not notice that a list names
    /// them all, and would copy every entry it reads to leave nothing out (#380).
    #[must_use]
    pub fn expression(&self, columns: &[Column]) -> String {
        let text = self.text.replace('"', "\"\"");
        let prefix = if self.prefix { "*" } else { "" };
        if columns == Column::ALL {
            return format!("\"{text}\"{prefix}");
        }
        let names: Vec<&str> = columns.iter().map(|c| c.name()).collect();
        format!("{{{}}} : \"{text}\"{prefix}", names.join(" "))
    }
}

/// Take one token, keeping a quoted phrase together.
///
/// The token is a slice of the input rather than a copy, so [`check`] can say where in what
/// was typed each one sits.
fn take_token(input: &str) -> (&str, &str) {
    let mut in_quotes = false;
    for (i, c) in input.char_indices() {
        match c {
            '"' => in_quotes = !in_quotes,
            c if c.is_whitespace() && !in_quotes => return (&input[..i], &input[i..]),
            _ => {}
        }
    }
    (input, "")
}

/// Every token of `input`, with its byte offset — the one tokenizer [`Query::parse`] and
/// [`check`] share, so the two can never disagree about where a token ends.
fn tokens(input: &str) -> impl Iterator<Item = (usize, &str)> {
    let mut rest = input;
    core::iter::from_fn(move || {
        let trimmed = rest.trim_start();
        if trimmed.is_empty() {
            return None;
        }
        let start = input.len() - trimmed.len();
        let (token, remainder) = take_token(trimmed);
        rest = remainder;
        Some((start, token))
    })
}

fn parse_term(token: &str) -> Term {
    if let Some(phrase) = token.strip_prefix('"').and_then(|t| t.strip_suffix('"')) {
        return Term::Phrase(phrase.to_owned());
    }
    let Some((operator, value)) = token.split_once(':') else {
        return Term::Word(token.to_ascii_lowercase());
    };
    let value = value.trim_matches('"');
    if value.is_empty() {
        // `from:` with nothing after it is a query being typed, not an error.
        return Term::Word(token.to_ascii_lowercase());
    }
    let unknown = || Term::Unknown(token.to_owned());
    let Some(field) = Field::named(operator) else {
        return unknown();
    };
    match field {
        Field::Sender => Term::Sender(value.to_ascii_lowercase()),
        Field::Recipient => Term::Recipient(value.to_ascii_lowercase()),
        Field::Subject => Term::Subject(value.to_ascii_lowercase()),
        Field::Has if value.eq_ignore_ascii_case("attachment") => Term::HasAttachment(true),
        Field::Is if value.eq_ignore_ascii_case("unread") => Term::Unread(true),
        Field::Is if value.eq_ignore_ascii_case("read") => Term::Unread(false),
        Field::Has | Field::Is => unknown(),
        Field::Location => Term::Location(value.to_ascii_lowercase()),
        Field::Before => parse_date(value).map_or_else(unknown, Term::Before),
        Field::After => parse_date(value).map_or_else(unknown, Term::After),
    }
}

/// `YYYY-MM-DD`, as milliseconds since the epoch.
///
/// Deliberately one format. A search box that accepted several would have to guess between
/// them, and guessing wrong about a date silently returns the wrong messages.
fn parse_date(value: &str) -> Option<u64> {
    let mut parts = value.split('-');
    let year: i64 = parts.next()?.parse().ok()?;
    let month: i64 = parts.next()?.parse().ok()?;
    let day: i64 = parts.next()?.parse().ok()?;
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    // Days from the civil epoch — Howard Hinnant's algorithm, which is exact and needs no
    // calendar library.
    let y = if month <= 2 { year - 1 } else { year };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    u64::try_from(days * 86_400_000).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_operator_fr20_names_is_supported() {
        let q = Query::parse(
            "from:a@b.test to:c@d.test subject:report has:attachment is:unread \
             in:inbox before:2026-01-01 after:2025-01-01 \"exact phrase\" loose",
        );
        let has = |m: fn(&Term) -> bool| q.terms.iter().any(m);
        assert!(has(|t| matches!(t, Term::Sender(_))));
        assert!(has(|t| matches!(t, Term::Recipient(_))));
        assert!(has(|t| matches!(t, Term::Subject(_))));
        assert!(has(|t| matches!(t, Term::HasAttachment(true))));
        assert!(has(|t| matches!(t, Term::Unread(true))));
        assert!(has(|t| matches!(t, Term::Location(_))));
        assert!(has(|t| matches!(t, Term::Before(_))));
        assert!(has(|t| matches!(t, Term::After(_))));
        assert!(has(|t| matches!(t, Term::Phrase(_))));
        assert!(has(|t| matches!(t, Term::Word(_))));
    }

    #[test]
    fn a_quoted_phrase_survives_its_spaces() {
        let q = Query::parse("\"quarterly report\"");
        assert_eq!(q.terms, vec![Term::Phrase("quarterly report".into())]);
    }

    #[test]
    fn a_half_typed_query_parses_rather_than_failing() {
        // FR-19 requires results **as the user types**, so most queries this sees are
        // syntactically incomplete by definition. Rejecting them would leave the user with
        // no results and no way to tell why.
        for input in ["from:", "\"unterminated", "subject", ":", "  ", "from:a@"] {
            let _ = Query::parse(input);
        }
    }

    #[test]
    fn an_unknown_operator_stays_searchable_as_text() {
        // `foo:bar` in a subject is something somebody might genuinely be looking for, and
        // discarding it would return the wrong results rather than none.
        let q = Query::parse("ticket:12345");
        assert_eq!(q.terms, vec![Term::Unknown("ticket:12345".into())]);
        assert!(q.carries_a_relevance_signal());
    }

    #[test]
    fn a_pure_metadata_filter_carries_no_relevance_signal() {
        // D-79: ranking a metadata filter by a made-up score would be inventing an order
        // rather than reporting one, so it falls back to D-55's list order.
        assert!(!Query::parse("is:unread has:attachment in:inbox").carries_a_relevance_signal());
        assert!(Query::parse("is:unread invoice").carries_a_relevance_signal());
    }

    #[test]
    fn dates_convert_to_the_epoch_correctly() {
        assert_eq!(parse_date("1970-01-01"), Some(0));
        assert_eq!(parse_date("2000-01-01"), Some(946_684_800_000));
        assert_eq!(parse_date("2026-01-01"), Some(1_767_225_600_000));
    }

    #[test]
    fn a_malformed_date_becomes_an_unknown_term_rather_than_a_wrong_one() {
        // Guessing wrong about a date silently returns the wrong messages, which is worse
        // than not understanding it.
        for input in ["before:notadate", "after:2026-13-01", "before:2026-01-99"] {
            let q = Query::parse(input);
            assert!(
                matches!(q.terms[0], Term::Unknown(_)),
                "{input} -> {:?}",
                q.terms[0]
            );
        }
    }

    #[test]
    fn nothing_typed_can_reach_the_index_query_syntax() {
        // A person's `-`, `OR`, `NEAR(` or `*` is text, and a stray quote cannot close the
        // phrase early and open a second clause.
        let q = Query::parse("from:a\"b");
        let scope = q.terms[0].text_scope().unwrap();
        assert_eq!(scope.expression(scope.columns), "{sender} : \"a\"\"b\"*");

        let phrase = Term::Phrase("x OR y NEAR(z)".into());
        let scope = phrase.text_scope().unwrap();
        assert_eq!(
            scope.expression(&[Column::Body]),
            "{body} : \"x OR y NEAR(z)\""
        );
        // Every column is asked for by naming none (#380), and the text is still quoted.
        assert_eq!(scope.expression(scope.columns), "\"x OR y NEAR(z)\"");
    }

    #[test]
    fn each_operator_searches_only_its_own_field() {
        let columns = |input: &str| Query::parse(input).terms[0].text_scope().unwrap().columns;
        assert_eq!(columns("from:alice"), &[Column::Sender]);
        assert_eq!(columns("to:bob"), &[Column::Recipients]);
        assert_eq!(columns("subject:report"), &[Column::Subject]);
        assert_eq!(columns("invoice"), Column::ALL);
        assert!(Query::parse("is:unread").terms[0].text_scope().is_none());
    }

    #[test]
    fn punctuation_alone_asks_nothing_of_the_index() {
        assert!(Term::Word("--".into()).text_scope().unwrap().is_empty());
        assert!(!Term::Word("a".into()).text_scope().unwrap().is_empty());
    }

    #[test]
    fn everything_but_an_unknown_term_can_be_delegated() {
        let q = Query::parse("from:a@b.test ticket:1 invoice");
        assert_eq!(q.delegable().len(), 2);
    }

    #[test]
    fn every_value_the_vocabulary_offers_is_one_the_parser_accepts() {
        // A completion list that offered a word the parser then read as text would be the
        // confusion this table exists to remove.
        for op in OPERATORS {
            let samples: Vec<String> = match op.field.values() {
                Values::Text => vec!["alice".into()],
                Values::OneOf(values) => values.iter().map(|v| (*v).to_owned()).collect(),
                Values::Date => vec!["2026-01-01".into()],
                Values::Folder => vec!["inbox".into(), "\"Project X\"".into()],
            };
            for value in samples {
                let token = format!("{}:{value}", op.name);
                let q = Query::parse(&token);
                assert!(
                    !matches!(q.terms[0], Term::Unknown(_) | Term::Word(_)),
                    "{token} -> {:?}",
                    q.terms[0]
                );
                assert_eq!(check(&token)[0].reading, Reading::Operator, "{token}");
            }
        }
    }

    #[test]
    fn every_canonical_name_is_offered_once_and_every_field_has_one() {
        let canonical: Vec<_> = OPERATORS.iter().filter(|o| o.canonical).collect();
        for op in OPERATORS {
            assert_eq!(
                canonical.iter().filter(|c| c.field == op.field).count(),
                1,
                "{:?}",
                op.field
            );
        }
    }

    #[test]
    fn the_check_says_where_each_token_is_and_how_it_was_read() {
        let input = "  form:alice is:flagged \"q r\" from: before:2026-1-x invoice in:\"A B\"";
        let found = check(input);
        let at = |t: &TokenCheck| &input[t.start..t.start + t.len];
        let read: Vec<_> = found
            .iter()
            .map(|t| (at(t), t.reading, t.suggestion))
            .collect();
        assert_eq!(
            read,
            vec![
                ("form:alice", Reading::UnknownOperator, Some("from")),
                ("is:flagged", Reading::UnacceptedValue, None),
                ("\"q r\"", Reading::Phrase, None),
                ("from:", Reading::NeedsValue, None),
                ("before:2026-1-x", Reading::UnacceptedValue, None),
                ("invoice", Reading::Text, None),
                ("in:\"A B\"", Reading::Operator, None),
            ]
        );
    }

    #[test]
    fn a_near_miss_is_suggested_and_a_far_one_is_not() {
        assert_eq!(check("subjcet:x")[0].suggestion, Some("subject"));
        assert_eq!(check("is:unrea")[0].suggestion, Some("unread"));
        assert_eq!(check("is:unraed")[0].suggestion, Some("unread"));
        assert_eq!(check("has:attachments")[0].suggestion, Some("attachment"));
        assert_eq!(check("ticket:1")[0].suggestion, None);
        assert_eq!(check("ticket:1")[0].reading, Reading::UnknownOperator);
    }

    #[test]
    fn an_unclosed_quote_is_reported_rather_than_read_as_a_phrase() {
        let found = check("\"quarterly report");
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].reading, Reading::UnclosedQuote);
    }

    #[test]
    fn operator_names_are_case_blind_like_the_parser() {
        assert_eq!(check("FROM:alice")[0].reading, Reading::Operator);
        assert_eq!(check("Is:Unread")[0].reading, Reading::Operator);
        assert!(matches!(
            Query::parse("Is:Unread").terms[0],
            Term::Unread(true)
        ));
    }

    #[test]
    fn the_tokenizer_offsets_survive_multibyte_text() {
        let input = "café  is:unread";
        let found = check(input);
        assert_eq!(
            &input[found[1].start..found[1].start + found[1].len],
            "is:unread"
        );
    }
}
