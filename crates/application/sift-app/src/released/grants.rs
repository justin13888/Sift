//! Where a renewed token pair goes when the account it was asked for is being removed — #437.

use super::*;
use sift_credentials::oauth::{AuthError, Refreshing, store_pair};
use sift_credentials::refresh::Pair;
use sift_provider::oauth::TokenAnswer;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

/// The accounts whose sign-in a removal has begun to erase, which a renewed pair is checked
/// against before it is stored.
///
/// **One lock held across the check and the write**, and taken by the erasure before its first
/// deletion. So a pair is either stored before the erasure, which then erases it, or not stored
/// at all: neither lane has to clean up after the other, and a crash between them leaves
/// nothing behind. Its own lock rather than the application's, because both lanes reach the
/// credential store with the application let go of (#271). Nothing takes the application
/// while holding it.
#[derive(Clone, Default)]
pub(crate) struct Grants(Arc<Mutex<BTreeMap<AccountId, Removal>>>);

enum Removal {
    /// Its sign-in is being erased. A pair granted meanwhile waits here: a refusal puts the
    /// account back, and a provider that rotates has already spent the pair it replaces.
    UnderWay(Option<Pair>),
    /// It is gone. Kept for the life of the process, as an identity is never reused and a
    /// request may still be out: a few bytes for each account a person removes.
    Over,
}

impl core::fmt::Debug for Grants {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("Grants")
    }
}

impl Grants {
    fn removals(&self) -> MutexGuard<'_, BTreeMap<AccountId, Removal>> {
        // Every change to it is one assignment, so a panic elsewhere leaves it whole.
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Store what a refresh was granted, before anything uses it — or, for an account being
    /// removed, set it aside, and for one already removed, drop it.
    ///
    /// The pair is answered in every case. The caller's last held step finds whether there is
    /// still an account to use it for.
    pub(crate) fn settle(
        &self,
        store: &Credentials,
        id: AccountId,
        refreshing: Refreshing,
        answer: Result<TokenAnswer, AuthError>,
    ) -> Result<Pair, AuthError> {
        let pair = refreshing.granted(answer)?;
        let mut removals = self.removals();
        match removals.get_mut(&id) {
            None => store_pair(store, id, &pair)?,
            Some(Removal::UnderWay(aside)) => *aside = Some(pair.clone()),
            Some(Removal::Over) => {}
        }
        Ok(pair)
    }

    /// The account's sign-in is about to be erased.
    pub(crate) fn removing(&self, id: AccountId) {
        self.removals().insert(id, Removal::UnderWay(None));
    }

    /// It has been removed, and a pair set aside for it goes too.
    pub(crate) fn removed(&self, id: AccountId) {
        self.removals().insert(id, Removal::Over);
    }

    /// Its removal was refused. A pair set aside for it is stored, before the account is listed
    /// and anything can ask for another.
    ///
    /// Where the store refuses this too the pair is lost, as one refused at any other time is,
    /// and the account asks to be signed in to again.
    pub(crate) fn kept(&self, id: AccountId, store: &Credentials) {
        let mut removals = self.removals();
        if let Some(Removal::UnderWay(Some(pair))) = removals.remove(&id) {
            let _ = store_pair(store, id, &pair);
        }
    }
}
