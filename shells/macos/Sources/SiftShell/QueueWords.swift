import Foundation

/// The sentence FR-34's runtime panel states over the queue, apart from the view that draws it
/// so it can be tested with no core and no window.
///
/// **Only what left is called sent.** `Pending` is durably recorded and not sent; `Issued` has
/// left, and `Reconciling` has left with no answer. `Expired` and `Quarantined` have stopped,
/// and either may never have been sent at all (#374).
enum QueueWords {
    static let empty = "Nothing is waiting to be sent."

    /// Whether a change in this state has stopped, and so is one a person can act on.
    static func stopped(_ state: String) -> Bool { state == "Expired" || state == "Quarantined" }

    /// A change by the layer's name for it. One this build cannot read is never given another's.
    static func change(_ intent: String) -> String {
        intent == "unrecognised" ? "unrecognised change" : intent
    }

    /// Why the selected change stopped and what can be done about it; empty where it has not.
    static func remedy(intent: String, state: String, canRetry: Bool) -> String {
        guard stopped(state) else { return "" }
        if intent == "unrecognised" {
            return "This version of Sift does not recognise this change, so it cannot try it "
                + "again. A later version may. Dismissing it discards it."
        }
        guard canRetry else {
            return "This mailbox does not support this change now, so it cannot be tried again. "
                + "Dismissing it discards it."
        }
        let why = state == "Expired"
            ? "Sift stopped trying to send this change because it had waited too long."
            : "Sift stopped this change because the mailbox did not support it. It does now."
        return why + " Try it again, or dismiss it to leave the message as the server has it."
    }

    /// The sentence for a queue whose rows stand in `states`, as the layer names them.
    static func summary(_ states: [String]) -> String {
        guard !states.isEmpty else { return empty }
        let sent = states.filter { $0 == "Issued" || $0 == "Reconciling" }.count
        let stopped = states.filter(stopped).count
        let recorded = "\(states.count) change(s) recorded"
        switch (sent, stopped) {
        case (0, 0): return "\(recorded), none sent. Every one is still Pending."
        case (_, 0): return "\(recorded), \(sent) of them already sent."
        case (0, _): return "\(recorded), \(stopped) of them stopped and no longer being sent."
        default:
            return "\(recorded), \(sent) of them already sent and \(stopped) stopped and no "
                + "longer being sent."
        }
    }
}
