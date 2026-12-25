import AppKit
import XCTest

/// #406: which of a selection the runtime panel's two actions take, by key, button and menu, and
/// that a permanent delete is never sent as confirmed unless the person confirmed it (FR-14).
final class QueueListTests: XCTestCase {
    private struct Sent: Equatable {
        let account: String
        let key: String
        let confirmed: Bool
    }

    private var list: QueueList!
    private var window: NSWindow!
    private var retried: [Sent] = []
    private var dismissed: [String] = []
    private var said: [String] = []
    private var refusals = 0
    /// The question on screen, and what its answer is handed to.
    private var asked: (alert: NSAlert, answer: (NSApplication.ModalResponse) -> Void)?

    private static let archive = change("archive", "archive", "Expired")
    private static let flag = change("flag", "flag", "Quarantined")
    private static let destroy = change("destroy", "permanently-delete", "Expired")
    private static let destroyToo = change("destroy-too", "permanently-delete", "Expired")
    private static let waiting = change("waiting", "archive", "Pending", canRetry: false)
    private static let unreadable = change(
        "unreadable", "unrecognised", "Quarantined", canRetry: false)
    private static let all = [archive, flag, destroy, destroyToo, waiting, unreadable]

    private static func change(
        _ key: String, _ intent: String, _ state: String, canRetry: Bool = true
    ) -> QueuedChange {
        QueuedChange(
            key: key, message: "m-\(key)", intent: intent, state: state, sequence: 1,
            attempts: 0, canRetry: canRetry)
    }

    override func setUp() {
        super.setUp()
        _ = NSApplication.shared
        list = QueueList()
        list.retry = { [unowned self] account, change, confirmed in
            retried.append(Sent(account: account, key: change.key, confirmed: confirmed))
            return change.key != "flag"
        }
        list.dismiss = { [unowned self] _, change in
            dismissed.append(change.key)
            return true
        }
        list.acted = { [unowned self] in said.append($0) }
        list.refused = { [unowned self] in refusals += 1 }
        // A sheet attaches only to a window on screen, which a test does not put there.
        list.ask = { [unowned self] alert, over, answer in
            XCTAssertEqual(over, window)
            asked = (alert, answer)
        }
        window = NSWindow(
            contentRect: NSRect(x: 0, y: 0, width: 700, height: 300),
            styleMask: [.titled], backing: .buffered, defer: true)
        window.isReleasedWhenClosed = false
        window.contentView = list.table
        list.show(Self.all, of: "mail")
    }

    override func tearDown() {
        asked = nil
        window.close()
        window = nil
        list = nil
        super.tearDown()
    }

    private func select(_ changes: QueuedChange...) {
        list.table.selectRowIndexes(
            IndexSet(changes.compactMap { Self.all.firstIndex(of: $0) }),
            byExtendingSelection: false)
    }

    private func press(_ characters: String, keyCode: UInt16) throws {
        let event = try XCTUnwrap(
            NSEvent.keyEvent(
                with: .keyDown, location: .zero, modifierFlags: [], timestamp: 0,
                windowNumber: window.windowNumber, context: nil, characters: characters,
                charactersIgnoringModifiers: characters, isARepeat: false, keyCode: keyCode))
        list.table.keyDown(with: event)
    }

    private func pressReturn() throws { try press("\r", keyCode: 36) }
    private func pressDelete() throws { try press("\u{7F}", keyCode: 51) }

    /// Answer the question with the button of that title, as its sheet would.
    private func answer(_ title: String) throws {
        let (alert, answer) = try XCTUnwrap(asked, "nothing was asked")
        asked = nil
        let index = try XCTUnwrap(alert.buttons.firstIndex { $0.title == title })
        answer(.init(rawValue: NSApplication.ModalResponse.alertFirstButtonReturn.rawValue + index))
    }

    // MARK: the confirmation

    func testAPermanentDeleteIsNotSentUntilThePersonConfirms() throws {
        select(Self.destroy)
        try pressReturn()
        XCTAssertEqual(retried, [], "it was sent while it was still being asked about")
        try answer("Delete Permanently")
        XCTAssertEqual(retried, [Sent(account: "mail", key: "destroy", confirmed: true)])
    }

    func testAnyAnswerButConfirmingSendsNothing() throws {
        select(Self.destroy)
        try pressReturn()
        try answer("Cancel")
        for response in [NSApplication.ModalResponse.cancel, .abort, .stop, .OK] {
            try pressReturn()
            try XCTUnwrap(asked).answer(response)
        }
        XCTAssertEqual(retried, [])
        XCTAssertEqual(said, [])
    }

    func testAPermanentDeleteAmongOthersHoldsThemAllUntilItIsConfirmed() throws {
        select(Self.archive, Self.destroy, Self.destroyToo)
        try pressReturn()
        XCTAssertEqual(retried, [])
        XCTAssertEqual(asked?.alert.messageText, "Delete 2 messages permanently?")
        try answer("Cancel")
        XCTAssertEqual(retried, [])

        try pressReturn()
        try answer("Delete Permanently")
        XCTAssertEqual(
            retried,
            [
                Sent(account: "mail", key: "archive", confirmed: false),
                Sent(account: "mail", key: "destroy", confirmed: true),
                Sent(account: "mail", key: "destroy-too", confirmed: true),
            ])
    }

    /// Return opens the question from the list, so a held key must not answer it.
    func testReturnDoesNotConfirm() throws {
        select(Self.destroy)
        try pressReturn()
        let buttons = try XCTUnwrap(asked).alert.buttons
        XCTAssertEqual(buttons.map(\.title), ["Delete Permanently", "Cancel"])
        XCTAssertFalse(buttons.contains { $0.keyEquivalent == "\r" })
    }

    func testWithNowhereToAskNothingIsSent() throws {
        window.contentView = nil
        select(Self.destroy)
        try pressReturn()
        XCTAssertEqual(retried, [])
        XCTAssertEqual(refusals, 1)
    }

    /// What is confirmed is what was asked about, though the list has changed since.
    func testTheAnswerCoversOnlyWhatWasAskedAbout() throws {
        select(Self.destroy)
        try pressReturn()
        list.show([Self.destroyToo], of: "another")
        list.table.selectRowIndexes([0], byExtendingSelection: false)
        try answer("Delete Permanently")
        XCTAssertEqual(retried, [Sent(account: "mail", key: "destroy", confirmed: true)])
    }

    // MARK: what each action takes

    func testRetryingWhatDeletesNothingAsksNothing() throws {
        select(Self.archive, Self.flag, Self.waiting, Self.unreadable)
        try pressReturn()
        XCTAssertNil(asked)
        XCTAssertEqual(
            retried,
            [
                Sent(account: "mail", key: "archive", confirmed: false),
                Sent(account: "mail", key: "flag", confirmed: false),
            ])
        XCTAssertEqual(
            said, ["1 change(s) queued again. 1 could not be, and stay as they were."])
    }

    func testDeleteDismissesOnlyWhatHasStopped() throws {
        select(Self.archive, Self.waiting, Self.unreadable)
        try pressDelete()
        XCTAssertEqual(dismissed, ["archive", "unreadable"])
        XCTAssertEqual(said, ["2 change(s) dismissed."])
        XCTAssertEqual(retried, [])
    }

    func testAKeyWithNothingToActOnIsRefused() throws {
        select(Self.waiting)
        try pressReturn()
        try pressDelete()
        XCTAssertEqual(refusals, 2)
        XCTAssertEqual(retried, [])
        XCTAssertEqual(dismissed, [])
    }

    // MARK: what is offered

    func testTheButtonsAndTheMenuOfferWhatTheSelectionAllows() throws {
        let menu = try XCTUnwrap(list.table.menu)
        func offered() -> [Bool] {
            menu.update()
            let buttons = [list.retryButton.isEnabled, list.dismissButton.isEnabled]
            XCTAssertEqual(menu.items.map(\.isEnabled), buttons, "the menu and buttons disagree")
            return buttons
        }
        XCTAssertEqual(offered(), [false, false], "nothing is selected")
        select(Self.waiting)
        XCTAssertEqual(offered(), [false, false])
        select(Self.unreadable)
        XCTAssertEqual(offered(), [false, true])
        select(Self.waiting, Self.archive)
        XCTAssertEqual(offered(), [true, true])
    }

    func testTheButtonsAndTheMenuActOnTheSelection() throws {
        let menu = try XCTUnwrap(list.table.menu)
        select(Self.archive)
        list.retryButton.performClick(nil)
        list.dismissButton.performClick(nil)
        menu.performActionForItem(at: 0)
        menu.performActionForItem(at: 1)
        XCTAssertEqual(retried.map(\.key), ["archive", "archive"])
        XCTAssertEqual(dismissed, ["archive", "archive"])
    }

    func testTheRemedyIsForOneChangeAtATime() {
        select(Self.archive)
        XCTAssertTrue(list.remedy.stringValue.contains("Try it again"))
        select(Self.archive, Self.flag)
        XCTAssertEqual(list.remedy.stringValue, "")
    }

    /// The queue is read again after each action, and what is still in it stays selected.
    func testARefreshKeepsTheSelectionByChangeAndNotByRow() {
        select(Self.flag)
        list.show([Self.waiting, Self.archive, Self.flag], of: "mail")
        XCTAssertEqual(list.table.selectedRowIndexes, [2])
        list.show([Self.waiting], of: "mail")
        XCTAssertEqual(list.table.selectedRowIndexes, [])
        XCTAssertFalse(list.dismissButton.isEnabled)
    }
}
