import XCTest

/// #341: how an account's tags nest in the sidebar, when a refresh redraws them, and what their
/// remembered collapse holds.
final class SidebarTagTests: XCTestCase {
    private final class Row {
        let name: String
        var children: [Row] = []
        init(_ name: String) { self.name = name }

        /// `name(child, …)`, for comparing a whole tree at once.
        var shape: String {
            children.isEmpty ? name : "\(name)(\(children.map(\.shape).joined(separator: ",")))"
        }
    }

    private func nested(_ rows: [(Int, String)]) -> String {
        let root = Row("Tags")
        SidebarTags.nest(rows.map { (depth: $0.0, row: Row($0.1)) }, under: root) {
            $0.children.append($1)
        }
        return root.shape
    }

    func testARowsParentIsTheNearestRowBeforeItOneLevelUp() {
        // As the layer lists `A/B/C`, `A/B/C/H`, `A/D`, `E`: depth first, siblings in order.
        XCTAssertEqual(
            nested([(0, "A"), (1, "B"), (2, "C"), (3, "H"), (1, "D"), (0, "E")]),
            "Tags(A(B(C(H)),D),E)")
        XCTAssertEqual(nested([(0, "A"), (0, "B")]), "Tags(A,B)", "a flat account")
        XCTAssertEqual(nested([]), "Tags")
    }

    func testARowDeeperThanItsPlaceHangsBeneathTheDeepestRowRatherThanBeingDropped() {
        XCTAssertEqual(nested([(0, "A"), (3, "Z"), (-1, "B")]), "Tags(A(Z),B)")
    }

    func testTheWalkListsEachRowBeforeItsChildren() {
        let root = Row("r")
        let a = Row("a")
        a.children = [Row("b")]
        root.children = [a, Row("c")]
        XCTAssertEqual(SidebarTags.walk([root], children: \.children).map(\.name), ["r", "a", "b", "c"])
    }

    func testARefreshRedrawsOnlyWhenTheTagsShapeChanged() {
        let listed: [(value: String, carried: Bool)] = [("Work", false), ("Work/A", true)]
        let drawn: [(value: String, structural: Bool)] = [("Work", true), ("Work/A", false)]
        XCTAssertFalse(SidebarTags.changed(listed: listed, drawn: drawn))
        XCTAssertTrue(SidebarTags.changed(listed: listed, drawn: Array(drawn.prefix(1))), "one removed")
        XCTAssertTrue(SidebarTags.changed(listed: listed + [("B", true)], drawn: drawn), "one added")
        XCTAssertTrue(
            SidebarTags.changed(listed: [("Work", true), ("Work/A", true)], drawn: drawn),
            "a parent became carried")
        XCTAssertTrue(SidebarTags.changed(listed: listed.reversed(), drawn: drawn), "moved")
        XCTAssertFalse(SidebarTags.changed(listed: [], drawn: []))
    }

    func testATagsKeyHoldsNoPartOfItsName() {
        let key = SidebarCollapse.tagKey("Clients/Acme Payroll", account: "acct")
        XCTAssertTrue(key.hasPrefix("acct/tag#"))
        XCTAssertFalse(key.contains("Acme"))
        XCTAssertFalse(key.contains("Clients"))
        XCTAssertTrue(SidebarCollapse.isTagKey(key))
        XCTAssertEqual(key, SidebarCollapse.tagKey("Clients/Acme Payroll", account: "acct"), "stable")
        XCTAssertNotEqual(key, SidebarCollapse.tagKey("Clients/Acme Payroll", account: "other"), "salted")
        XCTAssertNotEqual(key, SidebarCollapse.tagKey("Clients/Acme", account: "acct"))
    }

    func testTagsNoLongerListedAreForgottenAndNothingElseIs() {
        var stored: [String]? = nil
        var state = SidebarCollapse(stored: nil, save: { stored = $0 })
        let kept = SidebarCollapse.tagKey("Kept", account: "acct")
        let gone = SidebarCollapse.tagKey("Gone", account: "removed")
        for key in ["acct", "acct/7", "acct/tags", kept, gone, "acct/tag/Old Name", "saved/3"] {
            state.record(key, collapsed: true, restoring: false, filtering: false)
        }
        state.forgetTags(except: [kept])
        XCTAssertEqual(stored, ["acct", "acct/7", "acct/tags", kept, "saved/3"].sorted())
        XCTAssertFalse(
            stored?.contains { $0.contains("Old Name") } ?? true, "an earlier build's name is dropped")

        stored = nil
        state.forgetTags(except: [kept])
        XCTAssertNil(stored, "nothing forgotten, nothing written")
    }

    /// #460: at a launch the accounts are drawn before their tags have been read.
    func testTagsNotReadYetAreNotTakenForTagsThatAreGone() {
        var stored: [String]? = nil
        let kept = SidebarCollapse.tagKey("Kept", account: "acct")
        var state = SidebarCollapse(stored: [kept], save: { stored = $0 })
        state.forgetTags(except: nil)
        XCTAssertNil(stored)
        XCTAssertFalse(state.isOpen(kept, filtering: false))
        state.forgetTags(except: [])
        XCTAssertEqual(stored, [], "an account listed with no tags has none to remember")
    }

    func testRowsNotReadYetKeepTheOnesDrawnAndAnEmptyListingDrawsNone() {
        let pending = SidebarListing(listed: nil, drawn: ["Inbox"])
        XCTAssertEqual(pending.rows, ["Inbox"])
        XCTAssertFalse(pending.read)
        let empty = SidebarListing(listed: [], drawn: ["Inbox"])
        XCTAssertEqual(empty.rows, [])
        XCTAssertTrue(empty.read)
        XCTAssertEqual(SidebarListing<String>(listed: nil, drawn: nil).rows, [])
    }
}
