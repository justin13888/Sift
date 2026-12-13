import AppKit
import CSift

/// D-97's account and folder sidebar.
///
/// The unified inbox sits above the accounts rather than inside one, because D-4 makes it the
/// primary reason a person runs a multi-account client at all — putting it under an account
/// would be filing it under one of the things it exists to combine.
final class SidebarViewController: NSViewController {
    private let outline = NSOutlineView()
    private let scroll = NSScrollView()
    private var entries: [Entry] = []

    /// Told which account, and which of its folders, to show — D-4's zero identity is every
    /// account merged, and folder zero is the whole account.
    var onSelect: ((SiftId, Int64) -> Void)?

    private struct Entry {
        let title: String
        let symbol: String
        /// The observation anchor. Zero is the unified inbox.
        let account: SiftId
        /// One of the account's folders (#196), or zero for the account row itself.
        let folder: Int64
        /// D-49's condition for this account, drawn beside it. `nil` for the unified row,
        /// which is not an account and has no condition of its own, and for a folder row,
        /// whose account row already carries it.
        let condition: SiftCondition?
        /// What the account row says about the account at a glance (#250) — `nil` on the rows
        /// that are not accounts.
        var status: AccountStatus?

        var isFolder: Bool { folder != 0 }
    }

    override func loadView() {
        outline.headerView = nil
        outline.rowSizeStyle = .default
        // An account row carries its status on a second line; a folder row is one line.
        outline.usesAutomaticRowHeights = true
        outline.floatsGroupRows = false
        outline.indentationPerLevel = 14
        outline.dataSource = self
        outline.delegate = self
        outline.selectionHighlightStyle = .sourceList
        outline.setAccessibilityLabel("Accounts and folders")
        // FR-4's removal, on the row it removes — the place a person looks for it. Built when it
        // opens, because what it offers depends on which row was clicked, and the unified row
        // is not an account and has nothing to remove.
        let menu = NSMenu()
        menu.delegate = self
        outline.menu = menu

        let column = NSTableColumn(identifier: .init("item"))
        column.resizingMask = .autoresizingMask
        outline.addTableColumn(column)
        outline.outlineTableColumn = column

        scroll.documentView = outline
        scroll.hasVerticalScroller = true
        scroll.drawsBackground = false

        // The sidebar material, which is what makes a sidebar read as one on this platform.
        let effect = NSVisualEffectView()
        effect.material = .sidebar
        effect.blendingMode = .behindWindow
        effect.autoresizingMask = [.width, .height]
        scroll.frame = effect.bounds
        scroll.autoresizingMask = [.width, .height]
        effect.addSubview(scroll)
        view = effect
    }

    /// Fill from what the layer holds.
    ///
    /// **The accounts are asked for rather than assumed.** This used to be one hardcoded row
    /// that ignored the argument it was handed, so an account a person had signed in to was
    /// invisible in the one surface whose job is to show it, and there was no way to look at
    /// one mailbox rather than all of them.
    ///
    /// Each account's folders are listed beneath it (#196) — the **watched** ones, because
    /// those are the ones whose mail Sift holds. An unwatched folder would draw an empty list
    /// that looks like an empty folder; it is still a destination for *Move to Folder…*.
    func reload(app: OpaquePointer?) {
        let previous = selected()
        // D-4's unified inbox is above the accounts rather than inside one: putting it under
        // an account would be filing it under one of the things it exists to combine.
        entries = [
            Entry(title: "All Inboxes", symbol: "tray.2", account: .zero, folder: 0, condition: nil)
        ]
        let now = Date()
        for account in Account.all(app: app) {
            entries.append(
                Entry(
                    title: account.name,
                    symbol: "person.crop.circle",
                    account: account.id,
                    folder: 0,
                    condition: account.condition,
                    status: AccountStatus.of(account, now: now)))
            for folder in Folder.all(app: app, account: account.id) where folder.watched {
                entries.append(
                    Entry(
                        title: folder.name, symbol: folder.symbol, account: account.id,
                        folder: folder.id, condition: nil))
            }
        }
        outline.reloadData()
        // Hold the selection across a reload. An account added while the unified inbox was
        // showing must not silently retarget the list to something else. A folder that is no
        // longer listed falls back to its account rather than to the unified inbox.
        let row =
            entries.firstIndex { $0.account.same(as: previous.account) && $0.folder == previous.folder }
            ?? entries.firstIndex { $0.account.same(as: previous.account) && !$0.isFolder }
            ?? 0
        outline.selectRowIndexes([row], byExtendingSelection: false)
    }

    /// Redraw each account's status line in place (#250) — the account's condition, or what is
    /// said beside it, changed.
    ///
    /// **In place, so the selection and the list it drives are left alone**: a status that
    /// changes once a minute must not re-anchor the message list once a minute. Where the set of
    /// accounts itself changed, that is a reload's job and this hands over to it.
    func refreshStatus(app: OpaquePointer?) {
        let accounts = Account.all(app: app)
        let rows = entries.indices.filter { !entries[$0].isFolder && !entries[$0].account.same(as: .zero) }
        guard rows.count == accounts.count,
            zip(rows, accounts).allSatisfy({ entries[$0.0].account.same(as: $0.1.id) })
        else {
            reload(app: app)
            return
        }
        let now = Date()
        var changed = IndexSet()
        for (row, account) in zip(rows, accounts) {
            let status = AccountStatus.of(account, now: now)
            if entries[row].status != status {
                announceStatus(of: entries[row].title, from: entries[row].status, to: status)
                entries[row].status = status
                changed.insert(row)
            }
        }
        guard !changed.isEmpty else { return }
        outline.reloadData(forRowIndexes: changed, columnIndexes: [0])
    }

    /// NFR-27: say an account's status aloud when it changes in a way that matters — into a
    /// condition, or back out of one. The routine turns, *syncing* and *synced N min ago*, are
    /// not announced: they happen on every sync, and a screen reader that speaks each one is
    /// one a person turns off. From the window in front only, because every window's sidebar
    /// draws the same accounts.
    private func announceStatus(of account: String, from old: AccountStatus?, to new: AccountStatus) {
        guard let old, view.window?.isMainWindow == true else { return }
        func routine(_ status: AccountStatus) -> Bool {
            status.symbol == "checkmark.circle" || status.text.hasPrefix("Syncing")
        }
        guard !(routine(old) && routine(new)) else { return }
        announce("\(account): \(new.text)", from: outline)
    }

    /// Where the keyboard goes when the sidebar is asked for — `navigate.focus-sidebar`.
    var focusTarget: NSView { outline }

    /// Move to the next or previous account, wrapping through the unified inbox.
    ///
    /// The unified row is part of the cycle rather than a separate destination: it is what
    /// `navigate.unified-inbox` names directly, and stepping past the last account arriving
    /// somewhere that is not an account would be a step the user cannot reverse.
    func step(by delta: Int) {
        // The account rows only: a folder is not an account, and stepping into one would be
        // `navigate.next-folder`'s job done under another name.
        let accounts = entries.indices.filter { !entries[$0].isFolder }
        guard accounts.count > 1 else { return }
        let current = outline.selectedRow < 0 ? 0 : outline.selectedRow
        // From a folder row, "here" is the account it belongs to.
        let owner = accounts.last { $0 <= current } ?? 0
        let position = accounts.firstIndex(of: owner) ?? 0
        let next = accounts[(position + delta + accounts.count) % accounts.count]
        select(next)
    }

    /// Move to the next or previous row of the sidebar, folders included —
    /// `navigate.next-folder` and `navigate.previous-folder` (#196, FR-24).
    ///
    /// **Every row is a stop, in the order drawn**, wrapping through the unified inbox the way
    /// stepping between accounts does: an account row is the whole account, which is a
    /// destination of its own, and skipping it would leave no keyboard path back to it.
    func stepFolder(by delta: Int) {
        guard entries.count > 1 else { return }
        let current = outline.selectedRow < 0 ? 0 : outline.selectedRow
        select((current + delta + entries.count) % entries.count)
    }

    private func select(_ row: Int) {
        outline.selectRowIndexes([row], byExtendingSelection: false)
        outline.scrollRowToVisible(row)
    }

    /// Select D-4's unified inbox — `navigate.unified-inbox`.
    func selectUnified() {
        guard !entries.isEmpty else { return }
        outline.selectRowIndexes([0], byExtendingSelection: false)
    }

    private func selected() -> (account: SiftId, folder: Int64) {
        let row = outline.selectedRow
        guard row >= 0, row < entries.count else { return (.zero, 0) }
        return (entries[row].account, entries[row].folder)
    }
}

extension SidebarViewController: NSMenuDelegate {
    func menuNeedsUpdate(_ menu: NSMenu) {
        menu.removeAllItems()
        let row = outline.clickedRow
        // An account row only: a folder is not something Sift can remove.
        guard row > 0, row < entries.count, !entries[row].isFolder else { return }
        let item = NSMenuItem(
            title: "Remove \u{201C}\(entries[row].title)\u{201D}…",
            action: #selector(removeClicked(_:)), keyEquivalent: "")
        item.target = self
        item.tag = row
        menu.addItem(item)
    }

    /// Asked, never done here: the confirmation that says what is lost is the application
    /// shell's, and it is the same one the menu bar, Settings and the re-authentication alert
    /// reach, so four ways in are not four wordings of the most destructive thing Sift offers.
    @objc private func removeClicked(_ sender: NSMenuItem) {
        guard sender.tag > 0, sender.tag < entries.count, !entries[sender.tag].isFolder else {
            return
        }
        ApplicationShell.shared.confirmRemoval(of: entries[sender.tag].account)
    }
}

extension SidebarViewController: NSOutlineViewDataSource, NSOutlineViewDelegate {
    func outlineView(_ outlineView: NSOutlineView, numberOfChildrenOfItem item: Any?) -> Int {
        item == nil ? entries.count : 0
    }

    func outlineView(_ outlineView: NSOutlineView, child index: Int, ofItem item: Any?) -> Any {
        index
    }

    func outlineView(_ outlineView: NSOutlineView, isItemExpandable item: Any) -> Bool { false }

    func outlineViewSelectionDidChange(_ notification: Notification) {
        let (account, folder) = selected()
        onSelect?(account, folder)
    }

    func outlineView(
        _ outlineView: NSOutlineView, viewFor tableColumn: NSTableColumn?, item: Any
    ) -> NSView? {
        guard let index = item as? Int, index < entries.count else { return nil }
        let entry = entries[index]
        let identifier = NSUserInterfaceItemIdentifier("sidebar")
        let cell =
            outlineView.makeView(withIdentifier: identifier, owner: self) as? SidebarCell
            ?? SidebarCell(identifier: identifier)
        // A folder sits beneath its account. The outline is flat — every row is a destination
        // and none collapses — so the nesting is drawn as an indent rather than a disclosure.
        cell.indent = entry.isFolder ? 18 : 4
        cell.textField?.stringValue = entry.title
        // D-49 draws the worst condition once, in the annunciator. Here it is only a tint on
        // the row, so an account that needs something is findable in a list of five without
        // the sidebar growing a second badge that says the same thing in a different place.
        cell.textField?.textColor =
            (entry.condition.map { $0 != Annunciator.healthy } ?? false)
            ? .systemOrange : .labelColor
        cell.imageView?.image = NSImage(
            systemSymbolName: entry.symbol, accessibilityDescription: entry.title)
        // #250 — the account's status at a glance: words, a symbol beside them, and the tint
        // last, so nothing is said by colour alone. VoiceOver reads the row as one sentence.
        cell.show(status: entry.status)
        if let status = entry.status {
            cell.setAccessibilityLabel("\(entry.title), \(status.text)")
            cell.toolTip = status.text
        } else {
            cell.setAccessibilityLabel(entry.title)
            cell.toolTip = nil
        }
        return cell
    }
}

/// One sidebar row: a symbol and a title, indented by how deep the row sits — and, on an
/// account's row, its status beneath the title (#250).
private final class SidebarCell: NSTableCellView {
    private let stack: NSStackView
    private var leading: NSLayoutConstraint?
    private let statusIcon = NSImageView()
    private let statusText = NSTextField(labelWithString: "")
    private let statusLine: NSStackView

    /// Show an account's status beneath its title, or nothing on a row that is not an account.
    func show(status: AccountStatus?) {
        guard let status else {
            statusLine.isHidden = true
            return
        }
        statusLine.isHidden = false
        statusText.stringValue = status.text
        statusIcon.image = NSImage(systemSymbolName: status.symbol, accessibilityDescription: nil)
        statusIcon.contentTintColor = status.tint
    }

    var indent: CGFloat {
        get { leading?.constant ?? 0 }
        set { leading?.constant = newValue }
    }

    init(identifier: NSUserInterfaceItemIdentifier) {
        let image = NSImageView()
        let text = NSTextField(labelWithString: "")
        text.font = .preferredFont(forTextStyle: .body)
        text.lineBreakMode = .byTruncatingTail
        statusText.font = .preferredFont(forTextStyle: .caption1)
        statusText.textColor = .secondaryLabelColor
        statusText.lineBreakMode = .byTruncatingTail
        statusIcon.symbolConfiguration = NSImage.SymbolConfiguration(textStyle: .caption1)
        // The row speaks for itself as one sentence; its parts are not read twice.
        statusIcon.setAccessibilityElement(false)
        statusText.setAccessibilityElement(false)
        statusLine = NSStackView(views: [statusIcon, statusText])
        statusLine.orientation = .horizontal
        statusLine.spacing = 3
        statusLine.isHidden = true
        let lines = NSStackView(views: [text, statusLine])
        lines.orientation = .vertical
        lines.alignment = .leading
        lines.spacing = 1
        stack = NSStackView(views: [image, lines])
        stack.orientation = .horizontal
        stack.alignment = .centerY
        stack.spacing = 6
        stack.translatesAutoresizingMaskIntoConstraints = false
        super.init(frame: .zero)
        self.identifier = identifier
        addSubview(stack)
        textField = text
        imageView = image
        let leading = stack.leadingAnchor.constraint(equalTo: leadingAnchor, constant: 4)
        NSLayoutConstraint.activate([
            leading,
            stack.centerYAnchor.constraint(equalTo: centerYAnchor),
            stack.topAnchor.constraint(greaterThanOrEqualTo: topAnchor, constant: 3),
            stack.bottomAnchor.constraint(lessThanOrEqualTo: bottomAnchor, constant: -3),
            stack.trailingAnchor.constraint(lessThanOrEqualTo: trailingAnchor, constant: -4),
        ])
        self.leading = leading
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("not used") }
}
