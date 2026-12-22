import AppKit
import XCTest

/// #360: the AppKit holders of a closed window Sift turns off. The window is never shown.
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
        let window = NSWindow(
            contentRect: NSRect(x: 0, y: 0, width: 100, height: 100),
            styleMask: [.titled, .closable],
            backing: .buffered,
            defer: true
        )
        window.isReleasedWhenClosed = false
        window.isRestorable = true
        WindowHolders.applyToMainWindow(window)
        XCTAssertFalse(window.isRestorable)
    }
}
