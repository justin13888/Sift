//! Folders — D-83 — and the cursor each one keeps.

use super::*;

/// What reconciling an enumeration did.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FolderReport {
    pub discovered: Vec<String>,
    pub retired: Vec<String>,
    pub unchanged: usize,
}

/// Reconcile an enumeration into the store.
///
/// **A folder that stops appearing is retired, not deleted** — D-83. Its messages stop being
/// present *in it* and stay reachable through search and threads, which is the difference
/// between a folder disappearing from a sidebar and a user's mail disappearing.
///
/// A folder that reappears is un-retired rather than re-created, so its cursor and its
/// backfill position survive. Deleting and recreating would restart a completed backfill.
///
/// # Errors
/// See [`IngestError`].
pub fn reconcile_folders(
    store: &Connection,
    remote: &[RemoteFolder],
) -> Result<FolderReport, IngestError> {
    let mut report = FolderReport::default();
    let known: Vec<(i64, String, bool)> = {
        let mut stmt = store
            .prepare("SELECT id, remote_id, retired FROM folder WHERE remote_id IS NOT NULL")?;
        let rows = stmt.query_map([], |r| {
            Ok((r.get(0)?, r.get::<_, String>(1)?, r.get::<_, i64>(2)? != 0))
        })?;
        rows.collect::<Result<_, _>>()?
    };

    for folder in remote {
        let display = normalize::for_display(&folder.display_name)
            .as_str()
            .to_owned();
        let special = folder.special_use.map(special_use_name);
        // A folder FR-5 has a special use for is a standard one whatever the adapter said.
        let system = i64::from(folder.system || folder.special_use.is_some());
        match known
            .iter()
            .find(|(_, remote_id, _)| *remote_id == folder.id.0)
        {
            Some((id, _, retired)) => {
                store.execute(
                    "UPDATE folder SET display_name = ?2, special_use = ?3, system = ?4, retired = 0
                     WHERE id = ?1",
                    params![id, display, special, system],
                )?;
                if *retired {
                    report.discovered.push(folder.id.0.clone());
                } else {
                    report.unchanged += 1;
                }
            }
            None => {
                store.execute(
                    "INSERT INTO folder (remote_id, special_use, display_name, watched, system)
                     VALUES (?1, ?2, ?3, ?4, ?5)",
                    params![
                        folder.id.0,
                        special,
                        display,
                        // FR-43: a newly discovered folder is *discovered*, not adopted. The
                        // inbox is the one exception, because an account whose inbox is not
                        // watched is an account that shows nothing.
                        i64::from(folder.special_use == Some(SpecialUse::Inbox)),
                        system
                    ],
                )?;
                report.discovered.push(folder.id.0.clone());
            }
        }
    }

    for (id, remote_id, retired) in &known {
        if !retired && !remote.iter().any(|f| f.id.0 == *remote_id) {
            store.execute("UPDATE folder SET retired = 1 WHERE id = ?1", params![id])?;
            report.retired.push(remote_id.clone());
        }
    }

    // The tree, once every folder of this enumeration has a local identity to be named by
    // (#285). A parent is recorded only where it is a folder the provider still enumerates and
    // not the folder itself; anything else — a hidden root, a retired folder, a provider naming
    // a folder its own parent — leaves the folder at the top. A longer cycle is not refused
    // here, because the store holds what the provider said; the one read that walks the tree
    // breaks it.
    for folder in remote {
        store.execute(
            "UPDATE folder SET parent_id = (
                 SELECT p.id FROM folder p
                 WHERE p.remote_id = ?2 AND p.remote_id <> ?1 AND p.retired = 0
             )
             WHERE remote_id = ?1",
            params![folder.id.0, folder.parent.as_ref().map(|p| p.0.as_str())],
        )?;
    }
    Ok(report)
}

/// The text the store's `folder.special_use` column holds for a special use — written here,
/// and read by anything that matches against that column rather than spelling it again.
#[must_use]
pub const fn special_use_name(use_: SpecialUse) -> &'static str {
    match use_ {
        SpecialUse::Inbox => "Inbox",
        SpecialUse::Archive => "Archive",
        SpecialUse::Sent => "Sent",
        SpecialUse::Trash => "Trash",
        SpecialUse::Spam => "Spam",
        SpecialUse::Drafts => "Drafts",
    }
}

/// A folder's local identity, which D-83 makes the key.
///
/// # Errors
/// See [`IngestError`].
pub fn folder_local_id(store: &Connection, remote: &RemoteFolderId) -> Result<i64, IngestError> {
    store
        .query_row(
            "SELECT id FROM folder WHERE remote_id = ?1",
            params![remote.0],
            |r| r.get(0),
        )
        .map_err(|_| IngestError::UnknownFolder(remote.clone()))
}

/// The folders FR-43 says to sync.
///
/// # Errors
/// See [`IngestError`].
pub fn watched_folders(store: &Connection) -> Result<Vec<(i64, RemoteFolderId)>, IngestError> {
    let mut stmt = store.prepare(
        "SELECT id, remote_id FROM folder
         WHERE watched = 1 AND retired = 0 AND remote_id IS NOT NULL
         ORDER BY id",
    )?;
    let rows = stmt.query_map([], |r| {
        Ok((r.get(0)?, RemoteFolderId(r.get::<_, String>(1)?)))
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// The account's inbox — the folder FR-5 resolves to that use — or `None` where no folder
/// discovered so far is one.
///
/// # Errors
/// See [`IngestError`].
pub fn inbox(store: &Connection) -> Result<Option<i64>, IngestError> {
    Ok(store
        .query_row(
            "SELECT id FROM folder
             WHERE special_use = ?1 AND retired = 0 AND remote_id IS NOT NULL
             ORDER BY id LIMIT 1",
            params![special_use_name(SpecialUse::Inbox)],
            |r| r.get(0),
        )
        .optional()?)
}

/// Put a folder into, or out of, FR-43's watched set.
///
/// # Errors
/// See [`IngestError`].
pub fn set_watched(store: &Connection, folder: i64, watched: bool) -> Result<(), IngestError> {
    store.execute(
        "UPDATE folder SET watched = ?2 WHERE id = ?1",
        params![folder, i64::from(watched)],
    )?;
    Ok(())
}

// ---------------------------------------------------------------------------
// The cursor.
// ---------------------------------------------------------------------------

/// The cursor a folder resumes from, or `None` where it has never synced.
///
/// **Per folder, never per account.** One folder's validity change must not invalidate the
/// account.
///
/// # Errors
/// See [`IngestError`].
pub fn cursor_of(
    store: &Connection,
    folder: i64,
) -> Result<Option<sift_provider::adapter::Cursor>, IngestError> {
    let cursor: Option<Vec<u8>> = store
        .query_row(
            "SELECT cursor FROM folder_sync_state WHERE folder_id = ?1",
            params![folder],
            |r| r.get(0),
        )
        .unwrap_or(None);
    Ok(cursor.map(sift_provider::adapter::Cursor))
}

/// The state a folder is in.
///
/// # Errors
/// See [`IngestError`].
pub fn state_of(store: &Connection, folder: i64) -> Result<Option<String>, IngestError> {
    Ok(store
        .query_row(
            "SELECT state FROM folder_sync_state WHERE folder_id = ?1",
            params![folder],
            |r| r.get(0),
        )
        .ok())
}

/// Which remote identifiers in a page this account does not already hold.
///
/// # Errors
/// See [`IngestError`].
pub fn unknown_to_us(
    store: &Connection,
    ids: &[RemoteMessageId],
) -> Result<Vec<RemoteMessageId>, IngestError> {
    let mut stmt = store.prepare("SELECT 1 FROM message WHERE remote_id = ?1")?;
    let mut out = Vec::new();
    for id in ids {
        if !stmt.exists(params![id.0])? {
            out.push(id.clone());
        }
    }
    Ok(out)
}
