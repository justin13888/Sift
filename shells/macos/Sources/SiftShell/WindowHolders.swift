import AppKit

// AppKit only, no core (#360), so the `SiftShellTests` bundle compiles this file alone and tests
// what keeps a closed window alive and what lets go of it.
//
// **Gap, stated rather than closed.** The tests prove what these functions do. They do not
// prove that `ApplicationShell.applicationWillFinishLaunching` and `MainWindowController.show`
// call them: both files link `CSift`, which the test bundle does not. Nor do they run
// `NSApplication.run`, whose autorelease pool is the holder. `mise run measure-footprint --
// --cycles N` covers both, on the application that ships.

/// What keeps a window past its close, and what Sift does about it (#360).
///
/// The holder is AppKit's. `NSApplication.run` keeps one autorelease pool around each turn of its
/// loop. A turn begins by reading the application's window list, which puts every window still
/// in it into that pool, and then waits for an event with the pool open. A window closed while
/// it waits stays in the pool, and so in `NSApp.windows`, until an event ends the turn.
enum WindowHolders {
    /// How long after a close the event loop's turn is ended.
    ///
    /// The close animation holds the window too, and was measured to let go of it 200 to 300 ms
    /// after the close. A turn ended before that begins the next one with the window still
    /// listed, and so held again. Too short a delay leaves one empty window until the next
    /// event, and never a second.
    static let closeAnimationAllowance = DispatchTimeInterval.seconds(1)

    /// Runs work on the main queue once a delay has passed. A variable only so that a test can
    /// hold the work and run it itself, rather than race the clock (#375). The application
    /// never sets it.
    static var schedule: (DispatchTimeInterval, @escaping () -> Void) -> Void = { delay, work in
        DispatchQueue.main.asyncAfter(deadline: .now() + delay, execute: work)
    }

    /// Called before the first window and the first menu.
    static func applyToApplication() {
        // **No automatic window tabbing.** D-97 has three window kinds and a tab is not one of
        // them, so nothing here merges windows into tabs. AppKit reads this as it makes the
        // first window and the Window menu, which would otherwise grow tab items for a feature
        // Sift does not have.
        NSWindow.allowsAutomaticWindowTabbing = false
        _ = closeObserver
    }

    /// **Every window's close ends a turn of the event loop**, one event per close, so a closed
    /// window is freed rather than held until the person next touches Sift. L3 closes windows
    /// with no event at all, and an application in the menu bar may not get one for hours.
    ///
    /// One registration for the process. It fires on a close and never on a timer of its own, so
    /// it costs an idle Sift nothing.
    private static let closeObserver: NSObjectProtocol = NotificationCenter.default.addObserver(
        forName: NSWindow.willCloseNotification, object: nil, queue: nil
    ) { _ in
        schedule(closeAnimationAllowance, endEventLoopTurn)
    }

    /// Post an event nothing handles. The loop takes it, drains its pool, and begins again.
    private static func endEventLoopTurn() {
        guard
            let event = NSEvent.otherEvent(
                with: .applicationDefined, location: .zero, modifierFlags: [], timestamp: 0,
                windowNumber: 0, context: nil, subtype: 0, data1: 0, data2: 0)
        else { return }
        NSApplication.shared.postEvent(event, atStart: false)
    }

    /// **Not restorable.** Nothing restores the main window: it has no restoration class, and
    /// the application shell opens it itself at launch.
    static func applyToMainWindow(_ window: NSWindow) {
        window.isRestorable = false
    }

    /// One line counting Sift's windows among `windows`, open and closed, panels excluded: what
    /// `mise run measure-footprint -- --cycles N` reads.
    ///
    /// Exactly `NSWindow`, which leaves out every subclass: what AppKit makes for itself (the
    /// menu-bar item's), and Sift's own two panels, the command palette and the search
    /// suggestions. Sift keeps those hidden to show again, so counting one would report as
    /// closed and not freed a panel that is meant to stay. A minimized window is not visible and
    /// is not closed either.
    static func report(of windows: [NSWindow]) -> String {
        let made = windows.filter { type(of: $0) == NSWindow.self }
        let open = made.filter { $0.isVisible || $0.isMiniaturized }.count
        return "windows: open=\(open) closed=\(made.count - open)"
    }
}
