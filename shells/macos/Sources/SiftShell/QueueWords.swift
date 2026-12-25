import Foundation

/// The sentence FR-34's runtime panel states over the queue, apart from the view that draws it
/// so it can be tested with no core and no window.
///
/// **Only what left is called sent.** `Pending` is durably recorded and not sent; `Issued` has
/// left, and `Reconciling` has left with no answer. `Expired` and `Quarantined` have stopped,
/// and either may never have been sent at all (#374).
enum QueueWords {
    static let empty = "Nothing is waiting to be sent."

    /// The sentence for a queue whose rows stand in `states`, as the layer names them.
    static func summary(_ states: [String]) -> String {
        guard !states.isEmpty else { return empty }
        let sent = states.filter { $0 == "Issued" || $0 == "Reconciling" }.count
        let stopped = states.filter { $0 == "Expired" || $0 == "Quarantined" }.count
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
