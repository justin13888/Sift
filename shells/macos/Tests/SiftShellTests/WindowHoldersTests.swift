import AppKit
import XCTest

/// #360: what lets go of a closed window, and how closed ones are counted. No window is shown.
///
/// That the application shell and the main window controller call these is not tested here; see
/// `WindowHolders.swift`.
final class WindowHoldersTests: XCTestCase {
    func testTurnsAutomaticWindowTabbingOffApplicationWide() {
        let before = NSWindow.allowsAutomaticWindowTabbing
        defer { NSWindow.allowsAutomaticWindowTabbing = before }
        NSWindow.allowsAutomaticWindowTabbing = true
        WindowHolders.applyToApplication()
        XCTAssertFalse(NSWindow.allowsAutomaticWindowTabbing)
    }

    func testMakesTheMainWindowNonRestorable() {
        let window = window()
        window.isRestorable = true
        WindowHolders.applyToMainWindow(window)
        XCTAssertFalse(window.isRestorable)
    }

    /// The event is what ends the event loop's turn, which is what drains the pool holding the
    /// window. It MUST NOT come before the close animation lets go.
    func testClosingAWindowPostsOneEventOnceTheAnimationIsOver() {
        let app = NSApplication.shared
        WindowHolders.applyToApplication()
        WindowHolders.applyToApplication()
        while next(from: app, within: 0) != nil {}
        let window = window()
        window.close()
        XCTAssertNil(next(from: app, within: 0.5))
        XCTAssertNotNil(next(from: app, within: 2))
        XCTAssertNil(next(from: app, within: 0.5), "registering twice must not post twice")
    }

    func testCountsAWindowThatIsNotOnScreenAsClosedAndIgnoresAppKitsOwn() {
        let panel = NSPanel(
            contentRect: .zero, styleMask: [.titled], backing: .buffered, defer: true)
        XCTAssertEqual(
            WindowHolders.report(of: [window(), window(), panel]), "windows: open=0 closed=2")
        XCTAssertEqual(WindowHolders.report(of: []), "windows: open=0 closed=0")
    }

    private func next(from app: NSApplication, within seconds: TimeInterval) -> NSEvent? {
        app.nextEvent(
            matching: .applicationDefined, until: Date(timeIntervalSinceNow: seconds),
            inMode: .default, dequeue: true)
    }

    private func window() -> NSWindow {
        let window = NSWindow(
            contentRect: NSRect(x: 0, y: 0, width: 100, height: 100),
            styleMask: [.titled, .closable], backing: .buffered, defer: true)
        window.isReleasedWhenClosed = false
        return window
    }
}
