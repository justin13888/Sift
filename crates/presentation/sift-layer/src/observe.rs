//! D-18's observations, the rows a shell reads outside one, and what a window tells the layer
//! about itself.

use std::sync::Arc;

use sift_app::attention::Signal;
use sift_app::rows::MessageRow;
use sift_foundation::identity::{AccountId, LocalId};
use sift_session::{Generation, ObservationId, Watching};

use crate::Failed;
use crate::accounts::folder_scope;
use crate::jobs::ask_filter_build;
use crate::layer::Layer;
use crate::post::{Task, hasten_timer, post};

impl Layer {
    /// Observe a window of the message list — D-18.
    ///
    /// Anchored rather than an integer range: no account is D-4's unified inbox, and `folder`
    /// narrows an account's list to one of its folders (#196). Each delivery is the whole window
    /// as it now stands, with the generation it was computed under. It is read off the shell's
    /// loop, so the first arrives on a later turn, and it arrives even where the window holds
    /// nothing. A list that changed twice before the shell was ready for it is delivered once
    /// (D-152).
    ///
    /// # Errors
    /// A folder was named without an account, or the session is poisoned.
    pub fn observe_messages(
        &self,
        account: Option<AccountId>,
        folder: Option<i64>,
        limit: u32,
        deliver: impl Fn(ObservationId, Generation, &[MessageRow]) + Send + Sync + 'static,
    ) -> Result<ObservationId, Failed> {
        let folder = folder_scope(account, folder)?;
        self.observe(
            Watching::Messages {
                account,
                folder,
                limit,
            },
            deliver,
        )
    }

    /// Observe the messages of one account that carry a tag — FR-37.
    ///
    /// # Errors
    /// The tag is empty, or the session is poisoned.
    pub fn observe_tag(
        &self,
        account: AccountId,
        tag: &str,
        limit: u32,
        deliver: impl Fn(ObservationId, Generation, &[MessageRow]) + Send + Sync + 'static,
    ) -> Result<ObservationId, Failed> {
        if tag.is_empty() {
            return Err(Failed);
        }
        self.observe(
            Watching::Tagged {
                account,
                tag: tag.to_owned(),
                limit,
            },
            deliver,
        )
    }

    fn observe(
        &self,
        watching: Watching,
        deliver: impl Fn(ObservationId, Generation, &[MessageRow]) + Send + Sync + 'static,
    ) -> Result<ObservationId, Failed> {
        let id = self.locked()?.observe(watching);
        self.sinks.lock()?.insert(id.0, Arc::new(deliver));
        // The first delivery fills a list the shell has never drawn.
        post(self, Task::Deliver);
        Ok(id)
    }

    /// Cancel an observation. **Synchronous**: once this returns, no further delivery for it
    /// is made — D-48.
    ///
    /// # Errors
    /// It is not a live observation.
    pub fn cancel_observation(&self, observation: ObservationId) -> Result<(), Failed> {
        // The sink goes first. After this returns no callback for this observation can be
        // reached, which is D-48's synchronous-cancellation guarantee — a delivery already
        // posted to the shell's loop finds nothing to call and is discarded on arrival
        // rather than being something this call had to wait for.
        self.sinks.lock()?.remove(&observation.0);
        self.withdraw_window(observation);
        self.locked()?
            .cancel(observation)
            .then_some(())
            .ok_or(Failed)
    }

    /// One message's row, as a list draws it.
    ///
    /// # Errors
    /// No account holds it, or the store could not be read.
    pub fn message_row(&self, message: LocalId) -> Result<MessageRow, Failed> {
        self.locked()?.app().message_row(message)?.ok_or(Failed)
    }

    /// One conversation's messages, oldest first — D-54 (#199).
    ///
    /// # Errors
    /// The store could not be read.
    pub fn thread_rows(&self, message: LocalId, limit: u32) -> Result<Vec<MessageRow>, Failed> {
        Ok(self.locked()?.app().thread_rows(message, limit)?)
    }

    /// What a reader reports about the message in front of it — D-52's mark-read dwell (#261).
    ///
    /// # Errors
    /// The session is poisoned.
    pub fn reader_attention(&self, message: LocalId, signal: Signal) -> Result<(), Failed> {
        let seen = {
            let mut session = self.locked()?;
            session.app_mut().reader_attention(message, signal);
            // D-38 (#334): a rendered message has been looked at, so its correction mark goes.
            matches!(signal, Signal::Rendered) && session.app_mut().corrected_seen(message)
        };
        // After the session is let go of: the timer reads the wheel through it.
        if matches!(signal, Signal::Rendered | Signal::Focused) {
            hasten_timer(self);
        }
        // The row that lost its mark is redrawn on the next hop, not at the next sync.
        if seen {
            post(self, Task::Deliver);
        }
        Ok(())
    }

    /// Tell the layer whether a window exists — FR-25. It returns at once: the filter engine a
    /// window needs is built on the worker, and until it is ready every remote fetch is
    /// refused.
    ///
    /// With no window nothing is selected (D-99, #486): the list that drew the selection is gone,
    /// and a gesture made without it would act on messages nobody can see are selected.
    ///
    /// # Errors
    /// The session is poisoned.
    pub fn set_window_present(&self, present: bool) -> Result<(), Failed> {
        let engine = {
            let mut session = self.locked()?;
            // Through the method rather than the field: the last window closing is when
            // NFR-42's filter engine is released, and one opening is when it is built.
            let app = session.app_mut();
            app.set_window_present(present);
            if !present {
                self.replace_selection(app, Vec::new(), false);
            }
            app.start_filter_build()
        };
        if engine {
            ask_filter_build(self);
        }
        Ok(())
    }
}
