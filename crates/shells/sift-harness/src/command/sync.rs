//! A live account: memory, folders, the watched set, and syncing.

use super::*;

pub(super) fn memory(app: &App) -> Output {
    let mut out = Vec::new();
    for s in Subsystem::ALL {
        let bytes = sift_alloc::live_bytes(*s);
        if bytes != 0 {
            out.push(format!("{:<14} {bytes:>12}", s.name()));
        }
    }
    out.push(format!(
        "{:<14} {:>12}",
        "-- total",
        sift_alloc::total_attributed()
    ));
    out.push(
        "   (the residual — footprint minus this — is what the soak gate sends you to)".to_owned(),
    );
    // The declared caches, each by its own report. The body cache is on disk, so it is listed
    // beside the attribution rather than counted in it.
    let body = app.body_cache_report();
    out.push(format!(
        "{:<14} {:>12} of {} ({} entries, {} hits, {} misses, {} evicted; on disk)",
        body.name,
        body.live_bytes,
        body.capacity_bytes,
        body.entries,
        body.hits,
        body.misses,
        body.evictions
    ));
    // NFR-52's, one per account, on disk too (#290).
    for name in app.account_names() {
        if let Some(r) = app.envelope_report(name) {
            out.push(format!(
                "{:<14} {:>12} of {} ({} messages, {} evicted; on disk; {name})",
                r.name, r.live_bytes, r.capacity_bytes, r.entries, r.evictions
            ));
        }
    }
    Ok(out)
}

pub(super) fn now_millis() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

// ---------------------------------------------------------------------------
// A live account: folders, the watched set, syncing, and reading a message.
// ---------------------------------------------------------------------------

/// D-83's enumeration, reconciled into the store.
pub(super) fn folders(app: &mut App, args: &[&str]) -> Output {
    let [name] = args else {
        return Err("folders <account>".to_owned());
    };
    let account = app.account(name)?;
    let adapter = account
        .adapter
        .as_ref()
        .ok_or("this account has no provider behind it")?;
    let report = sift_sync::run::discover_folders(adapter.as_ref(), &account.store)
        .map_err(|e| e.to_string())?;

    let mut out = vec![format!(
        "{} discovered, {} retired, {} unchanged",
        report.discovered.len(),
        report.retired.len(),
        report.unchanged
    )];
    let mut stmt = account
        .store
        .store
        .prepare(
            "SELECT id, remote_id, special_use, display_name, watched, retired
             FROM folder ORDER BY id",
        )
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, Option<String>>(1)?.unwrap_or_default(),
                r.get::<_, Option<String>>(2)?.unwrap_or_default(),
                r.get::<_, String>(3)?,
                r.get::<_, i64>(4)? != 0,
                r.get::<_, i64>(5)? != 0,
            ))
        })
        .map_err(|e| e.to_string())?;
    for row in rows {
        let (id, remote, special, display, watched, retired) = row.map_err(|e| e.to_string())?;
        out.push(format!(
            "  {id}  {remote:<20} {display:<16} use={special:<8} {}{}",
            if watched { "watched" } else { "-" },
            // D-83: retired, never deleted. Its messages stop being present *in it* and stay
            // reachable through search and threads.
            if retired { "  retired" } else { "" }
        ));
    }
    Ok(out)
}

/// The folders a shell lists — the read `sift_folders` makes, through the same function (#196).
///
/// Distinct from `folders`, which asks the provider: this asks only the store, so it is what a
/// shell would draw with no network, and the identities it prints are what `do
/// message.move-to-folder <id>` and `search --folder <id>` take.
pub(super) fn folder_list(app: &mut App, args: &[&str]) -> Output {
    let [name] = args else {
        return Err("folder-list <account>".to_owned());
    };
    let account = app.account(name)?;
    let folders = sift_app::folder::folders(account)?;
    if folders.is_empty() {
        return Ok(vec!["(no folders)".to_owned()]);
    }
    // The tree as a shell draws it (#285): each name indented by its depth, a standard folder
    // with no role marked `std` in the role column, and the unread count after the name.
    Ok(folders
        .iter()
        .map(|f| {
            let role = match (&f.role, f.system) {
                (Some(role), _) => role.as_str(),
                (None, true) => "std",
                (None, false) => "-",
            };
            format!(
                "  {:<4} {:<8} {}{}{}{}",
                f.id,
                role,
                "  ".repeat(usize::try_from(f.depth).unwrap_or(0)),
                f.name,
                if f.unread > 0 {
                    format!("  [{} unread]", f.unread)
                } else {
                    String::new()
                },
                if f.watched { "  (watched)" } else { "" }
            )
        })
        .collect())
}

/// FR-43's watched set, per account and persisted.
pub(super) fn watch(app: &mut App, args: &[&str]) -> Output {
    let [name, remote, state] = args else {
        return Err("watch <account> <remote-id> <on|off>".to_owned());
    };
    let on = match *state {
        "on" => true,
        "off" => false,
        _ => return Err("watch <account> <remote-id> <on|off>".to_owned()),
    };
    let account = app.account(name)?;
    let folder = sift_sync::ingest::folder_local_id(
        &account.store.store,
        &sift_provider::adapter::RemoteFolderId((*remote).to_owned()),
    )
    .map_err(|e| e.to_string())?;
    sift_sync::ingest::set_watched(&account.store.store, folder, on).map_err(|e| e.to_string())?;
    // Its state is the one it had when it was last read, so it reads as live from here.
    if on {
        account.queue.fall_behind();
    }
    Ok(vec![format!(
        "{remote} {}",
        if on {
            "watched"
        } else {
            // Deliberately not a seventh folder state: an unwatched folder stops being
            // scheduled and its stored state is *retained*, so re-watching does not restart
            // from Unsynced.
            "unwatched — its state is kept, so re-watching resumes"
        }
    )])
}

/// One turn of the sync: cursor, delta, envelopes, one transaction.
pub(super) fn sync(app: &mut App, args: &[&str]) -> Output {
    let (name, pages) = match args {
        [name] => ((*name).to_owned(), 20usize),
        [name, pages] => (
            (*name).to_owned(),
            pages.parse().map_err(|_| "max-pages must be a number")?,
        ),
        _ => return Err("sync <account> [max-pages]".to_owned()),
    };
    let account = app.account(&name)?;
    let adapter = account
        .adapter
        .take()
        .ok_or("this account has no provider behind it")?;

    // Folders first: a delta needs somewhere to put what it finds, and D-83 assigns local
    // identity on discovery rather than on first use.
    fn turn(
        adapter: &sift_app::authorize::Live,
        account: &mut sift_app::OpenAccount,
        pages: usize,
    ) -> Result<sift_sync::ingest::PageReport, sift_sync::run::RunError> {
        sift_sync::run::discover_folders(adapter.as_ref(), &account.store).and_then(|_| {
            sift_sync::run::sync_account(adapter.as_ref(), &mut account.store, &account.ids, pages)
        })
    }
    let mut outcome = turn(&adapter, account, pages);

    // The token expired. D-88's single-flight refresh runs in the broker — this shell asks
    // for one and tries again **once**, because a second failure after a fresh credential is
    // not about the credential.
    //
    // The account is not torn down and the user is not prompted: only the refresh itself can
    // conclude that the *grant* is gone, and treating a rejected access token as that
    // conclusion is how an application appears to have lost the user's credentials when it
    // has merely been running for an hour.
    let mut refreshed = false;
    if matches!(
        &outcome,
        Err(sift_sync::run::RunError::Provider {
            failure: sift_provider::adapter::Failure::CredentialRefused,
            ..
        })
    ) {
        let account_id = account.id;
        match refresh_credential(app, &name, account_id) {
            Ok(access) => {
                adapter.present_credential(&access);
                outcome = turn(&adapter, app.account(&name)?, pages);
                refreshed = true;
            }
            Err(why) => {
                let account = app.account(&name)?;
                account.adapter = Some(adapter);
                return Err(why);
            }
        }
    }

    let account = app.account(&name)?;
    let account_id = account.id;
    account.adapter = Some(adapter);
    // D-127, as `App::sync` does: the walk may have refined what the adapter declares — an
    // account whose mailbox list has nowhere to archive to (#330) — and the job is where
    // that is adopted.
    account.adopt_declared();
    let report = outcome.map_err(|e| e.to_string())?;
    // D-51 (#329), as `App::sync` does: the delta walked, so applied intents' overlays go.
    account.queue.retire_confirmed();
    if report.unfinished {
        account.queue.fall_behind();
    }
    if refreshed {
        // The new pair completed a request, so D-88's superseded one can go. It is retained
        // until exactly this moment, because against a provider that rotates refresh tokens
        // a crash in between would leave the account holding one the provider has already
        // invalidated, and no way back.
        let _ = app.broker.confirm(account_id);
    }

    Ok(vec![
        format!(
            "{} inserted, {} updated, {} removed",
            report.inserted, report.updated, report.removed
        ),
        format!(
            "{} delivered — FR-23's new mail, which is delivered-and-unread at this moment \
             and cannot be reconstructed later",
            report.delivered
        ),
    ])
}
