//! Where a renewed token pair goes when it cannot be stored at once: the account it was asked
//! for is being removed (#437), or the credential store refused it (#445).

use super::*;
use sift_credentials::oauth::{AuthError, Broker, Refreshing, Registration, store_pair};
use sift_credentials::refresh::{FailureKind, Pair};
use sift_credentials::store::{Item, StoreError};
use sift_provider::oauth::TokenAnswer;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

/// The pairs granted and not yet stored, and the accounts whose sign-in a removal has begun to
/// erase, which a renewed pair is checked against before it is stored.
///
/// **One lock held across the check and the write**, and taken by the erasure before its first
/// deletion. So a pair is either stored before the erasure, which then erases it, or not stored
/// at all: neither lane has to clean up after the other, and a crash between them leaves
/// nothing behind. Its own lock rather than the application's, because both lanes reach the
/// credential store with the application let go of (#271). Nothing takes the application
/// while holding it.
///
/// **In memory only**: quitting loses a pair the store never took, because there is nowhere
/// else it may be written (NFR-23). At most one is held for an account.
#[derive(Clone, Default)]
pub(crate) struct Grants(Arc<Mutex<Standings>>);

type Standings = BTreeMap<AccountId, Standing>;

enum Standing {
    /// The credential store refused the pair, which is written before the stored one is next
    /// read: a provider that rotates has already spent the stored one.
    Unstored(Unstored),
    /// Its sign-in is being erased. A pair not yet stored, or granted meanwhile, waits here: a
    /// refusal puts the account back.
    UnderWay(Option<Unstored>),
    /// It is gone. Kept for the life of the process, as an identity is never reused and a
    /// request may still be out: a few bytes for each account a person removes.
    Over,
}

/// A pair that was granted, and that nothing may use before it is stored (D-88).
struct Unstored {
    pair: Pair,
    /// The refresh token it was granted for.
    replaces: String,
}

impl Unstored {
    /// Store it — unless what is stored now is neither what it replaces nor its own, which a
    /// write that was refused part-way leaves. Then the account was signed in to again since,
    /// and that is the newer pair.
    fn store(&self, store: &Credentials, id: AccountId) -> Result<(), AuthError> {
        match store.read(id, Item::Refresh) {
            Ok(stored) if stored != self.replaces && stored != self.pair.refresh => Ok(()),
            Ok(_) | Err(StoreError::NotFound) => store_pair(store, id, &self.pair),
            Err(refused) => Err(refused.into()),
        }
    }
}

/// Store the pair kept for this account, where one is. It stays where the store refuses it.
fn store_kept(
    standings: &mut Standings,
    store: &Credentials,
    id: AccountId,
) -> Result<(), AuthError> {
    if let Some(Standing::Unstored(kept)) = standings.get(&id) {
        kept.store(store, id)?;
        standings.remove(&id);
    }
    Ok(())
}

impl core::fmt::Debug for Grants {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("Grants")
    }
}

impl Grants {
    fn standings(&self) -> MutexGuard<'_, Standings> {
        // No pair is out of it while the credential store is asked, so a panic there leaves it
        // whole.
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// [`Broker::begin_refresh`], reading the pair as [`Self::prepare`] does.
    pub(crate) fn begin(
        &self,
        broker: &mut Broker<Credentials>,
        registration: &Registration,
        id: AccountId,
    ) -> Result<Refreshing, AuthError> {
        if !broker.claim_refresh(id) {
            return Err(AuthError::Failed(FailureKind::AlreadyRunning));
        }
        let prepared = self.prepare(broker.store(), registration, id);
        if prepared.is_err() {
            broker.release_refresh(id);
        }
        prepared
    }

    /// Read the pair a refresh presents, for an account whose slot the caller has claimed —
    /// once a pair kept for it is stored. Where the store still refuses that one nothing is
    /// read, so the spent token behind it is never presented.
    pub(crate) fn prepare(
        &self,
        store: &Credentials,
        registration: &Registration,
        id: AccountId,
    ) -> Result<Refreshing, AuthError> {
        let mut standings = self.standings();
        if let Some(Standing::UnderWay(Some(_))) = standings.get(&id) {
            // Being removed, with a pair that waits on how that ends. What is stored is spent.
            return Err(AuthError::Failed(FailureKind::AlreadyRunning));
        }
        store_kept(&mut standings, store, id)?;
        drop(standings);
        Refreshing::prepare(store, registration, id)
    }

    /// Store what a refresh was granted, before anything uses it. One the store refuses is
    /// kept, and answered as the refusal. For an account being removed it is set aside, and for
    /// one already removed, dropped: both answer the pair, and the caller's last held step
    /// finds whether there is still an account to use it for.
    pub(crate) fn settle(
        &self,
        store: &Credentials,
        id: AccountId,
        refreshing: Refreshing,
        answer: Result<TokenAnswer, AuthError>,
    ) -> Result<Pair, AuthError> {
        let replaces = refreshing.presented().to_owned();
        let pair = refreshing.granted(answer)?;
        let granted = Unstored {
            pair: pair.clone(),
            replaces,
        };
        let mut standings = self.standings();
        match standings.get_mut(&id) {
            None | Some(Standing::Unstored(_)) => {
                if let Err(refused) = store_pair(store, id, &pair) {
                    standings.insert(id, Standing::Unstored(granted));
                    return Err(refused);
                }
                standings.remove(&id);
            }
            Some(Standing::UnderWay(aside)) => *aside = Some(granted),
            Some(Standing::Over) => {}
        }
        Ok(pair)
    }

    /// The account's sign-in is about to be erased. A pair kept for it is set aside with it.
    pub(crate) fn removing(&self, id: AccountId) {
        let mut standings = self.standings();
        let aside = match standings.remove(&id) {
            Some(Standing::Unstored(kept)) => Some(kept),
            Some(Standing::UnderWay(aside)) => aside,
            Some(Standing::Over) | None => None,
        };
        standings.insert(id, Standing::UnderWay(aside));
    }

    /// It has been removed, and a pair set aside for it goes too.
    pub(crate) fn removed(&self, id: AccountId) {
        self.standings().insert(id, Standing::Over);
    }

    /// Its removal was refused. A pair set aside for it is stored, before the account is listed
    /// and anything can ask for another — or, where the store refuses this too, kept until it
    /// does not.
    pub(crate) fn kept(&self, id: AccountId, store: &Credentials) {
        let mut standings = self.standings();
        if let Some(Standing::UnderWay(aside)) = standings.get_mut(&id) {
            match aside.take() {
                Some(kept) => {
                    standings.insert(id, Standing::Unstored(kept));
                    // Asked again when the account next needs it, and its condition set then.
                    let _ = store_kept(&mut standings, store, id);
                }
                None => {
                    standings.remove(&id);
                }
            }
        }
    }
}
