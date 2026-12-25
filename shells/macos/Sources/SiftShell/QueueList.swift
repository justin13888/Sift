import AppKit

/// One row of FR-34's queue, copied out of the layer's.
struct QueuedChange: Equatable {
    /// The change's own identifier, as text: what the panel hands back to the layer.
    let key: String
    let message: String
    let intent: String
    let state: String
    let sequence: UInt64
    let attempts: UInt32
    let canRetry: Bool

    /// FR-14's one intent with nothing to undo it, so the person is asked before it is queued.
    var destroysMessage: Bool { intent == "permanently-delete" }
}

/// FR-34's queue as a list, and what a person can do about a change in it that has stopped
/// (#406): which changes each action takes, when it is offered, and what is asked first. The keys
/// and the buttons take the selection, and the context menu takes what it was opened on.
///
/// **It reaches no core**, so all of that is tested without one. It hands each decision out
/// through `retry` and `dismiss`, and the panel that made it puts them to the layer.
final class QueueList: NSObject {
    let table = QueueTable()
    let retryButton = NSButton(title: "Try Again", target: nil, action: nil)
    let dismissButton = NSButton(title: "Dismiss", target: nil, action: nil)
    /// Why the selected change stopped, and what the two buttons would do about it.
    let remedy = NSTextField(wrappingLabelWithString: "")

    /// Try one change of the named account again; whether it was taken. The last argument is
    /// true only for a permanent delete the person has just confirmed.
    var retry: (String, QueuedChange, Bool) -> Bool = { _, _, _ in false }
    /// Let one change of the named account go; whether it was taken.
    var dismiss: (String, QueuedChange) -> Bool = { _, _ in false }
    /// What came of an action, in a sentence, once every change in it has been asked for.
    var acted: (String) -> Void = { _ in }
    /// An action was asked for with nothing selected that it applies to.
    var refused: () -> Void = { NSSound.beep() }

    /// Put a question to the person over a window, and hand back which button answered it.
    var ask: (NSAlert, NSWindow, @escaping (NSApplication.ModalResponse) -> Void) -> Void = {
        $0.beginSheetModal(for: $1, completionHandler: $2)
    }

    private(set) var changes: [QueuedChange] = []
    private var account: String?
    /// What the context menu was opened on, and whose it is. Held from the opening rather than
    /// read when an item is chosen: a flush's answer can refill the list under an open menu, and
    /// the clicked row's number then names another change.
    private var menuTarget: (account: String?, changes: [QueuedChange]) = (nil, [])

    private static let columns: [(id: String, title: String, width: CGFloat)] = [
        ("change", "Change", 150), ("state", "State", 90), ("sequence", "Order", 50),
        ("attempts", "Tries", 50), ("message", "Message", 270),
    ]

    override init() {
        super.init()
        for (id, title, width) in Self.columns {
            let column = NSTableColumn(identifier: NSUserInterfaceItemIdentifier(id))
            column.title = title
            column.width = width
            table.addTableColumn(column)
        }
        table.rowHeight =
            NSFont.preferredFont(forTextStyle: .subheadline).boundingRectForFont.height + 6
        table.allowsMultipleSelection = true
        table.dataSource = self
        table.delegate = self
        table.onRetry = { [weak self] in self?.retrySelected() }
        table.onDismiss = { [weak self] in self?.dismissSelected() }
        table.setAccessibilityLabel("The mutation queue")
        table.setAccessibilityHelp(
            "Select a change that has stopped. Return tries it again, and Delete dismisses it.")

        let menu = NSMenu()
        menu.addItem(
            withTitle: "Try Again", action: #selector(retryFromMenu), keyEquivalent: "")
        menu.addItem(
            withTitle: "Dismiss", action: #selector(dismissFromMenu), keyEquivalent: "")
        for item in menu.items { item.target = self }
        menu.delegate = self
        table.menu = menu

        retryButton.bezelStyle = .rounded
        retryButton.target = self
        retryButton.action = #selector(retrySelected)
        retryButton.toolTip = "Queue the selected changes again"
        dismissButton.bezelStyle = .rounded
        dismissButton.target = self
        dismissButton.action = #selector(dismissSelected)
        dismissButton.toolTip = "Discard the selected changes without sending them"
        remedy.font = .preferredFont(forTextStyle: .callout)
        remedy.preferredMaxLayoutWidth = 660
        offer()
    }

    /// Fill the list, keeping selected whatever of the selection is still in it.
    func show(_ now: [QueuedChange], of account: String?) {
        let kept = Set(selectedChanges().map(\.key))
        self.account = account
        changes = now
        table.reloadData()
        table.selectRowIndexes(
            IndexSet(changes.indices.filter { kept.contains(changes[$0].key) }),
            byExtendingSelection: false)
        offer()
    }

    private func selectedChanges() -> [QueuedChange] {
        table.selectedRowIndexes.filter { $0 < changes.count }.map { changes[$0] }
    }

    private static func retryable(_ chosen: [QueuedChange]) -> [QueuedChange] {
        chosen.filter(\.canRetry)
    }

    private static func dismissable(_ chosen: [QueuedChange]) -> [QueuedChange] {
        chosen.filter { QueueWords.stopped($0.state) }
    }

    /// What a context menu opened now is about: the clicked row alone when it is outside the
    /// selection, and otherwise the whole selection, as Finder and Mail have it.
    private func clickedChanges() -> [QueuedChange] {
        let row = table.menuRow
        guard changes.indices.contains(row), !table.selectedRowIndexes.contains(row) else {
            return selectedChanges()
        }
        return [changes[row]]
    }

    /// Bring the buttons and the sentence above them in line with the selection.
    private func offer() {
        let chosen = selectedChanges()
        retryButton.isEnabled = !Self.retryable(chosen).isEmpty
        dismissButton.isEnabled = !Self.dismissable(chosen).isEmpty
        remedy.stringValue =
            chosen.count == 1
            ? QueueWords.remedy(
                intent: chosen[0].intent, state: chosen[0].state, canRetry: chosen[0].canRetry)
            : ""
    }

    @objc private func retrySelected() { retry(selectedChanges(), in: account) }
    @objc private func dismissSelected() { dismiss(selectedChanges(), in: account) }
    @objc private func retryFromMenu() { retry(menuTarget.changes, in: menuTarget.account) }
    @objc private func dismissFromMenu() { dismiss(menuTarget.changes, in: menuTarget.account) }

    /// Queue the stopped changes among these again. A permanent delete among them is asked
    /// about first, as it was when it was made (FR-14), and none of them is queued until it is
    /// answered.
    private func retry(_ chosen: [QueuedChange], in account: String?) {
        let again = Self.retryable(chosen)
        guard let account, !again.isEmpty else { return refused() }
        let destroying = again.filter(\.destroysMessage).count
        guard destroying > 0 else { return send(again, in: account, confirmed: false) }
        // With no window there is nowhere to ask, and so nothing is sent.
        guard let window = table.window else { return refused() }
        ask(Self.question(destroying), window) { [weak self] response in
            guard response == .alertFirstButtonReturn else { return }
            self?.send(again, in: account, confirmed: true)
        }
    }

    private static func question(_ destroying: Int) -> NSAlert {
        let alert = NSAlert()
        alert.messageText =
            destroying == 1 ? "Delete 1 message permanently?"
            : "Delete \(destroying) messages permanently?"
        alert.informativeText = "This cannot be undone once it is sent."
        alert.addButton(withTitle: "Delete Permanently")
        alert.addButton(withTitle: "Cancel")
        alert.alertStyle = .critical
        // Return is what opens this from the list, so a held key must not also answer it.
        alert.buttons[0].keyEquivalent = ""
        return alert
    }

    private func send(_ again: [QueuedChange], in account: String, confirmed: Bool) {
        finish(again, done: "queued again") { retry(account, $0, confirmed && $0.destroysMessage) }
    }

    private func dismiss(_ chosen: [QueuedChange], in account: String?) {
        let going = Self.dismissable(chosen)
        guard let account, !going.isEmpty else { return refused() }
        finish(going, done: "dismissed") { dismiss(account, $0) }
    }

    private func finish(
        _ chosen: [QueuedChange], done: String, _ ask: (QueuedChange) -> Bool
    ) {
        let taken = chosen.filter(ask).count
        var said = "\(taken) change(s) \(done)."
        if taken < chosen.count {
            said += " \(chosen.count - taken) could not be, and stay as they were."
        }
        acted(said)
    }
}

extension QueueList: NSMenuDelegate, NSMenuItemValidation {
    func menuNeedsUpdate(_ menu: NSMenu) { menuTarget = (account, clickedChanges()) }

    /// The item chosen is acted on after this, from `menuTarget`.
    func menuDidClose(_ menu: NSMenu) { table.menuRow = -1 }

    func validateMenuItem(_ item: NSMenuItem) -> Bool {
        let chosen = menuTarget.changes
        return item.action == #selector(retryFromMenu)
            ? !Self.retryable(chosen).isEmpty : !Self.dismissable(chosen).isEmpty
    }
}

extension QueueList: NSTableViewDataSource, NSTableViewDelegate {
    func numberOfRows(in tableView: NSTableView) -> Int { changes.count }

    func tableViewSelectionDidChange(_ notification: Notification) { offer() }

    func tableView(_ tableView: NSTableView, viewFor tableColumn: NSTableColumn?, row: Int)
        -> NSView?
    {
        guard let tableColumn, row < changes.count else { return nil }
        let change = changes[row]
        let text: String
        switch tableColumn.identifier.rawValue {
        case "change": text = QueueWords.change(change.intent)
        case "state": text = change.state
        case "sequence": text = "\(change.sequence)"
        case "attempts": text = "\(change.attempts)"
        default: text = change.message
        }
        let label = NSTextField(labelWithString: text)
        label.font = .monospaced(.subheadline)
        label.lineBreakMode = .byTruncatingTail
        let cell = NSTableCellView()
        cell.textField = label
        cell.addSubview(label)
        label.translatesAutoresizingMaskIntoConstraints = false
        NSLayoutConstraint.activate([
            label.leadingAnchor.constraint(equalTo: cell.leadingAnchor, constant: 4),
            label.trailingAnchor.constraint(equalTo: cell.trailingAnchor, constant: -4),
            label.centerYAnchor.constraint(equalTo: cell.centerYAnchor),
        ])
        return cell
    }
}

/// The queue's table. Return tries the selection again and Delete dismisses it, so neither
/// needs the pointer, nor the system setting that lets Tab reach a button (FR-24).
final class QueueTable: NSTableView {
    var onRetry: () -> Void = {}
    var onDismiss: () -> Void = {}
    /// The row whose click is opening the context menu, or -1 for a menu opened without one.
    /// Not `clickedRow`, which goes on naming the last row clicked, so that a menu then opened
    /// from the keyboard would be about it.
    var menuRow = -1

    override func menu(for event: NSEvent) -> NSMenu? {
        let menu = super.menu(for: event)
        switch event.type {
        case .rightMouseDown, .leftMouseDown, .otherMouseDown: menuRow = clickedRow
        default: menuRow = -1
        }
        return menu
    }

    override func keyDown(with event: NSEvent) {
        switch event.specialKey {
        case .carriageReturn, .enter, .newline: onRetry()
        case .delete, .deleteForward, .backspace: onDismiss()
        default: super.keyDown(with: event)
        }
    }
}
