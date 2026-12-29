//! Triage: undo, the action register, and the mutation queue.

use super::*;

/// FR-15 — what could be taken back, and taking it back.
///
/// Two verbs in one because they answer the same question: a countdown a shell cannot read is
/// a countdown a shell cannot draw.
pub(super) fn undo(session: &mut Session) -> Output {
    let now = now_millis();
    let Some(record) = session.undoable() else {
        return Err("there is nothing to undo".to_owned());
    };
    let mut out = vec![if record.timed {
        format!(
            "undo `{}` over {} message(s) — {} ms left on FR-15's window",
            record.intent,
            record.messages,
            record.remaining_millis(now)
        )
    } else {
        format!(
            "undo `{}` over {} message(s) — no countdown; it stays reversible either way",
            record.intent, record.messages
        )
    }];
    let gesture = session.undo_last(now)?;
    out.extend(
        gesture
            .enqueued
            .iter()
            .map(|m| format!("{m}: {} enqueued", gesture.intent.unwrap_or_default())),
    );
    out.extend(already_so(&gesture));
    out.extend(gesture.skipped.iter().map(|(m, why)| format!("{m}: {why}")));
    // Never a queue retraction. The original may already have reached the server, and a
    // design that tries to cancel in flight has two outcomes to reason about.
    out.push("-- reversed by compensation, not by retraction".to_owned());
    Ok(out)
}

/// The messages a gesture had nothing to change about (FR-15). A shell says nothing of them.
fn already_so(gesture: &sift_session::gesture::Gesture) -> impl Iterator<Item = String> + '_ {
    let intent = gesture.intent.unwrap_or_default();
    let unchanged = gesture.unchanged.iter();
    unchanged.map(move |m| format!("{m}: {intent} changes nothing, already so"))
}

/// FR-37's tags to choose from (#312): the selection's with no argument, which is what
/// *Remove Tag…* offers, or an account's, which is what *Add Tag…* offers.
pub(super) fn tags(session: &mut Session, args: &[&str]) -> Output {
    let names = match args {
        [] => session.selection_tags()?,
        [account] => session.account_tags(account)?,
        _ => return Err("tags [account]".to_owned()),
    };
    let mut out = vec![format!("-- {} tag(s)", names.len())];
    out.extend(names.into_iter().map(|t| format!("tag  {}", t.name)));
    Ok(out)
}

pub(super) fn actions(session: &mut Session) -> Output {
    let mut out = vec![format!(
        "-- {} of {} available",
        session.palette().len(),
        action::ACTIONS.len()
    )];
    out.extend(session.palette().iter().map(|a| format!("  {}", a.id)));
    Ok(out)
}

pub(super) fn invoke(session: &mut Session, args: &[&str]) -> Output {
    let [id, extra @ ..] = args else {
        return Err("do <action-id> [arg]".to_owned());
    };
    let parameter = extra.iter().find(|a| !a.starts_with("--")).copied();
    let confirmed = extra.contains(&"--confirmed");

    // D-98 makes an unavailable action **absent**, and a shell shows nothing at all. A harness
    // that also said nothing would be useless, so it reports which of the two gates closed —
    // which is exactly the information D-98 concedes a user does not get.
    if let Some(why) = session.why_unavailable(id) {
        return Err(format!("`{id}` is not available: {}", why.explain()));
    }
    let gesture = session.invoke(id, parameter, confirmed, now_millis())?;

    if !gesture.mutates {
        return Ok(vec![format!(
            "{}: no mutation (a navigation or a surface)",
            gesture.action
        )]);
    }
    let mut out: Vec<String> = gesture
        .enqueued
        .iter()
        .map(|m| format!("{m}: {} enqueued", gesture.intent.unwrap_or_default()))
        .collect();
    out.extend(already_so(&gesture));
    out.extend(gesture.skipped.iter().map(|(m, why)| format!("{m}: {why}")));
    out.push(format!(
        "-- optimistic: {}",
        if gesture.optimistic {
            "yes, before any round trip"
        } else {
            "no"
        }
    ));
    Ok(out)
}

pub(super) fn queue(app: &mut App, args: &[&str]) -> Output {
    let names: Vec<String> = match args {
        [] => app.account_names().into_iter().map(str::to_owned).collect(),
        [name] => vec![(*name).to_owned()],
        _ => return Err("queue [account]".to_owned()),
    };
    let mut out = Vec::new();
    for name in names {
        let a = app.account(&name)?;
        for e in a.queue.entries() {
            // A move's destination is the whole of it, and FR-15's undo is a move back: where
            // it goes is the one thing that says whether an undo put the message back (#315).
            let to = match e.intent {
                Intent::MoveTo { folder } => format!("  to {folder}"),
                _ => String::new(),
            };
            out.push(format!(
                "{name}  {}  seq={}  {}  {}{to}",
                e.message,
                e.sequence,
                e.operation(),
                e.state.name()
            ));
        }
    }
    if out.is_empty() {
        out.push("(queue empty)".to_owned());
    }
    Ok(out)
}

pub(super) fn flush(app: &mut App, args: &[&str]) -> Output {
    let (name, in_flight) = match args {
        [name] => ((*name).to_owned(), false),
        // Stop after issuing, so the crash path can actually be driven. Without this the
        // Issued state is unobservable from outside, and D-85's durable marker — the write
        // that costs something on every intent forever — would be untestable from a shell.
        [name, "--leave-in-flight"] => ((*name).to_owned(), true),
        _ => return Err("flush <account> [--leave-in-flight]".to_owned()),
    };
    // The read-only posture, and the account with no provider behind it, are the two branches
    // this shell keeps. Everything after them is `App::flush`, which is where it belongs: both
    // shells need it and D-17 makes a capability that exists in only one of them a defect.
    if !app.may_issue(&name) {
        let held = app.held(&name);
        return Ok(vec![
            format!("0 issued — writes are not authorized for `{name}`"),
            format!(
                "{held} intent(s) held. Nothing has been sent to the provider, and nothing \
                 will be until `account writes {name} on`."
            ),
        ]);
    }

    // An account with no provider behind it: the queue's own state machine, driven without a
    // wire. This is what the planner tests use, and it is deliberately still a real queue.
    // It stays here because it is a test affordance rather than something a person does.
    if app.account(&name)?.adapter.is_none() {
        let account = app.account(&name)?;
        let limit = account.capabilities.mutation_batch_size();
        let batch: Vec<u128> = account
            .queue
            .next_batch(limit)
            .iter()
            .map(|q| q.id)
            .collect();
        let mut out = vec![format!("issuing {} of at most {limit}", batch.len())];
        for id in &batch {
            account.queue.set_state(*id, State::Issued);
        }
        if in_flight {
            out.push(format!(
                "{} left Issued — the request went out and no answer came back",
                batch.len()
            ));
            return Ok(out);
        }
        for id in &batch {
            account.queue.set_state(*id, State::Settled);
        }
        account.queue.collect_settled();
        out.push(format!(
            "{} settled, {} still queued",
            batch.len(),
            account.queue.len()
        ));
        return Ok(out);
    }

    if in_flight {
        // Against a real provider there is nothing to stop between the marker and the
        // request: the whole point of D-85's ordering is that the two are not separable from
        // outside. The crash path is driven with `restart` instead.
        return Err(
            "--leave-in-flight is for an account with no provider; use `restart` to drive \
             what a crash leaves"
                .to_owned(),
        );
    }

    let flushed = app.flush(&name)?;
    let report = &flushed.report;
    let mut out = vec![format!(
        "{} issued: {} applied, {} refused, {} deferred, {} reconciling, {} quarantined",
        report.issued,
        report.applied,
        report.refused,
        report.deferred,
        report.reconciling,
        report.quarantined
    )];
    if let Some(delay) = report.retry_after_millis {
        out.push(format!(
            "the provider stated {delay} ms — a deadline on the wheel, never a sleep"
        ));
    }
    if let Some(error) = flushed.error {
        out.push(format!("failed: {error}"));
    }
    out.push(format!("{} still queued", flushed.queued));
    Ok(out)
}

/// The wheel's flush of one account (D-25) — the flush that sends almost every intent, with
/// nobody asking — and what it reports: whether it issued anything, a failure, and D-38's
/// reconciliation notices, which the boundary hands a shell through its ninth host callback.
pub(super) fn wheel(app: &mut App, args: &[&str]) -> Output {
    use sift_foundation::state::Parameter;
    let [name] = args else {
        return Err("wheel <account>".to_owned());
    };
    let id = app.account(name)?.id;
    let mut report = sift_app::TickReport::default();
    app.perform(&sift_app::Due::Flush(id), &mut report);
    let mut out = vec![format!(
        "wheel: {} flushed, {} failed, {} notice(s)",
        report.flushed.len(),
        report.failures.len(),
        report.notices.len()
    )];
    // The batches the fire drained back to back, by how many intents each carried (#317).
    if !report.batches.is_empty() {
        let sizes: Vec<String> = report.batches.iter().map(usize::to_string).collect();
        out.push(format!("batches: {}", sizes.join(" ")));
    }
    out.extend(
        report
            .failures
            .iter()
            .map(|(n, why)| format!("failed: {n}: {why}")),
    );
    for notice in &report.notices {
        let said: Vec<String> = notice
            .parameters()
            .iter()
            .map(|p| match p {
                Parameter::Account(account) if *account == id => (*name).to_owned(),
                Parameter::Identified(what) => (*what).to_owned(),
                Parameter::Count(n) => n.to_string(),
                other => format!("{other:?}"),
            })
            .collect();
        out.push(format!("notice: {} {}", notice.id(), said.join(" ")));
    }
    out.push(format!("{} still queued", app.account(name)?.queue.len()));
    Ok(out)
}

pub(super) fn restart(app: &mut App, args: &[&str]) -> Output {
    let [name] = args else {
        return Err("restart <account>".to_owned());
    };
    let name = (*name).to_owned();
    let a = app.account(&name)?;
    // What a crash leaves. A request that went out and whose answer never came back is
    // exactly this, and inferring sent-versus-unsent at startup cannot be done correctly.
    a.queue.recover_after_restart();
    let reconciling = a
        .queue
        .entries()
        .iter()
        .filter(|q| q.state == State::Reconciling)
        .count();
    Ok(vec![format!(
        "{reconciling} intent(s) moved to Reconciling"
    )])
}
