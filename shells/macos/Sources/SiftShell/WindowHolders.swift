import AppKit

// AppKit only, no core (#360), so the `SiftShellTests` bundle compiles this file alone and tests
// that the two AppKit holders of a closed window Sift gains nothing from are off.
//
// **Gap, stated rather than closed.** The tests prove what these functions set. They do not
// prove that `ApplicationShell.applicationWillFinishLaunching` and `MainWindowController.show`
// call them: both files link `CSift`, which the test bundle does not, so reading those two call
// sites is what covers that.

/// The AppKit holders of a window past its close that Sift turns off (#360).
enum WindowHolders {
    /// **No automatic window tabbing.** D-97 has three window kinds and a tab is not one of
    /// them, so nothing here merges windows into tabs. Left on, every window joins a tab group
    /// AppKit owns, which is one more holder of a window past its close, and the Window menu
    /// grows tab items for a feature Sift does not have. Called before the first window and
    /// the first menu, which is when AppKit reads it.
    static func applyToApplication() {
        NSWindow.allowsAutomaticWindowTabbing = false
    }

    /// **Not restorable.** Nothing restores the main window: it has no restoration class, and
    /// the application shell opens it itself at launch. A restorable window is still tracked by
    /// AppKit's state restoration past its close, so the flag only kept one more holder of a
    /// closed window and bought nothing.
    static func applyToMainWindow(_ window: NSWindow) {
        window.isRestorable = false
    }
}
