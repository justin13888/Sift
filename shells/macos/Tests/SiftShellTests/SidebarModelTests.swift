import XCTest

/// #342: the sidebar's collapse persistence, folder filter, stepping and coalesced count
/// refresh (#285), which were covered only by the QA rows SIDE-1 and SIDE-2 until now.
final class SidebarCollapseTests: XCTestCase {
    /// What `save` last wrote, standing in for the defaults the controller writes to.
    private var stored: [String]?

    private func collapse() -> SidebarCollapse {
        SidebarCollapse(stored: stored, save: { [unowned self] in self.stored = $0 })
    }

    func testFirstLaunchHasEverythingOpen() {
        let state = collapse()
        XCTAssertTrue(state.keys.isEmpty)
        XCTAssertTrue(state.isOpen("account", filtering: false))
        XCTAssertNil(stored, "nothing is written until a person collapses something")
    }

    func testWhatAPersonCollapsesSurvivesALaunch() {
        var state = collapse()
        state.record("acct/7", collapsed: true, restoring: false, filtering: false)
        state.record("acct", collapsed: true, restoring: false, filtering: false)
        XCTAssertEqual(stored, ["acct", "acct/7"], "saved sorted, so two launches write the same list")

        var relaunched = collapse()
        XCTAssertFalse(relaunched.isOpen("acct", filtering: false))
        XCTAssertFalse(relaunched.isOpen("acct/7", filtering: false))
        XCTAssertTrue(relaunched.isOpen("acct/8", filtering: false))

        relaunched.record("acct", collapsed: false, restoring: false, filtering: false)
        XCTAssertEqual(stored, ["acct/7"])
        XCTAssertTrue(collapse().isOpen("acct", filtering: false))
    }

    func testTheSidebarsOwnExpansionIsNotRemembered() {
        var state = collapse()
        state.record("acct", collapsed: true, restoring: false, filtering: false)
        // A reload re-expands rows itself; a filter opens every match. Neither is a choice.
        state.record("acct", collapsed: false, restoring: true, filtering: false)
        state.record("acct", collapsed: false, restoring: false, filtering: true)
        state.record("other", collapsed: true, restoring: false, filtering: true)
        XCTAssertEqual(stored, ["acct"])
        XCTAssertEqual(state.keys, ["acct"])
    }

    func testFilteringOpensWhatWasCollapsedWithoutForgettingIt() {
        var state = collapse()
        state.record("acct", collapsed: true, restoring: false, filtering: false)
        XCTAssertTrue(state.isOpen("acct", filtering: true))
        XCTAssertFalse(state.isOpen("acct", filtering: false), "cleared filter restores the collapse")
    }
}

final class SidebarFilterTests: XCTestCase {
    /// A stand-in for the controller's row: a class, as the outline needs.
    private final class Row {
        let title: String
        let matchable: Bool
        var children: [Row]
        init(_ title: String, matchable: Bool = true, _ children: [Row] = []) {
            self.title = title
            self.matchable = matchable
            self.children = children
        }
    }

    private func pruned(_ row: Row, _ query: String) -> Row? {
        SidebarModel.pruned(
            row, to: query, title: \.title, matchable: \.matchable, children: \.children,
            rebuilt: { Row($0.title, matchable: $0.matchable, $1) })
    }

    /// Titles, depth first, indented by level — what the outline would draw fully opened.
    private func drawn(_ row: Row?, depth: Int = 0) -> [String] {
        guard let row else { return [] }
        return [String(repeating: " ", count: depth) + row.title]
            + row.children.flatMap { drawn($0, depth: depth + 1) }
    }

    private func account() -> Row {
        Row("Work", [
            Row("Inbox"),
            Row("Projects", [Row("Alpha"), Row("Beta")]),
            Row("Receipts"),
        ])
    }

    func testKeepsOnlyMatchesAndTheRowsTheySitBeneath() {
        XCTAssertEqual(drawn(pruned(account(), "alp")), ["Work", " Projects", "  Alpha"])
    }

    func testMatchesAnywhereInTheTitleIgnoringCase() {
        XCTAssertEqual(drawn(pruned(account(), "CEIPT")), ["Work", " Receipts"])
    }

    func testAMatchingRowKeepsEverythingBeneathIt() {
        let root = account()
        let projects = root.children[1]
        let kept = pruned(root, "projects")
        XCTAssertEqual(drawn(kept), ["Work", " Projects", "  Alpha", "  Beta"])
        XCTAssertTrue(kept?.children.first === projects, "a whole match is drawn as itself")
    }

    func testNoMatchDrawsNothing() {
        XCTAssertNil(pruned(account(), "zzz"))
    }

    func testANarrowedRowIsACopyAndTheOriginalStaysWhole() {
        let root = account()
        let kept = pruned(root, "beta")
        XCTAssertFalse(kept === root)
        XCTAssertEqual(drawn(root).count, 6, "clearing the filter draws the whole tree again")
    }

    func testAnUnmatchableRowIsKeptOnlyForWhatIsBeneathIt() {
        let unified = Row("All Inboxes", matchable: false)
        XCTAssertNil(pruned(unified, "inbox"))
        let heading = Row("All", matchable: false, [Row("Inbox")])
        XCTAssertEqual(drawn(pruned(heading, "all")), [], "its own title is not matched")
        XCTAssertEqual(drawn(pruned(heading, "inbox")), ["All", " Inbox"])
    }
}

final class SidebarStepTests: XCTestCase {
    // Rows 0 to 6: unified, account A, its folders 2 and 3, account B, its folder 5, a
    // display-only folder at 6 that is not a stop.
    private let accounts = [0, 1, 4]
    private let stops = [0, 1, 2, 3, 4, 5]

    func testAccountStepsWrapThroughTheUnifiedInbox() {
        XCTAssertEqual(SidebarModel.accountStep(accounts: accounts, selected: 0, delta: 1), 1)
        XCTAssertEqual(SidebarModel.accountStep(accounts: accounts, selected: 4, delta: 1), 0)
        XCTAssertEqual(SidebarModel.accountStep(accounts: accounts, selected: 0, delta: -1), 4)
    }

    func testAnAccountStepFromAFolderStartsAtItsAccount() {
        XCTAssertEqual(SidebarModel.accountStep(accounts: accounts, selected: 3, delta: 1), 4)
        XCTAssertEqual(SidebarModel.accountStep(accounts: accounts, selected: 3, delta: -1), 0)
        XCTAssertEqual(SidebarModel.accountStep(accounts: accounts, selected: 5, delta: 1), 0)
    }

    func testNoSelectionCountsAsTheUnifiedInbox() {
        XCTAssertEqual(SidebarModel.accountStep(accounts: accounts, selected: -1, delta: 1), 1)
    }

    func testOneAccountRowHasNowhereToStep() {
        XCTAssertNil(SidebarModel.accountStep(accounts: [0], selected: 0, delta: 1))
        XCTAssertNil(SidebarModel.folderStep(stops: [0], selected: 0, delta: 1))
        XCTAssertNil(SidebarModel.folderStep(stops: [], selected: -1, delta: -1))
    }

    func testFolderStepsVisitEveryStopInOrderAndWrap() {
        var here = 0
        var visited: [Int] = []
        for _ in 0..<stops.count {
            here = SidebarModel.folderStep(stops: stops, selected: here, delta: 1)!
            visited.append(here)
        }
        XCTAssertEqual(visited, [1, 2, 3, 4, 5, 0])
        XCTAssertEqual(SidebarModel.folderStep(stops: stops, selected: 0, delta: -1), 5)
    }

    func testFolderStepsPassOverADisplayOnlyFolderBothWays() {
        // Row 2 is drawn only for the tree's shape; 1 and 3 are either side of it.
        let stops = [0, 1, 3, 4]
        XCTAssertEqual(SidebarModel.folderStep(stops: stops, selected: 1, delta: 1), 3)
        XCTAssertEqual(SidebarModel.folderStep(stops: stops, selected: 3, delta: -1), 1)
    }

    func testFolderStepsFromARowThatIsNotAStopLandEitherSideOfIt() {
        let stops = [0, 1, 3, 4]
        XCTAssertEqual(SidebarModel.folderStep(stops: stops, selected: 2, delta: 1), 3)
        XCTAssertEqual(SidebarModel.folderStep(stops: stops, selected: 2, delta: -1), 1)
        // None selected: forward is the first stop, back is the last.
        XCTAssertEqual(SidebarModel.folderStep(stops: stops, selected: -1, delta: 1), 0)
        XCTAssertEqual(SidebarModel.folderStep(stops: stops, selected: -1, delta: -1), 4)
    }
}

final class CoalescerTests: XCTestCase {
    /// Each scheduled closure with the delay it asked for, run only when the test says so.
    private var scheduled: [(TimeInterval, () -> Void)] = []

    private func coalescer() -> Coalescer {
        Coalescer(delay: 1, schedule: { [unowned self] in self.scheduled.append(($0, $1)) })
    }

    func testRequestsWhileOneIsPendingRunOnce() {
        let refresh = coalescer()
        var runs: [Int] = []
        for request in 1...5 { refresh.request { runs.append(request) } }
        XCTAssertEqual(scheduled.count, 1)
        XCTAssertEqual(scheduled.first?.0, 1)
        XCTAssertTrue(refresh.pending)
        XCTAssertEqual(runs, [], "nothing runs until the delay has passed")

        scheduled.removeFirst().1()
        XCTAssertEqual(runs, [1])
        XCTAssertFalse(refresh.pending)
    }

    func testARequestAfterOneRanSchedulesAnother() {
        let refresh = coalescer()
        var runs = 0
        refresh.request { runs += 1 }
        scheduled.removeFirst().1()
        refresh.request { runs += 1 }
        XCTAssertEqual(scheduled.count, 1)
        scheduled.removeFirst().1()
        XCTAssertEqual(runs, 2)
    }

    func testTheMainQueueScheduleRunsAfterTheDelay() {
        let ran = expectation(description: "ran")
        Coalescer(delay: 0.01).request { ran.fulfill() }
        wait(for: [ran], timeout: 5)
    }
}
