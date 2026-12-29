import AppKit
import CSift

/// FR-6's message list: a virtualized table fed by a D-18 observation.
///
/// # What this does not do
///
/// It does not query, sort, filter, or decide what a row looks like beyond drawing it. The
/// layer windows the list, orders it on D-55's server-assigned time, resolves it through
/// D-51's overlay and normalizes every attacker-controlled string under NFR-54 before any of
/// it arrives. A shell that re-sorted would be a shell the other one could disagree with.
///
/// It also never asks. Rows arrive as change batches; the only thing sent the other way is
/// the declared window.
final class MessageListViewController: NSViewController {
    /// The rows as last delivered. The layer's window and this array are the same list, and
    /// keeping them so is the whole of what applying a batch means.
    var base: [MessageRow] = []

    /// What the table draws: `base`, with the open thread's messages beneath its row.
    private(set) var rows: [MessageRow] = []

    /// The thread shown open, if any — D-54's native rows (#199).
    ///
    /// **The shell's state, not the layer's**: D-103 names the collapse state as something a
    /// thread's identity is pointed at from this side. One at a time, because expanding is
    /// done to the row the caret is on, and the caret is in one place. `members` is the
    /// thread as `sift_thread_rows` listed it, oldest first, without the row it opened from.
    var openThread: (anchor: MessageRow, members: [MessageRow])?

    /// How many of a thread's messages are drawn. A conversation longer than this shows its
    /// oldest ones; the bound is here because every list this shell asks for has one.
    private static let threadLimit: UInt32 = 200

    let table = ListTable()
    private let scroll = NSScrollView()
    var app: OpaquePointer?
    private var observation = SiftObservation(SiftObservation_NONE)

    /// Told when the selection changes, so the reader can follow it. The core is told by
    /// `crossSelection`, which also runs where a redraw dropped the selected row: the reader
    /// keeps that message, because it may be what the person is reading.
    var onSelect: ((MessageRow?) -> Void)?

    /// FR-19 — search replaces the list's contents rather than opening a window.
    ///
    /// The two things shown beside the results are not decoration. **A query that found
    /// nothing and one that was misread look identical from the results alone**, so the
    /// interpretation is shown; and empty results and unevaluated filters also look identical,
    /// so what the build could not answer is shown too. A person searching `has:attachment`,
    /// getting nothing, and concluding they have no attachments has been misled by a filter
    /// that never ran.
    ///
    /// How it is asked and drawn is `MessageListViewController+Search`; what it keeps is here.
    var searching = false
    /// Whether the list is showing results rather than the folder.
    var isSearching: Bool { searching }
    /// The one request of the layer's local search that is not answered yet: a search, its next
    /// page, or every hit.
    var pending: PendingRequest? {
        didSet {
            var was = false
            if case .everyHit = oldValue?.what { was = true }
            if was != isEveryHitPending { onSelectingEveryHit?() }
        }
    }

    /// What one search came to, for the window to put into words.
    struct SearchOutcome {
        typealias Server = ServerHalf
        let query: String
        /// Results drawn — `base`, not `rows`: an open thread's members are not results.
        let count: Int
        /// More local matches exist past `count` (#293), so the count is not all of them.
        var more = false
        /// How each term was read, joined by `; `.
        let interpretation: String
        /// What the search could not answer, one per line.
        let caveats: String
        let server: Server
        /// The local search itself did not run, and the list still shows the folder.
        let localFailed: Bool
        /// It is still being made. What is drawn is not its answer, so nothing else here says
        /// anything yet but `query` (#464).
        var pending = false
    }

    /// The search whose results are drawn: what a next page and every hit are of.
    var lastSearch: SearchScope?
    /// The search that could not be made, where the last one asked for could not, for asking again.
    var unanswered: SearchScope?

    func report(
        _ interpretation: String, _ caveats: String, _ server: SearchOutcome.Server
    ) {
        guard let last = lastSearch else { return }
        lastReport = (interpretation, caveats, server)
        updateEmptyState()
        var outcome = SearchOutcome(
            query: last.query, count: base.count, interpretation: interpretation,
            caveats: caveats, server: server, localFailed: false)
        outcome.more = nextPage != nil
        onSearchReport?(outcome)
    }

    /// What the last report said beside the rows, so a next page reports the same words with
    /// its new count.
    var lastReport: (String, String, SearchOutcome.Server)?

    /// Where the next page of results starts, while more local matches exist past `base` (#293).
    var nextPage: SiftSearchCursor?
    /// A next page was asked for and not yet run: reaching the end asks once, not once per
    /// redraw of the last row.
    var pageRequested = false
    /// The layer refused a next page. Not asked again by scrolling, which would ask on every
    /// redraw of the last row; the next search starts over, and the count stays incomplete.
    var pagingFailed = false

    /// What Select All over search results selected (#294): every hit of the query, not only the
    /// rows drawn. `nil` once the person selects something else, or searches again.
    var everyHit: Set<SIMD2<UInt64>>?
    /// The table's selection is being redrawn to match every hit, so the change it reports is
    /// not a selection the person made and must not replace the layer's.
    var drawingEveryHit = false

    /// Told how many messages Select All over search results selected — what the next action
    /// applies to, for the window to say. `nil` where it could not be done.
    var onEveryHit: ((Int?) -> Void)?
    /// Told when that begins to be gathered, and when it no longer is, however it ended.
    var onSelectingEveryHit: (() -> Void)?

    /// The server half this list is waiting for, if any.
    var pendingServer: UInt64?

    /// Where the outcome goes. The list draws rows; the window draws sentences about them.
    var onSearchReport: ((SearchOutcome) -> Void)?
    var onSearchCleared: (() -> Void)?

    /// `Escape` in the list while it shows results, or waits for them: back to the folder.
    override func cancelOperation(_ sender: Any?) {
        if searching || isSearchPending { clearSearch() } else { super.cancelOperation(sender) }
    }

    // MARK: - The empty result

    /// One quiet line where the rows would be (#263). An empty table under a search is
    /// otherwise indistinguishable from a list that has not loaded; everything else about the
    /// search — how it was read, what it could not look at — is beside the search field, where
    /// the question was asked, rather than stacked in the middle of the window.
    private let emptyState = NSTextField(labelWithString: "")

    func updateEmptyState() {
        let drawn = searching && base.isEmpty ? lastSearch : nil
        emptyState.isHidden = drawn == nil
        guard let drawn else { return }
        emptyState.stringValue = SearchWords.emptyList(
            query: drawn.query, searching: isSearchPending, server: lastReport?.2 ?? .notAsked)
    }

    // Row geometry. Two lines plus the breathing room a mail list needs to be scannable;
    // sized from the body font so that the system's larger-text setting grows the row rather
    // than clipping what is drawn in it.
    private var rowHeight: CGFloat {
        max(72, NSFont.preferredFont(forTextStyle: .body).boundingRectForFont.height * 3.4)
    }

    override func loadView() {
        table.headerView = nil
        table.rowHeight = rowHeight
        table.style = .inset
        table.usesAlternatingRowBackgroundColors = false
        table.allowsMultipleSelection = true
        table.selectionHighlightStyle = .regular
        table.dataSource = self
        table.delegate = self
        // ⌘A over search results is every hit, not the rows that happen to be drawn (#294).
        table.onSelectAll = { [weak self] in self?.selectEveryHit() ?? false }
        table.standsForMore = { [weak self] in
            guard let self else { return false }
            return self.everyHit != nil || self.isEveryHitPending
        }
        table.onSelected = { [weak self] in self?.crossSelection() }
        table.setAccessibilityLabel("Messages")

        let column = NSTableColumn(identifier: .init("message"))
        column.resizingMask = .autoresizingMask
        table.addTableColumn(column)

        scroll.documentView = table
        scroll.hasVerticalScroller = true
        scroll.drawsBackground = false
        // NFR-6 wants 60 fps with zero dropped frames over a 10,000-row fling. Live resize
        // redraw is the thing most likely to cost it, and a list has nothing that needs to
        // reflow mid-drag.
        scroll.contentView.postsBoundsChangedNotifications = false

        emptyState.font = .preferredFont(forTextStyle: .callout)
        emptyState.textColor = .secondaryLabelColor
        emptyState.alignment = .center
        emptyState.lineBreakMode = .byTruncatingMiddle
        emptyState.isHidden = true

        let container = NSView()
        for v in [scroll, emptyState] as [NSView] {
            v.translatesAutoresizingMaskIntoConstraints = false
            container.addSubview(v)
        }
        NSLayoutConstraint.activate([
            scroll.topAnchor.constraint(equalTo: container.safeAreaLayoutGuide.topAnchor),
            scroll.leadingAnchor.constraint(equalTo: container.leadingAnchor),
            scroll.trailingAnchor.constraint(equalTo: container.trailingAnchor),
            scroll.bottomAnchor.constraint(equalTo: container.bottomAnchor),
            // Near the top, where the first row would be, rather than centred: it is a line
            // about an empty list, not the window's headline.
            emptyState.topAnchor.constraint(
                equalTo: container.safeAreaLayoutGuide.topAnchor, constant: 24),
            emptyState.centerXAnchor.constraint(equalTo: scroll.centerXAnchor),
            emptyState.widthAnchor.constraint(lessThanOrEqualTo: scroll.widthAnchor, constant: -32),
        ])
        view = container
    }

    /// Register the observation. **Anchored, not a range** — D-18.
    ///
    /// `folder` narrows an account's list to one of its folders, and zero is the whole account
    /// (#196). `tag` lists the account's messages carrying it instead (#341).
    func observe(
        app: OpaquePointer, account: SiftId, folder: Int64 = 0, tag: String? = nil,
        window: UInt32 = 500
    ) {
        self.app = app
        cancel()
        everyHit = nil
        // Another list: a thread open in the last one is not open in this one.
        openThread = nil

        var handle = SiftObservation(SiftObservation_NONE)
        // The context is this controller, unretained: the layer never dereferences it and
        // hands it straight back, and cancellation in `cancel()` is what guarantees no
        // delivery outlives the controller.
        let context = Unmanaged.passUnretained(self).toOpaque()
        let deliver: SiftRowsCallback = { context, _, _, rows in
            guard let context else { return }
            let me = Unmanaged<MessageListViewController>.fromOpaque(context).takeUnretainedValue()
            // **Receive, record, return.** Calling back into the layer from here is what
            // D-48 forbids; anything this triggers happens on the next turn of the loop.
            me.received(rows.ptr.map { ptr in (0..<rows.len).map { MessageRow(ptr[$0]) } } ?? [])
        }
        let status =
            if let tag {
                SiftText.withBytes(tag) { ptr, len in
                    sift_observe_tag(
                        UnsafeMutablePointer(app), account, ptr, len, window, deliver, context, &handle)
                }
            } else {
                sift_observe_messages(
                    UnsafeMutablePointer(app), account, folder, window, deliver, context, &handle)
            }
        if status == Ok { observation = handle }

        // **The rows on screen belong to the observation just cancelled (#249).** They are
        // replaced by the first delivery, which arrives some turns from now (D-152) and arrives
        // even where the new list is empty. Most are read within a frame or two, so the old rows
        // stand until then rather than blinking.
        //
        // Not for longer than a person takes to notice, though: over a slow disk, or a store
        // that cannot be read at all, a list that kept them would look as if the sidebar click
        // had done nothing.
        awaitingFirst = true
        asked = Mailbox(account: account.words, folder: folder, tag: tag)
        let registered = observation
        DispatchQueue.main.asyncAfter(deadline: .now() + StaleRows.stand) { [weak self] in
            guard let self,
                StaleRows.go(awaiting: self.awaitingFirst, asked: registered, showing: self.observation)
            else { return }
            self.received([])
        }
    }

    /// Whether the current observation has yet to deliver. Its first delivery is a whole
    /// mailbox replacing another, not an update to the one on screen.
    private var awaitingFirst = false

    struct Mailbox: Equatable {
        let account: SIMD2<UInt64>, folder: Int64, tag: String?
    }
    /// The mailbox last asked for, and the one drawn: `nil` before any, and for search results.
    private var asked: Mailbox?
    var drawn: Mailbox?

    /// D-48's synchronous cancellation: when this returns, nothing further arrives, ever.
    func cancel() {
        // Nothing is coming for an observation that no longer exists, so nothing is awaited.
        awaitingFirst = false
        guard let app, observation.rawValue != SiftObservation_NONE else { return }
        _ = sift_cancel_observation(UnsafeMutablePointer(app), observation)
        observation = SiftObservation(SiftObservation_NONE)
    }

    deinit {
        cancel()
        // Every search holds this controller as its context, unretained.
        cancelSearches()
    }

    /// A delivery arrived.
    ///
    /// **The window, replaced.** This used to append what arrived, which is only correct while
    /// nothing ever leaves: a sync that removes a message left its row on screen, and opening
    /// it failed with the store saying no account holds that message — because none did any
    /// more. The layer now sends the whole window, and this array and that window are the same
    /// list, which is the invariant that matters most.
    ///
    /// D-18's change vocabulary is still the right answer and is still unwired: a move drawn
    /// as a move keeps a row's identity and a cell's state, and `reloadData` keeps neither.
    /// What it costs today is animation. What appending cost was correctness.
    private func received(_ incoming: [MessageRow]) {
        let previous = currentPick()
        let wasEmpty = rows.isEmpty
        let replacing = awaitingFirst
        awaitingFirst = false
        base = incoming
        rebuild()
        table.redraw {
            restore(previous)
            // Another mailbox: a message it does not hold is not selected in it, and the reader
            // does not go on showing it.
            if replacing, let caret = previous.caret, !rows.contains(where: { $0 == caret }) {
                table.deselectAll(nil)
                if !rows.isEmpty { selectOnItsOwn(0) }
            }
            // The newest message, on first fill. A reader that opens on "nothing selected" makes
            // a person click before the product does anything, and the top of the list is what
            // they were going to click. Selected on the list's own account, so the reader shows it
            // and never marks it read: D-52's dwell is for a message the person chose.
            if wasEmpty, previous.caret == nil, !rows.isEmpty {
                selectOnItsOwn(0)
            }
            // Nothing selected sends no notice, so the reader is told here (#491).
            if ListTable.clearsReader(
                drawn: drawn, now: asked, isSelected: !table.selectedRowIndexes.isEmpty)
            {
                onSelect?(nil)
            }
            drawn = asked
        }
        // An open thread's messages may have changed with the list — read, archived, or
        // joined by a reply. Asked again on the next turn of the loop, because asking from
        // inside a delivery is what D-48 forbids.
        if openThread != nil {
            DispatchQueue.main.async { [weak self] in self?.refreshThread() }
        }
    }

    /// Whether the selection being delivered to `onSelect` is one the list made on its own
    /// rather than one the person made. Read by the window as it hands the row to the reader.
    private(set) var selectingOnItsOwn = false

    /// Select `index` without the person having chosen it.
    private func selectOnItsOwn(_ index: Int) {
        selectingOnItsOwn = true
        defer { selectingOnItsOwn = false }
        table.selectRowIndexes([index], byExtendingSelection: false)
    }

    /// What is selected, for the window's own surfaces.
    var selection: MessageRow? { selectedRow() }

    /// Move the selection — `read.next-message` and the three beside it.
    ///
    /// **The shell's own work, and it was crossing the boundary to nobody.** These are in
    /// D-98's register, they have no intent behind them, and invoking them returned success
    /// and moved nothing. Where the caret goes in a list this shell draws is not something the
    /// layer can answer.
    ///
    /// `unreadOnly` walks to the next row the list says is unread rather than to the next row,
    /// which is what ⇧⌘↓ means in a mail client.
    func move(by step: Int, unreadOnly: Bool) {
        guard !rows.isEmpty else { return }
        let current = table.selectedRow
        var index = current < 0 ? (step > 0 ? -1 : rows.count) : current
        while true {
            index += step
            guard index >= 0, index < rows.count else { return }
            if !unreadOnly || rows[index].unread { break }
        }
        table.selectRowIndexes([index], byExtendingSelection: false)
        table.scrollRowToVisible(index)
    }

    /// Where the keyboard goes when the list is asked for — `navigate.focus-list`.
    var focusTarget: NSView { table }

    private func selectedRow() -> MessageRow? {
        let index = table.selectedRow
        guard index >= 0, index < rows.count else { return nil }
        return rows[index]
    }

    /// Selection follows the **message**, not the cell index. A list that restored an index
    /// would move the selection whenever anything above it arrived or left.
    ///
    /// A message drawn twice — once in the list and once beneath an open thread — keeps the
    /// selection on the copy that had it.
    private func restore(_ row: MessageRow?) {
        guard let row, let index = index(of: row) else { return }
        table.selectRowIndexes([index], byExtendingSelection: false)
    }

    /// Where `row` is drawn now, preferring the copy drawn the same way it was.
    private func index(of row: MessageRow) -> Int? {
        rows.firstIndex(where: { $0 == row && $0.threadMember == row.threadMember })
            ?? rows.firstIndex(where: { $0 == row })
    }

    /// Every row picked, and the one the caret is on — what a redraw has to put back.
    typealias Pick = (rows: [MessageRow], caret: MessageRow?)

    func currentPick() -> Pick { (selectedRows, selectedRow()) }

    /// A pick being redrawn before its caret's row: not a change to report yet.
    private var restoringPick = false

    /// Put back every row of a pick by identity, not only the caret's: every picked row crosses
    /// as the selection (#294), so a redraw that kept one would shrink what a gesture acts on.
    /// The rest go first and quietly, then the caret's, so the reader keeps it and the whole
    /// selection crosses once. A picked row no longer drawn is not selected.
    func restore(_ pick: Pick) {
        let caret = pick.caret.flatMap { index(of: $0) }
        var others = IndexSet(pick.rows.compactMap { index(of: $0) })
        if let caret { others.remove(caret) }
        guard !others.isEmpty else {
            restore(pick.caret)
            return
        }
        guard let caret else {
            table.selectRowIndexes(others, byExtendingSelection: false)
            return
        }
        restoringPick = true
        table.selectRowIndexes(others, byExtendingSelection: false)
        restoringPick = false
        table.selectRowIndexes([caret], byExtendingSelection: true)
    }

    // MARK: D-54's native rows (#199)

    /// `read.expand-thread`: draw the selected row's thread beneath it, oldest first.
    ///
    /// The layer offers the gesture only when the selection is one message whose thread holds
    /// more than it, so this needs no check of its own beyond there being a row. A row already
    /// drawn as a member is in a thread that is already open, and expanding it again is
    /// nothing. The selection stays where it was; arrowing down walks the conversation, and the
    /// reader beneath shows whichever message is selected — the one body view D-54 allows.
    func expandThread() {
        guard let row = selectedRow(), !row.threadMember else { return }
        if let open = openThread, open.anchor == row { return }
        guard let members = threadMembers(of: row) else {
            NSSound.beep()
            return
        }
        openThread = (anchor: row, members: members)
        rebuild()
        table.redraw { restore(row) }
    }

    /// `read.collapse-thread`: fold the open thread back into its row, and select that row.
    ///
    /// From the row itself or from any message drawn beneath it. A thread that is not open has
    /// nothing to fold, and pressing it there does nothing.
    func collapseThread() {
        guard let open = openThread, let row = selectedRow() else { return }
        guard row.threadMember || row == open.anchor else { return }
        openThread = nil
        rebuild()
        table.redraw { restore(open.anchor) }
    }

    /// The thread `row` belongs to, without `row`, marked as members. `nil` where the layer
    /// refused.
    private func threadMembers(of row: MessageRow) -> [MessageRow]? {
        guard let app else { return nil }
        var listed = SiftRows_SiftMessageRow()
        guard
            sift_thread_rows(UnsafeMutablePointer(app), row.id, Self.threadLimit, &listed) == Ok
        else { return nil }
        // Copied now: the layer holds these only until the next call.
        guard let ptr = listed.ptr else { return [] }
        return (0..<listed.len).compactMap { index in
            var member = MessageRow(ptr[index])
            guard !(member == row) else { return nil }
            member.threadMember = true
            return member
        }
    }

    /// Ask for the open thread again, after the list it hangs from changed.
    ///
    /// A thread whose row has left the list closes with it: there is nowhere to draw it.
    private func refreshThread() {
        guard let open = openThread else { return }
        let previous = currentPick()
        if !base.contains(where: { $0 == open.anchor }) {
            openThread = nil
        } else if let members = threadMembers(of: open.anchor) {
            openThread = (anchor: open.anchor, members: members)
        }
        rebuild()
        table.redraw { restore(previous) }
    }

    /// Lay out what the table draws: the delivered rows, with the open thread's messages
    /// directly beneath the row it was opened from.
    func rebuild() {
        guard let open = openThread, let index = base.firstIndex(where: { $0 == open.anchor })
        else {
            rows = base
            return
        }
        var laid = base
        laid.insert(contentsOf: open.members, at: index + 1)
        rows = laid
    }
}

extension MessageListViewController: NSTableViewDataSource, NSTableViewDelegate {
    func numberOfRows(in tableView: NSTableView) -> Int { rows.count }

    func tableView(
        _ tableView: NSTableView, viewFor tableColumn: NSTableColumn?, row: Int
    ) -> NSView? {
        guard row < rows.count else { return nil }
        let identifier = NSUserInterfaceItemIdentifier("row")
        let cell =
            tableView.makeView(withIdentifier: identifier, owner: self) as? MessageRowView
            ?? MessageRowView(identifier: identifier)
        cell.show(rows[row])
        // The end of a search's results is where the next page is asked for (#293).
        if searching, row == rows.count - 1 { requestNextPage() }
        return cell
    }

    func tableViewSelectionDidChange(_ notification: Notification) {
        // Redrawing every hit as selected is not a selection the person made, and the layer
        // already holds the larger one it stands for.
        guard !table.isEmptying, !drawingEveryHit, !restoringPick else { return }
        leaveEveryHit()
        onSelect?(selectedRow())
        table.reportSelection()
    }
}

extension MessageListViewController {
    /// Every row selected, in list order — what crosses as D-99's selection, so a gesture acts
    /// on each message picked rather than on the one the caret is on.
    var selectedRows: [MessageRow] {
        table.selectedRowIndexes.compactMap { $0 < rows.count ? rows[$0] : nil }
    }

    /// Make the drawn selection the core's (D-99, #486). Only `table.reportSelection` calls this,
    /// and nothing else in the shell sets the core's selection but Select All over search results.
    ///
    /// Without it every message-scoped action stays hidden and the whole Message menu is empty.
    /// Keyed on identity rather than index: a row that moves under a selection is the same
    /// message, and a selection that followed the index would silently retarget the gesture. A
    /// list of search results says that it is one, which is what withholds permanent delete from
    /// several hits (FR-17, #294).
    private func crossSelection() {
        guard let app else { return }
        let ids = selectedRows.map(\.id)
        if searching {
            _ = sift_select_hits(UnsafeMutablePointer(app), ids, ids.count)
        } else {
            _ = sift_select(UnsafeMutablePointer(app), ids, ids.count)
        }
    }

    /// Have the bodies either side of `row` fetched while it is read (D-73, #492): the row below
    /// first, since that is the way a list is read. With no row, or several selected, none is,
    /// and what was asked for before is given up.
    func fetchAhead(around row: MessageRow?) {
        guard let app else { return }
        var ids: [SiftId] = []
        if let row, table.selectedRowIndexes.count == 1 {
            let index = table.selectedRow
            // A message drawn a second time, beneath its open thread, is no neighbour of itself.
            ids = [index + 1, index - 1].compactMap { rows.indices.contains($0) ? rows[$0] : nil }
                .filter { $0 != row }
                .map(\.id)
        }
        _ = sift_fetch_ahead(UnsafeMutablePointer(app), ids, ids.count)
    }
}

extension SiftObservation {
    var rawValue: UInt64 { self }
}
