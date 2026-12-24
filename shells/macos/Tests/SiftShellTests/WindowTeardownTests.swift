import AppKit
import XCTest

/// #366: a quit closes every window that holds the layer's pointer before the layer is freed.
///
/// That the application shell lists every such window is not tested here; see
/// `WindowTeardown.swift`.
final class WindowTeardownTests: XCTestCase {
    private var log: [String] = []

    private final class Holder: NSObject, LayerHolder, NSWindowDelegate {
        let name: String
        var heldWindow: NSWindow?
        let record: (String) -> Void

        init(_ name: String, window: NSWindow?, record: @escaping (String) -> Void) {
            self.name = name
            self.heldWindow = window
            self.record = record
            super.init()
            window?.delegate = self
        }

        func letGoOfLayer() { record("\(name) lets go") }
        func windowWillClose(_ notification: Notification) { record("\(name) closes") }
    }

    private func makeWindow() -> NSWindow {
        let window = NSWindow(
            contentRect: NSRect(x: 0, y: 0, width: 200, height: 200),
            styleMask: [.titled, .closable],
            backing: .buffered,
            defer: true
        )
        window.isReleasedWhenClosed = false
        return window
    }

    private func holder(_ name: String, window: NSWindow?) -> Holder {
        Holder(name, window: window) { [unowned self] in log.append($0) }
    }

    func testEveryOpenWindowLetsGoAndClosesBeforeTheShutdown() {
        let (first, second) = (makeWindow(), makeWindow())
        first.orderFront(nil)
        second.orderFront(nil)
        let holders = [holder("first", window: first), holder("second", window: second)]
        WindowTeardown.run(holders) { log.append("shutdown") }
        XCTAssertEqual(
            log,
            ["first lets go", "first closes", "second lets go", "second closes", "shutdown"])
        XCTAssertFalse(first.isVisible)
        XCTAssertFalse(second.isVisible)
    }

    /// AppKit's own close, as the process ends, comes after the shutdown.
    func testALaterCloseReachesNoDelegateAndFindsNoContent() {
        let window = makeWindow()
        window.contentViewController = NSTabViewController()
        window.orderFront(nil)
        let holders = [holder("main", window: window)]
        WindowTeardown.run(holders) { log.append("shutdown") }
        window.close()
        XCTAssertEqual(log, ["main lets go", "main closes", "shutdown"])
        XCTAssertNil(window.contentViewController)
        XCTAssertNil(window.toolbar)
    }

    func testAWindowWithASheetClosesAndTheSheetIsCancelled() {
        let window = makeWindow()
        window.orderFront(nil)
        let sheet = makeWindow()
        window.beginSheet(sheet) { [unowned self] in
            log.append($0 == .cancel ? "sheet cancelled" : "sheet answered \($0.rawValue)")
        }
        XCTAssertEqual(window.sheets, [sheet])
        let holders = [holder("main", window: window)]
        WindowTeardown.run(holders) { log.append("shutdown") }
        XCTAssertEqual(log, ["main lets go", "sheet cancelled", "main closes", "shutdown"])
        XCTAssertFalse(sheet.isVisible)
        XCTAssertFalse(window.isVisible)
    }

    func testAHolderWithNoWindowStillLetsGoAndNoHolderStillShutsDown() {
        WindowTeardown.run([holder("closed", window: nil)]) { log.append("shutdown") }
        XCTAssertEqual(log, ["closed lets go", "shutdown"])
        log = []
        WindowTeardown.run([]) { log.append("shutdown") }
        XCTAssertEqual(log, ["shutdown"])
    }

    /// The layer may hold a controller as an unretained callback context until it is shut down.
    func testTheHoldersOutliveTheShutdown() {
        weak var held: Holder?
        var aliveAtShutdown = false
        func holders() -> [LayerHolder] {
            let made = holder("main", window: nil)
            held = made
            return [made]
        }
        WindowTeardown.run(holders()) { aliveAtShutdown = held != nil }
        XCTAssertTrue(aliveAtShutdown)
    }
}
