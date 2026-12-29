import AppKit
import XCTest

/// #486: after a redraw the core holds the selection that is drawn, whatever became of the rows.
final class ListTableTests: XCTestCase, NSTableViewDataSource, NSTableViewDelegate {
    private var table: ListTable!
    private var window: NSWindow!
    private var rows: [String] = []
    /// What the core holds, and how often it was told.
    private var held: [String] = []
    private var told = 0
    private var notices = 0

    override func setUp() {
        super.setUp()
        rows = ["a", "b", "c", "d"]
        held = []
        table = ListTable()
        table.allowsMultipleSelection = true
        table.addTableColumn(NSTableColumn(identifier: .init("message")))
        table.dataSource = self
        table.delegate = self
        table.onSelected = { [weak self] in
            guard let self else { return }
            self.told += 1
            self.held = self.drawn
        }
        let scroll = NSScrollView(frame: NSRect(x: 0, y: 0, width: 300, height: 300))
        scroll.documentView = table
        window = NSWindow(
            contentRect: scroll.frame, styleMask: [.titled], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.contentView = scroll
        table.reloadData()
        window.layoutIfNeeded()
        told = 0
        notices = 0
    }

    override func tearDown() {
        window.close()
        window = nil
        table = nil
        super.tearDown()
    }

    private var drawn: [String] { table.selectedRowIndexes.map { rows[$0] } }

    private func pick(_ picked: String...) {
        table.selectRowIndexes(
            IndexSet(picked.compactMap { rows.firstIndex(of: $0) }), byExtendingSelection: false)
        XCTAssertEqual(held, picked)
        told = 0
        notices = 0
    }

    /// Redraw as the list does: what was picked and is still there is picked again.
    private func redraw(as next: [String]) {
        let picked = drawn
        rows = next
        table.redraw {
            let kept = IndexSet(picked.compactMap { rows.firstIndex(of: $0) })
            if !kept.isEmpty { table.selectRowIndexes(kept, byExtendingSelection: false) }
        }
    }

    func numberOfRows(in tableView: NSTableView) -> Int { rows.count }

    func tableView(_ tableView: NSTableView, viewFor column: NSTableColumn?, row: Int) -> NSView? {
        NSTextField(labelWithString: rows[row])
    }

    func tableViewSelectionDidChange(_ notification: Notification) {
        guard !table.isEmptying else { return }
        notices += 1
        table.reportSelection()
    }

    /// AppKit's own behaviour, and why a redraw has to report.
    func testAPlainReloadDropsTheSelectionAndSaysNothing() {
        for next in [["a", "c", "d"], ["a", "b", "c", "d"], []] {
            rows = ["a", "b", "c", "d"]
            table.reloadData()
            pick("b")
            rows = next
            table.reloadData()
            XCTAssertEqual(table.selectedRowIndexes, [], "\(next)")
            XCTAssertEqual(notices, 0, "\(next)")
            XCTAssertEqual(held, ["b"], "\(next)")
        }
    }

    func testAPickedRowThatLeavesTheListLeavesTheSelection() {
        // Archived: another row takes its place, and is not selected for being there.
        pick("b")
        redraw(as: ["a", "c", "d"])
        XCTAssertEqual(drawn, [])
        XCTAssertEqual(held, [])

        // Another list, with none of its rows or with no row at all.
        for next in [["x", "y"], []] {
            rows = ["a", "b", "c", "d"]
            table.reloadData()
            pick("a", "b")
            redraw(as: next)
            XCTAssertEqual(held, [], "\(next)")
        }
    }

    func testTheRowsThatStayAreWhatIsHeldAndAreReportedOnce() {
        pick("a", "c", "d")
        redraw(as: ["n", "a", "b", "d"])
        XCTAssertEqual(drawn, ["a", "d"])
        XCTAssertEqual(held, ["a", "d"])
        XCTAssertEqual(told, 1)
        XCTAssertEqual(notices, 1, "only what was put back is noticed")
    }

    func testARedrawWhileEveryHitIsHeldDoesNotReplaceIt() {
        pick("a", "b")
        held = ["a", "b", "far down the results"]
        table.standsForMore = { true }
        redraw(as: ["a", "b", "c", "d", "e"])
        XCTAssertEqual(told, 0)
        XCTAssertEqual(held, ["a", "b", "far down the results"])

        // It stops standing for more within a redraw where the core refuses to gather it again.
        table.redraw {
            table.standsForMore = { false }
            table.selectRowIndexes([0], byExtendingSelection: false)
        }
        XCTAssertEqual(held, ["a"])
    }

    func testARedrawAfterTheWindowClosedReportsNothing() {
        pick("b")
        held = []
        table.isClosed = true
        redraw(as: ["a", "b"])
        XCTAssertEqual(drawn, ["b"])
        XCTAssertEqual(told, 0)
        XCTAssertFalse(ListTable().isClosed, "a window opened again reports")
    }

    func testOnlyAnotherMailboxWithNothingSelectedClearsTheReader() {
        /// Whether it is cleared once the list of `now` is redrawn as `next`.
        func clears(_ drawn: String?, _ now: String, _ next: [String]) -> Bool {
            redraw(as: next)
            return ListTable.clearsReader(
                drawn: drawn, now: now, isSelected: !table.selectedRowIndexes.isEmpty)
        }
        pick("b")
        XCTAssertFalse(clears("inbox", "work", ["b", "x"]), "another that holds the message")
        XCTAssertFalse(clears("inbox", "inbox", ["x"]), "archived from the same mailbox")
        XCTAssertTrue(clears("inbox", "work", ["y", "z"]), "archived, then another with rows")
        XCTAssertTrue(clears("inbox", "empty", []), "archived, then an empty folder")
        XCTAssertTrue(clears(nil, "empty", []), "a search left for an empty folder")
        XCTAssertFalse(clears("inbox", "inbox", []), "the same mailbox emptied")
        XCTAssertFalse(clears("inbox", "inbox", ["a"]), "and filled again")
    }

    func testTheListIsAskedBeforeTheTableSelectsEveryRow() {
        table.onSelectAll = { true }
        table.selectAll(nil)
        XCTAssertEqual(drawn, [])
        table.onSelectAll = { false }
        table.selectAll(nil)
        XCTAssertEqual(held, rows)
    }
}
