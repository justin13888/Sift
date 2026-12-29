import AppKit
import CSift

extension ReaderViewController {
    /// `read.find-in-message` — FR-24's keyboard route to finding text in the open message.
    ///
    /// Shows the bar and gives it the keyboard. Invoked again while the bar is open, it selects
    /// the query so a new one can be typed over it, which is what the platform's own find does.
    func beginFind() {
        _ = view
        // The text on screen is not the chosen message's yet, so there is nothing to find in.
        guard acts() else { return }
        // The plain-text view finds with the text system's own bar: the text is native, so
        // the platform's find applies to it directly and the body's bar has nothing to search.
        if !plainScroll.isHidden {
            view.window?.makeFirstResponder(plainText)
            let show = NSMenuItem()
            show.tag = NSTextFinder.Action.showFindInterface.rawValue
            plainText.performTextFinderAction(show)
            return
        }
        guard showing != nil, let body = liveBody, !body.isHidden else {
            NSSound.beep()
            return
        }
        // Remembered only when the bar opens: a second ⌘F while it is open would otherwise
        // remember the find field itself, and closing would hand the keyboard straight back
        // to the bar it just hid.
        if findBar.isHidden {
            findReturn = ReaderViewController.owner(of: view.window?.firstResponder)
        }
        findBar.isHidden = false
        view.window?.makeFirstResponder(findField)
        findField.currentEditor()?.selectAll(nil)
    }

    /// The view that takes the keyboard when the reader is focused — the body, which accepts
    /// it, rather than this controller's container, which refuses it. `nil` while no message
    /// is shown: there is nothing in the reader to put the keyboard on.
    var focusTarget: NSView? {
        _ = view
        if !plainScroll.isHidden { return plainText }
        guard let body = liveBody, !body.isHidden else { return nil }
        return body.keyboardTarget
    }

    /// The responder a first responder stands for. A text field being edited is first
    /// responder through the window's shared field editor, and the field editor belongs to
    /// whichever field is edited next — the field is what has to be given the keyboard back.
    private static func owner(of responder: NSResponder?) -> NSResponder? {
        if let editor = responder as? NSTextView, editor.isFieldEditor,
            let field = editor.delegate as? NSResponder
        {
            return field
        }
        return responder
    }

    /// Find the query again, forwards or backwards, reporting only whether there was a match —
    /// the engine's find answers that and not a count.
    private func findAgain(backwards: Bool) {
        let query = findField.stringValue
        guard !query.isEmpty, !pane.isHolding, let body = liveBody else {
            findReport.stringValue = ""
            return
        }
        body.find(query, backwards: backwards) { [weak self] found in
            // A later query may have been typed while this one was answered; the report is
            // about what the field says now or it is about nothing.
            guard let self, self.findField.stringValue == query else { return }
            self.findReport.stringValue = found ? "" : "Not found"
            if !found {
                NSAccessibility.post(
                    element: self.findReport, notification: .announcementRequested,
                    userInfo: [.announcement: "Not found", .priority: NSAccessibilityPriorityLevel.high.rawValue])
            }
        }
    }

    @objc func endFind() {
        closeFindBar()
    }

    /// Hide the bar, and where it had the keyboard, hand the keyboard back rather than leave
    /// it in a hidden field or with the window (FR-24).
    ///
    /// It goes to whatever had it before the bar opened, where that is still an on-screen view
    /// that takes it; otherwise to the body. **Not to this controller's view**, a plain
    /// container that refuses first responder, so the window would take the keyboard and
    /// nothing a person could see would have it. A bar closed while the keyboard is elsewhere —
    /// Done clicked after focusing the list, or the message changing under a list selection —
    /// leaves the keyboard where it is.
    func closeFindBar() {
        let hadKeyboard = !findBar.isHidden && findBarHasKeyboard
        findBar.isHidden = true
        findReport.stringValue = ""
        let back = findReturn
        findReturn = nil
        guard hadKeyboard, let window = view.window else { return }
        if let back = back as? NSView, back.window === window, !back.isHiddenOrHasHiddenAncestor,
            back.acceptsFirstResponder, window.makeFirstResponder(back)
        {
            return
        }
        // With no message there is nothing to give it to, and the window holding it is still
        // better than a hidden field that would go on taking keystrokes.
        window.makeFirstResponder(focusTarget)
    }

    /// Whether the keyboard is in the find bar — in the field, through the field editor, or on
    /// Done under full keyboard access.
    private var findBarHasKeyboard: Bool {
        guard let view = ReaderViewController.owner(of: view.window?.firstResponder) as? NSView
        else { return false }
        return view.isDescendant(of: findBar)
    }
}

extension ReaderViewController: NSSearchFieldDelegate {
    /// Return and Shift-Return step through matches; Escape closes the bar.
    func control(
        _ control: NSControl, textView: NSTextView, doCommandBy selector: Selector
    ) -> Bool {
        guard control === findField else { return false }
        switch selector {
        case #selector(NSResponder.insertNewline(_:)):
            let shift = NSApp.currentEvent?.modifierFlags.contains(.shift) == true
            findAgain(backwards: shift)
            return true
        case #selector(NSResponder.cancelOperation(_:)):
            endFind()
            return true
        default:
            return false
        }
    }

    /// A query that changed is a query nothing has been found for yet.
    func controlTextDidChange(_ notification: Notification) {
        guard (notification.object as? NSSearchField) === findField else { return }
        findReport.stringValue = ""
    }
}
