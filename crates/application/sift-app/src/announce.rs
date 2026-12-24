//! FR-23 — which new mail a wheel fire announces, under each account's per-folder rule.

use crate::{App, rows, settings};
use sift_foundation::identity::AccountId;
use std::collections::BTreeMap;

impl App {
    /// FR-23's per-folder rule for an account: its own, or — where it has none, or holds text
    /// that is not a rule — the installation default.
    ///
    /// Unreadable text falls back to the default rather than to silence or to everything: the
    /// default is what the user was last told an account without a rule does, and a stored
    /// value this build cannot read is closer to "no rule" than to either extreme.
    #[must_use]
    pub fn notification_rule(&self, name: &str) -> settings::FolderRule {
        let own = match self.account_setting(name, settings::FOLDER_RULES) {
            Ok(settings::Value::Text(text)) => settings::FolderRule::parse(&text).ok().flatten(),
            _ => None,
        };
        own.unwrap_or_else(|| self.default_notification_rule())
    }

    /// The rule a new account inherits — D-101's *notification defaults for new accounts*.
    pub(crate) fn default_notification_rule(&self) -> settings::FolderRule {
        let inbox = !matches!(
            self.setting("notify.new-mail-in-inbox"),
            Ok(settings::Value::Flag(false))
        );
        settings::FolderRule::installation_default(inbox)
    }

    /// What FR-23 announces of one account's arrivals in one wheel fire, if anything.
    ///
    /// Three filters, in the order that makes the later ones cheapest:
    ///
    /// 1. **Quiet mode** announces nothing, and reads nothing else.
    /// 2. **The account's per-folder rule** drops what arrived in a folder it leaves out. The
    ///    count was summed across every watched folder, so without this a watched archive's
    ///    arrivals were announced as though they were the inbox's.
    /// 3. **Across accounts, the same message is announced once.** An arrival whose D-44
    ///    fallback digest another account already announced in this fire is dropped. The
    ///    comparison is the list's FR-7 marker's — the whole digest under its rule version,
    ///    and never the all-zero digest an envelope-less row carries — and it is legal for
    ///    the same reason: nothing durable is written and no candidate crosses an account
    ///    boundary. Only an arrival this account *announces* is recorded, so an account whose
    ///    rule leaves a folder out does not silence another whose rule includes it.
    ///
    /// What survives is counted, and the newest of it is read through the overlay as the list
    /// reads it. `None` where nothing survives.
    pub(crate) fn announcement(
        &self,
        id: AccountId,
        name: &str,
        arrivals: &[sift_sync::ingest::Arrival],
        announced: &mut BTreeMap<(u32, Vec<u8>), AccountId>,
    ) -> Option<NewMail> {
        let quiet = matches!(
            self.setting("notify.quiet-mode"),
            Ok(settings::Value::Flag(true))
        );
        if quiet {
            return None;
        }
        let rule = self.notification_rule(name);
        self.announcement_under(&rule, id, name, arrivals, announced)
    }

    /// [`Self::announcement`]'s second and third filters, under a rule already resolved.
    pub(crate) fn announcement_under(
        &self,
        rule: &settings::FolderRule,
        id: AccountId,
        name: &str,
        arrivals: &[sift_sync::ingest::Arrival],
        announced: &mut BTreeMap<(u32, Vec<u8>), AccountId>,
    ) -> Option<NewMail> {
        let store = &self.accounts.get(name)?.store.store;

        let mut kept: Vec<sift_sync::ingest::Arrival> = Vec::with_capacity(arrivals.len());
        for arrival in arrivals {
            let special_use: Option<String> = store
                .query_row(
                    "SELECT special_use FROM folder WHERE id = ?1",
                    [arrival.folder],
                    |r| r.get(0),
                )
                .ok()
                .flatten();
            if !rule.admits(arrival.folder, special_use.as_deref()) {
                continue;
            }
            let digest: Option<(u32, Vec<u8>)> = store
                .query_row(
                    "SELECT digest_rule_version, fallback_digest FROM message WHERE id = ?1",
                    [arrival.id.to_bytes().to_vec()],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .ok()
                .filter(|(_, bytes): &(u32, Vec<u8>)| bytes.iter().any(|b| *b != 0));
            if let Some(digest) = digest {
                match announced.get(&digest) {
                    Some(first) if *first != id => continue,
                    Some(_) => {}
                    None => {
                        announced.insert(digest, id);
                    }
                }
            }
            kept.push(*arrival);
        }

        let newest = kept
            .iter()
            .max_by_key(|a| (a.received_millis, a.id.as_u128()))?;
        Some(NewMail {
            account: id,
            delivered: kept.len(),
            newest: self.message_row(newest.id).ok().flatten(),
        })
    }
}

/// One account's new mail from one wheel fire — FR-23.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewMail {
    pub account: AccountId,
    /// Delivered-and-unread arrivals in this fire. Never zero: an account that received
    /// nothing has no entry.
    pub delivered: usize,
    /// The most recently received of them, read through the overlay as the list reads it.
    /// `None` where it is no longer visible — archived by a rule, or by a gesture, between
    /// the arrival and this read — and then there is nothing a notification could open.
    pub newest: Option<rows::MessageRow>,
}
