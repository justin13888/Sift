//! D-98's register, invoked — the one place a gesture becomes an intent.
//!
//! # Why this is not in a shell, and why it is not in the application either
//!
//! It was in a shell. The enqueue, the journal write, the undo group and the capability gate
//! all lived in the harness, which meant the macOS shell had to grow a second copy of them to
//! let a person archive anything. Two implementations of "what a gesture does" is precisely
//! what D-65's harness exists to prevent: its claim is that it drives the application through
//! the entry points a shell uses, and a shell that had to reimplement the gesture would make
//! that claim false about the only part that writes to disk.
//!
//! It is not in `sift-app` either, and the reason is D-59 rather than taste. The action
//! register is presentation-layer, `sift-app` is application-layer, and the edges point one
//! way. So the gesture lives here, beside D-18's registry, where both the register and the
//! application are in scope — which is also where a shell already is.
//!
//! # The order that matters
//!
//! **The journal is written before the store.** D-74 makes the store discardable and the
//! journal not, and the reverse order loses a mutation the user watched succeed. The failure
//! this order *can* leave is an intent enqueued whose optimistic effect was never applied,
//! which is invisible and self-correcting because the overlay is derived from the queue.
//!
//! # The undo group is assigned at the gesture
//!
//! Not per message. That is what makes FR-17's bulk operation one undoable unit rather than a
//! hundred, and it is decided here because here is where the gesture is.

use sift_foundation::identity::LocalId;
use sift_mutations::intent::Intent;
use sift_presentation::action::{self, Action, Context, MutationKind};
use sift_provider::capability::{Capabilities, JunkReporting};

use crate::Session;

/// D-86's undo record. **In the layer, not the shell.**
///
/// A window shell is destroyed when its window closes, in a product that runs with no window
/// at all — so a user who archives a message and closes the window would have a countdown that
/// dies with the view, which is not a decision anyone made. The layer holds it; a shell renders
/// it, and the always-on surface can present it when there is no window.
///
/// It survives a window closing and **not** a quit: a compensation offered at the next launch
/// would act on a gesture the user has lost the context for.
#[derive(Debug, Clone)]
pub struct Undoable {
    /// D-85's group. One gesture, however many messages — which is what makes FR-17's bulk
    /// operation one undoable unit rather than a hundred.
    pub undo_group: u128,
    pub action: &'static str,
    /// What it did, for the affordance's own words.
    pub intent: &'static str,
    pub messages: usize,
    /// When the gesture happened. The countdown is `L22_UNDO_WINDOW` from here.
    pub at_millis: u64,
    /// Whether FR-15's **timed** window applies, as opposed to ordinary reversibility.
    ///
    /// Only intents that remove the message from the view the user is looking at. Mark-read,
    /// flag and tag leave the message in front of the user, where the affordance that applied
    /// the change is also the one that reverses it — and a countdown on every message the
    /// reader marks read would make the mechanism worthless by making it constant.
    pub timed: bool,
    /// D-40's junk-reporting value over the selection the gesture acted on, captured then.
    /// What a junk report did — a report or a move — is a fact of the accounts it went to,
    /// and the selection has moved on by the time the affordance is drawn (#313).
    pub junk_reporting: JunkReporting,
}

impl Undoable {
    /// Whether the countdown is still running.
    #[must_use]
    pub fn within_window(&self, now_millis: u64) -> bool {
        self.timed
            && now_millis.saturating_sub(self.at_millis)
                < sift_foundation::limits::L22_UNDO_WINDOW.as_millis() as u64
    }

    /// Milliseconds left on the countdown, or zero.
    #[must_use]
    pub fn remaining_millis(&self, now_millis: u64) -> u64 {
        let window = sift_foundation::limits::L22_UNDO_WINDOW.as_millis() as u64;
        window.saturating_sub(now_millis.saturating_sub(self.at_millis))
    }
}

/// What one gesture did.
#[derive(Debug, Clone)]
pub struct Gesture {
    pub action: &'static str,
    /// Whether this action mutates at all. A navigation is a legal gesture that enqueues
    /// nothing, and reporting that as "0 enqueued" would read as a failure.
    pub mutates: bool,
    /// The intent's name, where there was one.
    pub intent: Option<&'static str>,
    /// D-85's group. One per gesture, so undo takes back the gesture rather than a message.
    pub undo_group: u128,
    /// What was durably enqueued, in selection order.
    pub enqueued: Vec<LocalId>,
    /// What was not, and why. A message whose account is gone is skipped rather than fatal:
    /// the rest of a bulk gesture is still the user's.
    pub skipped: Vec<(LocalId, String)>,
    /// Whether the overlay hides it before any round trip.
    pub optimistic: bool,
}

/// Why an action is unavailable.
///
/// D-98 makes an unavailable action **absent** rather than disabled, and concedes the cost in
/// its own words: "one keystroke does nothing in one account with no visible reason". A shell
/// shows nothing. This exists so that the harness, the debug view and a diagnosis can say
/// which of the two gates closed, without putting the explanation in front of a user who did
/// not ask for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unavailable {
    /// Nothing in the selection belongs to an account, so no capabilities are known.
    NoAccountBehindTheSelection,
    /// The account declares it cannot do this.
    CapabilitiesDoNotPermitIt,
    /// The selection, the open message or the window is missing.
    ScopeNotSatisfied,
    /// Nothing behind this boundary can carry it out yet, whatever the account declares.
    ///
    /// **Distinct from the capability answer, deliberately.** Telling a person their provider
    /// cannot do something that no provider can do here sends them looking for a setting that
    /// would not help.
    NotReachableYet(&'static str),
    /// FR-17: an intent nothing can undo is not offered over several search results, whatever
    /// the account declares. A capability answer would send the user looking for a setting.
    ExcludedOverSearchHits,
    /// Unflag over a selection where nothing reads as flagged: there is nothing for it to do
    /// (#314). Neither the account nor the scope is the reason.
    NothingFlagged,
}

impl Unavailable {
    #[must_use]
    pub const fn explain(self) -> &'static str {
        match self {
            Self::NoAccountBehindTheSelection => {
                "nothing in the selection belongs to an account, so no capabilities are known"
            }
            Self::CapabilitiesDoNotPermitIt => {
                "the account's declared capabilities do not permit it"
            }
            Self::ScopeNotSatisfied => {
                "its scope is not satisfied — check the selection, the open message, or the window"
            }
            Self::NotReachableYet(why) => why,
            Self::ExcludedOverSearchHits => {
                "it cannot be undone, so it is not offered over several search results (FR-17)"
            }
            Self::NothingFlagged => "nothing in the selection is flagged",
        }
    }
}

impl Session {
    /// What is true right now, for deciding enablement.
    #[must_use]
    pub fn action_context<'a>(&self, capabilities: &'a Option<Capabilities>) -> Context<'a> {
        self.context(capabilities, self.selection_has_flagged())
    }

    fn context<'a>(&self, capabilities: &'a Option<Capabilities>, flagged: bool) -> Context<'a> {
        Context {
            selection_len: self.app().selection.len(),
            selection_is_thread: self.app().selection_is_thread(),
            selection_from_search: self.app().selection_from_search,
            selection_has_flagged: flagged,
            has_open_message: self.app().open_message.is_some(),
            open_sender_attested: self.app().open_sender_attested(),
            has_window: self.app().has_window,
            capabilities: capabilities.as_ref(),
        }
    }

    /// [`Self::action_context`] for one action. The selection's rows are read for their flag
    /// only where the action is unflag, the one it decides, so a shell asking after each
    /// item of a menu reads no row for the others.
    fn context_for<'a>(
        &self,
        action: &Action,
        capabilities: &'a Option<Capabilities>,
    ) -> Context<'a> {
        let flagged = action.mutates == Some(MutationKind::Unflag) && self.selection_has_flagged();
        self.context(capabilities, flagged)
    }

    /// Whether an action is available — which is what decides whether a shell draws it.
    #[must_use]
    pub fn action_available(&self, id: &str) -> bool {
        let capabilities = self.app().selection_capabilities();
        action::by_id(id).is_some_and(|a| a.is_available(&self.context_for(a, &capabilities)))
    }

    /// D-40's junk-reporting value over the selection: the intersection of its accounts'
    /// (D-99), or [`JunkReporting::None`] where nothing is selected or no account holds it.
    ///
    /// What lets a shell word the junk affordance as what the accounts will do — a report or
    /// a move — from the declared capability rather than from a provider's name (#313).
    #[must_use]
    pub fn selection_junk_reporting(&self) -> JunkReporting {
        self.app()
            .selection_capabilities()
            .map_or(JunkReporting::None, |c| c.junk_reporting)
    }

    /// Whether any message in the selection reads as flagged — the row a shell draws, so the
    /// overlay decides where a flag or unflag is still on its way (D-51). What offers
    /// `message.unflag` (#314).
    ///
    /// A message no account holds, one the overlay hides, or a store that cannot be read
    /// counts as not flagged, which withholds unflag rather than offering one that would
    /// change nothing. It stops at the first flagged message.
    #[must_use]
    pub fn selection_has_flagged(&self) -> bool {
        self.app().selection.iter().any(|&message| {
            let Some(owner) = self
                .app()
                .owner_of(message)
                .cloned()
                .or_else(|| self.app().owner_of_stored(message))
            else {
                return false;
            };
            self.app()
                .accounts()
                .find(|(name, _)| **name == owner)
                .and_then(|(_, account)| sift_app::rows::message_row(account, message).ok()?)
                .is_some_and(|row| row.flagged)
        })
    }

    /// Why an action is not available, or `None` where it is.
    #[must_use]
    pub fn why_unavailable(&self, id: &str) -> Option<Unavailable> {
        let capabilities = self.app().selection_capabilities();
        let action = action::by_id(id)?;
        let context = self.context_for(action, &capabilities);
        if action.is_available(&context) {
            return None;
        }
        if let sift_presentation::action::Reach::NotYet(why) = action.reach {
            return Some(Unavailable::NotReachableYet(why));
        }
        if action.excluded_over_search_hits(&context) {
            return Some(Unavailable::ExcludedOverSearchHits);
        }
        // Only once the scope and the account would allow it, so a selection no account holds
        // is still told that rather than told nothing is flagged.
        let permitted = action
            .mutates
            .zip(capabilities.as_ref())
            .is_some_and(|(kind, caps)| kind.representative().permitted_by(caps));
        if context.selection_len > 0 && permitted && action.nothing_to_unflag(&context) {
            return Some(Unavailable::NothingFlagged);
        }
        Some(if action.mutates.is_some() && capabilities.is_none() {
            Unavailable::NoAccountBehindTheSelection
        } else if action.mutates.is_some() {
            Unavailable::CapabilitiesDoNotPermitIt
        } else {
            Unavailable::ScopeNotSatisfied
        })
    }

    /// The palette: a **filtered view of the register**, never a list of its own.
    #[must_use]
    pub fn palette(&self) -> Vec<&'static Action> {
        let capabilities = self.app().selection_capabilities();
        action::palette(&self.action_context(&capabilities))
    }

    /// Invoke an action over the current selection.
    ///
    /// `parameter` carries what the gesture supplies and the register does not — a folder for
    /// a move, a name for a tag. `confirmed` answers FR-14's single exception, and is ignored
    /// by every action that does not require it.
    ///
    /// # Errors
    /// The identifier is not in the register, the action is unavailable, a required parameter
    /// is missing, confirmation is required and absent, a pause or a resume of every account
    /// could not be recorded, or the journal refused an intent —
    /// which is the one failure that must not be swallowed, because it means a gesture the
    /// user watched succeed would not survive a restart.
    pub fn invoke(
        &mut self,
        id: &str,
        parameter: Option<&str>,
        confirmed: bool,
        now: u64,
    ) -> Result<Gesture, String> {
        let action =
            action::by_id(id).ok_or_else(|| format!("no action `{id}` in the register"))?;
        if let Some(why) = self.why_unavailable(id) {
            return Err(format!("`{id}` is not available: {}", why.explain()));
        }

        let Some(kind) = action.mutates else {
            self.carry_out(action.id)?;
            return Ok(Gesture {
                action: action.id,
                mutates: false,
                intent: None,
                undo_group: 0,
                enqueued: Vec::new(),
                skipped: Vec::new(),
                optimistic: false,
            });
        };

        let intent = build(kind, parameter)?;
        if intent.requires_confirmation() && !confirmed {
            // FR-14's single exception. **Confirmed before it is issued** rather than undone
            // after, and never applied optimistically ahead of the server — because there is
            // nothing to undo once it has happened.
            return Err(format!("`{id}` requires confirmation before it is issued"));
        }

        // At the gesture rather than per message: FR-17's bulk operation is one undoable unit.
        let undo_group = self.app_mut().next_intent_id();
        let junk_reporting = self.selection_junk_reporting();
        let mut enqueued = Vec::new();
        let mut skipped = Vec::new();
        let mut origins: Vec<(LocalId, Intent, Option<i64>)> = Vec::new();

        for message in self.app().selection.clone() {
            let Some(owner) = self
                .app()
                .owner_of(message)
                .cloned()
                .or_else(|| self.app().owner_of_stored(message))
            else {
                skipped.push((message, "no account holds this message".to_owned()));
                continue;
            };
            // **A destination is a folder of this message's own account** (#196). D-83's
            // identity is local to one account, so the number a picker offered for one names a
            // different folder, or none, in another — and a selection may span accounts.
            if let Intent::MoveTo { folder } = &intent {
                let folder = *folder;
                let account = self.app_mut().account(&owner)?;
                if !sift_app::folder::holds(account, folder)? {
                    skipped.push((
                        message,
                        format!("`{owner}` has no folder {folder} to move this message to"),
                    ));
                    continue;
                }
            }
            let account = self.app_mut().account(&owner)?;
            // **Where it was, captured now.** FR-15 reverses an archive by moving the message
            // back, and "back" is a fact that only exists before the gesture: once the overlay
            // hides the row and the provider applies the change, nothing says where it came
            // from. Read here, or the most common destructive action in the product has no
            // undo at all — which is exactly what the first run of this showed.
            let restore_to = origin(account, message);
            // Journal first, store second — D-74's ordering. The reverse loses a mutation the
            // user watched succeed.
            self.app_mut()
                .enqueue_intent(&owner, message, &intent, undo_group, now)?;
            origins.push((message, intent.clone(), restore_to));
            enqueued.push(message);
        }

        // The record is kept only where there is something to take back. A gesture that
        // enqueued nothing has nothing to compensate, and offering undo for it would be a
        // control that does nothing.
        if !enqueued.is_empty() {
            self.undoable = Some(Undoable {
                undo_group,
                action: action.id,
                intent: intent.name(),
                messages: enqueued.len(),
                at_millis: now,
                timed: intent.removes_from_view(),
                junk_reporting,
            });
            self.undone.clear();
            self.undone = origins;
        }

        Ok(Gesture {
            action: action.id,
            mutates: true,
            intent: Some(intent.name()),
            undo_group,
            enqueued,
            skipped,
            optimistic: intent.applies_optimistically(),
        })
    }

    /// What could be undone right now, if anything.
    #[must_use]
    pub fn undoable(&self) -> Option<&Undoable> {
        self.undoable.as_ref()
    }

    /// FR-15 — reverse the last gesture.
    ///
    /// **Executed as the compensation, never as a queue retraction.** The original may already
    /// have reached the server; a design that tries to cancel in flight has two outcomes to
    /// reason about, and one that always compensates has one.
    ///
    /// Nothing is withheld to make this cheap. D-86 rejected holding the intent back for the
    /// duration of the window, because that reintroduces a race at the end of every window
    /// against a flush that may already have started — on the most frequent destructive action
    /// in the product. The saving arrives anyway: intents flush on the scheduler's tick, and an
    /// archive and its compensation inside one interval collapse under the coalescing rule that
    /// already exists.
    ///
    /// **What a compensation restores is local state, never a remote side effect.** Reporting
    /// not-junk returns the message and tells the provider it was wrong; it cannot un-train the
    /// classifier, and this must not be described as promising that.
    ///
    /// # Errors
    /// There is nothing to undo, the intent has no compensation, or the journal refused one.
    pub fn undo_last(&mut self, now: u64) -> Result<Gesture, String> {
        let record = self.undoable.clone().ok_or("there is nothing to undo")?;
        if self.undone.is_empty() {
            return Err("there is nothing to undo".to_owned());
        }
        // Cloned rather than taken: a failed undo must leave the record standing. Consuming it
        // on the way *in* means a compensation that could not be built also destroys the only
        // affordance for building it, and the user is told there is nothing to undo about a
        // gesture they just watched happen.
        let undone = self.undone.clone();

        // The undo is its own gesture with its own group, because it is its own thing that
        // happened — and because undoing an undo is a redo, which falls out for free.
        let undo_group = self.app_mut().next_intent_id();
        let mut enqueued = Vec::new();
        let mut skipped = Vec::new();
        let mut name = "";

        for (message, original, restore_to) in undone {
            // `restore_to` was read at the gesture, before the overlay hid the row. A
            // compensation that moved mail to a folder nobody chose would be worse than one
            // that did not run, so an intent with no recorded origin is reported rather than
            // guessed at.
            let Some(compensation) = original.compensation(restore_to) else {
                skipped.push((
                    message,
                    format!("`{}` has no compensation", original.name()),
                ));
                continue;
            };
            name = compensation.name();
            let Some(owner) = self
                .app()
                .owner_of(message)
                .cloned()
                .or_else(|| self.app().owner_of_stored(message))
            else {
                skipped.push((message, "no account holds this message".to_owned()));
                continue;
            };
            // An undone archive is a move back, and the folder is the whole of it — carried as
            // the intent's parameter.
            self.app_mut()
                .enqueue_intent(&owner, message, &compensation, undo_group, now)?;
            enqueued.push(message);
        }

        if enqueued.is_empty() {
            // The record stands, so the user can be told why rather than told nothing.
            return Err(format!(
                "`{}` could not be undone: {}",
                record.intent,
                skipped
                    .first()
                    .map_or("nothing was reversible", |(_, why)| why.as_str())
            ));
        }
        // Only now: the gesture has been reversed, so there is nothing left to reverse.
        self.undoable = None;
        self.undone.clear();
        Ok(Gesture {
            action: "undo.last-gesture",
            mutates: true,
            intent: Some(name),
            undo_group,
            enqueued,
            skipped,
            optimistic: true,
        })
    }
}

/// FR-15's origin: the location a gesture takes `message` out of, which is where its
/// compensation puts it back — `None` where it is in no folder the provider still enumerates.
///
/// **The inbox, where the message is in it.** On an account whose archive semantics are remove
/// from inbox, that is the one location archive takes away, and on any account it is where
/// triage happens. A message in the inbox is often in another location too — an inbox tab is a
/// folder of its own (#298) — and it was the lowest local identifier that used to win, which
/// could be the tab: undoing the archive then moved the message into the tab and left it out
/// of the inbox (#315).
///
/// Elsewhere, a folder with no special use before one with a role, because that is a place
/// somebody filed it; archive, sent and drafts after those; trash and spam last, since a
/// message in one of them and anywhere else is on its way out of the other. The local
/// identifier only breaks a tie between locations of the same rank, so the answer is stable.
///
/// The role names are the ones `sift_sync::ingest::special_use_name` writes.
fn origin(account: &sift_app::OpenAccount, message: LocalId) -> Option<i64> {
    account
        .store
        .store
        .query_row(
            "SELECT l.folder_id FROM message_location l JOIN folder f ON f.id = l.folder_id
             WHERE l.message_id = ?1 AND f.retired = 0
             ORDER BY CASE COALESCE(f.special_use, '')
                          WHEN 'Inbox' THEN 0
                          WHEN '' THEN 1
                          WHEN 'Trash' THEN 3
                          WHEN 'Spam' THEN 3
                          ELSE 2
                      END,
                      l.folder_id
             LIMIT 1",
            rusqlite::params![message.to_bytes().to_vec()],
            |r| r.get(0),
        )
        .ok()
}

/// The intent a gesture builds. Parameters come from the gesture, never from the register.
fn build(kind: MutationKind, parameter: Option<&str>) -> Result<Intent, String> {
    Ok(match kind {
        MutationKind::Archive => Intent::Archive,
        MutationKind::DeleteToTrash => Intent::DeleteToTrash,
        MutationKind::PermanentlyDelete => Intent::PermanentlyDelete,
        MutationKind::MoveTo => Intent::MoveTo {
            folder: parameter
                .ok_or("move-to needs a folder")?
                .parse()
                .map_err(|_| "folder must be a number")?,
        },
        MutationKind::Flag => Intent::Flag,
        MutationKind::Unflag => Intent::Unflag,
        MutationKind::MarkRead => Intent::MarkRead,
        MutationKind::MarkUnread => Intent::MarkUnread,
        MutationKind::AddTag => Intent::AddTag {
            name: parameter.ok_or("add-tag needs a name")?.to_owned(),
        },
        MutationKind::RemoveTag => Intent::RemoveTag {
            name: parameter.ok_or("remove-tag needs a name")?.to_owned(),
        },
        MutationKind::ReportJunk => Intent::ReportJunk,
        MutationKind::ReportNotJunk => Intent::ReportNotJunk,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use sift_app::App;

    /// One shape account holding a message in its inbox (folder 1), with a user folder (2 and
    /// 8), a trash (3) and an archive (4).
    fn session() -> (Session, LocalId) {
        let mut app = App::new();
        app.add_account("mail", "rich").expect("add");
        let account = app.account("mail").expect("open");
        account
            .store
            .store
            .execute(
                "INSERT INTO folder (id, remote_id, special_use, display_name, watched)
                 VALUES (2, 'work', NULL, 'Work', 0), (3, 'bin', 'Trash', 'Bin', 0),
                        (4, 'old', 'Archive', 'Old', 0), (8, 'kept', NULL, 'Kept', 0)",
                [],
            )
            .expect("folder");
        let id = account.ids.next();
        sift_app::insert_message(account, id, "a message", 100).expect("insert");
        app.selection = vec![id];
        (Session::new(app), id)
    }

    /// What the journal recorded for each intent, oldest first.
    fn journaled(session: &mut Session) -> Vec<(String, Option<String>)> {
        let account = session.app_mut().account("mail").expect("open");
        let mut stmt = account
            .store
            .journal
            .prepare("SELECT operation, parameter FROM intent ORDER BY created_millis, rowid")
            .expect("prepare");
        stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .expect("query")
            .map(|r| r.expect("row"))
            .collect()
    }

    #[test]
    fn a_move_and_its_undo_are_journaled_with_their_destination() {
        // The journal carried the operation's name and not its argument, so a restart
        // rebuilt a move with nowhere to go — which NFR-48 can only quarantine. An undone
        // archive is a move back, so this was every undo that had not yet flushed.
        let (mut session, _) = session();
        let gesture = session
            .invoke("message.move-to-folder", Some("2"), false, 1_000)
            .expect("move");
        assert_eq!(gesture.enqueued.len(), 1);
        session.undo_last(2_000).expect("undo");
        // The undo replaced the move it compensates before either flushed (D-86, #349), so
        // the one row left carries the undo's destination.
        assert_eq!(
            journaled(&mut session),
            [("move-to".to_owned(), Some("1".to_owned()))]
        );
    }

    /// Put `message` in `folders` and nowhere else.
    fn locate(session: &mut Session, message: LocalId, folders: &[i64]) {
        let account = session.app_mut().account("mail").expect("open");
        let id = message.to_bytes().to_vec();
        account
            .store
            .store
            .execute(
                "DELETE FROM message_location WHERE message_id = ?1",
                rusqlite::params![id],
            )
            .expect("clear");
        for folder in folders {
            account
                .store
                .store
                .execute(
                    "INSERT INTO message_location (message_id, folder_id) VALUES (?1, ?2)",
                    rusqlite::params![id, folder],
                )
                .expect("locate");
        }
    }

    #[test]
    fn an_undone_archive_returns_to_the_inbox_over_a_lower_numbered_location() {
        // #315: an inbox tab is a location of its own, and the provider may list it before
        // the inbox. The lowest identifier won, so the undo moved the message into the tab
        // and left it archived.
        let (mut session, id) = session();
        let account = session.app_mut().account("mail").expect("open");
        account
            .store
            .store
            .execute(
                "INSERT INTO folder (id, remote_id, special_use, display_name, watched)
                 VALUES (0, 'a-tab', NULL, 'A tab', 0)",
                [],
            )
            .expect("folder");
        locate(&mut session, id, &[0, 1]);
        session
            .invoke("message.archive", None, false, 1_000)
            .expect("archive");
        session.undo_last(2_000).expect("undo");
        // The move back subsumed the unflushed archive (#349).
        assert_eq!(
            journaled(&mut session),
            [("move-to".to_owned(), Some("1".to_owned()))]
        );
    }

    #[test]
    fn a_bulk_gesture_returns_each_message_to_its_own_folder() {
        // FR-17 and FR-15: one undo group, and one origin per message rather than per gesture.
        let (mut session, first) = session();
        let account = session.app_mut().account("mail").expect("open");
        let second = account.ids.next();
        sift_app::insert_message(account, second, "filed", 200).expect("insert");
        locate(&mut session, second, &[2]);
        session.app_mut().selection = vec![first, second];
        session
            .invoke("message.delete-to-trash", None, false, 1_000)
            .expect("trash");
        let undone = session.undo_last(2_000).expect("undo");
        assert_eq!(undone.enqueued, [first, second]);
        let journal = journaled(&mut session);
        assert_eq!(
            journal[2..],
            [
                ("move-to".to_owned(), Some("1".to_owned())),
                ("move-to".to_owned(), Some("2".to_owned())),
            ],
            "{journal:?}"
        );
    }

    #[test]
    fn below_the_inbox_a_filed_folder_outranks_archive_and_archive_outranks_trash() {
        // FR-15's fallback, each role folder numbered below the location that wins over it.
        for (located, origin) in [(&[3, 8][..], "8"), (&[4, 8], "8"), (&[3, 4], "4")] {
            let (mut session, id) = session();
            locate(&mut session, id, located);
            let moved = session.invoke("message.move-to-folder", Some("1"), false, 1_000);
            moved.expect("move");
            session.undo_last(2_000).expect("undo");
            // The move back replaced the unflushed move (#349), so it is the only row.
            let journal = journaled(&mut session);
            assert_eq!(journal.len(), 1, "{journal:?}");
            assert_eq!(journal[0].1.as_deref(), Some(origin), "{journal:?}");
        }
    }

    #[test]
    fn a_message_in_no_enumerated_folder_has_no_origin_and_is_not_guessed_at() {
        // A retired folder is not somewhere a message can be moved to (D-83), so it is no
        // origin either, and the undo is refused rather than sent somewhere nobody chose.
        let (mut session, id) = session();
        locate(&mut session, id, &[2]);
        let account = session.app_mut().account("mail").expect("open");
        account
            .store
            .store
            .execute("UPDATE folder SET retired = 1 WHERE id = 2", [])
            .expect("retire");
        session
            .invoke("message.archive", None, false, 1_000)
            .expect("archive");
        let refused = session.undo_last(2_000).expect_err("no origin");
        assert!(refused.contains("has no compensation"), "{refused}");
        assert!(session.undoable().is_some(), "the record stands");
    }

    #[test]
    fn a_destination_the_messages_own_account_does_not_have_is_refused() {
        // D-83's identity is local to one account: a number chosen in one names another
        // folder, or none, in the next. Moving there would file mail somewhere nobody chose.
        let (mut session, id) = session();
        let gesture = session
            .invoke("message.move-to-folder", Some("9"), false, 1_000)
            .expect("the gesture runs");
        assert!(
            gesture.enqueued.is_empty(),
            "a move to nowhere was enqueued"
        );
        assert_eq!(gesture.skipped.len(), 1);
        assert_eq!(gesture.skipped[0].0, id);
        assert!(journaled(&mut session).is_empty());
        assert!(session.undoable().is_none());
    }

    #[test]
    fn unflag_is_offered_once_the_row_reads_flagged_and_builds_the_unflag_intent() {
        // #314. Nothing is flagged, so unflag is absent and says why; a pending flag makes
        // the row read flagged through the overlay, and unflag then enqueues `unflag`.
        let (mut session, id) = session();
        let unflag = "message.unflag";
        assert!(!session.action_available(unflag));
        assert_eq!(
            session.why_unavailable(unflag),
            Some(Unavailable::NothingFlagged)
        );
        assert!(session.invoke(unflag, None, false, 500).is_err());
        session
            .invoke("message.flag", None, false, 1_000)
            .expect("flag");
        assert!(session.selection_has_flagged());
        assert!(session.action_available(unflag));
        let gesture = session.invoke(unflag, None, false, 2_000).expect("unflag");
        assert_eq!(gesture.intent, Some("unflag"));
        assert_eq!(gesture.enqueued, [id]);
        // The unflag annihilated the unflushed flag, and the journal follows (#349).
        assert!(journaled(&mut session).is_empty());
        assert!(!session.action_available(unflag), "the row reads unflagged");
    }

    #[test]
    fn several_search_hits_are_not_destroyed_even_when_confirmed() {
        // FR-17 (#311): one confirmation over a result set nobody read is the loss the rule
        // exists to prevent, so the gesture is refused before anything is journaled.
        let (mut session, first) = session();
        let account = session.app_mut().account("mail").expect("open");
        let second = account.ids.next();
        sift_app::insert_message(account, second, "another hit", 200).expect("insert");
        session.app_mut().selection = vec![first, second];
        session.app_mut().selection_from_search = true;
        let destroy = "message.permanently-delete";
        assert!(!session.action_available(destroy));
        assert_eq!(
            session.why_unavailable(destroy),
            Some(Unavailable::ExcludedOverSearchHits)
        );
        let refused = session
            .invoke(destroy, None, true, 1_000)
            .expect_err("refused");
        assert!(refused.contains("FR-17"), "{refused}");
        assert!(journaled(&mut session).is_empty());
        // One hit is one message the user can see.
        session.app_mut().selection = vec![first];
        let gesture = session.invoke(destroy, None, true, 2_000).expect("one hit");
        assert_eq!(gesture.enqueued, [first]);
    }
}
