import AppKit
import CSift

/// FR-44's smart folders: saving the search in front of the person, editing one, removing one.
///
/// Each is a sheet on the window the gesture came from, like every other prompt here, and none
/// is an intent: they change what this installation keeps, never a mailbox. The query is kept
/// only because the person asked, which is why saving always names it first.
extension ApplicationShell {
    /// `search.save`: keep the window's search — its query and the scope it is running in —
    /// under a name the person gives it. An empty search field has nothing to keep, so the
    /// field is offered instead.
    func saveSearch() {
        guard let window = windows.first(where: \.isKey) ?? windows.first,
            let host = window.hostWindow
        else {
            NSSound.beep()
            return
        }
        guard let search = window.searchToSave else {
            window.focusSearch()
            return
        }
        let name = Self.field(search.query, placeholder: "Name")
        let alert = NSAlert()
        alert.messageText = "Save this search as a smart folder"
        alert.informativeText =
            "\u{201C}\(search.query)\u{201D} will be kept on this Mac and shown in the sidebar "
            + "with how many messages it matches."
        alert.accessoryView = name
        alert.addButton(withTitle: "Save")
        alert.addButton(withTitle: "Cancel")
        alert.beginSheetModal(for: host) { [weak self] response in
            guard response == .alertFirstButtonReturn, let self else { return }
            let saved = SavedSearch.save(
                app: self.app, name: name.stringValue, query: search.query,
                account: search.account, folder: search.folder)
            guard saved != nil else {
                self.savedSearchRefused("Sift couldn\u{2019}t save this search.", on: host)
                return
            }
            self.savedSearchesChanged()
            announce("Saved \u{201C}\(name.stringValue)\u{201D} as a smart folder", from: nil)
        }
        DispatchQueue.main.async { host.makeFirstResponder(name) }
    }

    /// `search.edit-saved`, and the smart folder's own *Edit Smart Folder…*: rename it or change
    /// its query. Its scope and its place stay as they are.
    func editSavedSearch(_ search: SavedSearch? = nil) {
        let window = windows.first(where: \.isKey) ?? windows.first
        guard let search = search ?? window?.selectedSavedSearch, let host = window?.hostWindow
        else {
            NSSound.beep()
            return
        }
        let name = Self.field(search.name, placeholder: "Name")
        let query = Self.field(search.query, placeholder: "Search")
        let fields = NSStackView(views: [name, query])
        fields.orientation = .vertical
        fields.spacing = 8
        fields.frame = NSRect(x: 0, y: 0, width: 280, height: 60)
        let alert = NSAlert()
        alert.messageText = "Edit \u{201C}\(search.name)\u{201D}"
        alert.informativeText = "The smart folder searches the same accounts and folders as before."
        alert.accessoryView = fields
        alert.addButton(withTitle: "Save")
        alert.addButton(withTitle: "Cancel")
        alert.beginSheetModal(for: host) { [weak self] response in
            guard response == .alertFirstButtonReturn, let self else { return }
            guard search.edit(app: self.app, name: name.stringValue, query: query.stringValue) else {
                self.savedSearchRefused(
                    "A smart folder needs a name and a search.", on: host)
                return
            }
            self.savedSearchesChanged()
        }
        DispatchQueue.main.async { host.makeFirstResponder(name) }
    }

    /// `search.remove-saved`, and the smart folder's own *Remove…*: confirmed, because nothing
    /// undoes it, and said to change no mail, because it does not.
    func removeSavedSearch(_ search: SavedSearch? = nil) {
        let window = windows.first(where: \.isKey) ?? windows.first
        guard let search = search ?? window?.selectedSavedSearch, let host = window?.hostWindow
        else {
            NSSound.beep()
            return
        }
        let alert = NSAlert()
        alert.messageText = "Remove the smart folder \u{201C}\(search.name)\u{201D}?"
        alert.informativeText = "Its search is forgotten. No messages are changed."
        alert.addButton(withTitle: "Remove")
        alert.addButton(withTitle: "Cancel")
        alert.beginSheetModal(for: host) { [weak self] response in
            guard response == .alertFirstButtonReturn, let self else { return }
            if !search.remove(app: self.app) { NSSound.beep() }
            self.savedSearchesChanged()
        }
    }

    /// Every window's sidebar draws the same smart folders, so a change in one is drawn in all.
    func savedSearchesChanged() {
        for window in windows { window.savedSearchesChanged() }
    }

    private func savedSearchRefused(_ text: String, on host: NSWindow) {
        let alert = NSAlert()
        alert.messageText = text
        alert.alertStyle = .warning
        DispatchQueue.main.async { alert.beginSheetModal(for: host) }
    }

    private static func field(_ value: String, placeholder: String) -> NSTextField {
        let field = NSTextField(frame: NSRect(x: 0, y: 0, width: 280, height: 24))
        field.stringValue = value
        field.placeholderString = placeholder
        field.setAccessibilityLabel(placeholder)
        return field
    }
}
