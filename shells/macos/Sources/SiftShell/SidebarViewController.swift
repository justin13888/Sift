import AppKit
import CSift

/// D-97's account and folder sidebar.
///
/// The unified inbox sits above the accounts rather than inside one, because D-4 makes it the
/// primary reason a person runs a multi-account client at all — putting it under an account
/// would be filing it under one of the things it exists to combine.
///
/// Each account's folders are a tree beneath it (#285), nested as the provider nests them and
/// ordered by the layer: the provider's standard folders first, in a fixed order, then the
/// user's by name. An account or a folder with folders beneath it collapses, and what is
/// collapsed is remembered across launches. A filter field above the tree narrows it to the
/// folders whose names match, for an account with more folders than fit.
final class SidebarViewController: NSViewController {
    private let outline = NSOutlineView()
    private let scroll = NSScrollView()
    private let filterField = NSSearchField()
    /// Every row as listed, before the filter.
    private var roots: [Node] = []
    /// What is drawn: `roots`, or the part of them the filter keeps.
    private var shown: [Node] = []
    /// The rows a person collapsed, by `Node.key`, kept across launches.
    private var collapsed = Set(UserDefaults.standard.stringArray(forKey: collapsedKey) ?? [])
    private static let collapsedKey = "SidebarCollapsed"
    /// Set while the sidebar itself expands rows or moves the selection, so neither is taken for
    /// something a person did.
    private var restoring = false
    /// The pending coalesced count refresh, if one is scheduled.
    private var countsPending = false
    /// The application the rows were last read from — what an account popover's remedy acts on.
    private var app: OpaquePointer?

    /// Told which account, and which of its folders, to show — D-4's zero identity is every
    /// account merged, and folder zero is the whole account.
    var onSelect: ((SiftId, Int64) -> Void)?

    /// One sidebar row. A class, because the outline keys its rows by identity.
    private final class Node {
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
        /// The account's record, which its dot and popover are drawn from (#283) — `nil` on the
        /// rows that are not accounts.
        var record: Account?
        /// A folder's unread messages (#285); zero draws nothing.
        var unread: Int
        /// A folder drawn only because a watched one sits beneath it: Sift holds none of its
        /// mail, so it is there for the shape of the tree and is not somewhere to go.
        let structural: Bool
        var children: [Node] = []

        init(
            title: String, symbol: String, account: SiftId, folder: Int64,
            condition: SiftCondition?, status: AccountStatus? = nil, record: Account? = nil,
            unread: Int = 0, structural: Bool = false
        ) {
            self.title = title
            self.symbol = symbol
            self.account = account
            self.folder = folder
            self.condition = condition
            self.status = status
            self.record = record
            self.unread = unread
            self.structural = structural
        }

        var isFolder: Bool { folder != 0 }
        var isUnified: Bool { !isFolder && account.same(as: .zero) }
        /// What collapse state is remembered by: the account, and the folder within it.
        var key: String { isFolder ? "\(account.key)/\(folder)" : account.key }

        /// This row with only the descendants `query` keeps, or `nil` where none match. A row
        /// whose own title matches keeps everything beneath it.
        func pruned(to query: String) -> Node? {
            if !isUnified, title.localizedCaseInsensitiveContains(query) { return self }
            let kept = children.compactMap { $0.pruned(to: query) }
            guard !kept.isEmpty else { return nil }
            let copy = Node(
                title: title, symbol: symbol, account: account, folder: folder,
                condition: condition, status: status, record: record, unread: unread,
                structural: structural)
            copy.children = kept
            return copy
        }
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
        scroll.translatesAutoresizingMaskIntoConstraints = false

        // #285: narrows a large tree to the folders whose names match. Escape clears it, as in
        // every search field on the platform.
        filterField.placeholderString = "Filter Folders"
        filterField.setAccessibilityLabel("Filter folders")
        filterField.sendsSearchStringImmediately = true
        filterField.target = self
        filterField.action = #selector(filterChanged(_:))
        filterField.translatesAutoresizingMaskIntoConstraints = false
        filterField.nextKeyView = outline

        // The sidebar material, which is what makes a sidebar read as one on this platform.
        let effect = NSVisualEffectView()
        effect.material = .sidebar
        effect.blendingMode = .behindWindow
        effect.addSubview(filterField)
        effect.addSubview(scroll)
        NSLayoutConstraint.activate([
            filterField.topAnchor.constraint(equalTo: effect.safeAreaLayoutGuide.topAnchor, constant: 6),
            filterField.leadingAnchor.constraint(equalTo: effect.leadingAnchor, constant: 8),
            filterField.trailingAnchor.constraint(equalTo: effect.trailingAnchor, constant: -8),
            scroll.topAnchor.constraint(equalTo: filterField.bottomAnchor, constant: 6),
            scroll.leadingAnchor.constraint(equalTo: effect.leadingAnchor),
            scroll.trailingAnchor.constraint(equalTo: effect.trailingAnchor),
            scroll.bottomAnchor.constraint(equalTo: effect.bottomAnchor),
        ])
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
    /// those are the ones whose mail Sift holds, and any folder a watched one is nested in, for
    /// the shape of the tree (#285). An unwatched folder would draw an empty list that looks
    /// like an empty folder; it is still a destination for *Move to Folder…*.
    func reload(app: OpaquePointer?) {
        let previous = selected()
        self.app = app
        // D-4's unified inbox is above the accounts rather than inside one: putting it under
        // an account would be filing it under one of the things it exists to combine.
        roots = [
            Node(title: "All Inboxes", symbol: "tray.2", account: .zero, folder: 0, condition: nil)
        ]
        let now = Date()
        for account in Account.all(app: app) {
            let node = Node(
                title: account.name, symbol: "person.crop.circle", account: account.id, folder: 0,
                condition: account.condition, status: AccountStatus.of(account, now: now),
                record: account)
            node.children = Self.tree(of: Folder.all(app: app, account: account.id), in: account.id)
            roots.append(node)
        }
        redraw(holding: previous)
    }

    /// The folders worth drawing, as a tree: every watched folder, and every folder one is
    /// nested in. The layer lists them depth first, so a parent always comes before its child.
    private static func tree(of folders: [Folder], in account: SiftId) -> [Node] {
        var needed = Set<Int64>()
        for folder in folders.reversed() where folder.watched || needed.contains(folder.id) {
            needed.insert(folder.id)
            if folder.parent != 0 { needed.insert(folder.parent) }
        }
        var top: [Node] = []
        var byId: [Int64: Node] = [:]
        for folder in folders where needed.contains(folder.id) {
            let node = Node(
                title: folder.name, symbol: folder.symbol, account: account, folder: folder.id,
                condition: nil, unread: folder.unread, structural: !folder.watched)
            byId[folder.id] = node
            if let parent = byId[folder.parent] {
                parent.children.append(node)
            } else {
                top.append(node)
            }
        }
        return top
    }

    /// Draw `roots` through the filter, expand what is not collapsed, and select `previous`
    /// again where it is still drawn.
    private func redraw(holding previous: (account: SiftId, folder: Int64)) {
        let query = filterField.stringValue.trimmingCharacters(in: .whitespaces)
        shown = query.isEmpty ? roots : roots.compactMap { $0.pruned(to: query) }
        restoring = true
        defer { restoring = false }
        outline.reloadData()
        // While filtering everything kept is open, because a match inside a collapsed row is
        // one nobody can see; what a person collapsed is left as it was for afterwards.
        func expand(_ nodes: [Node]) {
            for node in nodes where !node.children.isEmpty {
                guard !query.isEmpty || !collapsed.contains(node.key) else { continue }
                outline.expandItem(node)
                expand(node.children)
            }
        }
        expand(shown)
        // Hold the selection across a reload. An account added while the unified inbox was
        // showing must not silently retarget the list to something else. A folder that is no
        // longer drawn falls back to its account rather than to the unified inbox — except
        // under a filter, which hides rows without anyone choosing another, so there the
        // selection is only cleared and the list is left where it is.
        let target =
            row(where: { $0.account.same(as: previous.account) && $0.folder == previous.folder })
            ?? (query.isEmpty
                ? row(where: { $0.account.same(as: previous.account) && !$0.isFolder }) : nil)
            ?? (query.isEmpty ? 0 : nil)
        if let target {
            restoring = false
            outline.selectRowIndexes([target], byExtendingSelection: false)
        } else {
            outline.deselectAll(nil)
        }
    }

    @objc private func filterChanged(_ sender: NSSearchField) {
        redraw(holding: current)
    }

    /// What the list is showing, as the sidebar last told it — held apart from the outline's
    /// selection, which a filter can hide.
    private var current: (account: SiftId, folder: Int64) = (.zero, 0)

    /// Redraw each account's status line in place (#250) — the account's condition, or what is
    /// said beside it, changed.
    ///
    /// **In place, so the selection and the list it drives are left alone**: a status that
    /// changes once a minute must not re-anchor the message list once a minute. Where the set of
    /// accounts itself changed, that is a reload's job and this hands over to it. The folders'
    /// unread counts are refreshed with it, since a sync round that changes the status is what
    /// brings new mail.
    func refreshStatus(app: OpaquePointer?) {
        let accounts = Account.all(app: app)
        let nodes = roots.filter { !$0.isUnified }
        guard nodes.count == accounts.count,
            zip(nodes, accounts).allSatisfy({ $0.0.account.same(as: $0.1.id) })
        else {
            reload(app: app)
            return
        }
        self.app = app
        let now = Date()
        for (node, account) in zip(nodes, accounts) {
            let status = AccountStatus.of(account, now: now)
            let standing = AccountDiagnosis.of(account).standing
            let redraw =
                node.status != status || node.record.map { AccountDiagnosis.of($0).standing } != standing
            node.record = account
            // An open popover explains the account as it is now, never a condition that cleared.
            AccountStatusPopover.shown?.update(account)
            if redraw {
                if node.status != status { announceStatus(of: node.title, from: node.status, to: status) }
                node.status = status
                reloadRow(of: node)
            }
        }
        refreshCounts(app: app)
    }

    /// Redraw each folder's unread count in place (#285), coalesced: the list redelivers on
    /// every change it shows, and one redraw a second is all a count needs.
    func countsMayHaveChanged(app: OpaquePointer?) {
        guard !countsPending else { return }
        countsPending = true
        DispatchQueue.main.asyncAfter(deadline: .now() + 1) { [weak self] in
            self?.countsPending = false
            self?.refreshCounts(app: app)
        }
    }

    private func refreshCounts(app: OpaquePointer?) {
        for account in roots where !account.isUnified {
            let counts = Dictionary(
                Folder.all(app: app, account: account.account).map { ($0.id, $0.unread) },
                uniquingKeysWith: { first, _ in first })
            func visit(_ nodes: [Node]) {
                for node in nodes {
                    if let unread = counts[node.folder], unread != node.unread {
                        node.unread = unread
                        reloadRow(of: node)
                    }
                    visit(node.children)
                }
            }
            visit(account.children)
        }
    }

    /// Redraw one row, and its pruned copy where a filter drew a copy instead.
    private func reloadRow(of node: Node) {
        guard let drawn = row(where: { $0.account.same(as: node.account) && $0.folder == node.folder })
        else { return }
        if let copy = outline.item(atRow: drawn) as? Node, copy !== node {
            copy.status = node.status
            copy.record = node.record
            copy.unread = node.unread
        }
        outline.reloadData(forRowIndexes: [drawn], columnIndexes: [0])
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

    /// Where Tab enters the sidebar: its filter field, which Tab leaves for the rows.
    var filterTarget: NSView { filterField }

    /// The node drawn at `row`, if there is one.
    private func node(at row: Int) -> Node? {
        row >= 0 ? outline.item(atRow: row) as? Node : nil
    }

    /// The first drawn row whose node satisfies `test`.
    private func row(where test: (Node) -> Bool) -> Int? {
        (0..<outline.numberOfRows).first { node(at: $0).map(test) ?? false }
    }

    /// Move to the next or previous account, wrapping through the unified inbox.
    ///
    /// The unified row is part of the cycle rather than a separate destination: it is what
    /// `navigate.unified-inbox` names directly, and stepping past the last account arriving
    /// somewhere that is not an account would be a step the user cannot reverse.
    func step(by delta: Int) {
        // The account rows only: a folder is not an account, and stepping into one would be
        // `navigate.next-folder`'s job done under another name.
        let accounts = (0..<outline.numberOfRows).filter { node(at: $0)?.isFolder == false }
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
    /// **Every row drawn is a stop, in the order drawn**, wrapping through the unified inbox the
    /// way stepping between accounts does: an account row is the whole account, which is a
    /// destination of its own, and skipping it would leave no keyboard path back to it. A
    /// folder drawn only for the shape of the tree is passed over, since there is nothing
    /// there to show, and so is anything inside a collapsed row.
    func stepFolder(by delta: Int) {
        let stops = (0..<outline.numberOfRows).filter { node(at: $0)?.structural == false }
        guard stops.count > 1 else { return }
        let here = outline.selectedRow
        let position =
            stops.firstIndex(of: here)
            ?? (delta > 0 ? (stops.lastIndex { $0 < here } ?? -1) : (stops.firstIndex { $0 > here } ?? stops.count))
        select(stops[(position + delta + stops.count) % stops.count])
    }

    private func select(_ row: Int) {
        outline.selectRowIndexes([row], byExtendingSelection: false)
        outline.scrollRowToVisible(row)
    }

    /// Select D-4's unified inbox — `navigate.unified-inbox`.
    func selectUnified() {
        guard let row = row(where: { $0.isUnified }) else {
            // Filtered away: the filter is cleared, since the unified inbox is always a place.
            filterField.stringValue = ""
            redraw(holding: (.zero, 0))
            return
        }
        outline.selectRowIndexes([row], byExtendingSelection: false)
    }

    private func selected() -> (account: SiftId, folder: Int64) {
        guard let node = node(at: outline.selectedRow) else { return current }
        return (node.account, node.folder)
    }

    /// Remember what a person collapsed or opened, but not what the sidebar did itself.
    private func remember(_ notification: Notification, collapsed isCollapsed: Bool) {
        guard !restoring, filterField.stringValue.isEmpty,
            let node = notification.userInfo?["NSObject"] as? Node
        else { return }
        if isCollapsed { collapsed.insert(node.key) } else { collapsed.remove(node.key) }
        UserDefaults.standard.set(collapsed.sorted(), forKey: Self.collapsedKey)
    }
}

extension SidebarViewController: NSMenuDelegate {
    func menuNeedsUpdate(_ menu: NSMenu) {
        menu.removeAllItems()
        // An account row only: a folder is not something Sift can remove.
        guard let node = node(at: outline.clickedRow), !node.isFolder, !node.isUnified else {
            return
        }
        // #283: the popover the row's dot opens, reachable without a pointer on the dot.
        let status = NSMenuItem(
            title: "Account Status\u{2026}", action: #selector(statusClicked(_:)), keyEquivalent: "")
        status.target = self
        status.representedObject = node
        menu.addItem(status)
        menu.addItem(.separator())
        let item = NSMenuItem(
            title: "Remove \u{201C}\(node.title)\u{201D}…",
            action: #selector(removeClicked(_:)), keyEquivalent: "")
        item.target = self
        item.representedObject = node
        menu.addItem(item)
    }

    @objc private func statusClicked(_ sender: NSMenuItem) {
        guard let node = sender.representedObject as? Node else { return }
        showStatus(of: node)
    }

    /// Open the account's status popover (#283) beside its row's dot, or the row where the dot is
    /// not drawn.
    private func showStatus(of node: Node) {
        guard let record = node.record,
            let row = row(where: { $0.account.same(as: node.account) && !$0.isFolder })
        else { return }
        let cell = outline.view(atColumn: 0, row: row, makeIfNecessary: false) as? SidebarCell
        let anchor: NSView = cell?.statusAnchor ?? cell ?? outline
        AccountStatusPopover.show(for: record, app: app, relativeTo: anchor)
    }

    /// Asked, never done here: the confirmation that says what is lost is the application
    /// shell's, and it is the same one the menu bar, Settings and the re-authentication alert
    /// reach, so four ways in are not four wordings of the most destructive thing Sift offers.
    @objc private func removeClicked(_ sender: NSMenuItem) {
        guard let node = sender.representedObject as? Node, !node.isFolder, !node.isUnified else {
            return
        }
        ApplicationShell.shared.confirmRemoval(of: node.account)
    }
}

extension SidebarViewController: NSOutlineViewDataSource, NSOutlineViewDelegate {
    func outlineView(_ outlineView: NSOutlineView, numberOfChildrenOfItem item: Any?) -> Int {
        (item as? Node)?.children.count ?? shown.count
    }

    func outlineView(_ outlineView: NSOutlineView, child index: Int, ofItem item: Any?) -> Any {
        (item as? Node)?.children[index] ?? shown[index]
    }

    func outlineView(_ outlineView: NSOutlineView, isItemExpandable item: Any) -> Bool {
        !((item as? Node)?.children.isEmpty ?? true)
    }

    func outlineView(_ outlineView: NSOutlineView, shouldSelectItem item: Any) -> Bool {
        (item as? Node)?.structural == false
    }

    func outlineViewItemDidCollapse(_ notification: Notification) {
        remember(notification, collapsed: true)
    }

    func outlineViewItemDidExpand(_ notification: Notification) {
        remember(notification, collapsed: false)
    }

    func outlineViewSelectionDidChange(_ notification: Notification) {
        // No row selected is a filter hiding the one that was, never a choice of somewhere else.
        guard !restoring, let node = node(at: outline.selectedRow) else { return }
        current = (node.account, node.folder)
        onSelect?(node.account, node.folder)
    }

    func outlineView(
        _ outlineView: NSOutlineView, viewFor tableColumn: NSTableColumn?, item: Any
    ) -> NSView? {
        guard let node = item as? Node else { return nil }
        let identifier = NSUserInterfaceItemIdentifier("sidebar")
        let cell =
            outlineView.makeView(withIdentifier: identifier, owner: self) as? SidebarCell
            ?? SidebarCell(identifier: identifier)
        cell.textField?.stringValue = node.title
        // D-49 draws the worst condition once, in the annunciator. Here it is only a tint on
        // the row, so an account that needs something is findable in a list of five without
        // the sidebar growing a second badge that says the same thing in a different place.
        // A folder drawn only for the tree's shape is secondary, since nothing in it is held.
        cell.textField?.textColor =
            (node.condition.map { $0 != Annunciator.healthy } ?? false)
            ? .systemOrange : node.structural ? .secondaryLabelColor : .labelColor
        cell.imageView?.image = NSImage(
            systemSymbolName: node.symbol, accessibilityDescription: node.title)
        // #250 — the account's status at a glance: words, a symbol beside them, and the tint
        // last, so nothing is said by colour alone. VoiceOver reads the row as one sentence.
        cell.show(status: node.status)
        cell.show(unread: node.unread)
        // #283's dot: the account's standing in colour, opening the cause and one remedy.
        let diagnosis = node.record.map { AccountDiagnosis.of($0) }
        cell.show(dot: diagnosis, account: node.title)
        cell.onDot = { [weak self, weak node] in
            guard let self, let node else { return }
            self.showStatus(of: node)
        }
        var spoken = node.title
        if node.unread > 0 { spoken += ", \(node.unread) unread" }
        if let status = node.status {
            spoken += ", \(status.text)"
            // Hovering says the cause too; the popover adds when it last synced and the remedy.
            cell.toolTip = diagnosis.map { "\(status.text)\n\($0.cause)" } ?? status.text
        } else {
            cell.toolTip = nil
        }
        cell.setAccessibilityLabel(spoken)
        return cell
    }
}

/// One sidebar row: a symbol and a title — on an account's row its status beneath the title
/// (#250), and on a folder's its unread count at the trailing edge (#285).
private final class SidebarCell: NSTableCellView {
    private let stack: NSStackView
    private let statusIcon = NSImageView()
    private let statusText = NSTextField(labelWithString: "")
    private let statusLine: NSStackView
    private let unreadText = NSTextField(labelWithString: "")
    /// #283's coloured dot at the trailing edge of an account's row, which opens its popover.
    private let dot = NSButton()
    /// What clicking the dot does — the sidebar opens the account's popover.
    var onDot: (() -> Void)?

    /// Where an account's popover points.
    var statusAnchor: NSView? { dot.isHidden ? nil : dot }

    /// Show the account's dot in its standing's colour, or nothing on a row that is not an
    /// account. Labelled in words, so the colour is never the only thing that says it.
    func show(dot diagnosis: AccountDiagnosis?, account: String) {
        guard let diagnosis else {
            dot.isHidden = true
            return
        }
        dot.isHidden = false
        dot.contentTintColor = diagnosis.standing.colour
        dot.setAccessibilityLabel("Status of \(account): \(diagnosis.headline)")
        dot.toolTip = diagnosis.headline
    }

    @objc private func dotClicked() { onDot?() }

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

    /// Show a folder's unread count, or nothing where there is none.
    func show(unread: Int) {
        unreadText.isHidden = unread == 0
        unreadText.stringValue = unread.formatted()
    }

    init(identifier: NSUserInterfaceItemIdentifier) {
        let image = NSImageView()
        let text = NSTextField(labelWithString: "")
        text.font = .preferredFont(forTextStyle: .body)
        text.lineBreakMode = .byTruncatingTail
        text.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        statusText.font = .preferredFont(forTextStyle: .caption1)
        statusText.textColor = .secondaryLabelColor
        statusText.lineBreakMode = .byTruncatingTail
        statusIcon.symbolConfiguration = NSImage.SymbolConfiguration(textStyle: .caption1)
        unreadText.font = .monospacedDigitSystemFont(
            ofSize: NSFont.preferredFont(forTextStyle: .callout).pointSize, weight: .regular)
        unreadText.textColor = .secondaryLabelColor
        unreadText.alignment = .right
        unreadText.isHidden = true
        unreadText.setContentCompressionResistancePriority(.required, for: .horizontal)
        unreadText.setContentHuggingPriority(.required, for: .horizontal)
        unreadText.translatesAutoresizingMaskIntoConstraints = false
        dot.isBordered = false
        dot.bezelStyle = .regularSquare
        dot.imagePosition = .imageOnly
        dot.image = NSImage(systemSymbolName: "circle.fill", accessibilityDescription: nil)
        dot.symbolConfiguration = NSImage.SymbolConfiguration(pointSize: 8, weight: .regular)
        dot.setButtonType(.momentaryChange)
        dot.isHidden = true
        dot.setContentCompressionResistancePriority(.required, for: .horizontal)
        dot.setContentHuggingPriority(.required, for: .horizontal)
        dot.translatesAutoresizingMaskIntoConstraints = false
        // The row speaks for itself as one sentence; its parts are not read twice.
        statusIcon.setAccessibilityElement(false)
        statusText.setAccessibilityElement(false)
        unreadText.setAccessibilityElement(false)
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
        addSubview(unreadText)
        addSubview(dot)
        dot.target = self
        dot.action = #selector(dotClicked)
        textField = text
        imageView = image
        NSLayoutConstraint.activate([
            stack.leadingAnchor.constraint(equalTo: leadingAnchor, constant: 4),
            stack.centerYAnchor.constraint(equalTo: centerYAnchor),
            stack.topAnchor.constraint(greaterThanOrEqualTo: topAnchor, constant: 3),
            stack.bottomAnchor.constraint(lessThanOrEqualTo: bottomAnchor, constant: -3),
            stack.trailingAnchor.constraint(lessThanOrEqualTo: unreadText.leadingAnchor, constant: -4),
            unreadText.trailingAnchor.constraint(equalTo: trailingAnchor, constant: -6),
            unreadText.centerYAnchor.constraint(equalTo: centerYAnchor),
            stack.trailingAnchor.constraint(lessThanOrEqualTo: dot.leadingAnchor, constant: -4),
            dot.trailingAnchor.constraint(equalTo: trailingAnchor, constant: -6),
            dot.centerYAnchor.constraint(equalTo: centerYAnchor),
            dot.widthAnchor.constraint(equalToConstant: 16),
            dot.heightAnchor.constraint(equalToConstant: 16),
        ])
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("not used") }
}
