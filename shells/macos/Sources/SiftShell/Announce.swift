import AppKit

/// NFR-27: say a change of state aloud to a screen reader.
///
/// **For changes the person did not cause and cannot see from where the keyboard is**: a search
/// that replaced the list behind the field, a condition that arrived from a sync, a toast that
/// appeared at the bottom of the window, a message that failed to open. A change the focused
/// control already reports is not announced again, and nothing per keystroke or per tick is.
///
/// Posted on the given element where it is on screen, and otherwise on the main window, so an
/// announcement from a view that has just been removed is still spoken.
func announce(
    _ text: String, priority: NSAccessibilityPriorityLevel = .medium, from element: NSView? = nil
) {
    guard !text.isEmpty else { return }
    let target: Any
    if let element, element.window != nil {
        target = element
    } else if let window = NSApp.mainWindow ?? NSApp.keyWindow {
        target = window
    } else {
        target = NSApp as Any
    }
    NSAccessibility.post(
        element: target, notification: .announcementRequested,
        userInfo: [
            .announcement: text,
            .priority: priority.rawValue,
        ])
}

/// What Select All over search results says (#294): how many messages the next action applies
/// to. Most of them are past the drawn rows, so nothing on screen states the count.
func everyHitSentence(_ count: Int) -> String {
    switch count {
    case 0: return "No results to select."
    case 1: return "The one result selected."
    default:
        let number = NumberFormatter.localizedString(from: NSNumber(value: count), number: .decimal)
        return "All \(number) results selected. An action applies to all \(number) messages."
    }
}

extension NSFont {
    /// A fixed-pitch face at a text style's size, for the places that show addresses, logs and
    /// tables where columns must line up. Sized from the style rather than a point size, so the
    /// system's text-size setting reaches it as it reaches every other label.
    static func monospaced(_ style: NSFont.TextStyle) -> NSFont {
        .monospacedSystemFont(ofSize: preferredFont(forTextStyle: style).pointSize, weight: .regular)
    }
}
