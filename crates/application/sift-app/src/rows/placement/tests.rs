//! Of which messages the stored read, flag and tag state is believed (#498).

use super::*;
use crate::App;
use crate::rows::already_holds;

/// An account whose message `1` is in its inbox, which is watched and live, beside a folder that
/// is not watched, one that is recovering, and one that is retired.
fn account(app: &mut App) -> (&mut OpenAccount, LocalId) {
    app.add_account("mail", "rich").expect("add");
    let account = app.account("mail").expect("open");
    account
        .store
        .store
        .execute_batch(
            "INSERT INTO folder (id, remote_id, display_name, watched, retired)
             VALUES (2, 'filed', 'Filed', 0, 0), (3, 'slow', 'Slow', 1, 0),
                    (4, 'gone', 'Gone', 1, 1);
             INSERT INTO folder_sync_state (folder_id, state)
             VALUES (1, 'Live'), (2, 'Live'), (3, 'Recovering'), (4, 'Live');",
        )
        .expect("folders");
    let id = LocalId::from_u128(1);
    crate::insert_message(account, id, "a message", 100).expect("insert");
    (account, id)
}

fn locate(account: &OpenAccount, message: LocalId, folders: &[i64]) {
    let store = &account.store.store;
    store
        .execute("DELETE FROM message_location", [])
        .expect("nowhere");
    for folder in folders {
        store
            .execute(
                "INSERT INTO message_location (message_id, folder_id) VALUES (?1, ?2)",
                rusqlite::params![message.to_bytes().to_vec(), folder],
            )
            .expect("located");
    }
}

/// Whether the message is known to be as `intent` asks. That it reads so is asserted.
fn known(account: &OpenAccount, message: LocalId, intent: &Intent) -> Option<bool> {
    let folders = Folders::of(account);
    let pending = &mut Pending::default();
    let holds = already_holds(account, pending, folders.as_ref(), message, intent);
    assert_eq!(holds.shown, Some(true), "{intent:?}");
    holds.known
}

#[test]
fn the_stored_state_is_known_only_where_a_sync_keeps_a_folder_of_the_message_current() {
    let mut app = App::new();
    let (account, id) = account(&mut app);
    let untag = Intent::RemoveTag {
        name: "work".to_owned(),
    };
    for (located, kept) in [
        (&[1][..], true),
        // One is enough, whatever else it is in.
        (&[1, 2, 3], true),
        (&[2], false),
        (&[3], false),
        (&[4], false),
        (&[], false),
    ] {
        locate(account, id, located);
        for intent in [&Intent::MarkUnread, &Intent::Unflag, &untag] {
            let known = known(account, id, intent);
            assert_eq!(known, kept.then_some(true), "{intent:?}, {located:?}");
        }
    }

    // What is pending is known wherever the message is, and says nothing of another state.
    account.queue.enqueue(1, id, Intent::Flag, 0);
    assert_eq!(known(account, id, &Intent::Flag), Some(true));
    assert_eq!(known(account, id, &Intent::MarkUnread), None);
}

#[test]
fn the_stored_state_is_not_known_while_the_store_may_be_behind() {
    let mut app = App::new();
    let (account, id) = account(&mut app);
    account.queue.fall_behind();
    assert_eq!(known(account, id, &Intent::MarkUnread), None);
    account.queue.retire_confirmed();
    assert_eq!(known(account, id, &Intent::MarkUnread), Some(true));
}
