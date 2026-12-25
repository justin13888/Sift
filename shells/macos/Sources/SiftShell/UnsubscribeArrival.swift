import Foundation

/// What an answer read behind an open document does to its unsubscribe button (FR-42, D-138),
/// apart from the reader that does it, so it can be tested with no core and no window.
///
/// **Gap, stated rather than closed.** The tests prove the choice made here. That
/// `ReaderViewController.verdictArrived` hands in the document's own state and follows the
/// answer is not proved: that file imports AppKit and `CSift`, which the test bundle links
/// neither of. Reading `verdictArrived` is what covers it.
struct UnsubscribeArrival {
    enum Step: Equatable {
        /// The body is opened again, and draws its own button.
        case openAgain
        /// The button is read from the core again. Even where the address was already known,
        /// because the verdict that came with this answer decides its warning.
        case redraw
        /// The view on screen shows no button. Leaving it draws one from `offers`.
        case remember
    }

    /// The answer permits content the document withheld.
    let opensAgain: Bool
    /// The document had an address when it opened.
    let known: Bool
    /// The answer brought one.
    let declared: Bool
    /// The message's source is on screen.
    let raw: Bool
    /// The message is one Sift cannot read, and its notice is on screen.
    let sealed: Bool

    /// Whether the document has an address to offer from now on. An answer that brings none
    /// takes nothing away: the one the body suggested still stands.
    var offers: Bool { known || declared }

    var step: Step {
        if opensAgain { return .openAgain }
        return raw || sealed ? .remember : .redraw
    }
}
