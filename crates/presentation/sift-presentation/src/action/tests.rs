//! The register's tests.

use super::*;
use sift_provider::capability::{
    ArchiveSemantics, AuthenticationVerdict, DeltaMechanism, IdStability, JunkReporting,
    LocationCardinality, Magnitude, PushMechanism, SnippetSource, TagSupport, ThreadOperations,
    TrashSemantics,
};
use std::collections::BTreeSet;

fn caps(tags: TagSupport, junk: JunkReporting) -> Capabilities {
    Capabilities {
        location_cardinality: LocationCardinality::ExactlyOne,
        tag_support: tags,
        tag_hierarchy: sift_provider::capability::TagHierarchy::Flat,
        tag_identity: sift_provider::capability::TagIdentity::Exact,
        archive: ArchiveSemantics::MoveToSpecialUse,
        trash: TrashSemantics::MoveToTrash,
        permanent_delete: true,
        thread_operations: ThreadOperations::ClientFanOut,
        junk_reporting: junk,
        delta: DeltaMechanism::FullScan,
        push: PushMechanism::PollOnly,
        id_stability: IdStability::StablePerFolder,
        server_search: sift_provider::capability::ServerSearch::ALL,
        max_fetch_batch_size: Magnitude::Unknown,
        max_mutation_batch_size: Magnitude::Unknown,
        request_budget: Magnitude::Unknown,
        snippet_source: SnippetSource::ClientDerived,
        authentication_verdict: AuthenticationVerdict::WithEnvelope,
        attachment_presence: sift_provider::capability::AttachmentPresence::WithBody,
        unrecognised: Vec::new(),
    }
}

fn full<'a>(c: &'a Capabilities) -> Context<'a> {
    Context {
        selection_len: 1,
        selection_is_thread: true,
        selection_from_search: false,
        selection_has_flagged: true,
        has_open_message: true,
        open_sender_attested: true,
        has_window: true,
        capabilities: Some(c),
    }
}

#[test]
fn identifiers_are_unique() {
    // They are an ABI surface: the harness invokes by them, the palette filters on
    // them, and both shells bind to them. Two actions sharing one would make a keystroke
    // ambiguous and a test unrepeatable.
    let ids: BTreeSet<&str> = ACTIONS.iter().map(|a| a.id).collect();
    assert_eq!(ids.len(), ACTIONS.len(), "two actions share an identifier");
}

#[test]
fn every_mutating_action_is_an_intent() {
    // D-98: "the action set MUST NOT contain a mutation that is not an intent." One that
    // was would be a write path outside the queue — no compensation, no undo, no
    // crash consistency.
    let c = caps(TagSupport::ReadWrite, JunkReporting::NativeReport);
    for a in ACTIONS.iter().filter(|a| a.mutates.is_some()) {
        let kind = a.mutates.expect("filtered");
        assert!(
            kind.representative().permitted_by(&c),
            "{} is not an intent a capable account permits",
            a.id
        );
    }
}

#[test]
fn every_intent_has_an_action() {
    // The other direction: an intent with no action is a mutation the user cannot reach
    // from the keyboard, which FR-24 forbids.
    let mutating: BTreeSet<&str> = ACTIONS
        .iter()
        .filter_map(|a| a.mutates)
        .map(|k| k.representative().name())
        .collect();
    for expected in [
        "archive",
        "delete-to-trash",
        "permanently-delete",
        "move-to",
        "mark-read",
        "mark-unread",
        "flag",
        "unflag",
        "add-tag",
        "remove-tag",
        "report-junk",
        "report-not-junk",
    ] {
        assert!(mutating.contains(expected), "no action issues `{expected}`");
    }
}

#[test]
fn an_unavailable_action_is_absent_from_the_palette_rather_than_disabled() {
    // D-98's recorded weakness, made observable: the palette changes shape between
    // accounts, and this is where that happens.
    let no_tags = caps(TagSupport::None, JunkReporting::NativeReport);
    let visible: BTreeSet<&str> = palette(&full(&no_tags)).iter().map(|a| a.id).collect();
    assert!(
        !visible.contains("message.add-tag"),
        "a tag action survived on an account without tags"
    );
    assert!(visible.contains("message.archive"));
}

#[test]
fn junk_actions_vanish_where_the_account_cannot_report() {
    let none = caps(TagSupport::ReadWrite, JunkReporting::None);
    let visible: BTreeSet<&str> = palette(&full(&none)).iter().map(|a| a.id).collect();
    assert!(!visible.contains("message.report-junk"));
    assert!(!visible.contains("message.report-not-junk"));
}

#[test]
fn scope_gates_before_capability_does() {
    // An empty selection makes every selection-scoped action unavailable regardless of
    // what the account can do.
    let c = caps(TagSupport::ReadWrite, JunkReporting::NativeReport);
    let empty = Context {
        selection_len: 0,
        selection_is_thread: false,
        selection_from_search: false,
        selection_has_flagged: false,
        has_open_message: false,
        open_sender_attested: false,
        has_window: true,
        capabilities: Some(&c),
    };
    assert!(!by_id("message.archive").unwrap().is_available(&empty));
    assert!(!by_id("read.show-raw-source").unwrap().is_available(&empty));
    // Application scope survives, because quitting does not need a selection.
    assert!(by_id("app.quit").unwrap().is_available(&empty));
}

#[test]
fn application_actions_work_with_no_window_open() {
    // Sift is resident with nothing on screen. Quitting, pausing and adding an account
    // all have to work in that state — FR-25's whole distinction depends on it. So does
    // removing one: FR-2's re-authentication alert arrives with no window open, and it is
    // one of the places removal is offered.
    let nothing = Context {
        selection_len: 0,
        selection_is_thread: false,
        selection_from_search: false,
        selection_has_flagged: false,
        has_open_message: false,
        open_sender_attested: false,
        has_window: false,
        capabilities: None,
    };
    for id in [
        "app.quit",
        "app.pause-sync",
        "app.add-account",
        "app.remove-account",
        "app.discard-and-refill",
        "app.command-palette",
    ] {
        assert!(
            by_id(id).unwrap().is_available(&nothing),
            "{id} needs a window"
        );
    }
    assert!(!by_id("app.close-window").unwrap().is_available(&nothing));
}

#[test]
fn a_mutating_action_with_no_known_capabilities_is_unavailable() {
    // The failure direction that matters: without knowing what the account can do, an
    // action that writes must not be offered.
    let unknown = Context {
        selection_len: 1,
        selection_is_thread: true,
        selection_from_search: false,
        selection_has_flagged: false,
        has_open_message: true,
        open_sender_attested: true,
        has_window: true,
        capabilities: None,
    };
    assert!(!by_id("message.archive").unwrap().is_available(&unknown));
    assert!(
        by_id("read.toggle-dark-transform")
            .unwrap()
            .is_available(&unknown),
        "reading is not gated"
    );
}

#[test]
fn find_in_message_is_offered_exactly_when_a_message_is_open() {
    // D-116 answered the P0 spike with the engine's own find, so FR-24's keyboard route to
    // finding text is a real action rather than one carried as not-yet.
    let find = by_id("read.find-in-message").expect("in the register");
    assert_eq!(find.reach, Reach::Now);
    assert_eq!(find.mutates, None, "finding text mutates nothing");
    let open = Context {
        selection_len: 1,
        selection_is_thread: true,
        selection_from_search: false,
        selection_has_flagged: false,
        has_open_message: true,
        open_sender_attested: true,
        has_window: true,
        capabilities: None,
    };
    let closed = Context {
        has_open_message: false,
        open_sender_attested: false,
        ..open
    };
    assert!(find.is_available(&open));
    assert!(!find.is_available(&closed), "there is nothing to find in");
}

#[test]
fn show_plain_text_is_offered_exactly_when_a_message_is_open() {
    // FR-9: the plain-text view reads the open document's text through
    // `sift_document_text`, so it is reachable wherever a message is open and nowhere else.
    let plain = by_id("read.show-plain-text").expect("in the register");
    assert_eq!(plain.reach, Reach::Now);
    assert_eq!(plain.mutates, None, "showing a view mutates nothing");
    let open = Context {
        selection_len: 1,
        selection_is_thread: false,
        selection_from_search: false,
        selection_has_flagged: false,
        has_open_message: true,
        open_sender_attested: true,
        has_window: true,
        capabilities: None,
    };
    let closed = Context {
        has_open_message: false,
        open_sender_attested: false,
        ..open
    };
    assert!(plain.is_available(&open));
    assert!(!plain.is_available(&closed), "there is no message to show");
}

#[test]
fn show_raw_source_is_offered_exactly_when_a_message_is_open() {
    // FR-9 and D-126: the raw view fetches the open message's source through
    // `sift_request_source`, so it is reachable wherever a message is open and nowhere else.
    let raw = by_id("read.show-raw-source").expect("in the register");
    assert_eq!(raw.reach, Reach::Now);
    assert_eq!(raw.mutates, None, "showing a view mutates nothing");
    let open = Context {
        selection_len: 1,
        selection_is_thread: false,
        selection_from_search: false,
        selection_has_flagged: false,
        has_open_message: true,
        open_sender_attested: false,
        has_window: true,
        capabilities: None,
    };
    let closed = Context {
        has_open_message: false,
        ..open
    };
    assert!(raw.is_available(&open));
    assert!(!raw.is_available(&closed), "there is no message to show");
}

#[test]
fn always_allow_from_sender_is_offered_exactly_when_the_open_sender_is_attested() {
    // #198, FR-8: the durable allowance keys on an attested origin, so the menu item is
    // absent — not greyed, D-98 — wherever the bar's own button is absent.
    let allow = by_id("read.allow-remote-content-for-sender").expect("in the register");
    assert_eq!(allow.reach, Reach::Now);
    assert_eq!(
        allow.mutates, None,
        "an allowance is not a mailbox mutation"
    );
    let attested = Context {
        selection_len: 1,
        selection_is_thread: false,
        selection_from_search: false,
        selection_has_flagged: false,
        has_open_message: true,
        open_sender_attested: true,
        has_window: true,
        capabilities: None,
    };
    let unattested = Context {
        open_sender_attested: false,
        ..attested
    };
    // A stale bit with no message open still offers nothing.
    let closed = Context {
        has_open_message: false,
        ..attested
    };
    assert!(allow.is_available(&attested));
    assert!(
        !allow.is_available(&unattested),
        "nothing to key the allowance on"
    );
    assert!(!allow.is_available(&closed), "there is no open message");
}

#[test]
fn an_action_nothing_can_perform_is_absent_whatever_the_account_declares() {
    // D-98's rule is that an unavailable action is absent rather than greyed, and until
    // `Reach` existed the mechanism could only express scope and capability — so an action
    // no shell could carry out was offered everywhere and did nothing when pressed.
    let everything = Context {
        selection_len: 1,
        selection_is_thread: true,
        selection_from_search: false,
        selection_has_flagged: false,
        has_open_message: true,
        open_sender_attested: true,
        has_window: true,
        capabilities: None,
    };
    // The register holds no such action today, so one is declared here the way the
    // register would declare it.
    {
        let action = not_yet(
            "read.something-unperformable",
            Scope::OpenMessage,
            "nothing in any shell can perform this yet",
        );
        assert!(
            !action.is_available(&everything),
            "an unperformable action is offered in a context that satisfies its scope"
        );
    }
    // And the reason is a sentence rather than an empty marker: it is what a person
    // adding the missing piece reads first.
    for action in ACTIONS {
        if let Reach::NotYet(why) = action.reach {
            assert!(
                why.len() > 20,
                "`{}` says nothing about why it cannot be performed",
                action.id
            );
        }
    }
}

#[test]
fn the_not_yet_set_is_exactly_the_one_the_qa_checklist_and_release_notes_name() {
    // `packaging/QA_CHECKLIST.md` (READ-3, READ-7) and the release
    // notes' known limitation tell a tester which menu items never appear, citing the issue
    // that tracks each. An action that becomes reachable — or one newly declared not yet —
    // fails here, which is the prompt to correct those rows in the same change.
    let not_yet: BTreeSet<&str> = ACTIONS
        .iter()
        .filter(|a| matches!(a.reach, Reach::NotYet(_)))
        .map(|a| a.id)
        .collect();
    // Empty since FR-9's raw source became reachable (#213): every menu item a tester is
    // told about appears.
    let expected: BTreeSet<&str> = BTreeSet::new();
    assert_eq!(not_yet, expected);
}

#[test]
fn the_thread_gestures_are_offered_exactly_when_the_selection_is_a_thread() {
    // D-54's native rows (#199). A selection of a message that is its own thread, or of
    // several, has nothing to expand into and no one place to put it.
    let thread = Context {
        selection_len: 1,
        selection_is_thread: true,
        selection_from_search: false,
        selection_has_flagged: false,
        has_open_message: false,
        open_sender_attested: false,
        has_window: true,
        capabilities: None,
    };
    let lone = Context {
        selection_is_thread: false,
        ..thread
    };
    for id in ["read.expand-thread", "read.collapse-thread"] {
        let action = by_id(id).expect("in the register");
        assert_eq!(action.reach, Reach::Now, "`{id}` is reachable");
        assert_eq!(action.mutates, None, "showing a thread mutates nothing");
        assert!(action.is_available(&thread), "`{id}` hidden over a thread");
        assert!(
            !action.is_available(&lone),
            "`{id}` offered over a lone message"
        );
    }
}

#[test]
fn permanent_delete_is_absent_over_several_search_hits_and_nowhere_else() {
    // FR-17 excludes it from the search-result form of a bulk operation. A single hit is
    // one message the user can see, and a folder's selection is not a search's.
    let c = caps(TagSupport::ReadWrite, JunkReporting::NativeReport);
    let destroy = by_id("message.permanently-delete").unwrap();
    let trash = by_id("message.delete-to-trash").unwrap();
    for (len, from_search, offered) in [(2, true, false), (1, true, true), (2, false, true)] {
        let ctx = Context {
            selection_len: len,
            selection_from_search: from_search,
            ..full(&c)
        };
        assert_eq!(destroy.is_available(&ctx), offered, "{len}, {from_search}");
        assert!(
            trash.is_available(&ctx),
            "only the irreversible intent goes"
        );
    }
}

#[test]
fn unflag_is_offered_exactly_where_something_in_the_selection_is_flagged() {
    // #314: a message the server delivered flagged had no way back but undo. Unflag is its
    // own action, absent where it would change nothing; flag stays offered either way.
    let c = caps(TagSupport::ReadWrite, JunkReporting::NativeReport);
    let unflag = by_id("message.unflag").expect("in the register");
    let flag = by_id("message.flag").expect("in the register");
    assert_eq!(unflag.mutates, Some(MutationKind::Unflag));
    assert_eq!(
        unflag.mutates.map(|k| k.representative()),
        Some(Intent::Unflag)
    );
    let flagged = full(&c);
    let unflagged = Context {
        selection_has_flagged: false,
        ..flagged
    };
    assert!(unflag.is_available(&flagged));
    assert!(!unflag.is_available(&unflagged), "nothing to unflag");
    assert!(unflag.nothing_to_unflag(&unflagged));
    assert!(!flag.nothing_to_unflag(&unflagged), "only unflag is gated");
    assert!(flag.is_available(&flagged) && flag.is_available(&unflagged));
}

#[test]
fn the_harness_can_reach_every_action_by_identifier() {
    // The property FR-24's testability claim rests on, and what makes the command-driven
    // shell harness possible without UI automation.
    for a in ACTIONS {
        assert_eq!(by_id(a.id).map(|f| f.id), Some(a.id));
    }
    assert!(
        by_id("message.compose").is_none(),
        "there is no compose action, and never will be"
    );
}

#[test]
fn nothing_in_the_register_composes_or_sends_a_message() {
    // The no-send constraint, checked where a reviewer would look for it. FR-41's reply,
    // reply-all and forward are present and hand off; nothing constructs a message.
    // Matched on whole segments rather than substrings: "sender" legitimately contains
    // "send", and a check that cannot tell those apart is one somebody deletes the first
    // time it is wrong.
    for a in ACTIONS {
        for segment in a.id.split(['.', '-']) {
            assert!(
                !matches!(
                    segment,
                    "compose" | "send" | "sends" | "draft" | "drafts" | "outbox"
                ),
                "{} looks like a send path",
                a.id
            );
        }
    }
    for handoff in ["read.reply", "read.reply-all", "read.forward"] {
        assert!(
            by_id(handoff).is_some(),
            "{handoff} is FR-41's answer and is missing"
        );
    }
}

#[test]
fn undo_is_application_scoped_because_it_acts_over_a_group() {
    // D-85's undo group rather than a message: a bulk operation is one undoable unit, and
    // the record lives in this layer because a window shell dies with its window.
    assert_eq!(
        by_id("undo.last-gesture").unwrap().scope,
        Scope::Application
    );
}

#[test]
fn the_debug_surfaces_are_actions_rather_than_hidden_builds() {
    // FR-33 and FR-34 ship in release behind a preference. They are reachable actions,
    // because a surface that only exists in a debug build is the untested one.
    assert!(by_id("app.open-message-debug-view").is_some());
    assert!(by_id("app.open-runtime-panel").is_some());
}
