import AppKit

/// Select All over search results, while it is being gathered (D-158): shown beside the field,
/// said aloud, and the reason given where a gesture is refused meanwhile.
extension MainWindowController {
    /// Whether every result is being selected in this window, so nothing is selected yet.
    var isSelectingEveryHit: Bool { list.isEveryHitPending }

    /// It began, or ended in any way: answered, given up for something else, or cancelled. Only
    /// its beginning is said here. How it ended is `onEveryHit`'s, and where the person selected
    /// or searched instead, that is what they hear.
    func selectingEveryHitChanged() {
        renderSearchStatus(announce: false)
        if isSelectingEveryHit {
            announce(SearchWords.selectingEveryHit, from: list.focusTarget)
        }
    }

    /// Draw what a search came to, under what is being done with its results.
    func showSearchStatus(
        compact: String, count: String?, headline: String,
        lines: [(String, SearchStatusBar.Tone)], retry: Bool, announce: Bool
    ) {
        let beside = SearchWords.beside(
            compact: compact, count: count, selecting: isSelectingEveryHit)
        let selecting = beside.note.map { [($0, SearchStatusBar.Tone.note)] } ?? []
        searchStatus.show(
            compact: beside.compact, count: beside.count, headline: headline,
            lines: selecting + lines, retry: retry, closable: true, announce: announce)
    }
}
