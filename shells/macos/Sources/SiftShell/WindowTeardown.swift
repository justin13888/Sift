import AppKit

// AppKit only, no core (#366), so the `SiftShellTests` bundle compiles this file alone and tests
// the order a quit takes the windows and the layer down in.
//
// **Gap, stated rather than closed.** The tests use windows of their own. They do not prove that
// `ApplicationShell.layerHolders` lists every window holding the pointer, or that each one's
// `letGoOfLayer` lets go of all of it: those files link `CSift`, which the test bundle does not.

/// A window controller holding its own copy of the layer's pointer.
protocol LayerHolder: AnyObject {
    /// Its window, or `nil` once that has closed.
    var heldWindow: NSWindow? { get }
    /// Drop whatever would call into the layer when the window closes or the controller goes.
    /// The layer is still live here, and this may call it, but must not wait on it (D-70).
    func letGoOfLayer()
}

/// How a quit takes the windows down: every one before the layer (#366).
enum WindowTeardown {
    /// Let go of and close every holder's window, then run `shutdown`.
    ///
    /// The holders outlive `shutdown`, because the layer may hold one as an unretained callback
    /// context until then.
    static func run(_ holders: [LayerHolder], shutdown: () -> Void) {
        for holder in holders {
            // Read first: letting go may close the window and forget it.
            let window = holder.heldWindow
            holder.letGoOfLayer()
            if let window { close(window) }
        }
        withExtendedLifetime(holders, shutdown)
    }

    /// Close `window` for good. `close` and not `performClose`, which a sheet refuses; the sheet
    /// is answered as cancelled first. The delegate hears this close and no later one: AppKit
    /// closes what is left once more as the process ends.
    private static func close(_ window: NSWindow) {
        for sheet in window.sheets {
            window.endSheet(sheet, returnCode: .cancel)
            sheet.orderOut(nil)
        }
        window.close()
        window.delegate = nil
        window.toolbar = nil
        window.contentViewController = nil
        window.contentView = nil
    }
}
