//! The capability set's tests.

use super::*;

/// The four declared tables, transcribed from the per-provider documents.
///
/// These live in a test rather than in the adapter crates on purpose. D-12 sets the
/// test for whether this abstraction is right — *"if the abstraction needs
/// provider-name special-casing to accommodate them, the abstraction is wrong"* — and
/// the only way to run that test before the adapters exist is to declare what each
/// will say and check the planner copes with all four uniformly.
mod declared {
    use super::super::*;

    pub(super) fn jmap() -> Capabilities {
        Capabilities {
            location_cardinality: LocationCardinality::OneOrMore,
            tag_support: TagSupport::ReadWrite,
            tag_hierarchy: crate::capability::TagHierarchy::Flat,
            tag_identity: TagIdentity::CaseInsensitive,
            archive: ArchiveSemantics::RemoveFromInbox,
            trash: TrashSemantics::MoveToTrash,
            permanent_delete: true,
            thread_operations: ThreadOperations::Native,
            junk_reporting: JunkReporting::NativeReport,
            delta: DeltaMechanism::ChangesQuery,
            push: PushMechanism::EventStream,
            id_stability: IdStability::StableGlobally,
            server_search: ServerSearch::ALL,
            max_fetch_batch_size: Magnitude::Unknown,
            max_mutation_batch_size: Magnitude::Unknown,
            request_budget: Magnitude::Unknown,
            snippet_source: SnippetSource::ProviderSupplied,
            authentication_verdict: AuthenticationVerdict::WithEnvelope,
            attachment_presence: AttachmentPresence::WithEnvelope,
            unrecognised: Vec::new(),
        }
    }

    pub(super) fn graph() -> Capabilities {
        Capabilities {
            location_cardinality: LocationCardinality::ExactlyOne,
            tag_support: TagSupport::ReadWrite,
            tag_hierarchy: crate::capability::TagHierarchy::Flat,
            tag_identity: TagIdentity::Exact,
            archive: ArchiveSemantics::MoveToSpecialUse,
            trash: TrashSemantics::MoveToTrash,
            permanent_delete: true,
            thread_operations: ThreadOperations::Native,
            junk_reporting: JunkReporting::NativeReport,
            delta: DeltaMechanism::DeltaLink,
            push: PushMechanism::PollOnly,
            id_stability: IdStability::UnstableOnMove,
            server_search: ServerSearch {
                unread: false,
                location: false,
                dates: false,
                ..ServerSearch::ALL
            },
            max_fetch_batch_size: Magnitude::Unknown,
            max_mutation_batch_size: Magnitude::Unknown,
            request_budget: Magnitude::Unknown,
            snippet_source: SnippetSource::ProviderSupplied,
            authentication_verdict: AuthenticationVerdict::PerMessage,
            attachment_presence: AttachmentPresence::WithEnvelope,
            unrecognised: Vec::new(),
        }
    }

    pub(super) fn gmail() -> Capabilities {
        Capabilities {
            location_cardinality: LocationCardinality::OneOrMore,
            tag_support: TagSupport::ReadWrite,
            tag_hierarchy: crate::capability::TagHierarchy::Separated('/'),
            tag_identity: TagIdentity::Exact,
            archive: ArchiveSemantics::RemoveFromInbox,
            trash: TrashSemantics::MoveToTrash,
            permanent_delete: true,
            thread_operations: ThreadOperations::Native,
            junk_reporting: JunkReporting::NativeReport,
            delta: DeltaMechanism::HistoryCursor,
            push: PushMechanism::IdleOnePerConnection,
            id_stability: IdStability::StableGlobally,
            server_search: ServerSearch {
                location: false,
                ..ServerSearch::ALL
            },
            max_fetch_batch_size: Magnitude::Unknown,
            max_mutation_batch_size: Magnitude::Unknown,
            request_budget: Magnitude::Unknown,
            snippet_source: SnippetSource::ProviderSupplied,
            authentication_verdict: AuthenticationVerdict::WithEnvelope,
            attachment_presence: AttachmentPresence::WithBody,
            unrecognised: Vec::new(),
        }
    }

    /// The only one whose values are **probed rather than known**. This is the
    /// pessimistic end of the range: a server advertising nothing useful.
    pub(super) fn imap_minimal() -> Capabilities {
        Capabilities {
            location_cardinality: LocationCardinality::ExactlyOne,
            tag_support: TagSupport::None,
            tag_hierarchy: crate::capability::TagHierarchy::Flat,
            tag_identity: TagIdentity::CaseInsensitive,
            archive: ArchiveSemantics::MoveToSpecialUse,
            trash: TrashSemantics::FlagAndExpunge,
            permanent_delete: true,
            thread_operations: ThreadOperations::ClientFanOut,
            junk_reporting: JunkReporting::None,
            delta: DeltaMechanism::FullScan,
            push: PushMechanism::PollOnly,
            id_stability: IdStability::StablePerFolder,
            server_search: ServerSearch {
                attachment: false,
                location: false,
                ..ServerSearch::ALL
            },
            max_fetch_batch_size: Magnitude::Unknown,
            max_mutation_batch_size: Magnitude::Unknown,
            request_budget: Magnitude::Unknown,
            snippet_source: SnippetSource::ClientDerived,
            authentication_verdict: AuthenticationVerdict::None,
            attachment_presence: AttachmentPresence::WithBody,
            unrecognised: Vec::new(),
        }
    }

    pub(super) fn all() -> Vec<(&'static str, Capabilities)> {
        vec![
            ("jmap", jmap()),
            ("graph", graph()),
            ("gmail", gmail()),
            ("imap-minimal", imap_minimal()),
        ]
    }
}

#[test]
fn every_declared_table_plans_without_special_casing() {
    // D-12's own test for whether this abstraction is right. Every planner question is
    // asked of every provider and every one answers — no branch anywhere needs to know
    // which is which.
    for (name, c) in declared::all() {
        assert!(c.is_usable(), "{name} is not usable");
        assert!(c.fetch_batch_size() > 0, "{name} plans a fetch of nothing");
        assert!(
            c.mutation_batch_size() > 0,
            "{name} plans a mutation batch of nothing"
        );
        let _ = c.offers_tags();
        let _ = c.offers_junk_report();
        let _ = c.identifier_survives_a_move();
        let _ = c.connections_for(3);
        let _ = c.push_costs_radio_wakeups();
    }
}

#[test]
fn an_unknown_batch_row_still_plans() {
    // These tables declare both batch rows unknown, and all four still plan. That is the
    // whole of what rule 4 buys, and why an adapter whose limit is learned at run time can
    // declare it unknown until then.
    for (name, c) in declared::all() {
        assert_eq!(c.max_fetch_batch_size, Magnitude::Unknown, "{name}");
        assert_eq!(c.max_mutation_batch_size, Magnitude::Unknown, "{name}");
        assert_eq!(
            c.fetch_batch_size(),
            Capabilities::CONSERVATIVE_BATCH,
            "{name}"
        );
        assert_eq!(
            c.mutation_batch_size(),
            Capabilities::CONSERVATIVE_BATCH,
            "{name}"
        );
    }
}

#[test]
fn the_two_batch_rows_are_planned_independently() {
    // The reason the row was split: a provider whose read and write limits differ is
    // planned against each, rather than against the smaller of the two for both.
    let mut c = declared::jmap();
    c.max_fetch_batch_size = Magnitude::Known {
        value: 50,
        source: MagnitudeSource::Published,
    };
    c.max_mutation_batch_size = Magnitude::Known {
        value: 1000,
        source: MagnitudeSource::Published,
    };
    assert_eq!(c.fetch_batch_size(), 50);
    assert_eq!(c.mutation_batch_size(), 1000);
}

#[test]
fn a_known_magnitude_is_used_and_an_unknown_one_is_conservative() {
    let known = Magnitude::Known {
        value: 1000,
        source: MagnitudeSource::Published,
    };
    assert_eq!(known.plan_against(20), 1000);
    assert_eq!(Magnitude::Unknown.plan_against(20), 20);
}

#[test]
fn the_tag_affordance_follows_the_capability_rather_than_the_provider() {
    // D-12's stated example: "no tag support means no tag affordance; location
    // cardinality of exactly one means 'add tag' renders as 'move to folder'".
    assert!(declared::jmap().offers_tags());
    assert!(!declared::imap_minimal().offers_tags());
    assert!(declared::imap_minimal().tagging_is_really_moving());
    assert!(!declared::jmap().tagging_is_really_moving());
}

#[test]
fn junk_reporting_is_absent_rather_than_approximated() {
    // FR-39. A server with no junk support offers neither affordance, and a server with
    // only a folder offers a move *labelled as a move* — never a report button that
    // silently does something else.
    let none = declared::imap_minimal();
    assert!(!none.offers_junk_report() && !none.offers_junk_move());

    let mut move_only = declared::imap_minimal();
    move_only.junk_reporting = JunkReporting::FolderMoveOnly;
    assert!(
        !move_only.offers_junk_report(),
        "a move was presented as a report"
    );
    assert!(move_only.offers_junk_move());
}

#[test]
fn archive_is_absent_where_there_is_nowhere_to_archive_to() {
    // #330 and D-98: an account with no archive location declares that, and the intent is
    // absent rather than offered and refused. Every declared table offers it.
    for (name, declared) in declared::all() {
        assert!(declared.offers_archive(), "{name}");
    }
    let mut none = declared::jmap();
    none.archive = ArchiveSemantics::None;
    assert!(!none.offers_archive());
}

#[test]
fn the_one_provider_whose_identifiers_do_not_survive_a_move_is_visible_as_a_capability() {
    // "The single most important fact about this adapter" is a capability rather than a
    // provider name, which is what lets the sync engine ask about it without knowing
    // who it is talking to.
    assert!(!declared::graph().identifier_survives_a_move());
    for name in ["jmap", "gmail", "imap-minimal"] {
        let c = declared::all()
            .into_iter()
            .find(|(n, _)| *n == name)
            .unwrap()
            .1;
        assert!(c.identifier_survives_a_move(), "{name}");
    }
}

#[test]
fn the_connection_budget_is_spent_by_the_push_mechanism() {
    // L-23 is 16 for the whole installation, and this is what decides how many folders
    // may be watched at all when a provider cannot watch several over one connection.
    assert_eq!(
        declared::gmail().connections_for(3),
        3,
        "one connection per mailbox"
    );
    assert_eq!(
        declared::jmap().connections_for(3),
        1,
        "one stream for all of them"
    );
    assert_eq!(
        declared::graph().connections_for(3),
        0,
        "polling holds nothing open"
    );

    let mut notify = declared::imap_minimal();
    notify.push = PushMechanism::NotifyManyOverOne;
    assert_eq!(
        notify.connections_for(10),
        1,
        "NOTIFY must be preferred for this reason"
    );
}

#[test]
fn five_accounts_watching_three_folders_each_fits_the_connection_budget() {
    // The arithmetic L-23 is derived from, run against the declared tables rather than
    // asserted in prose: "five accounts watching three folders each, plus one for
    // on-demand work".
    let budget = u32::from(sift_foundation::limits::L23_CONNECTIONS as u16);
    let on_demand = 1;
    let accounts = 5;
    let watched_folders = 3;

    for (name, c) in declared::all() {
        let held = c.connections_for(watched_folders) * accounts + on_demand;
        assert!(
            held <= budget,
            "{name} would hold {held} connections against a budget of {budget}"
        );
    }

    // The mechanism that spends the most is one connection per watched mailbox, and it
    // is exactly what the budget was sized for — which is why NOTIFY "MUST be preferred
    // where available" and why, where neither is, Sift watches only the inbox and
    // refreshes other folders lazily on navigation.
    assert_eq!(
        declared::gmail().connections_for(watched_folders) * accounts + on_demand,
        budget,
        "the budget is no longer the arithmetic it was derived from"
    );
}

#[test]
fn a_failed_probe_leaves_the_last_successful_answer_standing() {
    // Rule 5. A server that timed out has not told us it stopped supporting anything,
    // and treating silence as a retraction would strip an account's capabilities on a
    // bad network — which is the same mistake D-88 refuses to make about credentials.
    let mut probed = Probed::observed(TagSupport::ReadWrite, 1_000);
    probed.failed();
    assert_eq!(probed.get(), TagSupport::ReadWrite);
    assert!(probed.was_observed());
}

#[test]
fn a_capability_that_genuinely_went_away_is_reported_as_changed() {
    // So that NFR-29 can surface it, and so that an intent already queued against it is
    // quarantined rather than executed or discarded.
    let mut probed = Probed::observed(TagSupport::ReadWrite, 1_000);
    assert!(
        probed.succeeded(TagSupport::None, 2_000),
        "the loss was not reported"
    );
    assert!(
        !probed.succeeded(TagSupport::None, 3_000),
        "an unchanged probe reported a change"
    );
}

#[test]
fn absence_at_first_contact_and_absence_after_success_are_not_the_same_thing() {
    let never = Probed::declared(TagSupport::None);
    let mut lost = Probed::observed(TagSupport::ReadWrite, 1_000);
    lost.succeeded(TagSupport::None, 2_000);
    assert_eq!(never.get(), lost.get(), "the values agree");
    assert!(!never.was_observed());
    assert!(
        lost.was_observed(),
        "the two absences are stored as the same thing"
    );
}

#[test]
fn an_unrecognised_capability_is_ignored_rather_than_fatal() {
    // Rule 2, and deliberately the opposite of D-66's rule at the shell boundary, where
    // an unknown discriminant is a *build* failure. The difference is justified: both
    // sides of that boundary ship in one binary, and a stored capability set does not.
    let mut c = declared::jmap();
    c.unrecognised.push(Unrecognised {
        row: "quantum-threading".to_owned(),
        value: "entangled".to_owned(),
    });
    assert!(
        c.is_usable(),
        "the account was refused over a row nobody understands"
    );
    assert_eq!(c.fetch_batch_size(), Capabilities::CONSERVATIVE_BATCH);
    assert_eq!(c.mutation_batch_size(), Capabilities::CONSERVATIVE_BATCH);
    assert_eq!(
        c.unrecognised.len(),
        1,
        "the row was dropped rather than preserved"
    );
}

#[test]
fn a_tag_name_is_bounded_by_l15_and_excludes_control_characters() {
    let c = declared::jmap();
    assert!(c.accepts_tag_name("work"));
    assert!(!c.accepts_tag_name(""));
    assert!(!c.accepts_tag_name(&"x".repeat(L15_TAG_NAME_CHARS as usize + 1)));
    assert!(!c.accepts_tag_name("work\u{0007}"));
    assert!(
        c.accepts_tag_name(&"x".repeat(L15_TAG_NAME_CHARS as usize)),
        "the bound is inclusive"
    );
}

#[test]
fn a_server_with_no_efficient_delta_is_visible_as_one() {
    // NFR-29: where resync cost is proportional to mailbox size rather than change
    // volume, Sift must degrade explicitly and visibly rather than quietly being slow.
    assert_eq!(declared::imap_minimal().delta, DeltaMechanism::FullScan);
    for name in ["jmap", "graph", "gmail"] {
        let c = declared::all()
            .into_iter()
            .find(|(n, _)| *n == name)
            .unwrap()
            .1;
        assert_ne!(c.delta, DeltaMechanism::FullScan, "{name}");
    }
}

#[test]
fn only_client_derived_snippets_risk_marking_a_mailbox_read() {
    // The named hazard: fetching body text without the peek form sets the seen flag, so
    // a backfill-derived snippet would mark an entire mailbox read.
    assert_eq!(
        declared::imap_minimal().snippet_source,
        SnippetSource::ClientDerived
    );
    assert_eq!(
        declared::jmap().snippet_source,
        SnippetSource::ProviderSupplied
    );
}

#[test]
fn server_search_is_declared_per_operator_and_absent_means_not_asked() {
    // FR-21 through D-12: which operators a server evaluates is a capability, so the
    // application asks the capability rather than the provider. A term whose flag is off
    // is applied locally, never sent and never dropped.
    let graph = declared::graph().server_search;
    assert!(graph.offered());
    assert!(graph.evaluates(&SearchTerm::Word("invoice".into())));
    assert!(!graph.evaluates(&SearchTerm::Unread(true)));
    assert!(!graph.evaluates(&SearchTerm::Before(0)));
    assert!(
        declared::jmap()
            .server_search
            .evaluates(&SearchTerm::Location("inbox".into()))
    );

    // Rule 1: nothing declared is nothing offered, and the default is nothing.
    assert!(!ServerSearch::NONE.offered());
    assert_eq!(ServerSearch::default(), ServerSearch::NONE);
    // Flags without text cannot answer the question FR-21 exists for.
    let flags_only = ServerSearch {
        text: false,
        ..ServerSearch::ALL
    };
    assert!(!flags_only.offered());

    // A selection spanning two accounts can delegate what both can.
    let both = ServerSearch::ALL.intersection(graph);
    assert_eq!(both, graph);
}

#[test]
fn a_tag_nests_only_by_the_separator_its_account_declares() {
    // #341: the nesting is the adapter's declaration, so the same name is one path on a
    // flat account and two levels on one that declares `/`.
    assert_eq!(TagHierarchy::Flat.path("Work/Clients"), ["Work/Clients"]);
    let slash = TagHierarchy::Separated('/');
    assert_eq!(slash.path("Work/Clients/Acme"), ["Work", "Clients", "Acme"]);
    assert_eq!(slash.path("Receipts"), ["Receipts"]);
    // An empty segment is kept, so `a//b` and `a/b` stay two tags.
    assert_eq!(slash.path("a//b"), ["a", "", "b"]);
    assert_eq!(
        TagHierarchy::Separated('.').path("Work/Clients"),
        ["Work/Clients"]
    );
    assert_eq!(declared::jmap().tag_hierarchy, TagHierarchy::Flat);
}

#[test]
fn whether_a_change_of_case_is_another_tag_is_the_accounts_to_say() {
    // #476. Only a difference in case is ever in doubt.
    for (identity, by_case) in [
        (TagIdentity::Exact, Some(false)),
        (TagIdentity::CaseInsensitive, Some(true)),
        (TagIdentity::Undeclared, None),
    ] {
        assert_eq!(identity.same("Work", "Work"), Some(true));
        assert_eq!(identity.same("Work", "Works"), Some(false));
        assert_eq!(identity.same("Work", "work"), by_case);
        assert_eq!(identity.same("work", "Work"), by_case);
    }
    assert_eq!(
        Capabilities::undeclared().tag_identity,
        TagIdentity::Undeclared
    );
}
