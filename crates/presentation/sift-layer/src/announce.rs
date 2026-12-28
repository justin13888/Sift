//! D-67's callbacks as the layer makes them: what changed since the shell was last told,
//! computed on the hop and handed over with no lock held.

use sift_foundation::condition::AccountCondition;
use sift_foundation::identity::AccountId;

use crate::accounts::{Refused, Unreachable, synced_secs};
use crate::count;
use crate::layer::Layer;

/// Tell the shell about a condition that has changed since it was last told.
///
/// **D-67's callbacks, finally invoked.** The set was registered at initialization and stored
/// whole, and nothing on this side ever called one — so FR-2's requirement that
/// re-authentication reach the user *with no window open* could not be met by any shell,
/// because the only thing that could have woken one never fired.
///
/// Called from the main-loop hop, which is where D-48 requires every callback to arrive. The
/// session lock is released before any of them, because a shell is permitted to call back into
/// the layer on the next turn of its loop and holding it here would make that a deadlock
/// waiting for a schedule.
pub(crate) fn announce_conditions(layer: &Layer) {
    let Ok(mut session) = layer.locked() else {
        return;
    };
    let names: Vec<String> = session
        .app()
        .accounts()
        .map(|(name, _)| name.clone())
        .collect();
    let mut now = Vec::with_capacity(names.len());
    for name in &names {
        let Ok(condition) = session.app_mut().condition_of(name) else {
            continue;
        };
        let attention = session.app_mut().attention_of(name).unwrap_or(None);
        let app = session.app();
        let Some((_, account)) = app.accounts().find(|(n, _)| *n == name) else {
            continue;
        };
        // By the minute, which is the most a status line says of it — *synced 3 min ago* — so
        // two syncs in one minute restate nothing.
        let status = (
            synced_secs(account) / 60,
            account.server_unreachable.map(Unreachable::of),
            account.access_refused.and_then(Refused::of),
            // Either can change behind a condition that does not: a second reason beside the
            // first, or a pause on an account that needs a sign-in.
            attention,
            app.is_paused(name),
        );
        now.push((account.id.as_u128(), condition, status));
    }

    let Ok(mut last) = layer.conditions.lock() else {
        return;
    };
    let Ok(mut statuses) = layer.statuses.lock() else {
        return;
    };
    let mut changed = Vec::new();
    // #250 — the status beside an unchanged condition: told, never logged as a transition.
    let mut restated = Vec::new();
    for (id, condition, status) in now {
        let previous = last.insert(id, condition);
        let said = statuses.insert(id, status);
        if previous != Some(condition) {
            changed.push((id, previous, condition));
        } else if said.is_some_and(|said| said != status) {
            restated.push((id, condition));
        }
    }
    drop(statuses);
    drop(last);
    // NFR-55 — each D-49 transition, by the condition's own identifier and the account's local
    // one, written while the session is still held and before any callback can reenter it.
    for (id, previous, condition) in &changed {
        session
            .app_mut()
            .diagnose_condition(*id, *previous, *condition);
    }
    drop(session);

    for (id, _, condition) in changed {
        let account = AccountId::from_u128(id);
        layer.host.account_condition_changed(account, condition);
        // FR-2 is the one that must arrive with nothing on screen, so it gets its own
        // callback rather than being inferred from the condition by a shell that may have no
        // window to infer it in.
        if condition == AccountCondition::NeedsAuthentication {
            layer.host.reauthentication_needed(account);
        }
    }
    for (id, condition) in restated {
        layer
            .host
            .account_condition_changed(AccountId::from_u128(id), condition);
    }
}

/// Keep a fire's new mail until the next main-loop hop announces it — FR-23.
///
/// Merged per account rather than appended, so that two fires landing before one hop are one
/// announcement, and so that what is held is bounded by the number of accounts however long
/// the main loop is away.
pub(crate) fn hold_new_mail(layer: &Layer, arrived: Vec<sift_app::NewMail>) {
    if arrived.is_empty() {
        return;
    }
    let Ok(mut held) = layer.new_mail.lock() else {
        return;
    };
    for new in arrived {
        match held.entry(new.account.as_u128()) {
            std::collections::btree_map::Entry::Vacant(slot) => {
                slot.insert(new);
            }
            std::collections::btree_map::Entry::Occupied(mut slot) => {
                let kept = slot.get_mut();
                kept.delivered = kept.delivered.saturating_add(new.delivered);
                let received = |m: &Option<sift_app::rows::MessageRow>| {
                    m.as_ref().map(|r| (r.received_millis, r.id.as_u128()))
                };
                if received(&new.newest) > received(&kept.newest) {
                    kept.newest = new.newest;
                }
            }
        }
    }
}

/// Tell the shell about the new mail the wheel brought in since it was last told — FR-23.
///
/// Taken whole and the lock released before any call, for the reason [`announce_conditions`]
/// gives: a shell may call back into the layer from its handler.
fn announce_new_mail(layer: &Layer) {
    let arrived = {
        let Ok(mut held) = layer.new_mail.lock() else {
            return;
        };
        core::mem::take(&mut *held)
    };
    for new in arrived.into_values() {
        layer
            .host
            .new_mail(new.account, count(new.delivered), new.newest.as_ref());
    }
}

/// Keep a flush's reconciliation notices until the next main-loop hop announces them — D-38.
///
/// Merged per account and intent, so what is held is bounded by the accounts times the closed
/// intent set however long the main loop is away, and two flushes before one hop are one
/// notice with their counts added.
pub(crate) fn hold_notices(layer: &Layer, notices: Vec<sift_foundation::state::State>) {
    use sift_foundation::state::{Parameter, StateId};
    if notices.is_empty() {
        return;
    }
    let Ok(mut held) = layer.notices.lock() else {
        return;
    };
    for notice in notices {
        if notice.id() != StateId::ReconciliationNotice {
            continue;
        }
        if let [
            Parameter::Account(account),
            Parameter::Identified(intent),
            Parameter::Count(count),
        ] = notice.parameters()
        {
            let kept = held.entry((account.as_u128(), *intent)).or_default();
            *kept = kept.saturating_add(*count);
        }
    }
}

/// Tell the shell what the provider refused since it was last told — D-38, the ninth callback.
///
/// Taken whole and the lock released before any call, for the reason [`announce_conditions`]
/// gives.
fn announce_notices(layer: &Layer) {
    let held = {
        let Ok(mut held) = layer.notices.lock() else {
            return;
        };
        core::mem::take(&mut *held)
    };
    for ((account, intent), count) in held {
        layer
            .host
            .reconciliation_notice(AccountId::from_u128(account), intent, count);
    }
}

/// Tell the shell which accounts a refused call may now be asked again for — D-122.
///
/// Run on the main-loop hop a job posts once it has given its adapters back, so an account
/// refused as busy is announced on the first hop that finds it home. One still out stays
/// remembered for a later hop; one removed meanwhile is forgotten, since there is nothing to
/// ask again. Called with no lock held, because a shell may call back on its next turn.
pub(crate) fn announce_returned(layer: &Layer) {
    let back: Vec<u128> = {
        // Nothing refused is the common case, and costs no hold of the session.
        if layer.refused.lock().map_or(true, |r| r.is_empty()) {
            return;
        }
        // The session first, then the refusals: the order a refusal itself takes them in.
        let Ok(session) = layer.locked() else {
            return;
        };
        let Ok(mut refused) = layer.refused.lock() else {
            return;
        };
        let app = session.app();
        let mut back = Vec::new();
        refused.retain(|name, id| match app.accounts().find(|(n, _)| *n == name) {
            Some((_, open)) if open.lent => true,
            Some(_) => {
                back.push(*id);
                false
            }
            None => false,
        });
        back
    };
    for id in back {
        layer.host.account_returned(AccountId::from_u128(id));
    }
}

/// Tell the shell what changed about its accounts, and ask for its lists to be read again.
///
/// **No list is read here.** This runs on the shell's loop, and what a list holds is a store
/// read (D-152): it is made on the reads lane, and each window that changed arrives on a hop of
/// its own.
///
/// **Every lock is released before a callback.** What a shell does with one can reach the layer
/// again before it returns, and that call would wait for a lock its own caller holds.
pub(crate) fn deliver(layer: &Layer) {
    announce_conditions(layer);
    announce_new_mail(layer);
    announce_notices(layer);
    announce_returned(layer);
    layer.ask_rows();
}
