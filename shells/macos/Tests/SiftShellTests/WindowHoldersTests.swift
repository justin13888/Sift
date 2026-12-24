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
    ///
    /// The test holds the scheduled work and runs it itself, so no clock decides the outcome
    /// (#375). That the work really waits is `testTheScheduleWaitsOutItsDelay`.
    func testClosingAWindowPostsOneEventOnceTheAnimationIsOver() {
        let schedule = WindowHolders.schedule
        defer { WindowHolders.schedule = schedule }
        var delays: [DispatchTimeInterval] = []
        var held: [() -> Void] = []
        WindowHolders.schedule = {
            delays.append($0)
            held.append($1)
        }
        WindowHolders.applyToApplication()
        WindowHolders.applyToApplication()
        _ = takePostedEvents()
        window().close()
        XCTAssertEqual(delays, [.seconds(1)], "registering twice must not schedule twice")
        XCTAssertEqual(takePostedEvents(), 0, "nothing is posted before the delay has passed")
        held.forEach { $0() }
        XCTAssertEqual(takePostedEvents(), 1)
    }

    /// Only the lower bound is asserted, which a busy machine cannot break. The timeout is there
    /// to end a run whose work never comes.
    func testTheScheduleWaitsOutItsDelay() {
        let ran = expectation(description: "the work ran")
        let start = DispatchTime.now()
        var end = start
        WindowHolders.schedule(.milliseconds(100)) {
            end = .now()
            ran.fulfill()
        }
        wait(for: [ran], timeout: 300)
        XCTAssertGreaterThanOrEqual(end, start + .milliseconds(100))
    }

    func testCountsAWindowThatIsNotOnScreenAsClosedAndIgnoresAppKitsOwn() {
        let panel = NSPanel(
            contentRect: .zero, styleMask: [.titled], backing: .buffered, defer: true)
        XCTAssertEqual(
            WindowHolders.report(of: [window(), window(), panel]), "windows: open=0 closed=2")
        XCTAssertEqual(WindowHolders.report(of: []), "windows: open=0 closed=0")
    }

    /// Dequeue every event already posted, without waiting, and count them.
    ///
    /// In a run loop mode of its own, which does not serve the main queue: the event another
    /// test's closed window has coming cannot be posted while this one counts.
    private func takePostedEvents() -> Int {
        var count = 0
        while NSApplication.shared.nextEvent(
            matching: .applicationDefined, until: .distantPast,
            inMode: RunLoop.Mode("net.justinchung.sift.tests.posted"), dequeue: true) != nil
        {
            count += 1
        }
        return count
    }

    private func window() -> NSWindow {
        let window = NSWindow(
            contentRect: NSRect(x: 0, y: 0, width: 100, height: 100),
            styleMask: [.titled, .closable], backing: .buffered, defer: true)
        window.isReleasedWhenClosed = false
        return window
    }
}
