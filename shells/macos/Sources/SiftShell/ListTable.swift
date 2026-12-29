import AppKit

// AppKit only, no core (#486), so the `SiftShellTests` bundle compiles this file alone and tests
// that a redraw leaves the core with the selection it drew.
//
// **Gap, stated rather than closed.** The tests prove what this table does. They do not prove that
// `MessageListViewController` redraws through it and never calls `reloadData` itself: that file
// links `CSift`, which the test bundle does not.

/// The message list's table: the one place its rows are redrawn, and the one place from which the
/// core is told what is drawn as selected (#486).
///
/// `reloadData` empties a table's selection and sends no notice of it. A list that reloaded by
/// itself therefore drew nothing as selected while the core went on holding what had been, and the
/// next gesture acted on messages nobody could see were selected.
final class ListTable: NSTableView {
    /// Whether the list handled Select All itself (#294); where it did not, the table selects every
    /// row it draws, as any table does.
    var onSelectAll: (() -> Bool)?

    /// Tells the core which rows are selected.
    var onSelected: (() -> Void)?

    /// Whether the core's selection is every hit of a search, or is about to be, so what is drawn
    /// is only the part of it on screen and must not replace it (#294).
    var standsForMore: () -> Bool = { false }

    /// The selection is being emptied so that it can be put back. A notice sent meanwhile is not of
    /// a selection anybody made.
    private(set) var isEmptying = false
    private var isRedrawing = false

    override func selectAll(_ sender: Any?) {
        if onSelectAll?() == true { return }
        super.selectAll(sender)
    }

    /// Draw the rows again with nothing selected, `restore` what stays selected, and tell the core
    /// what that came to, even where it is nothing. A row's old index means nothing among the new
    /// rows, so none is kept.
    func redraw(restoring restore: () -> Void = {}) {
        isRedrawing = true
        isEmptying = true
        reloadData()
        deselectAll(nil)
        isEmptying = false
        restore()
        isRedrawing = false
        reportSelection()
    }

    /// Tell the core what is drawn as selected, once where a redraw changes it several times.
    func reportSelection() {
        guard !isClosed, !isRedrawing, !standsForMore() else { return }
        onSelected?()
    }

    /// The window is gone, so a redraw still queued reports nothing. One opened again has its own.
    var isClosed = false

    /// Whether the reader is cleared: only where the mailbox `now` listed is not the one `drawn`
    /// before, `nil` for a search, and the redraw left nothing in it selected. An empty one never
    /// has anything selected, and one with rows has not where Archive took what was.
    static func clearsReader<M: Equatable>(drawn: M?, now: M?, isSelected: Bool) -> Bool {
        !isSelected && drawn != now
    }
}
