import Foundation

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
    /// a server, does not know.
    static func emptyList(query: String, searching: Bool, askingServer: Bool) -> String {
        if searching { return Self.searching }
        if askingServer { return "No messages here yet \u{2014} asking the server\u{2026}" }
        return "No messages match \u{201C}\(query)\u{201D}"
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
