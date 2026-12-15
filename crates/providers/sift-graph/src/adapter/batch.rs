//! How each intent resolves to a batch element, and what each element's answer means.

use super::*;

/// The write one intent resolves to, or the outcome that settles it without one.
///
/// **Every intent is resolved inside the adapter.** The layers above never learn that a move
/// here is a POST that answers with a new identifier, or that a tag change has to restate the
/// whole category list.
#[derive(Debug, Clone, PartialEq)]
pub enum Resolved {
    Write(BatchRequest),
    Settled(MutationOutcome),
}

/// Resolve one intent against the message's current categories, where it needs them.
#[must_use]
pub fn resolve(
    mutation: &WireMutation,
    categories: Option<&[String]>,
    capabilities: &Capabilities,
) -> Resolved {
    let id = &mutation.message;
    let move_to = |destination: &str| {
        Resolved::Write(BatchRequest::with_body(
            "POST",
            wire::move_target(id),
            serde_json::json!({ "destinationId": destination }),
        ))
    };
    let patch = |body: serde_json::Value| {
        Resolved::Write(BatchRequest::with_body(
            "PATCH",
            wire::message_target(id),
            body,
        ))
    };
    match &mutation.operation {
        // `ArchiveSemantics::MoveToSpecialUse`: a move, addressed by the well-known name so
        // that no folder identifier has to be looked up first.
        Operation::Archive => move_to(folder::ARCHIVE),
        // `TrashSemantics::MoveToTrash`: recoverable, through any client the user owns.
        Operation::DeleteToTrash => move_to(folder::DELETED_ITEMS),
        Operation::MoveTo(folder) => move_to(&folder.0),
        Operation::PermanentlyDelete => Resolved::Write(BatchRequest {
            method: "POST",
            url: wire::permanent_delete_target(id),
            body: None,
            prefer: None,
        }),
        Operation::SetRead(read) => patch(serde_json::json!({ "isRead": read })),
        Operation::SetFlagged(flagged) => patch(serde_json::json!({
            "flag": { "flagStatus": if *flagged { "flagged" } else { "notFlagged" } }
        })),
        Operation::AddTag(name) => {
            // L-15 bounds the name, and the capability decides whether tags exist at all.
            if !capabilities.accepts_tag_name(name) {
                return Resolved::Settled(MutationOutcome::Refused);
            }
            let current = categories.unwrap_or_default();
            if current.iter().any(|c| c == name) {
                // Already there. Nothing to send, and the intent has succeeded — which is
                // what "exactly once observable" means.
                return Resolved::Settled(MutationOutcome::Applied);
            }
            let mut next = current.to_vec();
            next.push(name.clone());
            patch(serde_json::json!({ "categories": next }))
        }
        Operation::RemoveTag(name) => {
            let current = categories.unwrap_or_default();
            if !current.iter().any(|c| c == name) {
                return Resolved::Settled(MutationOutcome::Applied);
            }
            let next: Vec<&String> = current.iter().filter(|c| *c != name).collect();
            patch(serde_json::json!({ "categories": next }))
        }
        // **Absent, not approximated.** The version of the API this adapter speaks has no
        // report call — only the move to the junk folder, which the capability table offers
        // as a move under FR-13, labelled as what it is. Sending the move here and calling it
        // a report is the "silently does something else" FR-39 forbids.
        Operation::ReportJunk | Operation::ReportNotJunk => {
            Resolved::Settled(MutationOutcome::Refused)
        }
    }
}

/// What one element's status says about the intent it carried.
#[must_use]
pub fn element_outcome(status: u16) -> MutationOutcome {
    match status {
        200..=299 => MutationOutcome::Applied,
        // The message is gone from under this identifier — deleted, or moved and so
        // renamed. The intent cannot apply to it and never will; the delta that reports the
        // move is what the layers above learn the new identifier from.
        404 | 410 => MutationOutcome::Refused,
        // The provider refused the request itself, in terms retrying will not change.
        400 | 403 | 405 | 413 | 422 => MutationOutcome::Refused,
        // A throttle, a conflict on the change key, the provider's own trouble. Retryable,
        // at the scheduler's discretion.
        _ => MutationOutcome::Transient,
    }
}

/// What a batch that never came back means for every intent it carried.
pub(super) fn unanswered(error: &GraphError) -> MutationOutcome {
    match error {
        // The request went out and the answer did not come back. D-85's *Reconciling*.
        GraphError::Transport(TransportError::Unknown(_)) => MutationOutcome::Unknown,
        GraphError::Refusal(Refusal::Denied { status, .. }) => element_outcome(*status),
        _ => MutationOutcome::Transient,
    }
}
