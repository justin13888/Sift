//! Carrying a gesture out: every read first, then one write for each account (#469).
//!
//! # What a refusal part way leaves
//!
//! A gesture over several accounts is several journals, and nothing commits to two of them at
//! once. So **the atomic unit is one account's share**: a row its journal refuses, or a disk
//! with no room for the commit, rolls the whole share back, and the other accounts are still
//! tried. What comes of it is then one of two things.
//!
//! - **Nothing was committed.** The gesture is an error. The queue is as it was, and so is the
//!   gesture before it, which can still be undone.
//! - **Something was.** The gesture happened, to that much: the rest is reported as skipped,
//!   and the undo covers exactly what was committed. What did commit is not reversed on its
//!   own — it may be on its way to the server, and a person who sees most of a selection leave
//!   the list can take it back themselves.
//!
//! Everything that can fail without having changed anything is therefore done before the first
//! commit, and nothing after it returns early.
//!
//! # What was already so is neither
//!
//! A message known to be as the gesture asks, or to be already where it would be put, is
//! **unchanged**: nothing is enqueued for it and nothing recorded, so an undo leaves it as it was
//! (FR-15, #476, #482). An undo is held to the same rule. Whether a change and the opposite one
//! after it cancel is the queue's to decide, by the stored state at the second (#483).
//!
//! **One that only reads as asked is sent the change, and is not recorded** (#498). Nothing keeps
//! the state of a message in a folder no sync reads, so leaving the change out could lose it. But
//! the person saw nothing change, and an undo that marked it unread would be changing it.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use sift_app::OpenAccount;
use sift_app::pending::Pending;
use sift_app::rows::{self, Folders};
use sift_foundation::identity::LocalId;
use sift_mutations::intent::Intent;
use sift_presentation::action::{self, Action};
use sift_provider::capability::JunkReporting;

use super::{Gesture, Undoable, build};
use crate::Session;

/// One message of a gesture, with everything about it that had to be read.
pub(super) struct Item {
    /// Its place in what the gesture was made over.
    at: usize,
    message: LocalId,
    intent: Intent,
    /// Where the gesture takes it out of, for its compensation to put it back.
    origin: Option<i64>,
    /// Whether an undo takes it back: the message did not already read as asked.
    recorded: bool,
}

/// What a gesture finds of one message.
#[derive(Default)]
struct Standing {
    /// It is known to be as asked, so there is nothing to send.
    already_so: bool,
    /// It reads as asked, known or not, so there is nothing to undo.
    reads_so: bool,
    origin: Option<i64>,
}

/// A gesture between its first read and its record.
#[derive(Default)]
pub(super) struct Carried {
    undo_group: u128,
    /// What each account is to enqueue, by its name.
    shares: BTreeMap<String, Vec<Item>>,
    /// Whether each account asked has the folder a move is to.
    has_destination: HashMap<String, bool>,
    /// What is pending on each account asked. One for each and not one between them, because a
    /// selection can take turns between accounts and each turn would make it again.
    pending: HashMap<String, Pending>,
    /// The folders of each account asked. `None` where they could not be read.
    folders: HashMap<String, Option<Folders>>,
    /// Every account the gesture is over, those it changes nothing of included.
    owners: BTreeSet<String>,
    committed: Vec<Item>,
    /// What was already as asked.
    unchanged: Vec<Item>,
    skipped: Vec<(usize, LocalId, String)>,
    /// The places of those skipped because their account's journal refused its share, which are
    /// the ones asking again could still enqueue.
    refused: HashSet<usize>,
    /// Why the first journal that refused did.
    refusal: Option<String>,
}

impl Carried {
    pub(super) fn new(undo_group: u128) -> Self {
        Self {
            undo_group,
            ..Self::default()
        }
    }

    fn skip(&mut self, at: usize, message: LocalId, why: String) {
        self.skipped.push((at, message, why));
    }

    /// Put a change to `message` in its account's share, or among what was already so.
    fn take(
        &mut self,
        account: &OpenAccount,
        owner: String,
        (at, message, intent): (usize, LocalId, Intent),
    ) {
        if !self.owners.contains(&owner) {
            self.owners.insert(owner.clone());
        }
        // Where it is not known, the gesture does as it was asked.
        let standing = self.standing(account, &owner, message, &intent);
        let item = Item {
            at,
            message,
            intent,
            origin: standing.origin,
            recorded: !standing.reads_so,
        };
        if standing.already_so {
            self.unchanged.push(item);
        } else {
            self.shares.entry(owner).or_default().push(item);
        }
    }

    /// Whether `message` is as `intent` asks, and where `intent` takes it out of.
    ///
    /// **Where it was is captured now.** FR-15 reverses an archive by moving the message back, and
    /// "back" is a fact that only exists before the gesture: once the overlay hides the row and
    /// the provider applies the change, nothing says where it came from. Both are read with what
    /// is pending over the store (D-51), so a second move is undone to where the first put it.
    fn standing(
        &mut self,
        account: &OpenAccount,
        owner: &str,
        message: LocalId,
        intent: &Intent,
    ) -> Standing {
        let moves = matches!(
            intent,
            Intent::Archive | Intent::DeleteToTrash | Intent::MoveTo { .. }
        );
        if !self.pending.contains_key(owner) {
            self.pending.insert(owner.to_owned(), Pending::default());
        }
        if !self.folders.contains_key(owner) {
            self.folders.insert(owner.to_owned(), Folders::of(account));
        }
        let Some(pending) = self.pending.get_mut(owner) else {
            return Standing::default();
        };
        let folders = self.folders.get(owner).and_then(Option::as_ref);
        if !moves {
            let holds = rows::already_holds(account, pending, folders, message, intent);
            return Standing {
                already_so: holds.known == Some(true),
                reads_so: holds.shown == Some(true),
                origin: None,
            };
        }
        folders
            .and_then(|folders| rows::moved(account, pending, folders, message, intent))
            .map_or_else(Standing::default, |moved| Standing {
                already_so: moved.already_there,
                reads_so: moved.already_there,
                origin: moved.origin,
            })
    }

    pub(super) fn has_share(&self, owner: &str) -> bool {
        self.shares.contains_key(owner)
    }

    pub(super) fn owners(&self) -> impl Iterator<Item = &str> {
        self.owners.iter().map(String::as_str)
    }

    /// How many messages nothing more will be done about.
    pub(super) fn settled(&self) -> usize {
        self.committed.len() + self.unchanged.len() + self.skipped.len()
    }

    /// Everything has been read, and [`next_step`](Self::next_step) may be asked. Each share is
    /// turned round, so that a step comes off its end and moves none of the rest.
    pub(super) fn ready(&mut self) {
        self.pending = HashMap::new();
        self.folders = HashMap::new();
        for share in self.shares.values_mut() {
            share.reverse();
        }
    }

    pub(super) fn has_more(&self) -> bool {
        !self.shares.is_empty()
    }

    /// The next `messages` of one account, in the order they were selected, with the rest of
    /// its share. The rest is out of this until it is given back.
    pub(super) fn next_step(&mut self, messages: usize) -> Option<(String, Vec<Item>, Vec<Item>)> {
        let (owner, mut rest) = self.shares.pop_first()?;
        let mut step = rest.split_off(rest.len().saturating_sub(messages));
        step.reverse();
        Some((owner, step, rest))
    }

    pub(super) fn put_back(&mut self, owner: String, rest: Vec<Item>) {
        if !rest.is_empty() {
            self.shares.insert(owner, rest);
        }
    }

    /// Leave alone what is left of a share whose account has just refused a step of it.
    pub(super) fn refuse_too(&mut self, rest: Vec<Item>) {
        let why = self.skipped.last().map(|(_, _, why)| why.clone());
        let why = why.unwrap_or_default();
        for item in rest {
            self.refused.insert(item.at);
            self.skip(item.at, item.message, why.clone());
        }
    }

    /// Leave alone a share whose account is no longer there.
    pub(super) fn lose(&mut self, items: Vec<Item>) {
        for item in items {
            self.skip(
                item.at,
                item.message,
                "its account has been removed".to_owned(),
            );
        }
    }

    /// Put what was done and what was not back in the order the gesture was made over. It was
    /// by account until here.
    fn in_order(&mut self) {
        self.committed.sort_unstable_by_key(|item| item.at);
        self.unchanged.sort_unstable_by_key(|item| item.at);
        self.skipped.sort_unstable_by_key(|(at, _, _)| *at);
    }

    fn into_gesture(self, action: &'static str, intent: &'static str, optimistic: bool) -> Gesture {
        Gesture {
            action,
            mutates: true,
            intent: Some(intent),
            undo_group: self.undo_group,
            enqueued: self.committed.iter().map(|item| item.message).collect(),
            unchanged: self.unchanged.iter().map(|item| item.message).collect(),
            skipped: self
                .skipped
                .into_iter()
                .map(|(_, message, why)| (message, why))
                .collect(),
            optimistic,
        }
    }
}

impl Session {
    /// Invoke an action over the current selection.
    ///
    /// `parameter` carries what the gesture supplies and the register does not — a folder for
    /// a move, a name for a tag. `confirmed` answers FR-14's single exception, and is ignored
    /// by every action that does not require it.
    ///
    /// A message selected twice is acted on once, and one known to be as asked not at all
    /// ([`Gesture::unchanged`]).
    ///
    /// # Errors
    /// The identifier is not in the register, the action is unavailable, a required parameter
    /// is missing, confirmation is required and absent, a pause or a resume of every account
    /// could not be recorded, or **no** account's journal took its share of the gesture —
    /// which is the one failure that must not be swallowed, because it means a gesture the
    /// user watched succeed would not survive a restart. Where some did, the rest is in
    /// [`Gesture::skipped`].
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

        if action.mutates.is_none() {
            self.carry_out(action.id)?;
            return Ok(Gesture {
                action: action.id,
                mutates: false,
                intent: None,
                undo_group: 0,
                enqueued: Vec::new(),
                unchanged: Vec::new(),
                skipped: Vec::new(),
                optimistic: false,
            });
        }

        let intent = intent_of(action, parameter, confirmed)?;
        let junk_reporting = self.selection_junk_reporting();
        let mut carried = Carried::new(self.app_mut().next_intent_id());
        for (at, message) in self.selected_once().into_iter().enumerate() {
            self.look_up(&mut carried, at, message, &intent)?;
        }
        self.commit(&mut carried, now);
        self.record(action, &intent, junk_reporting, carried, now)
    }

    /// The selection, in its order, each message once.
    pub(super) fn selected_once(&self) -> Vec<LocalId> {
        let mut named = HashSet::new();
        let selection = self.app().selection.iter().copied();
        selection.filter(|message| named.insert(*message)).collect()
    }

    /// Read what a gesture has to know about one message, writing nothing.
    pub(super) fn look_up(
        &mut self,
        carried: &mut Carried,
        at: usize,
        message: LocalId,
        intent: &Intent,
    ) -> Result<(), String> {
        let Some(owner) = self.owner(message) else {
            carried.skip(at, message, "no account holds this message".to_owned());
            return Ok(());
        };
        let account = self.app_mut().account(&owner)?;
        // **A destination is a folder of this message's own account** (#196). D-83's
        // identity is local to one account, so the number a picker offered for one names a
        // different folder, or none, in another — and a selection may span accounts.
        if let Intent::MoveTo { folder } = intent {
            let has = match carried.has_destination.get(&owner) {
                Some(has) => *has,
                None => {
                    let has = sift_app::folder::holds(account, *folder)?;
                    carried.has_destination.insert(owner.clone(), has);
                    has
                }
            };
            if !has {
                let why = format!("`{owner}` has no folder {folder} to move this message to");
                carried.skip(at, message, why);
                return Ok(());
            }
        }
        carried.take(account, owner, (at, message, intent.clone()));
        Ok(())
    }

    /// Enqueue each account's share, all of it or none. Nothing here returns early: by the
    /// second account, the first may have been changed.
    fn commit(&mut self, carried: &mut Carried, now: u64) {
        for (owner, share) in core::mem::take(&mut carried.shares) {
            self.commit_share(carried, &owner, share, now);
        }
    }

    /// Enqueue `share` for `owner`, all of it or none. Returns whether it was taken.
    pub(super) fn commit_share(
        &mut self,
        carried: &mut Carried,
        owner: &str,
        share: Vec<Item>,
        now: u64,
    ) -> bool {
        let items = share.iter().map(|item| (item.message, item.intent.clone()));
        let taken = self
            .app_mut()
            .enqueue_intents(owner, items, carried.undo_group, now);
        match taken {
            Ok(()) => {
                carried.committed.extend(share);
                true
            }
            Err(why) => {
                self.app_mut().diagnose_gesture_refused(owner, share.len());
                for item in share {
                    carried.refused.insert(item.at);
                    carried.skip(item.at, item.message, why.clone());
                }
                carried.refusal.get_or_insert(why);
                false
            }
        }
    }

    /// Record what a gesture did, so it can be taken back.
    pub(super) fn record(
        &mut self,
        action: &'static Action,
        intent: &Intent,
        junk_reporting: JunkReporting,
        mut carried: Carried,
        now: u64,
    ) -> Result<Gesture, String> {
        if carried.committed.is_empty()
            && let Some(why) = carried.refusal
        {
            return Err(why);
        }
        carried.in_order();
        // The record is kept only where there is something to take back. A gesture that changed
        // nothing the person saw has nothing to compensate, whatever it sent, and offering undo
        // for it would be a control that does nothing. The one before it can still be undone.
        let changed = carried.committed.iter().filter(|item| item.recorded);
        let undone: Vec<_> = changed
            .map(|item| (item.message, item.intent.clone(), item.origin))
            .collect();
        if !undone.is_empty() {
            self.undoable = Some(Undoable {
                undo_group: carried.undo_group,
                action: action.id,
                intent: intent.name(),
                messages: undone.len(),
                at_millis: now,
                timed: intent.removes_from_view(),
                junk_reporting,
            });
            self.undone = undone;
        }
        Ok(carried.into_gesture(action.id, intent.name(), intent.applies_optimistically()))
    }

    /// The account a message belongs to, by either way of asking.
    pub(super) fn owner(&self, message: LocalId) -> Option<String> {
        self.app()
            .owner_of(message)
            .cloned()
            .or_else(|| self.app().owner_of_stored(message))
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
    /// **An undo is refused in part as a gesture is.** What was compensated leaves the record,
    /// and what an account's journal refused stays in it, so asking again takes back the rest
    /// and nothing twice. What is known to be as it was before the gesture leaves the record too:
    /// there is nothing to reverse about it, and where that is all of it the undo is done.
    ///
    /// # Errors
    /// There is nothing to undo, the intent has no compensation, or no account's journal took
    /// its share. The record then stands, whole.
    pub fn undo_last(&mut self, now: u64) -> Result<Gesture, String> {
        if self.undoable().is_none() || self.undone.is_empty() {
            return Err("there is nothing to undo".to_owned());
        }
        // The undo is its own gesture with its own group, because it is its own thing that
        // happened — and because undoing an undo is a redo, which falls out for free.
        let mut carried = Carried::new(self.app_mut().next_intent_id());
        for at in 0..self.undone.len() {
            self.look_up_undone(&mut carried, at);
        }
        self.commit(&mut carried, now);
        self.record_undone(carried)
    }

    /// The compensation of the last gesture's change at `at`, writing nothing.
    pub(super) fn look_up_undone(&mut self, carried: &mut Carried, at: usize) {
        let Some((message, original, restore_to)) = self.undone.get(at) else {
            return;
        };
        let message = *message;
        // `restore_to` was read at the gesture, before the overlay hid the row. A
        // compensation that moved mail to a folder nobody chose would be worse than one
        // that did not run, so an intent with no recorded origin is reported rather than
        // guessed at.
        let Some(intent) = original.compensation(*restore_to) else {
            let why = format!("`{}` has no compensation", original.name());
            carried.skip(at, message, why);
            return;
        };
        let owner = self.owner(message);
        let Some((owner, account)) =
            owner.and_then(|owner| Some((owner.clone(), self.app_mut().account(&owner).ok()?)))
        else {
            carried.skip(at, message, "no account holds this message".to_owned());
            return;
        };
        // An undone archive is a move back, and the folder is the whole of it — carried as
        // the intent's parameter.
        carried.take(account, owner, (at, message, intent));
    }

    /// Take what an undo reversed out of the record, and leave what it could still reverse.
    pub(super) fn record_undone(&mut self, mut carried: Carried) -> Result<Gesture, String> {
        let record = self.undoable.clone().ok_or("there is nothing to undo")?;
        carried.in_order();
        // Where nothing was left out, there was nothing more to reverse, and that is an undo done
        // rather than one that failed.
        let reversed = carried.committed.first().or_else(|| {
            let whole = carried.skipped.is_empty();
            carried.unchanged.first().filter(|_| whole)
        });
        let Some(name) = reversed.map(|item| item.intent.name()) else {
            // The record stands, whole, so the user can be told why rather than told nothing —
            // and so that a compensation nothing took does not also destroy the only affordance
            // for asking for it again.
            return Err(format!(
                "`{}` could not be undone: {}",
                record.intent,
                carried
                    .skipped
                    .first()
                    .map_or("nothing was reversible", |(_, _, why)| why.as_str())
            ));
        };
        let mut next = 0;
        self.undone.retain(|_| {
            next += 1;
            carried.refused.contains(&(next - 1))
        });
        self.undoable = (!self.undone.is_empty()).then_some(Undoable {
            messages: self.undone.len(),
            ..record
        });
        Ok(carried.into_gesture("undo.last-gesture", name, true))
    }
}

/// What `action` asks for, where it has everything it needs to ask.
pub(super) fn intent_of(
    action: &Action,
    parameter: Option<&str>,
    confirmed: bool,
) -> Result<Intent, String> {
    let kind = action
        .mutates
        .ok_or_else(|| format!("`{}` changes no mail", action.id))?;
    let intent = build(kind, parameter)?;
    if intent.requires_confirmation() && !confirmed {
        // FR-14's single exception. **Confirmed before it is issued** rather than undone
        // after, and never applied optimistically ahead of the server — because there is
        // nothing to undo once it has happened.
        return Err(format!(
            "`{}` requires confirmation before it is issued",
            action.id
        ));
    }
    Ok(intent)
}

#[cfg(test)]
mod tests;
