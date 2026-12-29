//! The message list: listing, observing, rows, threads, selection and the window.

use super::*;
use sift_app::search::Shown;

pub(super) fn list(app: &mut App, args: &[&str]) -> Output {
    let (names, folder): (Vec<String>, Option<i64>) = match args {
        [] => (
            app.account_names().into_iter().map(str::to_owned).collect(),
            None,
        ),
        [name] => (vec![(*name).to_owned()], None),
        // One folder's list, as a shell draws it when the folder is selected (#196, #312).
        [name, "--folder", folder] => (
            vec![(*name).to_owned()],
            Some(folder.parse().map_err(|_| "a folder is a number")?),
        ),
        _ => return Err("list [account [--folder <id>]]".to_owned()),
    };
    let mut out = Vec::new();
    for name in names {
        let a = app.account(&name)?;
        // D-51 and D-55 both live in the projection now, rather than being reimplemented
        // here: a shell that reads through the overlay itself is a shell that can disagree
        // with the other one about what a person sees.
        let rows = match folder {
            Some(folder) => sift_app::rows::folder_rows(a, folder, L_LIST)?,
            None => sift_app::rows::message_rows(a, L_LIST)?,
        };
        for row in &rows {
            let suffix = if row.pending.is_empty() {
                String::new()
            } else {
                format!("   [pending: {}]", row.pending.join(", "))
            };
            out.push(format!("{name}  {}  {}{suffix}", row.id, row.subject));
        }
    }
    if out.is_empty() {
        out.push("(empty)".to_owned());
    }
    Ok(out)
}

/// Register a D-18 observation, the way a shell does when a list appears on screen.
pub(super) fn observe(session: &mut Session, args: &[&str]) -> Output {
    let (target, limit) = match args {
        [target] => (*target, L_LIST),
        [target, limit] => (
            *target,
            limit.parse().map_err(|_| "limit must be a number")?,
        ),
        _ => return Err("observe <account|*> [limit]".to_owned()),
    };
    // `*` is D-4's unified inbox: every account, merged, on one comparator.
    let account = if target == "*" {
        None
    } else {
        Some(session.app_mut().account(target)?.id)
    };
    let id = session.observe(Watching::Messages {
        account,
        folder: None,
        limit,
    });
    Ok(vec![format!("observing {} as #{}", target, id.0)])
}

/// Deliver what changed, the way the boundary does on the next turn of the shell's loop.
///
/// A poll that changed nothing prints nothing but the count, which is the property D-18
/// exists for: the common case is a signal that touched no window anybody is watching.
pub(super) fn poll(session: &mut Session) -> Output {
    let deliveries = session.poll()?;
    let mut out = Vec::new();
    for d in &deliveries {
        out.push(format!(
            "#{} generation={} {} change(s), {} incoming",
            d.observation.0,
            d.generation.0,
            d.batch.changes.len(),
            d.batch.incoming.len()
        ));
        for change in &d.batch.changes {
            out.push(format!("   {change:?}"));
        }
    }
    out.push(format!("-- {} delivery(ies)", deliveries.len()));
    Ok(out)
}

/// FR-6's row, field by field, as it crosses the boundary.
///
/// `list` prints what a person recognises; this prints what a shell is actually handed, so a
/// test can assert the fields rather than the sentence they were formatted into.
pub(super) fn row(app: &mut App, args: &[&str]) -> Output {
    let [name] = args else {
        return Err("row <account>".to_owned());
    };
    let account = app.account(name)?;
    let rows = sift_app::rows::message_rows(account, L_LIST)?;
    let mut out = Vec::new();
    for r in &rows {
        out.push(format!(
            "{}  received={} origination={} unread={} flagged={} attachments={} thread={} \
             sender={} subject={} snippet={}",
            r.id,
            r.received_millis,
            r.origination_millis,
            r.unread,
            r.flagged,
            r.has_attachments,
            r.thread_count,
            r.sender,
            r.subject,
            r.snippet,
        ));
    }
    if out.is_empty() {
        out.push("(empty)".to_owned());
    }
    Ok(out)
}

/// D-54's native rows (#199): the thread a message belongs to, oldest first, as a shell
/// expanding that row receives it through `sift_thread_rows`.
pub(super) fn thread(app: &mut App, args: &[&str]) -> Output {
    let [reference] = args else {
        return Err("thread <id|#n>".to_owned());
    };
    let message = resolve(app, reference)?;
    let rows = app.thread_rows(message, L_LIST)?;
    let mut out: Vec<String> = rows
        .iter()
        .map(|r| {
            format!(
                "{}{}  received={} unread={} sender={} subject={}",
                if r.id == message { "> " } else { "  " },
                r.id,
                r.received_millis,
                r.unread,
                r.sender,
                r.subject,
            )
        })
        .collect();
    if out.is_empty() {
        out.push("(no account holds this message)".to_owned());
    }
    Ok(out)
}

/// How many rows a harness listing asks for.
///
/// A window rather than everything, because the projection is windowed and a harness that
/// asked for an unbounded set would be exercising a path no shell uses.
const L_LIST: u32 = 500;

pub(super) fn parse_id(s: &str) -> Result<LocalId, String> {
    u128::from_str_radix(s, 16)
        .map(LocalId::from_u128)
        .map_err(|_| format!("`{s}` is not a message identity"))
}

pub(super) fn select(app: &mut App, args: &[&str]) -> Output {
    // A search result list's selection, as a shell reports it (FR-17, #311): every hit `search
    // <query>` shows, which is what selecting several hits on screen comes to.
    if let ["--hits", query @ ..] = args {
        if query.is_empty() {
            return Err("select --hits <query>".to_owned());
        }
        let report = app.search(&query.join(" "), None, u32::MAX)?;
        app.selection = report
            .hits
            .iter()
            .take(super::search::SEARCH_SHOWN)
            .map(|h| h.row.id)
            .collect();
        app.selection_from_search = true;
        return Ok(vec![format!(
            "{} selected, from a search",
            app.selection.len()
        )]);
    }
    // Select All over search results (#294): every hit of the query, past what `search` shows.
    if let ["--every-hit", query @ ..] = args {
        if query.is_empty() {
            return Err("select --every-hit <query>".to_owned());
        }
        let count = app.select_every_hit(&query.join(" "), None, None, &Shown::default())?;
        return Ok(vec![format!("{count} selected, every hit of a search")]);
    }
    // Identities are minted per run, so a scripted session cannot name them in advance.
    // `#n` selects the nth row of the current list instead, which is what a person driving
    // this by hand means anyway — and what makes a QA session reproducible.
    let mut ids = Vec::new();
    for a in args {
        if let Some(n) = a.strip_prefix('#') {
            let n: usize = n
                .parse()
                .map_err(|_| format!("`{a}` is not a row number"))?;
            let rows = visible_rows(app)?;
            let row = rows
                .get(n.checked_sub(1).ok_or("rows are numbered from 1")?)
                .ok_or_else(|| format!("there is no row {n}; the list has {}", rows.len()))?;
            ids.push(row.1);
        } else {
            ids.push(parse_id(a)?);
        }
    }
    app.selection = ids;
    app.selection_from_search = false;
    Ok(vec![format!("{} selected", app.selection.len())])
}

/// Resolve `#n` against the current list, or a raw identity.
pub(super) fn resolve(app: &mut App, reference: &str) -> Result<LocalId, String> {
    let Some(n) = reference.strip_prefix('#') else {
        return parse_id(reference);
    };
    let n: usize = n
        .parse()
        .map_err(|_| format!("`{reference}` is not a row number"))?;
    let rows = visible_rows(app)?;
    rows.get(n.checked_sub(1).ok_or("rows are numbered from 1")?)
        .map(|r| r.1)
        .ok_or_else(|| format!("there is no row {n}; the list has {}", rows.len()))
}

/// The rows a shell would be showing, in D-55's order, read through the overlay.
fn visible_rows(app: &mut App) -> Result<Vec<(String, LocalId)>, String> {
    let names: Vec<String> = app.account_names().into_iter().map(str::to_owned).collect();
    let mut rows = Vec::new();
    for name in names {
        let a = app.account(&name)?;
        let overlay = a.queue.overlay();
        for (id, _) in sift_app::list_messages(a)? {
            if overlay
                .for_message(id)
                .iter()
                .any(Intent::removes_from_view)
            {
                continue;
            }
            rows.push((name.clone(), id));
        }
    }
    Ok(rows)
}

pub(super) fn open(app: &mut App, args: &[&str]) -> Output {
    let [reference] = args else {
        return Err("open <id|#n>".to_owned());
    };
    // The same references `select` takes. A command that accepted only raw identities would
    // be one no scripted session could use, which is the trap this whole shell exists to
    // avoid.
    let id = resolve(app, reference)?;
    app.open_message = Some(id);
    app.selection = vec![id];
    app.selection_from_search = false;
    Ok(vec![format!("open {id}")])
}

pub(super) fn window(app: &mut App, args: &[&str]) -> Output {
    match args {
        ["open"] => {
            app.set_window_present(true);
            // There is no loop here to keep free, so the engine a shell builds behind the
            // window is built before the next command.
            app.build_filter_engine();
            Ok(vec!["window open".to_owned()])
        }
        ["close"] => {
            app.set_window_present(false);
            // FR-25: closing the window is not quitting. Sync continues, the queue
            // continues, and the process stays resident.
            Ok(vec![
                "window closed — still resident, still syncing".to_owned(),
            ])
        }
        _ => Err("window <open|close>".to_owned()),
    }
}
