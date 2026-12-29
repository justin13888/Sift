//! What is sent, and what is undone, for a message no sync keeps current (#498, FR-15, D-86).
//!
//! A server search stores what it finds, in folders no sync reads. So the state the store has of
//! such a message may be out of date, and only a real round trip shows what the server is left
//! with. These drive one: a mailbox of one inbox, which is watched, and one folder that is not.

use std::collections::BTreeMap;
use std::sync::{Mutex, MutexGuard};

use sift_provider::adapter::{
    Adapter, Change, Cursor, Delta, Envelope, Failure, MutationOutcome, Operation, PartDescriptor,
    Provenance, RemoteFolder, RemoteFolderId, RemoteMessageId, SearchTerm, SpecialUse,
    WireMutation,
};
use sift_provider::capability::Capabilities;

use super::pairs::PAIRS;
use super::*;

const NAME: &str = "mail";
const INBOX: &str = "inbox";
const FILED: &str = "filed";

/// What the server has of one message.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Held {
    folder: &'static str,
    read: bool,
    flagged: bool,
    tagged: bool,
}

impl Held {
    /// In the state `action` asks for, or in the opposite one.
    fn for_action(folder: &'static str, action: &str, holding: bool) -> Self {
        let mut held = Self {
            folder,
            ..Self::default()
        };
        held.set(action, holding);
        held
    }

    fn set(&mut self, action: &str, holding: bool) {
        match action {
            "message.mark-read" => self.read = holding,
            "message.mark-unread" => self.read = !holding,
            "message.flag" => self.flagged = holding,
            "message.unflag" => self.flagged = !holding,
            "message.add-tag" => self.tagged = holding,
            "message.remove-tag" => self.tagged = !holding,
            other => panic!("{other} is no state"),
        }
    }

    fn holds(&self, action: &str) -> bool {
        let mut asked = self.clone();
        asked.set(action, true);
        asked == *self
    }
}

#[derive(Debug, Default)]
struct Mailbox {
    messages: BTreeMap<String, Held>,
    sent: Vec<Operation>,
}

#[derive(Clone)]
struct Server {
    capabilities: Capabilities,
    mailbox: Arc<Mutex<Mailbox>>,
}

#[derive(Debug)]
struct Unasked;

impl core::fmt::Display for Unasked {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("the test does not answer this")
    }
}

impl Server {
    fn mailbox(&self) -> MutexGuard<'_, Mailbox> {
        self.mailbox.lock().expect("mailbox")
    }

    fn held(&self, message: &str) -> Held {
        self.mailbox().messages[message].clone()
    }

    fn sent(&self) -> usize {
        self.mailbox().sent.len()
    }
}

impl Adapter for Server {
    type Error = Unasked;

    fn capabilities(&self) -> &Capabilities {
        &self.capabilities
    }
    fn enumerate_folders(&self) -> Result<Vec<RemoteFolder>, Unasked> {
        let folder = |id: &str, special_use| RemoteFolder {
            id: RemoteFolderId(id.to_owned()),
            display_name: id.to_owned(),
            special_use,
            parent: None,
            system: false,
        };
        Ok(vec![
            folder(INBOX, Some(SpecialUse::Inbox)),
            folder(FILED, None),
        ])
    }
    fn delta(&self, folder: &RemoteFolderId, cursor: Option<&Cursor>) -> Result<Delta, Unasked> {
        let mailbox = self.mailbox();
        let here = mailbox
            .messages
            .iter()
            .filter(|(_, m)| m.folder == folder.0);
        let changes = here.flat_map(|(id, _)| {
            let id = RemoteMessageId(id.clone());
            let changed = cursor.map(|_| Change::FlagsChanged { id: id.clone() });
            let provenance = Provenance::Discovered;
            [Change::Present { id, provenance }]
                .into_iter()
                .chain(changed)
        });
        Ok(Delta {
            changes: changes.collect(),
            next: Cursor(b"next".to_vec()),
            more: false,
        })
    }
    fn fetch_envelopes(&self, ids: &[RemoteMessageId]) -> Result<Vec<Envelope>, Unasked> {
        let mailbox = self.mailbox();
        let answer = ids.iter().filter_map(|id| {
            let held = mailbox.messages.get(&id.0)?;
            Some(Envelope {
                id: id.clone(),
                subject: Some(format!("needle {}", id.0)),
                received_at_millis: 1,
                folders: vec![RemoteFolderId(held.folder.to_owned())],
                tags: held.tagged.then(|| "work".to_owned()).into_iter().collect(),
                read: held.read,
                flagged: held.flagged,
                ..Envelope::default()
            })
        });
        Ok(answer.collect())
    }
    fn structure(&self, _: &RemoteMessageId) -> Result<Vec<PartDescriptor>, Unasked> {
        Err(Unasked)
    }
    fn fetch_part(&self, _: &RemoteMessageId, _: &str) -> Result<Vec<u8>, Unasked> {
        Err(Unasked)
    }
    fn apply(&self, batch: &[WireMutation]) -> Result<Vec<MutationOutcome>, Unasked> {
        let mut mailbox = self.mailbox();
        for WireMutation {
            message, operation, ..
        } in batch
        {
            mailbox.sent.push(operation.clone());
            let held = mailbox.messages.get_mut(&message.0).expect("held");
            match operation {
                Operation::SetRead(read) => held.read = *read,
                Operation::SetFlagged(flagged) => held.flagged = *flagged,
                Operation::AddTag(_) => held.tagged = true,
                Operation::RemoveTag(_) => held.tagged = false,
                other => panic!("{other:?} was not asked for"),
            }
        }
        Ok(vec![MutationOutcome::Applied; batch.len()])
    }
    fn watch(&self, _: &[RemoteFolderId]) -> Result<(), Unasked> {
        Err(Unasked)
    }
    fn search(&self, _: &[SearchTerm], _: usize) -> Result<Vec<RemoteMessageId>, Unasked> {
        let ids = self.mailbox().messages.keys().cloned().collect::<Vec<_>>();
        Ok(ids.into_iter().map(RemoteMessageId).collect())
    }
    fn classify(&self, _: &Unasked) -> Failure {
        Failure::Transient
    }
}

/// An account over a server holding `messages`, `m0` onwards, that has synced and then searched
/// it, so that it holds every one. All are selected.
fn searched(messages: &[Held]) -> (Session, Server, Vec<LocalId>) {
    let named = |(at, held): (usize, &Held)| (format!("m{at}"), held.clone());
    let server = Server {
        capabilities: sift_app::authorize::replayed().capabilities().clone(),
        mailbox: Arc::new(Mutex::new(Mailbox {
            messages: messages.iter().enumerate().map(named).collect(),
            sent: Vec::new(),
        })),
    };
    let mut app = App::new();
    app.add_account_of_kind(NAME, Box::new(server.clone()), sift_app::REPLAYED_KIND)
        .expect("added");
    app.sync(NAME, 10).expect("synced");
    app.set_writes_enabled(NAME, true).expect("authorized");
    app.search_with_server("needle", Some(NAME), 50)
        .expect("searched");
    let store = &app.account(NAME).expect("open").store.store;
    let ids: Vec<LocalId> = (0..messages.len())
        .map(|at| {
            let id: [u8; 16] = store
                .query_row(
                    "SELECT id FROM message WHERE remote_id = ?1",
                    [format!("m{at}")],
                    |r| r.get(0),
                )
                .expect("found");
            LocalId::from_bytes(id)
        })
        .collect();
    app.selection.clone_from(&ids);
    (Session::new(app), server, ids)
}

/// A flush expires what was enqueued L-17 ago, so a gesture is made at the time it is.
fn now() -> u64 {
    let since = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    u64::try_from(since.expect("after 1970").as_millis()).expect("fits")
}

/// Make a gesture over the selection, or undo the last where `action` is `None`.
fn make(session: &mut Session, action: Option<&str>, stepped: bool) -> Gesture {
    let tag = action.filter(|a| a.ends_with("-tag")).map(|_| "work");
    if !stepped {
        return match action {
            Some(action) => session.invoke(action, tag, false, now()),
            None => session.undo_last(now()),
        }
        .expect("made");
    }
    match action {
        Some(action) => session.begin_invoke(action, tag, false),
        None => session.begin_undo(),
    }
    .expect("begun");
    loop {
        if let Stepped::Ended(ended) = session.step_gesture(1, now()) {
            return ended.outcome.expect("made");
        }
    }
}

/// The gestures that can be made over a message that is already as they ask: unflag is offered
/// only where something reads as flagged.
fn offered_again() -> impl Iterator<Item = &'static str> {
    let actions = PAIRS.into_iter().map(|(action, _, _)| action);
    actions.filter(|action| *action != "message.unflag")
}

/// Send everything that is queued.
fn flush(session: &mut Session) {
    while !session
        .app_mut()
        .account(NAME)
        .expect("open")
        .queue
        .is_empty()
    {
        let flushed = session.app_mut().flush(NAME).expect("flushed");
        assert_eq!(flushed.error, None);
        assert!(flushed.report.applied > 0, "{flushed:?}");
    }
}

/// Send everything that is queued, and have a sync of the watched folders end after it.
fn settle(session: &mut Session) {
    flush(session);
    session.app_mut().sync(NAME, 10).expect("synced");
}

#[test]
fn marking_a_found_message_read_again_and_then_unread_leaves_it_unread() {
    // #498, as it was reproduced: the pair cancelled over a store that still said unread.
    let unread = Held::for_action(FILED, "message.mark-read", false);
    let (mut session, server, _) = searched(&[unread]);
    make(&mut session, Some("message.mark-read"), false);
    settle(&mut session);
    assert!(server.held("m0").read);
    make(&mut session, Some("message.mark-read"), false);
    make(&mut session, Some("message.mark-unread"), false);
    flush(&mut session);
    assert!(!server.held("m0").read, "the mark-unread was not sent");
}

#[test]
fn the_opposite_of_a_change_to_a_found_message_is_sent_after_a_sync() {
    for (first, second, _) in PAIRS {
        for undone in [false, true] {
            if !undone && !offered_again().any(|action| action == second) {
                continue; // The list reads unflagged again, so unflag is not offered over it.
            }
            for stepped in [false, true] {
                let what = format!("{first}, undone: {undone}, stepped: {stepped}");
                let (mut session, server, _) = searched(&[Held::for_action(FILED, first, false)]);
                make(&mut session, Some(first), stepped);
                settle(&mut session);
                assert!(server.held("m0").holds(first), "{what}");
                make(&mut session, (!undone).then_some(second), stepped);
                flush(&mut session);
                assert!(server.held("m0").holds(second), "{what}");
            }
        }
    }
}

#[test]
fn a_change_made_elsewhere_to_a_found_message_does_not_keep_a_gesture_from_being_sent() {
    // The store says that it is as asked, and it was when it was found. Nothing has said since.
    for action in offered_again() {
        let (mut session, server, _) = searched(&[Held::for_action(FILED, action, true)]);
        if let Some(held) = server.mailbox().messages.get_mut("m0") {
            held.set(action, false);
        }
        let gesture = make(&mut session, Some(action), false);
        assert_eq!(gesture.enqueued.len(), 1, "{action}");
        flush(&mut session);
        assert!(server.held("m0").holds(action), "{action}");
    }
}

#[test]
fn an_undo_leaves_a_found_message_that_already_was_as_asked() {
    // Sending and recording are two questions. Each is sent, because the store may be wrong of
    // it, and only what the person saw change is taken back.
    for (action, _, _) in PAIRS {
        for stepped in [false, true] {
            let what = format!("{action}, stepped: {stepped}");
            let was = [true, false, true].map(|holding| Held::for_action(FILED, action, holding));
            let (mut session, server, ids) = searched(&was);
            let gesture = make(&mut session, Some(action), stepped);
            assert_eq!(gesture.enqueued, ids, "{what}");
            assert!(gesture.unchanged.is_empty(), "{what}");
            assert_eq!(session.undoable().expect("one").messages, 1, "{what}");
            settle(&mut session);

            let undone = make(&mut session, None, stepped);
            assert_eq!(undone.enqueued, [ids[1]], "{what}");
            assert!(session.undoable().is_none(), "{what}");
            settle(&mut session);
            for (at, was) in was.iter().enumerate() {
                assert_eq!(server.held(&format!("m{at}")), *was, "{what}, m{at}");
            }
        }
    }
}

#[test]
fn a_gesture_that_changed_nothing_anyone_saw_leaves_the_undo_before_it() {
    for stepped in [false, true] {
        let read = Held::for_action(FILED, "message.mark-read", true);
        let (mut session, server, _) = searched(&[read]);
        make(&mut session, Some("message.flag"), stepped);
        let gesture = make(&mut session, Some("message.mark-read"), stepped);
        assert_eq!(gesture.enqueued.len(), 1);
        assert_eq!(session.undoable().expect("the flag's").intent, "flag");
        settle(&mut session);
        make(&mut session, None, stepped);
        flush(&mut session);
        let held = server.held("m0");
        assert!(held.read && !held.flagged, "{held:?}");
    }
}

#[test]
fn a_message_a_sync_keeps_current_is_sent_nothing_it_need_not_be() {
    for (first, second, _) in PAIRS {
        // As asked already, and then a change taken back before it was sent.
        let (mut session, server, ids) = searched(&[
            Held::for_action(INBOX, first, true),
            Held::for_action(INBOX, first, false),
        ]);
        let gesture = make(&mut session, Some(first), false);
        assert_eq!(gesture.unchanged, [ids[0]], "{first}");
        assert_eq!(gesture.enqueued, [ids[1]], "{first}");
        make(&mut session, None, false);
        assert!(held(&mut session, NAME).is_empty(), "{first}");

        session.app_mut().selection = vec![ids[1]];
        make(&mut session, Some(first), false);
        make(&mut session, Some(second), false);
        assert!(held(&mut session, NAME).is_empty(), "{first}");
        assert_eq!(server.sent(), 0, "{first}");

        // The same once one has been sent and a sync has read it back.
        make(&mut session, Some(first), false);
        settle(&mut session);
        assert_eq!(server.sent(), 1, "{first}");
        if offered_again().any(|action| action == first) {
            let again = make(&mut session, Some(first), false);
            assert_eq!(again.unchanged, [ids[1]], "{first}");
        }
    }
}

#[test]
fn a_change_is_sent_after_a_restart_until_a_whole_sync_has_read_the_folder() {
    // What was applied before the restart and not yet synced is in no record, so the store may
    // be behind it, in a watched folder too.
    for action in offered_again() {
        let (mut session, server, _) = searched(&[Held::for_action(INBOX, action, true)]);
        let queue = &mut session.app_mut().account(NAME).expect("open").queue;
        queue.restore([]);
        if let Some(held) = server.mailbox().messages.get_mut("m0") {
            held.set(action, false);
        }
        assert_eq!(make(&mut session, Some(action), false).enqueued.len(), 1);
        settle(&mut session);
        assert!(server.held("m0").holds(action), "{action}");
        let again = make(&mut session, Some(action), false);
        assert_eq!(again.unchanged.len(), 1, "{action}");
    }
}
