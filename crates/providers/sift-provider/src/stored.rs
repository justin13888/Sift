//! D-127 — D-12's capability set, as an account's store keeps it between runs.
//!
//! # Why it is stored at all
//!
//! An account restored at launch has no adapter until it reconnects. It is planned against
//! all the same: the palette is drawn, a selection resolves its affordances, and a search is
//! planned. The set it plans against in that gap is the one its adapter declared last time,
//! kept in the account's own store.
//!
//! # The form, and the rules it keeps
//!
//! One header line, then one `row=value` line per row. Text, because the set is open: the
//! provider model's growth rules are easier to keep in a format where a row is a line.
//!
//! - **Rule 1, an absent row is unsupported.** Decoding starts from [`Capabilities::undeclared`]
//!   and overwrites only the rows present. A set written by an older build, before a row
//!   existed, declines that row.
//! - **Rule 2, an unrecognised row is kept.** A row this build does not know, or a value it
//!   does not know for a row it does, goes into [`Capabilities::unrecognised`] and is written
//!   back unchanged. An unknown value never resets the row. A later build that writes a new
//!   value finds its own line again, after the row's known value, and reads it.
//! - **Rule 4, a magnitude is never "unsupported".** An absent magnitude is
//!   [`Magnitude::Unknown`], which plans at the conservative value.

use crate::capability::{
    ArchiveSemantics, AttachmentPresence, AuthenticationVerdict, Capabilities, DeltaMechanism,
    IdStability, JunkReporting, LocationCardinality, Magnitude, MagnitudeSource, PushMechanism,
    ServerSearch, SnippetSource, TagHierarchy, TagIdentity, TagSupport, ThreadOperations,
    TrashSemantics, Unrecognised,
};

/// The first line of a stored set, and its version.
///
/// Builds 0.1.0 to 0.1.2 wrote the account's kind into the same column, never a set. The
/// header tells the two apart: what does not start with it is not a set, and is not guessed
/// at.
const HEADER: &str = "capabilities/1";

/// A closed set of values with stable spellings. The spellings are stored, so they are
/// never renamed. A new value is a new spelling, under rule 3.
trait Spelled: Copy + PartialEq + 'static {
    const SPELLINGS: &'static [(Self, &'static str)];

    fn spelling(self) -> &'static str {
        Self::SPELLINGS
            .iter()
            .find_map(|(v, s)| (*v == self).then_some(*s))
            .unwrap_or_else(|| unreachable!("every value has a spelling"))
    }

    fn spelled(text: &str) -> Option<Self> {
        Self::SPELLINGS
            .iter()
            .find_map(|(v, s)| (*s == text).then_some(*v))
    }
}

impl Spelled for LocationCardinality {
    const SPELLINGS: &'static [(Self, &'static str)] = &[
        (Self::ExactlyOne, "exactly-one"),
        (Self::OneOrMore, "one-or-more"),
    ];
}

impl Spelled for TagSupport {
    const SPELLINGS: &'static [(Self, &'static str)] = &[
        (Self::None, "none"),
        (Self::ReadOnly, "read-only"),
        (Self::ReadWrite, "read-write"),
    ];
}

impl Spelled for TagIdentity {
    const SPELLINGS: &'static [(Self, &'static str)] = &[
        (Self::Exact, "exact"),
        (Self::CaseInsensitive, "case-insensitive"),
        (Self::Undeclared, "undeclared"),
    ];
}

impl Spelled for ArchiveSemantics {
    const SPELLINGS: &'static [(Self, &'static str)] = &[
        (Self::RemoveFromInbox, "remove-from-inbox"),
        (Self::MoveToSpecialUse, "move-to-special-use"),
        (Self::None, "none"),
    ];
}

impl Spelled for TrashSemantics {
    const SPELLINGS: &'static [(Self, &'static str)] = &[
        (Self::MoveToTrash, "move-to-trash"),
        (Self::FlagAndExpunge, "flag-and-expunge"),
    ];
}

impl Spelled for ThreadOperations {
    const SPELLINGS: &'static [(Self, &'static str)] = &[
        (Self::Native, "native"),
        (Self::ClientFanOut, "client-fan-out"),
    ];
}

impl Spelled for JunkReporting {
    const SPELLINGS: &'static [(Self, &'static str)] = &[
        (Self::NativeReport, "native-report"),
        (Self::FolderMoveOnly, "folder-move-only"),
        (Self::None, "none"),
    ];
}

impl Spelled for DeltaMechanism {
    const SPELLINGS: &'static [(Self, &'static str)] = &[
        (Self::HistoryCursor, "history-cursor"),
        (Self::DeltaLink, "delta-link"),
        (Self::ChangesQuery, "changes-query"),
        (Self::ModSeqResync, "modseq-resync"),
        (Self::FullScan, "full-scan"),
    ];
}

impl Spelled for PushMechanism {
    const SPELLINGS: &'static [(Self, &'static str)] = &[
        (Self::EventStream, "event-stream"),
        (Self::NotifyManyOverOne, "notify-many-over-one"),
        (Self::IdleOnePerConnection, "idle-one-per-connection"),
        (Self::PollOnly, "poll-only"),
    ];
}

impl Spelled for IdStability {
    const SPELLINGS: &'static [(Self, &'static str)] = &[
        (Self::StableGlobally, "stable-globally"),
        (Self::StablePerFolder, "stable-per-folder"),
        (Self::UnstableOnMove, "unstable-on-move"),
    ];
}

impl Spelled for SnippetSource {
    const SPELLINGS: &'static [(Self, &'static str)] = &[
        (Self::ProviderSupplied, "provider-supplied"),
        (Self::ClientDerived, "client-derived"),
        (Self::None, "none"),
    ];
}

impl Spelled for AuthenticationVerdict {
    const SPELLINGS: &'static [(Self, &'static str)] = &[
        (Self::WithEnvelope, "with-envelope"),
        (Self::PerMessage, "per-message"),
        (Self::None, "none"),
    ];
}

impl Spelled for AttachmentPresence {
    const SPELLINGS: &'static [(Self, &'static str)] = &[
        (Self::WithEnvelope, "with-envelope"),
        (Self::WithBody, "with-body"),
    ];
}

impl Spelled for MagnitudeSource {
    const SPELLINGS: &'static [(Self, &'static str)] = &[
        (Self::Published, "published"),
        (Self::Measured, "measured"),
        (Self::ConservativeDefault, "conservative-default"),
    ];
}

/// The server-search flags, by the operator each one answers for.
const SEARCH_FLAGS: &[&str] = &[
    "text",
    "phrase",
    "sender",
    "recipient",
    "subject",
    "attachment",
    "unread",
    "location",
    "dates",
];

fn search_flag<'a>(search: &'a mut ServerSearch, flag: &str) -> Option<&'a mut bool> {
    Some(match flag {
        "text" => &mut search.text,
        "phrase" => &mut search.phrase,
        "sender" => &mut search.sender,
        "recipient" => &mut search.recipient,
        "subject" => &mut search.subject,
        "attachment" => &mut search.attachment,
        "unread" => &mut search.unread,
        "location" => &mut search.location,
        "dates" => &mut search.dates,
        _ => return None,
    })
}

/// `flat`, or `separated:` and the one character that nests a tag (#341). A separator that
/// would break the line form is written as `flat`: the account loses the nesting, never the
/// rest of its set. No adapter declares one.
fn hierarchy(h: TagHierarchy) -> String {
    match h {
        TagHierarchy::Separated(c) if !c.is_control() => format!("separated:{c}"),
        TagHierarchy::Flat | TagHierarchy::Separated(_) => "flat".to_owned(),
    }
}

fn parse_hierarchy(text: &str) -> Option<TagHierarchy> {
    if text == "flat" {
        return Some(TagHierarchy::Flat);
    }
    let mut chars = text.strip_prefix("separated:")?.chars();
    match (chars.next(), chars.next()) {
        (Some(c), None) if !c.is_control() => Some(TagHierarchy::Separated(c)),
        _ => None,
    }
}

fn magnitude(m: Magnitude) -> String {
    match m {
        Magnitude::Unknown => "unknown".to_owned(),
        Magnitude::Known { value, source } => format!("{value}/{}", source.spelling()),
    }
}

fn parse_magnitude(text: &str) -> Option<Magnitude> {
    if text == "unknown" {
        return Some(Magnitude::Unknown);
    }
    let (value, source) = text.split_once('/')?;
    Some(Magnitude::Known {
        value: value.parse().ok()?,
        source: MagnitudeSource::spelled(source)?,
    })
}

/// Set `slot` from `value` where the value is known. An unknown value leaves the row as it
/// was, and says so.
fn set<T: Spelled>(slot: &mut T, value: &str) -> bool {
    T::spelled(value).map(|v| *slot = v).is_some()
}

impl Capabilities {
    /// The set an account plans against when nothing it declared can be read.
    ///
    /// **Every row at its most conservative.** Rule 1 reads an absent row as unsupported, so
    /// a set with no rows at all declines everything a row can decline: no tags, no junk
    /// affordance, no permanent delete, no server search, no per-message verdict. A semantic
    /// row takes the value that assumes least. A location is exactly one, identifiers do not
    /// survive a move, a thread is fanned out, and there is no efficient delta. Each
    /// magnitude is unknown, which plans at the conservative value (rule 4).
    ///
    /// This is what an account added before its set was stored plans against, from launch
    /// until its first reconnect replaces it with what its adapter declares. Archive and
    /// trash stay available, as they are on every account. Everything that depends on a
    /// declaration waits for that reconnect.
    #[must_use]
    pub const fn undeclared() -> Self {
        Self {
            location_cardinality: LocationCardinality::ExactlyOne,
            tag_support: TagSupport::None,
            tag_hierarchy: TagHierarchy::Flat,
            tag_identity: TagIdentity::Undeclared,
            archive: ArchiveSemantics::MoveToSpecialUse,
            trash: TrashSemantics::MoveToTrash,
            permanent_delete: false,
            thread_operations: ThreadOperations::ClientFanOut,
            junk_reporting: JunkReporting::None,
            delta: DeltaMechanism::FullScan,
            push: PushMechanism::PollOnly,
            id_stability: IdStability::UnstableOnMove,
            server_search: ServerSearch::NONE,
            max_fetch_batch_size: Magnitude::Unknown,
            max_mutation_batch_size: Magnitude::Unknown,
            request_budget: Magnitude::Unknown,
            snippet_source: SnippetSource::None,
            authentication_verdict: AuthenticationVerdict::None,
            attachment_presence: AttachmentPresence::WithBody,
            unrecognised: Vec::new(),
        }
    }

    /// The set as an account's store keeps it. See the module documentation.
    ///
    /// An unrecognised row whose name or value would break the line form, by carrying a line
    /// break or an `=` in its name, is not written. No adapter declares one.
    #[must_use]
    pub fn encode(&self) -> String {
        let flags: Vec<&str> = SEARCH_FLAGS
            .iter()
            .copied()
            .filter(|flag| {
                let mut search = self.server_search;
                search_flag(&mut search, flag).is_some_and(|on| *on)
            })
            .collect();
        let mut out = format!(
            "{HEADER}\n\
             location_cardinality={}\n\
             tag_support={}\n\
             tag_hierarchy={}\n\
             tag_identity={}\n\
             archive={}\n\
             trash={}\n\
             permanent_delete={}\n\
             thread_operations={}\n\
             junk_reporting={}\n\
             delta={}\n\
             push={}\n\
             id_stability={}\n\
             server_search={}\n\
             max_fetch_batch_size={}\n\
             max_mutation_batch_size={}\n\
             request_budget={}\n\
             snippet_source={}\n\
             authentication_verdict={}\n\
             attachment_presence={}\n",
            self.location_cardinality.spelling(),
            self.tag_support.spelling(),
            hierarchy(self.tag_hierarchy),
            self.tag_identity.spelling(),
            self.archive.spelling(),
            self.trash.spelling(),
            self.permanent_delete,
            self.thread_operations.spelling(),
            self.junk_reporting.spelling(),
            self.delta.spelling(),
            self.push.spelling(),
            self.id_stability.spelling(),
            flags.join(","),
            magnitude(self.max_fetch_batch_size),
            magnitude(self.max_mutation_batch_size),
            magnitude(self.request_budget),
            self.snippet_source.spelling(),
            self.authentication_verdict.spelling(),
            self.attachment_presence.spelling(),
        );
        for Unrecognised { row, value } in &self.unrecognised {
            if row.contains(['=', '\n']) || value.contains('\n') {
                continue;
            }
            out.push_str(row);
            out.push('=');
            out.push_str(value);
            out.push('\n');
        }
        out
    }

    /// A stored set, read back. `None` where `text` is not one, such as a kind string an
    /// earlier build wrote in its place. Rows are read under rules 1 and 2. See the module
    /// documentation.
    #[must_use]
    pub fn decode(text: &str) -> Option<Self> {
        let mut lines = text.lines();
        if lines.next()? != HEADER {
            return None;
        }
        let mut caps = Self::undeclared();
        for line in lines.filter(|l| !l.is_empty()) {
            let (row, value) = line.split_once('=').unwrap_or((line, ""));
            let known = match row {
                "location_cardinality" => set(&mut caps.location_cardinality, value),
                "tag_support" => set(&mut caps.tag_support, value),
                "tag_hierarchy" => parse_hierarchy(value)
                    .map(|h| caps.tag_hierarchy = h)
                    .is_some(),
                "tag_identity" => set(&mut caps.tag_identity, value),
                "archive" => set(&mut caps.archive, value),
                "trash" => set(&mut caps.trash, value),
                "permanent_delete" => value.parse().map(|v| caps.permanent_delete = v).is_ok(),
                "thread_operations" => set(&mut caps.thread_operations, value),
                "junk_reporting" => set(&mut caps.junk_reporting, value),
                "delta" => set(&mut caps.delta, value),
                "push" => set(&mut caps.push, value),
                "id_stability" => set(&mut caps.id_stability, value),
                "server_search" => {
                    // Flags are added to what is already set, never reset, so an unknown flag
                    // that was kept and written back cannot turn the known flags off.
                    for flag in value.split(',').filter(|f| !f.is_empty()) {
                        match search_flag(&mut caps.server_search, flag) {
                            Some(on) => *on = true,
                            None => caps.unrecognised.push(Unrecognised {
                                row: row.to_owned(),
                                value: flag.to_owned(),
                            }),
                        }
                    }
                    true
                }
                "max_fetch_batch_size" => parse_magnitude(value)
                    .map(|m| caps.max_fetch_batch_size = m)
                    .is_some(),
                "max_mutation_batch_size" => parse_magnitude(value)
                    .map(|m| caps.max_mutation_batch_size = m)
                    .is_some(),
                // The one row builds up to 0.1.3 wrote for both. It was the minimum over the
                // two, so it bounds each; it is read into both and written back as the two.
                "max_batch_size" => parse_magnitude(value)
                    .map(|m| {
                        caps.max_fetch_batch_size = m;
                        caps.max_mutation_batch_size = m;
                    })
                    .is_some(),
                "request_budget" => parse_magnitude(value)
                    .map(|m| caps.request_budget = m)
                    .is_some(),
                "snippet_source" => set(&mut caps.snippet_source, value),
                "authentication_verdict" => set(&mut caps.authentication_verdict, value),
                "attachment_presence" => set(&mut caps.attachment_presence, value),
                _ => false,
            };
            if !known {
                caps.unrecognised.push(Unrecognised {
                    row: row.to_owned(),
                    value: value.to_owned(),
                });
            }
        }
        Some(caps)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn every_row_away_from_undeclared() -> Capabilities {
        Capabilities {
            location_cardinality: LocationCardinality::OneOrMore,
            tag_support: TagSupport::ReadWrite,
            tag_hierarchy: TagHierarchy::Separated('/'),
            tag_identity: TagIdentity::CaseInsensitive,
            archive: ArchiveSemantics::RemoveFromInbox,
            trash: TrashSemantics::FlagAndExpunge,
            permanent_delete: true,
            thread_operations: ThreadOperations::Native,
            junk_reporting: JunkReporting::FolderMoveOnly,
            delta: DeltaMechanism::HistoryCursor,
            push: PushMechanism::IdleOnePerConnection,
            id_stability: IdStability::StablePerFolder,
            server_search: ServerSearch {
                location: false,
                ..ServerSearch::ALL
            },
            max_fetch_batch_size: Magnitude::Known {
                value: 50,
                source: MagnitudeSource::Published,
            },
            max_mutation_batch_size: Magnitude::Known {
                value: 1000,
                source: MagnitudeSource::Measured,
            },
            request_budget: Magnitude::Known {
                value: 7,
                source: MagnitudeSource::ConservativeDefault,
            },
            snippet_source: SnippetSource::ClientDerived,
            authentication_verdict: AuthenticationVerdict::WithEnvelope,
            attachment_presence: AttachmentPresence::WithEnvelope,
            unrecognised: vec![Unrecognised {
                row: "from_a_later_build".into(),
                value: "yes=really".into(),
            }],
        }
    }

    #[test]
    fn a_set_reads_back_as_it_was_written() {
        let caps = every_row_away_from_undeclared();
        assert_eq!(Capabilities::decode(&caps.encode()), Some(caps));
        let none = Capabilities::undeclared();
        assert_eq!(Capabilities::decode(&none.encode()), Some(none));
    }

    #[test]
    fn every_spelling_is_distinct_within_its_row() {
        fn distinct<T: Spelled>() {
            let mut seen: Vec<&str> = T::SPELLINGS.iter().map(|(_, s)| *s).collect();
            seen.sort_unstable();
            seen.dedup();
            assert_eq!(seen.len(), T::SPELLINGS.len());
        }
        distinct::<LocationCardinality>();
        distinct::<TagSupport>();
        distinct::<TagIdentity>();
        distinct::<ArchiveSemantics>();
        distinct::<TrashSemantics>();
        distinct::<ThreadOperations>();
        distinct::<JunkReporting>();
        distinct::<DeltaMechanism>();
        distinct::<PushMechanism>();
        distinct::<IdStability>();
        distinct::<SnippetSource>();
        distinct::<AuthenticationVerdict>();
        distinct::<AttachmentPresence>();
        distinct::<MagnitudeSource>();
    }

    #[test]
    fn a_tag_hierarchy_reads_back_and_a_malformed_one_is_kept_unread() {
        for separator in ['/', '.', '=', ':', '\u{2215}'] {
            let mut caps = Capabilities::undeclared();
            caps.tag_hierarchy = TagHierarchy::Separated(separator);
            assert_eq!(
                Capabilities::decode(&caps.encode()),
                Some(caps),
                "{separator:?}"
            );
        }
        // A line break cannot be written, so it is written as no nesting at all.
        let mut caps = Capabilities::undeclared();
        caps.tag_hierarchy = TagHierarchy::Separated('\n');
        let read = Capabilities::decode(&caps.encode()).expect("a set");
        assert_eq!(read.tag_hierarchy, TagHierarchy::Flat);
        // Rule 2: a value this build cannot read leaves the row flat and is kept.
        for value in ["separated:", "separated://", "nested-somehow"] {
            let text = format!("{HEADER}\ntag_hierarchy={value}\n");
            let caps = Capabilities::decode(&text).expect("a set");
            assert_eq!(caps.tag_hierarchy, TagHierarchy::Flat, "{value}");
            assert_eq!(caps.unrecognised.len(), 1, "{value}");
        }
    }

    #[test]
    fn what_an_earlier_build_stored_in_its_place_is_not_a_set() {
        // 0.1.0 to 0.1.2 wrote the account's kind here. It is not read as anything.
        for legacy in ["provider", "replayed", "rich", "some-kind", ""] {
            assert_eq!(Capabilities::decode(legacy), None, "{legacy:?}");
        }
    }

    #[test]
    fn an_absent_row_is_unsupported() {
        // Rule 1: a set with only a header declines everything.
        let caps = Capabilities::decode(HEADER).expect("a set");
        assert_eq!(caps, Capabilities::undeclared());
        assert!(!caps.offers_tags());
        assert!(!caps.offers_junk_report() && !caps.offers_junk_move());
        assert!(!caps.permanent_delete);
        assert!(!caps.server_search.offered());
        assert!(!caps.reads_verdict_per_message());
        assert!(!caps.records_attachments_at_ingest());
        assert!(!caps.identifier_survives_a_move());
        assert_eq!(caps.fetch_batch_size(), Capabilities::CONSERVATIVE_BATCH);
        assert_eq!(caps.mutation_batch_size(), Capabilities::CONSERVATIVE_BATCH);
    }

    #[test]
    fn the_single_batch_row_an_earlier_build_wrote_bounds_both() {
        // Builds up to 0.1.3 stored one row, the minimum over fetches and mutations, so it
        // is a limit each of the two may be planned against. Written back, it is the two.
        let text = format!("{HEADER}\nmax_batch_size=50/published\n");
        let caps = Capabilities::decode(&text).expect("a set");
        let fifty = Magnitude::Known {
            value: 50,
            source: MagnitudeSource::Published,
        };
        assert_eq!(caps.max_fetch_batch_size, fifty);
        assert_eq!(caps.max_mutation_batch_size, fifty);
        assert!(caps.unrecognised.is_empty());
        let written = caps.encode();
        assert!(!written.contains("max_batch_size="), "{written}");
        assert_eq!(Capabilities::decode(&written), Some(caps));
    }

    #[test]
    fn an_unrecognised_row_or_value_is_kept_and_changes_nothing_known() {
        // Rule 2, and rule 3's new value for a known row read by a build that predates it.
        let text = format!(
            "{HEADER}\ntag_support=read-write\ntag_support=some-later-value\n\
             server_search=text,by-mood\nsomething_new=42\n"
        );
        let caps = Capabilities::decode(&text).expect("a set");
        assert_eq!(caps.tag_support, TagSupport::ReadWrite);
        assert!(caps.server_search.text);
        assert_eq!(
            caps.unrecognised,
            [
                Unrecognised {
                    row: "tag_support".into(),
                    value: "some-later-value".into()
                },
                Unrecognised {
                    row: "server_search".into(),
                    value: "by-mood".into()
                },
                Unrecognised {
                    row: "something_new".into(),
                    value: "42".into()
                },
            ]
        );
        // Written back, and read again, nothing is lost or reset.
        assert_eq!(Capabilities::decode(&caps.encode()), Some(caps));
    }
}
