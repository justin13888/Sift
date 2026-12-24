//! D-98 — every operation is a named action, and the register is an ABI surface.
//!
//! # Three consumers, one list
//!
//! The register exists because three things need the same list and would otherwise each
//! have their own: the keyboard model (FR-24 requires **every** action be reachable without
//! a pointer), the command palette — which is "a filtered view of the register" rather than
//! a list of its own — and **the shell test harness, which invokes actions by identifier**.
//!
//! That third one is what makes FR-24's testability claim real rather than aspirational.
//! `docs/build/verification.md` puts it plainly: the harness and the action registry are
//! one thing.
//!
//! # An unavailable action is absent, not disabled
//!
//! D-98 records this as its own weakest point, and it is worth stating rather than
//! discovering: hiding unavailable actions **makes the interface change shape between
//! accounts**, so one keystroke does nothing in one account with no visible reason. The
//! alternative — showing it greyed — was rejected because a palette full of things that
//! cannot be done is a worse palette.
//!
//! # Bindings are not rebindable yet, and this is the seam
//!
//! Default bindings are per platform; the **identifier is shared and the key is not**.
//! Rebinding is deferred rather than refused, and the stable identifiers here are what it
//! would enter through.

use sift_mutations::intent::Intent;
use sift_provider::capability::Capabilities;

/// What an action operates on. Its scope decides when it can be enabled at all.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    Application,
    Window,
    /// Requires a non-empty list selection.
    Selection,
    /// Requires an open message.
    OpenMessage,
    /// Requires an open message whose sender D-11 attests — FR-8's durable allowance keys on
    /// that origin, and an unattested one has nothing trustworthy to key on (#198).
    AttestedSender,
    /// Requires a selection of exactly one message whose thread holds more than it — D-54's
    /// native rows (#199). A message that is its own thread has nothing to expand.
    Thread,
}

/// Whether anything behind this boundary can actually carry an action out.
///
/// **The third reason an action can be absent, and the one that was missing.** D-98 makes an
/// unavailable action absent rather than greyed, and the mechanism for deciding that expressed
/// only two things: whether the scope is satisfied and whether the account's capabilities
/// permit the mutation. An action that no shell could perform at all was therefore offered in
/// every menu and every palette, and pressing it did nothing or beeped — which is precisely
/// what D-98's rule exists to prevent, arriving by a door the rule did not cover.
///
/// The reason travels with the identifier rather than living in a commit message, so a person
/// adding the missing piece finds the sentence that says what is missing next to the thing
/// that is missing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reach {
    /// A shell can carry it out.
    Now,
    /// Nothing can, yet. **Not a preference and not a capability** — those are the other two
    /// reasons, and conflating them would tell a user their provider cannot do something that
    /// no provider can do here.
    NotYet(&'static str),
}

/// One action.
#[derive(Debug, Clone, Copy)]
pub struct Action {
    /// **Stable, and never reused.** The harness invokes by this, the palette filters on
    /// it, and both shells bind to it.
    pub id: &'static str,
    pub scope: Scope,
    /// The mutation this action issues, if it is one.
    ///
    /// D-98: "these are exactly FR-13's intent set; **the action set MUST NOT contain a
    /// mutation that is not an intent**." A mutation that is not an intent would be a write
    /// path outside the queue, which is a write with no compensation, no undo, and no
    /// crash-consistency.
    pub mutates: Option<MutationKind>,
    /// Whether anything can carry it out yet, and why not where it cannot.
    pub reach: Reach,
}

/// A mutating action's intent, named without its parameters — the parameters come from the
/// gesture, not the register.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MutationKind {
    Archive,
    DeleteToTrash,
    PermanentlyDelete,
    MoveTo,
    Flag,
    Unflag,
    MarkRead,
    MarkUnread,
    AddTag,
    RemoveTag,
    ReportJunk,
    ReportNotJunk,
}

impl MutationKind {
    /// A representative intent, for capability gating. Parameters are placeholders because
    /// enablement does not depend on them.
    #[must_use]
    pub fn representative(self) -> Intent {
        match self {
            Self::Archive => Intent::Archive,
            Self::DeleteToTrash => Intent::DeleteToTrash,
            Self::PermanentlyDelete => Intent::PermanentlyDelete,
            Self::MoveTo => Intent::MoveTo { folder: 0 },
            Self::Flag => Intent::Flag,
            Self::Unflag => Intent::Unflag,
            Self::MarkRead => Intent::MarkRead,
            Self::MarkUnread => Intent::MarkUnread,
            Self::AddTag => Intent::AddTag {
                name: String::new(),
            },
            Self::RemoveTag => Intent::RemoveTag {
                name: String::new(),
            },
            Self::ReportJunk => Intent::ReportJunk,
            Self::ReportNotJunk => Intent::ReportNotJunk,
        }
    }
}

const fn act(id: &'static str, scope: Scope) -> Action {
    Action {
        id,
        scope,
        mutates: None,
        reach: Reach::Now,
    }
}
const fn mutate(id: &'static str, kind: MutationKind) -> Action {
    Action {
        id,
        scope: Scope::Selection,
        mutates: Some(kind),
        reach: Reach::Now,
    }
}

/// An action the register declares and nothing can perform yet, with the reason.
///
/// The register holds none today — FR-9's raw source was the last (#213) — and the mechanism
/// stays for the next action a shell is given before anything can perform it.
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "no action in the register is unperformable today")
)]
const fn not_yet(id: &'static str, scope: Scope, why: &'static str) -> Action {
    Action {
        id,
        scope,
        mutates: None,
        reach: Reach::NotYet(why),
    }
}

/// The action set, as D-98 enumerates it.
pub const ACTIONS: &[Action] = &[
    // Message and selection — exactly FR-13's intent set.
    mutate("message.archive", MutationKind::Archive),
    mutate("message.delete-to-trash", MutationKind::DeleteToTrash),
    mutate(
        "message.permanently-delete",
        MutationKind::PermanentlyDelete,
    ),
    // The destination is the gesture's parameter: a folder is one of a set, and the set
    // crosses the boundary as `sift_folders` (#196), so a shell offers a picker over it. The
    // folder must be one of the message's own account's — the gesture refuses the rest.
    mutate("message.move-to-folder", MutationKind::MoveTo),
    mutate("message.flag", MutationKind::Flag),
    // Its own action rather than a toggle (#314): an identifier names one intent, and over a
    // selection of mixed state a toggle would have to guess which. Absent where nothing in
    // the selection is flagged, because then there is nothing for it to do.
    mutate("message.unflag", MutationKind::Unflag),
    mutate("message.mark-read", MutationKind::MarkRead),
    mutate("message.mark-unread", MutationKind::MarkUnread),
    mutate("message.add-tag", MutationKind::AddTag),
    mutate("message.remove-tag", MutationKind::RemoveTag),
    mutate("message.report-junk", MutationKind::ReportJunk),
    mutate("message.report-not-junk", MutationKind::ReportNotJunk),
    // Reading.
    act("read.open-message", Scope::Selection),
    act("read.open-in-standalone-reader", Scope::Selection),
    act("read.next-message", Scope::Window),
    act("read.previous-message", Scope::Window),
    act("read.next-unread", Scope::Window),
    act("read.previous-unread", Scope::Window),
    // D-54's native rows (#199): the shell lists the thread's members beneath its row
    // through `sift_thread_rows`, and whether a thread is open is the shell's own state.
    act("read.expand-thread", Scope::Thread),
    act("read.collapse-thread", Scope::Thread),
    // FR-9's two views, each drawn natively rather than through the body view. The plain-text
    // view crosses as `sift_document_text`, the sanitized tree's text; the raw source as
    // `sift_request_source`, D-126's one whole-message fetch, made only on this request.
    act("read.show-plain-text", Scope::OpenMessage),
    act("read.show-raw-source", Scope::OpenMessage),
    act("read.toggle-dark-transform", Scope::OpenMessage),
    // FR-8's durable allowance, offered exactly where the blocked-content bar offers its own
    // button: an open message whose stored authentication results attest the sender (#198).
    // Absent otherwise, per D-98, because there is no sender to record the choice against.
    act(
        "read.allow-remote-content-for-sender",
        Scope::AttestedSender,
    ),
    // D-116: the engine's own find, driven from a native field in the reader. It needs no
    // script, which D-50 forbids in the body view, and no intent — nothing is mutated.
    act("read.find-in-message", Scope::OpenMessage),
    // FR-41. These hand off to the platform's mail handler and construct nothing.
    act("read.reply", Scope::OpenMessage),
    act("read.reply-all", Scope::OpenMessage),
    act("read.forward", Scope::OpenMessage),
    // Navigation. Stepping between folders moves a window's sidebar over the folders
    // `sift_folders` lists (#196) — the shell's own work, like stepping between accounts.
    act("navigate.next-folder", Scope::Window),
    act("navigate.previous-folder", Scope::Window),
    act("navigate.next-account", Scope::Window),
    act("navigate.previous-account", Scope::Window),
    act("navigate.unified-inbox", Scope::Window),
    act("navigate.focus-list", Scope::Window),
    act("navigate.focus-reader", Scope::Window),
    act("navigate.focus-sidebar", Scope::Window),
    act("navigate.focus-search", Scope::Window),
    // Search.
    act("search.begin", Scope::Window),
    act("search.clear", Scope::Window),
    act("search.narrow-to-account", Scope::Window),
    // A scope rather than a query term, like the account: the search entry points take the
    // folder a window is looking at (#196).
    act("search.narrow-to-folder", Scope::Window),
    // FR-44's smart folders. Saving keeps the search in front of the window under a name the
    // shell asks for; editing and removing act on the smart folder its sidebar has selected.
    // None is an intent: they change what this installation keeps, never a mailbox.
    act("search.save", Scope::Window),
    act("search.edit-saved", Scope::Window),
    act("search.remove-saved", Scope::Window),
    // Application.
    act("app.new-window", Scope::Application),
    act("app.close-window", Scope::Window),
    act("app.quit", Scope::Application),
    act("app.pause-sync", Scope::Application),
    act("app.resume-sync", Scope::Application),
    act("app.add-account", Scope::Application),
    // FR-4. **Not a mutation in D-98's sense**, which is why it carries no intent: it changes
    // nothing in any mailbox. It erases what this installation holds, and the queue that every
    // mailbox change passes through is one of the things it erases. The shell confirms, stating
    // what is lost, and then crosses through `sift_request_forget_account` by identity.
    act("app.remove-account", Scope::Application),
    // D-43's discard-and-refill of the installation secret (#154). No intent, for the reason
    // removal has none: what it discards is this installation's own copy. The shell confirms
    // and then crosses through `sift_request_discard_and_refill`.
    act("app.discard-and-refill", Scope::Application),
    act("app.open-settings", Scope::Application),
    act("app.open-message-debug-view", Scope::OpenMessage),
    act("app.open-runtime-panel", Scope::Application),
    act("app.command-palette", Scope::Application),
    // Undo acts over D-85's undo group rather than over a message.
    act("undo.last-gesture", Scope::Application),
];

/// What is true right now, for deciding enablement.
#[derive(Debug, Clone, Copy)]
pub struct Context<'a> {
    pub selection_len: usize,
    /// Whether the selection is exactly one message whose thread holds more than it.
    pub selection_is_thread: bool,
    /// Whether the selection was made in a list of search results rather than a folder's. A
    /// shell reports it with the selection, because only the shell knows what its list shows.
    pub selection_from_search: bool,
    /// Whether any message in the selection reads as flagged, through the overlay — what
    /// decides whether unflag has anything to do (#314).
    pub selection_has_flagged: bool,
    pub has_open_message: bool,
    /// Whether the open message's sender is attested, so FR-8's durable allowance has an
    /// origin to key on. False wherever no message is open.
    pub open_sender_attested: bool,
    pub has_window: bool,
    /// The **intersection** of the capabilities of every account in the selection.
    ///
    /// D-99: a selection spanning accounts resolves affordances to the intersection rather
    /// than the union. The recorded cost is that the intersection silently shrinks available
    /// actions as a selection widens, with nothing saying why.
    pub capabilities: Option<&'a Capabilities>,
}

impl Action {
    /// Whether this action is available.
    ///
    /// **Not enabled means absent from the palette**, not shown disabled.
    #[must_use]
    pub fn is_available(&self, ctx: &Context<'_>) -> bool {
        // **First, because it is the reason that does not depend on state.** An action nothing
        // can perform is absent in every account and every selection, and reporting it as a
        // scope or a capability problem would tell a user their provider cannot do something
        // that no provider can do here.
        if matches!(self.reach, Reach::NotYet(_)) {
            return false;
        }
        let scope_ok = match self.scope {
            Scope::Application => true,
            Scope::Window => ctx.has_window,
            Scope::Selection => ctx.selection_len > 0,
            Scope::OpenMessage => ctx.has_open_message,
            Scope::AttestedSender => ctx.has_open_message && ctx.open_sender_attested,
            Scope::Thread => ctx.selection_is_thread,
        };
        if !scope_ok || self.excluded_over_search_hits(ctx) || self.nothing_to_unflag(ctx) {
            return false;
        }
        match (self.mutates, ctx.capabilities) {
            (Some(kind), Some(caps)) => kind.representative().permitted_by(caps),
            (Some(_), None) => false,
            (None, _) => true,
        }
    }

    /// FR-17: an intent confirmed because nothing can undo it — permanent delete — is not
    /// offered over **several** search results, where a wrong query and one confirmation would
    /// destroy mail nobody read. A single hit is one message the user can see, as in a folder.
    #[must_use]
    pub fn excluded_over_search_hits(&self, ctx: &Context<'_>) -> bool {
        ctx.selection_from_search
            && ctx.selection_len > 1
            && self
                .mutates
                .is_some_and(|kind| kind.representative().requires_confirmation())
    }

    /// Unflag over a selection where nothing reads as flagged has nothing to do, so it is
    /// absent there (#314) rather than offered as a gesture that changes nothing.
    #[must_use]
    pub fn nothing_to_unflag(&self, ctx: &Context<'_>) -> bool {
        self.mutates == Some(MutationKind::Unflag) && !ctx.selection_has_flagged
    }
}

/// Look an action up by identifier — what the harness does.
#[must_use]
pub fn by_id(id: &str) -> Option<&'static Action> {
    ACTIONS.iter().find(|a| a.id == id)
}

/// The palette's contents: a filtered view of the register, never a list of its own.
#[must_use]
pub fn palette(ctx: &Context<'_>) -> Vec<&'static Action> {
    ACTIONS.iter().filter(|a| a.is_available(ctx)).collect()
}

#[cfg(test)]
mod tests;
