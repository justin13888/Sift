import Foundation

/// Where the server half of a search stands (FR-21).
enum ServerHalf: Equatable {
    /// No account's server could add anything to this query.
    case notAsked
    /// This many servers are being asked.
    case asking(UInt32)
    /// Every server asked answered.
    case answered
    /// This many servers were asked and did not answer; the rest did.
    case failed(UInt32)
    /// The request could not be made, its answer was given up, or the store refused the merged
    /// answer.
    case couldNotAsk

    /// Where it stands once nothing more is coming for it. Only one still being asked changes.
    var givenUp: ServerHalf {
        if case .asking = self { return .couldNotAsk }
        return self
    }
}

/// What is said while a search is being made and where its results would be (FR-19, #464).
enum SearchWords {
    /// Beside the search field until the search is answered. No count: there is none yet.
    static let searching = "Searching\u{2026}"

    /// The same, where the status opens and for a screen reader that reads it.
    static func searchingHeadline(_ query: String) -> String {
        "Searching for \u{201C}\(query)\u{201D}\u{2026}"
    }

    /// The line where the rows would be, for a list of results that is empty. **Only a search that
    /// has been answered says that nothing matched.** One still being made, or still being asked of
    /// a server, does not know, and one that a server never answered knows only what is held here,
    /// whether the server failed or could not be asked.
    static func emptyList(query: String, searching: Bool, server: ServerHalf) -> String {
        if searching { return Self.searching }
        switch server {
        case .asking: return "No messages here yet \u{2014} asking the server\u{2026}"
        case .failed, .couldNotAsk:
            return "No messages Sift holds match \u{201C}\(query)\u{201D}"
        case .notAsked, .answered: return "No messages match \u{201C}\(query)\u{201D}"
        }
    }

    /// Said as Select All over search results begins (D-158).
    static let selectingEveryHit = "Selecting every result\u{2026}"

    /// What stands beside the search field, and the first line of its detail where there is one.
    /// While every result is being selected that comes before the scope and the count: nothing in
    /// the list is drawn as selected meanwhile, which looks like a selection that was lost.
    static func beside(compact: String, count: String?, selecting: Bool)
        -> (compact: String, count: String?, note: String?)
    {
        guard selecting else { return (compact, count, nil) }
        return (
            selectingEveryHit, nil,
            "Selecting every result. Nothing is selected until they have all been found, so "
                + "actions on messages are unavailable until then."
        )
    }

    /// Why a gesture was refused, where every result was still being selected. An undo is not over
    /// a selection, so that is never why one was refused.
    static func refused(selecting: Bool, undoing: Bool) -> String? {
        guard selecting, !undoing else { return nil }
        return "Nothing was changed. Sift is still selecting every result; try again when it has "
            + "finished."
    }

    /// Said where Select All over search results could not be done. Nothing is selected then.
    static let everyHitFailed = "Sift couldn\u{2019}t select every result, so nothing is selected."

    /// The layer's `name` markup as typographic quotes.
    static func unquote(_ text: String) -> String {
        let parts = text.split(separator: "`", omittingEmptySubsequences: false)
        return parts.enumerated().map { index, part in
            index == 0 ? String(part) : (index % 2 == 1 ? "\u{201C}" : "\u{201D}") + part
        }.joined()
    }
}
