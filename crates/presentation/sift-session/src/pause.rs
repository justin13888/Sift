//! D-95's gesture, as the register invokes it: pause every account, or resume every one.
//!
//! These two are the register's only actions that change something in the application and
//! enqueue no intent. A shell that carried them out itself was a second copy of D-95, and one
//! that merely invoked them was told it had worked (#453).

use crate::Session;

impl Session {
    /// Do what an action with no intent does here. Nothing, for all but the two: a navigation
    /// or a surface is the shell's own to carry out.
    ///
    /// # Errors
    /// The change could not be recorded, for any account.
    pub(crate) fn carry_out(&mut self, action: &str) -> Result<(), String> {
        match action {
            "app.pause-sync" => self.app_mut().set_all_paused(true),
            "app.resume-sync" => self.app_mut().set_all_paused(false),
            _ => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sift_app::App;

    /// With no container there is nowhere to record a pause, which is a refusal to store one.
    #[test]
    fn a_pause_that_cannot_be_recorded_is_a_failure_and_not_a_gesture() {
        let mut app = App::new();
        app.add_account("mail", "rich").expect("add");
        let mut session = Session::new(app);
        let refused = session.invoke("app.pause-sync", None, false, 1_000);
        assert!(refused.expect_err("said to have paused").contains("pause"));
        assert!(!session.app().is_paused("mail"));
        // Nothing is paused, so resuming has nothing to record and nothing to refuse.
        let resumed = session
            .invoke("app.resume-sync", None, false, 1_000)
            .expect("nothing to do");
        assert!(!resumed.mutates);
    }

    #[test]
    fn a_navigation_still_changes_nothing_and_succeeds() {
        let mut session = Session::new(App::new());
        assert!(
            session
                .invoke("app.command-palette", None, false, 1_000)
                .is_ok_and(|g| !g.mutates)
        );
    }
}
