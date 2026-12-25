//! Open documents: what a shell reads of one after its body is drawn, the consent given over
//! one, a save planned from one, and closing it.

use std::path::Path;
use std::sync::{Arc, OnceLock};

use sift_app::body::Reconsidered;
use sift_app::document::{Document, Unsubscribe, Withheld};
use sift_foundation::identity::LocalId;

use crate::Failed;
use crate::layer::Layer;

/// A rendered body and what is said beside it, held until its token is revoked.
#[derive(Debug)]
pub struct OpenDocument {
    /// Which message this is a render of. Carried rather than looked up, because consent is a
    /// decision about the message and the shell holds only a token.
    pub message: LocalId,
    pub document: Document,
    /// Where to unsubscribe, once a read made behind this document changed it (D-138). Beside
    /// the document rather than written into it: what was lent out of the document stays valid
    /// until it is closed. Set once, because that read is made once.
    later: OnceLock<Unsubscribe>,
}

impl OpenDocument {
    /// FR-42's destination, as it is known now.
    #[must_use]
    pub fn unsubscribe(&self) -> Option<&Unsubscribe> {
        self.later.get().or(self.document.unsubscribe.as_ref())
    }
}

/// A save, resolved to the exact path it will write — NFR-53. **What the user is shown**, and
/// what the save then writes, because the save takes the handle and not a path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttachmentPlan {
    /// What [`Layer::request_attachment_save`] takes.
    pub plan: u64,
    pub final_path: String,
    /// Whether the name differs from the sender's, which is worth saying out loud.
    pub renamed: bool,
    pub declared_size: u64,
}

/// Keep a rendered document until [`Layer::close_document`], keyed on its token — closing it is
/// what frees it, which is the same gesture that revokes the token: one lifetime, not two.
pub(crate) fn hold_document(
    layer: &Layer,
    message: LocalId,
    document: Document,
) -> Option<Arc<OpenDocument>> {
    let mut open = layer.documents.lock().ok()?;
    let held = open.entry(document.token.clone()).or_insert_with(|| {
        Arc::new(OpenDocument {
            message,
            document,
            later: OnceLock::new(),
        })
    });
    Some(Arc::clone(held))
}

/// Tell every open document of `message` what a read made behind it found, before the reader
/// that asked is told to look.
pub(crate) fn reconsider_documents(layer: &Layer, message: LocalId, known: &Reconsidered) {
    let Ok(open) = layer.documents.lock() else {
        return;
    };
    for held in open.values().filter(|held| held.message == message) {
        if let Some(now) = held.document.reconsidered(known)
            && held.unsubscribe() != Some(&now)
        {
            let _ = held.later.set(now);
        }
    }
}

impl Layer {
    /// The open document a token names.
    ///
    /// # Errors
    /// None is.
    pub fn document(&self, token: &str) -> Result<Arc<OpenDocument>, Failed> {
        self.documents.lock()?.get(token).cloned().ok_or(Failed)
    }

    /// D-135's disclosure: the images an open document was allowed and its proxy did not
    /// deliver, each with why in place of a rule. Known only once the fetches are answered, so
    /// a shell asks when the body has loaded.
    ///
    /// # Errors
    /// No such document is open.
    pub fn undelivered_images(&self, token: &str) -> Result<Vec<Withheld>, Failed> {
        let faults = self.locked()?.app().undelivered_images(token);
        Ok(undelivered(
            &self.document(token)?.document.allowed,
            &faults,
        ))
    }

    /// FR-8 — the user allows this message's remote content: for the open message, or
    /// `durable`, for its sender.
    ///
    /// # Errors
    /// No such document is open, there is no attested sender to key a durable allowance on, or
    /// the allowance could not be stored.
    pub fn allow_remote_content(&self, token: &str, durable: bool) -> Result<(), Failed> {
        // Which message the token names, resolved before the session is locked, because the
        // consent is a decision about the message and not about this render of it.
        let message = self.document(token)?.message;
        let mut session = self.locked()?;
        let app = session.app_mut();
        if !durable {
            // Both: the record that survives the re-render, and the live document, so that a
            // shell which does not re-render still sees the effect.
            app.allow_remote_content_once(message);
            return app.resources.allow_once(token).then_some(()).ok_or(Failed);
        }
        // **Refusing is refusing.** `allow_once` used to run either way, so a call the
        // boundary answered as failed still left the open document fetch-permitted — a
        // refusal that granted the thing it refused. The allowance is written to the
        // account's store before it is granted, so one that cannot outlive the process is
        // refused rather than granted for this run only (#219).
        app.allow_sender_durably(message, token).map_err(|_| Failed)
    }

    /// Resolve a save of one of an open message's parts into a directory, writing nothing.
    ///
    /// # Errors
    /// The message is not open or has no such part, or the path cannot be shown as text — and
    /// a path that cannot be shown cannot be written, under a requirement to show it first.
    pub fn plan_attachment_save(
        &self,
        message: LocalId,
        part: &str,
        directory: &Path,
    ) -> Result<AttachmentPlan, Failed> {
        let plan = self
            .locked()?
            .app()
            .plan_opened_attachment_save(message, part, directory)?;
        let handle = {
            let mut next = self.next_plan.lock()?;
            let handle = *next;
            *next += 1;
            handle
        };
        let shown = AttachmentPlan {
            plan: handle,
            final_path: plan.final_path.to_str().ok_or(Failed)?.to_owned(),
            renamed: plan.renamed,
            declared_size: plan.declared_size,
        };
        self.plans.lock()?.insert(handle, plan);
        Ok(shown)
    }

    /// Close a document: revoke its token, and let go of what is held for it — D-28.
    ///
    /// # Errors
    /// No such document is open.
    pub fn close_document(&self, token: &str) -> Result<(), Failed> {
        let remaining = {
            let mut documents = self.documents.lock()?;
            documents.remove(token);
            documents.len()
        };
        let mut session = self.locked()?;
        let app = session.app_mut();
        // **Only when the last one goes.** A reader that closed its message and left the menu
        // offering to reply to it would be offering a gesture over nothing — but the reader
        // opens the next document *before* revoking the previous token, under D-90, so
        // clearing on every close would clear the message that had just been opened.
        if remaining == 0 {
            app.open_message = None;
        }
        app.close_document(token).then_some(()).ok_or(Failed)
    }
}

/// The allowed images that `faults` names, by position, each saying why in place of a rule.
fn undelivered(allowed: &[(usize, Withheld)], faults: &[(usize, &'static str)]) -> Vec<Withheld> {
    faults
        .iter()
        .filter_map(|(position, why)| {
            let (_, image) = allowed.iter().find(|(at, _)| at == position)?;
            Some(Withheld {
                rule: (*why).to_owned(),
                ..image.clone()
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_undelivered_image_is_named_with_the_proxys_reason() {
        let image = |address: &str| Withheld {
            element: "img".to_owned(),
            attribute: "src".to_owned(),
            displayed: address.to_owned(),
            rule: String::new(),
        };
        let allowed = [(0, image("a.test/1")), (4, image("a.test/2"))];
        let named = undelivered(
            &allowed,
            &[(4, "the proxy is down"), (9, "not in this one")],
        );
        assert_eq!(named.len(), 1);
        assert_eq!(named[0].displayed, "a.test/2");
        assert_eq!(named[0].rule, "the proxy is down");
    }
}
