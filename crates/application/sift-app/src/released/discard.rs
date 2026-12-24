//! The installation secret's discard-and-refill, with the application let go of across the
//! credential store (#154). The order, and what a crash between any two steps leaves, is
//! [`crate::container`]'s.

use super::*;

impl App {
    /// Replace the installation secret through a [`Locked`]: discard the blob store it
    /// addresses, and re-seal the registry with everything in it (D-43).
    ///
    /// The registry is rewritten in a held step, because nothing else may read it while it is
    /// closed; it is a few pages. Everything the credential store does is released.
    ///
    /// # Errors
    /// No container is open, the credential store refused, or the registry could not be
    /// rewritten. No account or setting is lost; what was begun is finished by the next open.
    ///
    /// # Panics
    /// In a debug build, on the shell's loop (#262).
    pub fn discard_and_refill_held<L: Locked + ?Sized>(lock: &mut L) -> Result<(), String> {
        assert_off("replacing the installation secret");
        let (store, owner) = lock
            .with(|app| {
                let store = app.credentials.clone();
                let container = app.container.as_mut().ok_or("no container is open")?;
                container.reseal()?;
                Ok::<_, String>((store, *container.owner()))
            })
            .ok_or(UNREACHABLE)??;
        let next = container::mint_installation_secret(&store, &owner)?;
        lock.with(|app| {
            let container = app.container.as_mut().ok_or("no container is open")?;
            container.adopt_secret(next)
        })
        .ok_or(UNREACHABLE)??;
        container::discard_retired_secret(&store)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::Keys;
    use sift_credentials::store::Item;

    struct Root(PathBuf);

    impl Drop for Root {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn a_running_application_keeps_its_accounts_and_so_does_the_next_launch() {
        let root = Root(
            std::env::temp_dir().join(format!("sift-app-discard-running-{}", std::process::id())),
        );
        let keys = std::sync::Arc::new(Keys::default());
        let launch = || {
            let mut app = App::new();
            app.credentials = Credentials(keys.clone());
            app.open_container(&root.0).expect("container");
            app
        };
        let mut app = launch();
        let id = app.add_replayed_account("mail").expect("added");
        let before = keys
            .read(container::INSTALLATION, Item::DatabaseKey)
            .expect("the secret");

        App::discard_and_refill_held(&mut app).expect("discarded");

        assert_ne!(
            keys.read(container::INSTALLATION, Item::DatabaseKey)
                .expect("the secret"),
            before
        );
        assert!(
            keys.read(container::INSTALLATION, Item::RetiringDatabaseKey)
                .is_err(),
            "the replaced secret is still held"
        );
        // The registry the application is still holding takes a write, and the next launch
        // reads it.
        app.container
            .as_mut()
            .expect("open")
            .set_writes_enabled(id, true)
            .expect("still writable");
        drop(app);
        let app = launch();
        let account = app.accounts.get("mail").expect("kept");
        assert_eq!(account.id, id);
        assert!(account.writes_enabled);
    }

    /// The scratch mode has no registry and no secret: refused, and nothing is stored.
    #[test]
    fn with_no_container_open_nothing_is_minted() {
        let keys = std::sync::Arc::new(Keys::default());
        let mut app = App::new();
        app.credentials = Credentials(keys.clone());
        assert!(App::discard_and_refill_held(&mut app).is_err());
        assert!(
            keys.read(container::INSTALLATION, Item::DatabaseKey)
                .is_err()
        );
    }
}
