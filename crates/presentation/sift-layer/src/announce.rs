//! D-67's callbacks as the layer makes them, and the delivery that carries them: what changed
//! since the shell was last told, computed on the hop and handed over with no lock held.

use sift_foundation::condition::AccountCondition;
use sift_foundation::identity::AccountId;

use crate::accounts::{Refused, Unreachable, synced_secs};
use crate::count;
use crate::layer::Layer;
use crate::work::Sink;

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
    let Ok(mut session) = layer.session.lock() else {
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
        let Some((_, account)) = session.app().accounts().find(|(n, _)| *n == name) else {
            continue;
        };
        // By the minute, which is the most a status line says of it — *synced 3 min ago* — so
        // two syncs in one minute restate nothing.
        let status = (
            synced_secs(account) / 60,
            account.server_unreachable.map(Unreachable::of),
            account.access_refused.and_then(Refused::of),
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
        let Ok(session) = layer.session.lock() else {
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

/// Compute what changed and hand each batch to the observation that asked for it.
///
/// **Every lock is released before a callback.** What a shell does with one can reach the layer
/// again before it returns, and that call would wait for a lock its own caller holds.
pub(crate) fn deliver(layer: &Layer) {
    announce_conditions(layer);
    announce_new_mail(layer);
    announce_notices(layer);
    announce_returned(layer);
    let Ok(mut session) = layer.session.lock() else {
        return;
    };
    let Ok(deliveries) = session.poll() else {
        // A store that could not be read is a delivery that did not happen, not a window
        // that was emptied. The registration keeps the window it had and the next signal
        // tries again — a list that blanked itself on a locked database would be worse.
        return;
    };
    drop(session);

    // **Resolved under the lock, called outside it.** A shell is inside its own main loop when
    // one of these runs, and D-48 lets it call back into the layer on the next turn — but the
    // list it draws can also reach `observe` or `cancel` synchronously from a selection change,
    // and both take this mutex. Holding it across the callback makes that a self-deadlock one
    // call away, in a shell that has just grown several new selection-driven paths.
    let targets: Vec<(usize, Sink)> = {
        let Ok(sinks) = layer.sinks.lock() else {
            return;
        };
        deliveries
            .iter()
            .enumerate()
            // A sink removed by cancellation is the guarantee doing its job: the delivery was
            // computed before the cancel and finds nothing to call.
            .filter_map(|(i, d)| {
                sinks
                    .get(&d.observation.0)
                    .map(|sink| (i, Sink::clone(sink)))
            })
            .collect()
    };
    for (index, sink) in targets {
        let d = &deliveries[index];
        // **The window, not the rows entering it.** A shell given only the arrivals has no way
        // to express a removal, so it appends — and a sync that drops a message leaves the row
        // on screen pointing at something the store no longer holds. D-18's change vocabulary
        // is the specified answer, and it is written and tested; nothing carries it to a shell
        // yet, and until something does, the whole window is the honest delivery.
        sink(d.observation, d.generation, &d.window);
    }
}
