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
///
/// Beneath an account's folders are its tags (#341), nested as the layer nests them — by the
/// separator the account declares, never one this side assumes — and selecting one lists the
/// messages carrying it. Collapse and the filter cover them as they cover folders.
final class SidebarViewController: NSViewController {
    private let outline = NSOutlineView()
    private let scroll = NSScrollView()
    private let filterField = NSSearchField()
    /// Every row as listed, before the filter.
    private var roots: [Node] = []
    /// What is drawn: `roots`, or the part of them the filter keeps.
    private var shown: [Node] = []
    /// The rows a person collapsed, by `Node.key`, kept across launches.
    private var collapsed = SidebarCollapse(
        stored: UserDefaults.standard.stringArray(forKey: collapsedKey),
        save: { UserDefaults.standard.set($0, forKey: collapsedKey) })
    private static let collapsedKey = "SidebarCollapsed"
    /// Set while the sidebar itself expands rows or moves the selection, so neither is taken for
    /// something a person did.
    private var restoring = false
    /// The coalesced count refresh: one a second at most.
    private let countRefresh = Coalescer(delay: 1)
    /// The application the rows were last read from — what an account popover's remedy acts on.
    private var app: OpaquePointer?

    /// Told which account, and which of its folders or tags, to show — D-4's zero identity is
    /// every account merged, folder zero is the whole account, and a tag is `nil` but on a tag
    /// row (#341).
    var onSelect: ((SiftId, Int64, String?) -> Void)?
    /// Told which smart folder (FR-44) was chosen, so the window runs its query.
    var onSelectSaved: ((SavedSearch) -> Void)?

    /// What a row is the place of: an account, one of its folders or tags, or a smart folder.
    private typealias Place = (account: SiftId, folder: Int64, saved: Int64, tag: String)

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
        let condition: AccountCondition?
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
        /// FR-44: the smart folder's identity, `-1` on the heading the smart folders sit under,
        /// and zero on every other row.
        let saved: Int64
        /// The smart folder as last listed, with its count — `nil` on every other row.
        var search: SavedSearch?
        /// The whole tag a tag row lists (#341), as the layer named it; empty on every other row.
        let tag: String
        /// The heading an account's tags sit under (#341).
        let tagsHeading: Bool
        var children: [Node] = []
        /// What an account row's folders and tags were last drawn from: empty until they have
        /// been read, and empty on every other row.
        var folders: [Folder] = []
        var tags: [TagNode] = []

        init(
            title: String, symbol: String, account: SiftId, folder: Int64,
            condition: AccountCondition?, status: AccountStatus? = nil, record: Account? = nil,
            unread: Int = 0, structural: Bool = false, saved: Int64 = 0,
            search: SavedSearch? = nil, tag: String = "", tagsHeading: Bool = false
        ) {
            self.tag = tag
            self.tagsHeading = tagsHeading
            self.title = title
            self.symbol = symbol
            self.account = account
            self.folder = folder
            self.condition = condition
            self.status = status
            self.record = record
            self.unread = unread
            self.structural = structural
            self.saved = saved
            self.search = search
        }

        var isFolder: Bool { folder != 0 }
        /// A row of the account's tags, the heading they sit under included.
        var isTagRow: Bool { !tag.isEmpty || tagsHeading }
        private var isPlainAccountRow: Bool { !isFolder && !isTagRow && saved == 0 }
        var isUnified: Bool { isPlainAccountRow && account.same(as: .zero) }
        var isAccount: Bool { isPlainAccountRow && !account.same(as: .zero) }
        var place: Place { (account, folder, saved, tagsHeading ? "\u{0}" : tag) }
        /// What collapse state is remembered by: the account, and the folder or tag within it.
        var key: String {
            if saved != 0 { return "saved/\(saved)" }
            if tagsHeading { return "\(account.key)/tags" }
            if !tag.isEmpty { return SidebarCollapse.tagKey(tag, account: account.key) }
            return isFolder ? "\(account.key)/\(folder)" : account.key
        }

        func at(_ other: Place) -> Bool {
            account.same(as: other.account) && folder == other.folder && saved == other.saved
                && place.tag == other.tag
        }

        /// This row with only the descendants `query` keeps, or `nil` where none match. A row
        /// whose own title matches keeps everything beneath it.
        func pruned(to query: String) -> Node? {
            SidebarModel.pruned(
                self, to: query, title: \.title, matchable: { !$0.isUnified }, children: \.children,
                rebuilt: { $0.copy(keeping: $1) })
        }

        /// This row drawn with `kept` beneath it in place of its own children.
        func copy(keeping kept: [Node]) -> Node {
            let copy = Node(
                title: title, symbol: symbol, account: account, folder: folder,
                condition: condition, status: status, record: record, unread: unread,
                structural: structural, saved: saved, search: search, tag: tag,
                tagsHeading: tagsHeading)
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
        outline.setAccessibilityLabel("Accounts, folders and tags")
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
        filterField.placeholderString = "Filter Folders and Tags"
        filterField.setAccessibilityLabel("Filter folders and tags")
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

    /// Fill from what the layer holds, and have it read again.
    func reload(app: OpaquePointer?) {
        draw(app: app)
        refreshCounts(app: app)
    }

    /// Draw what the layer last read (D-152).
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
    ///
    /// **An account whose folders or tags have not been read yet keeps the ones it was drawn
    /// with**, and at a launch is drawn on its own until they have been. Neither is an account
    /// that has none, so nothing remembered about its rows is forgotten and the selection does
    /// not move off them.
    private func draw(app: OpaquePointer?) {
        let previous = selected()
        let drawn = roots.filter(\.isAccount)
        var pending = false
        self.app = app
        // D-4's unified inbox is above the accounts rather than inside one: putting it under
        // an account would be filing it under one of the things it exists to combine.
        roots = [
            Node(title: "All Inboxes", symbol: "tray.2", account: .zero, folder: 0, condition: nil)
        ]
        // FR-44's smart folders, beside the unified inbox for the reason it is above the
        // accounts: most of them span every account.
        let searches = SavedSearch.all(app: app)
        if !searches.isEmpty {
            let heading = Node(
                title: "Smart Folders", symbol: "folder.badge.gearshape", account: .zero,
                folder: 0, condition: nil, structural: true, saved: -1)
            heading.children = searches.map {
                Node(
                    title: $0.name, symbol: "magnifyingglass", account: .zero, folder: 0,
                    condition: nil, saved: $0.id, search: $0)
            }
            roots.append(heading)
        }
        let now = Date()
        for account in Account.all(app: app) {
            let node = Node(
                title: account.name, symbol: "person.crop.circle", account: account.id, folder: 0,
                condition: account.condition, status: AccountStatus.of(account, now: now),
                record: account)
            let before = drawn.first { $0.account.same(as: account.id) }
            let folders = SidebarListing(
                listed: Folder.listed(app: app, account: account.id), drawn: before?.folders)
            let tags = SidebarListing(
                listed: TagNode.listed(app: app, account: account.id), drawn: before?.tags)
            if !folders.read || !tags.read { pending = true }
            node.folders = folders.rows
            node.tags = tags.rows
            node.children = Self.tree(of: node.folders, in: account.id)
            if let tags = Self.tags(node.tags, in: account.id) { node.children.append(tags) }
            roots.append(node)
        }
        // A removed account's tags, and a deleted tag, are not remembered past the listing that
        // no longer has them. Without a layer, or with an account not read yet, there is no
        // such listing, so nothing is forgotten.
        let live = SidebarTags.walk(roots, children: \.children).filter { !$0.tag.isEmpty }
        collapsed.forgetTags(except: app == nil || pending ? nil : Set(live.map(\.key)))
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

    /// An account's tags as a heading with the tree beneath it (#341), or `nil` where it has
    /// none. The layer lists them depth first, so a row's parent is the nearest one before it
    /// a level up. A row no message carries is drawn for the shape and is not a destination.
    private static func tags(_ rows: [TagNode], in account: SiftId) -> Node? {
        guard !rows.isEmpty else { return nil }
        let heading = Node(
            title: "Tags", symbol: "tag", account: account, folder: 0, condition: nil,
            structural: true, tagsHeading: true)
        let nodes = rows.map { row in
            (depth: row.depth, row: Node(
                title: row.name, symbol: "tag", account: account, folder: 0, condition: nil,
                structural: !row.carried, tag: row.value))
        }
        SidebarTags.nest(nodes, under: heading) { $0.children.append($1) }
        return heading
    }

    /// Draw `roots` through the filter, expand what is not collapsed, and select `previous`
    /// again where it is still drawn.
    private func redraw(holding previous: Place) {
        let query = filterField.stringValue.trimmingCharacters(in: .whitespaces)
        shown = query.isEmpty ? roots : roots.compactMap { $0.pruned(to: query) }
        restoring = true
        defer { restoring = false }
        outline.reloadData()
        // While filtering everything kept is open, because a match inside a collapsed row is
        // one nobody can see; what a person collapsed is left as it was for afterwards.
        func expand(_ nodes: [Node]) {
            for node in nodes where !node.children.isEmpty {
                guard collapsed.isOpen(node.key, filtering: !query.isEmpty) else { continue }
                outline.expandItem(node)
                expand(node.children)
            }
        }
        expand(shown)
        // Hold the selection across a reload. An account added while the unified inbox was
        // showing must not silently retarget the list to something else. A folder that is no
        // longer drawn falls back to its account rather than to the unified inbox — except
        // under a filter, which hides rows without anyone choosing another, so there the
        // selection is only cleared and the list is left where it is. A smart folder that was
        // removed falls back to the unified inbox, which is where the smart folders sit.
        let target =
            row(where: { $0.at(previous) })
            ?? (query.isEmpty
                ? row(where: { $0.account.same(as: previous.account) && !$0.isFolder && $0.saved == 0 })
                : nil)
            ?? (query.isEmpty ? 0 : nil)
        if let target {
            // The window is told only where this puts it somewhere else. A redraw that a count
            // brought must not start the list again, or end the search the person is reading.
            restoring = !SidebarModel.tells(told: told, stays: node(at: target)?.at(current) == true)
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
    private var current: Place = (.zero, 0, 0, "")
    /// Whether the sidebar has told the list anything yet.
    private var told = false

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
        let nodes = roots.filter(\.isAccount)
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

    /// Read each folder's unread count and each smart folder's count again (#285, FR-44),
    /// coalesced: the list redelivers on every change it shows, and one reading a second is all
    /// a count needs. This is the only place a smart folder is counted (D-130): a gesture or a
    /// wheel fire's sync asks, and nothing asks on a timer of its own.
    func countsMayHaveChanged(app: OpaquePointer?) {
        countRefresh.request { [weak self] in self?.refreshCounts(app: app) }
    }

    /// Ask for both kinds of count, and redraw each when it has been read. Until then what is
    /// drawn is what was last read.
    private func refreshCounts(app: OpaquePointer?) {
        SidebarRead.mailboxes.ask(app: app) { [weak self] in self?.redrawFolders() }
        SidebarRead.savedSearches.ask(app: app) { [weak self] in self?.redrawSearches() }
    }

    /// Redraw each smart folder's count in place.
    private func redrawSearches() {
        let searches = SavedSearch.all(app: app)
        let drawn: [Node] = roots.first(where: { $0.saved == -1 })?.children ?? []
        guard searches.map(\.id) == drawn.map(\.saved) else {
            // A smart folder was added, removed or moved in another window: a redraw's job.
            draw(app: app)
            return
        }
        for (node, search) in zip(drawn, searches) where node.search?.countText != search.countText {
            node.search = search
            reloadRow(of: node)
        }
    }

    /// Redraw each folder's unread count in place, or everything where a sync brought or took
    /// away a folder or a tag.
    private func redrawFolders() {
        for account in roots where account.isAccount {
            // Not read, so what is drawn is still the last that was.
            guard let folders = Folder.listed(app: app, account: account.account),
                let tags = TagNode.listed(app: app, account: account.account)
            else { continue }
            // A change to either tree's shape is a redraw's job (#341).
            let drawn = SidebarTags.walk(account.children, children: \.children)
                .filter { !$0.tag.isEmpty }.map { (value: $0.tag, structural: $0.structural) }
            guard Folder.sameTree(folders, account.folders),
                !SidebarTags.changed(
                    listed: tags.map { (value: $0.value, carried: $0.carried) }, drawn: drawn)
            else {
                draw(app: app)
                return
            }
            let counts = Dictionary(
                folders.map { ($0.id, $0.unread) }, uniquingKeysWith: { first, _ in first })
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
        guard let drawn = row(where: { $0.at(node.place) }) else { return }
        if let copy = outline.item(atRow: drawn) as? Node, copy !== node {
            copy.status = node.status
            copy.record = node.record
            copy.unread = node.unread
            copy.search = node.search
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

    /// The smart folder the sidebar has selected, which `search.edit-saved` and
    /// `search.remove-saved` act on (FR-44).
    var selectedSearch: SavedSearch? { node(at: outline.selectedRow)?.search }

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
        let accounts = (0..<outline.numberOfRows).filter {
            node(at: $0).map { $0.isUnified || $0.isAccount } ?? false
        }
        // From a folder row, "here" is the account it belongs to.
        guard
            let next = SidebarModel.accountStep(
                accounts: accounts, selected: outline.selectedRow, delta: delta)
        else { return }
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
        guard
            let next = SidebarModel.folderStep(stops: stops, selected: outline.selectedRow, delta: delta)
        else { return }
        select(next)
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
            redraw(holding: (.zero, 0, 0, ""))
            return
        }
        outline.selectRowIndexes([row], byExtendingSelection: false)
    }

    private func selected() -> Place {
        node(at: outline.selectedRow)?.place ?? current
    }

    /// Remember what a person collapsed or opened, but not what the sidebar did itself.
    private func remember(_ notification: Notification, collapsed isCollapsed: Bool) {
        guard let node = notification.userInfo?["NSObject"] as? Node else { return }
        collapsed.record(
            node.key, collapsed: isCollapsed, restoring: restoring,
            filtering: !filterField.stringValue.isEmpty)
    }
}

extension SidebarViewController: NSMenuDelegate {
    func menuNeedsUpdate(_ menu: NSMenu) {
        menu.removeAllItems()
        guard let node = node(at: outline.clickedRow) else { return }
        if let search = node.search {
            savedSearchMenu(menu, for: search)
            return
        }
        // An account row only: a folder is not something Sift can remove.
        guard node.isAccount else { return }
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

    /// FR-44's smart folder's own commands: edit, move within the smart folders, and remove.
    /// The same edit and remove the Edit menu and the palette reach for the selected one.
    private func savedSearchMenu(_ menu: NSMenu, for search: SavedSearch) {
        let order: [Int64] = roots.first(where: { $0.saved == -1 })?.children.map(\.saved) ?? []
        let place = order.firstIndex(of: search.id) ?? 0
        let items: [(String, Selector, Int?)] = [
            ("Edit Smart Folder\u{2026}", #selector(editSavedClicked(_:)), nil),
            ("Move Up", #selector(moveSavedClicked(_:)), place > 0 ? place - 1 : nil),
            ("Move Down", #selector(moveSavedClicked(_:)), place + 1 < order.count ? place + 1 : nil),
            ("Remove \u{201C}\(search.name)\u{201D}\u{2026}", #selector(removeSavedClicked(_:)), nil),
        ]
        for (index, (title, action, to)) in items.enumerated() {
            // A move with nowhere to go is absent rather than disabled, as an action is.
            if action == #selector(moveSavedClicked(_:)), to == nil { continue }
            if index == items.count - 1 { menu.addItem(.separator()) }
            let item = NSMenuItem(title: title, action: action, keyEquivalent: "")
            item.target = self
            item.representedObject = search
            item.tag = to ?? 0
            menu.addItem(item)
        }
    }

    @objc private func editSavedClicked(_ sender: NSMenuItem) {
        guard let search = sender.representedObject as? SavedSearch else { return }
        ApplicationShell.shared.editSavedSearch(search)
    }

    @objc private func removeSavedClicked(_ sender: NSMenuItem) {
        guard let search = sender.representedObject as? SavedSearch else { return }
        ApplicationShell.shared.removeSavedSearch(search)
    }

    @objc private func moveSavedClicked(_ sender: NSMenuItem) {
        guard let search = sender.representedObject as? SavedSearch else { return }
        if !search.move(app: app, to: sender.tag) { NSSound.beep() }
        ApplicationShell.shared.savedSearchesChanged()
    }

    @objc private func statusClicked(_ sender: NSMenuItem) {
        guard let node = sender.representedObject as? Node else { return }
        showStatus(of: node)
    }

    /// Open the account's status popover (#283) beside its row's dot, or the row where the dot is
    /// not drawn.
    private func showStatus(of node: Node) {
        guard let record = node.record,
            let row = row(where: { $0.isAccount && $0.account.same(as: node.account) })
        else { return }
        let cell = outline.view(atColumn: 0, row: row, makeIfNecessary: false) as? SidebarCell
        let anchor: NSView = cell?.statusAnchor ?? cell ?? outline
        AccountStatusPopover.show(for: record, app: app, relativeTo: anchor)
    }

    /// Asked, never done here: the confirmation that says what is lost is the application
    /// shell's, and it is the same one the menu bar, Settings and the re-authentication alert
    /// reach, so four ways in are not four wordings of the most destructive thing Sift offers.
    @objc private func removeClicked(_ sender: NSMenuItem) {
        guard let node = sender.representedObject as? Node, node.isAccount else { return }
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
        current = node.place
        told = true
        if let search = node.search {
            onSelectSaved?(search)
        } else {
            onSelect?(node.account, node.folder, node.tag.isEmpty ? nil : node.tag)
        }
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
            (node.condition.map { $0 != .healthy } ?? false)
            ? .systemOrange : node.structural ? .secondaryLabelColor : .labelColor
        cell.imageView?.image = NSImage(
            systemSymbolName: node.symbol, accessibilityDescription: node.title)
        // #250 — the account's status at a glance: words, a symbol beside them, and the tint
        // last, so nothing is said by colour alone. VoiceOver reads the row as one sentence.
        cell.show(status: node.status)
        if let search = node.search {
            cell.show(count: search.countText)
        } else {
            cell.show(unread: node.unread)
        }
        // #283's dot: the account's standing in colour, opening the cause and one remedy.
        let diagnosis = node.record.map { AccountDiagnosis.of($0) }
        cell.show(dot: diagnosis, account: node.title)
        cell.onDot = { [weak self, weak node] in
            guard let self, let node else { return }
            self.showStatus(of: node)
        }
        var spoken = node.title
        if node.unread > 0 { spoken += ", \(node.unread) unread" }
        // A tag says what it is, so a row read aloud is not mistaken for a folder (#341).
        if !node.tag.isEmpty { spoken += node.structural ? ", tag group" : ", tag" }
        if let search = node.search {
            // A smart folder says what it is and what it searches, so a row read aloud is not
            // mistaken for a folder the provider holds.
            spoken += ", smart folder, \(search.spokenCount)"
            cell.toolTip = search.query
        } else if let status = node.status {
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
