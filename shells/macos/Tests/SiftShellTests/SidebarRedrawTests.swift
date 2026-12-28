import XCTest

/// #460: what a reading that arrives by itself redraws, and what it leaves alone.
final class SidebarRedrawTests: XCTestCase {
    private func folder(
        _ id: Int64, name: String = "Work", role: String = "", watched: Bool = true,
        parent: Int64 = 0, unread: Int = 0
    ) -> Folder {
        Folder(
            id: id, name: name, role: role, watched: watched, parent: parent, depth: 0,
            system: false, unread: unread)
    }

    func testAnUnreadCountAloneIsDrawnInPlace() {
        XCTAssertTrue(
            Folder.sameTree([folder(1), folder(2)], [folder(1, unread: 5), folder(2, unread: 1)]))
        XCTAssertTrue(Folder.sameTree([], []))
    }

    func testAnythingElseThatIsDrawnRedrawsTheTree() {
        let drawn = [folder(1), folder(2)]
        for (what, listed) in [
            ("one added", drawn + [folder(3)]),
            ("one removed", [folder(1)]),
            ("moved", [folder(2), folder(1)]),
            ("another folder", [folder(1), folder(9)]),
            ("renamed", [folder(1), folder(2, name: "Play")]),
            ("its icon", [folder(1), folder(2, role: "Sent")]),
            ("no longer held", [folder(1), folder(2, watched: false)]),
            ("nested", [folder(1), folder(2, parent: 1)]),
        ] {
            XCTAssertFalse(Folder.sameTree(listed, drawn), what)
        }
    }

    func testARedrawTellsTheWindowOnlyWhereItMovesTheSelection() {
        XCTAssertFalse(SidebarModel.tells(told: true, stays: true), "a count restarted the list")
        XCTAssertTrue(SidebarModel.tells(told: true, stays: false), "the row chosen is gone")
        XCTAssertTrue(SidebarModel.tells(told: false, stays: true), "nothing is listed at launch")
        XCTAssertTrue(SidebarModel.tells(told: false, stays: false))
    }

    func testAnotherMailboxsRowsGoOnlyWhileTheNewOnesHaveNotArrived() {
        XCTAssertTrue(StaleRows.go(awaiting: true, asked: 7, showing: 7))
        XCTAssertFalse(StaleRows.go(awaiting: false, asked: 7, showing: 7), "they arrived")
        XCTAssertFalse(StaleRows.go(awaiting: true, asked: 7, showing: 8), "another was chosen")
    }

    func testTagsThatCouldNotBeReadAreNotCalledNone() {
        XCTAssertFalse(TagWords.adding(listed: true).contains("could not"))
        XCTAssertTrue(TagWords.adding(listed: false).contains("could not read"))
        XCTAssertTrue(TagWords.adding(listed: false).contains("type one"))
    }
}
