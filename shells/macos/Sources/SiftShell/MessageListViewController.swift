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
    private var base: [MessageRow] = []

    /// What the table draws: `base`, with the open thread's messages beneath its row.
    private(set) var rows: [MessageRow] = []

    /// The thread shown open, if any — D-54's native rows (#199).
    ///
    /// **The shell's state, not the layer's**: D-103 names the collapse state as something a
    /// thread's identity is pointed at from this side. One at a time, because expanding is
    /// done to the row the caret is on, and the caret is in one place. `members` is the
    /// thread as `sift_thread_rows` listed it, oldest first, without the row it opened from.
    private var openThread: (anchor: MessageRow, members: [MessageRow])?

    /// How many of a thread's messages are drawn. A conversation longer than this shows its
    /// oldest ones; the bound is here because every list this shell asks for has one.
    private static let threadLimit: UInt32 = 200

    private let table = ListTable()
    private let scroll = NSScrollView()
    var app: OpaquePointer?
    private var observation = SiftObservation(SiftObservation_NONE)

    /// Told when the selection changes, so the reader can follow it.
    var onSelect: ((MessageRow?) -> Void)?

    /// FR-19 — search replaces the list's contents rather than opening a window.
    ///
    /// The two things shown beside the results are not decoration. **A query that found
    /// nothing and one that was misread look identical from the results alone**, so the
    /// interpretation is shown; and empty results and unevaluated filters also look identical,
    /// so what the build could not answer is shown too. A person searching `has:attachment`,
    /// getting nothing, and concluding they have no attachments has been misled by a filter
    /// that never ran.
    private var searching = false
    /// Whether the list is showing results rather than the folder.
    var isSearching: Bool { searching }

    /// `folder` narrows to one of `account`'s folders, and zero is the whole account (#196).
    func search(_ query: String, app: OpaquePointer, account: SiftId = .zero, folder: Int64 = 0) {
        guard !query.trimmingCharacters(in: .whitespaces).isEmpty else {
            clearSearch()
            return
        }
        self.app = app
        lastSearch = (query, account, folder)
        // A local search supersedes any server half still out; the layer will not deliver it.
        pendingServer = nil
        var found = SiftSearch()
        let ok = SiftText.withBytes(query) { ptr, len in
            sift_search(
                UnsafeMutablePointer(app), ptr, len, account, folder, Self.searchLimit, &found)
                == Ok
        }
        guard ok else {
            // **Said, not swallowed.** This used to return here and leave the list exactly as
            // it was, so a search that could not run looked like one that matched the folder.
            // The list stands — it is still the folder's — and the report says the search
            // did not happen and offers it again.
            onSearchReport?(
                SearchOutcome(
                    query: query, count: base.count, interpretation: "", caveats: "",
                    server: .notAsked, localFailed: true))
            return
        }

        // The observation keeps delivering while a search is on screen, and its batches would
        // fight the results for the same table. Cancelling is synchronous: when it returns, no
        // further delivery for it can arrive on any thread.
        cancel()
        searching = true
        everyHitSelected = false
        openThread = nil
        base = Self.copy(found)
        nextPage = found.more != 0 ? found.next : nil
        pagingFailed = false
        rebuild()
        table.reloadData()
        let interpretation = SiftText.string(found.interpretation)
        let caveats = SiftText.string(found.caveats)
        let asking = found.delegable_accounts
        // `base`, not `rows`: an open thread's members are drawn rows, not results.
        report(interpretation, caveats, asking > 0 ? .asking(asking) : .notAsked)
        onSelect?(nil)

        // FR-21's second half, once the first is on screen: only where some account's server
        // can say what the local index cannot. It runs on the layer's worker and answers on
        // this loop, so this call returns at once; and the worker lets go of the session for
        // every round trip, so the next keystroke's local search never waits for a slow server
        // (#182, #262). The layer drops the answer if another search is made first, so a slow
        // server never replaces fresher rows.
        guard asking > 0 else { return }
        var generation: UInt64 = 0
        let context = Unmanaged.passUnretained(self).toOpaque()
        let asked = SiftText.withBytes(query) { ptr, len in
            sift_search_server(
                UnsafeMutablePointer(app), ptr, len, account, folder, Self.searchLimit,
                { context, generation, status, result in
                    guard let context else { return }
                    let me = Unmanaged<MessageListViewController>
                        .fromOpaque(context).takeUnretainedValue()
                    // **Receive, record, return** — D-48. Copied here, because everything the
                    // result borrows is valid for this call only.
                    me.serverAnswered(
                        generation: generation,
                        rows: status == Ok ? MessageListViewController.copy(result) : nil,
                        next: result.more != 0 ? result.next : nil,
                        interpretation: SiftText.string(result.interpretation),
                        caveats: SiftText.string(result.caveats),
                        failed: result.failed_accounts)
                },
                context, &generation) == Ok
        }
        if asked {
            pendingServer = generation
        } else {
            // Not asked after all: the local rows stand, and the report says why there is no
            // second half rather than leaving "asking" on screen forever.
            report(interpretation, caveats, .couldNotAsk)
        }
    }

    /// What one search came to, for the window to put into words.
    struct SearchOutcome {
        /// Where the server half stands.
        enum Server: Equatable {
            /// No account's server could add anything to this query.
            case notAsked
            /// This many servers are being asked.
            case asking(UInt32)
            /// Every server asked answered.
            case answered
            /// This many servers were asked and did not answer; the rest did.
            case failed(UInt32)
            /// The request could not be made, or the store refused the merged answer.
            case couldNotAsk
        }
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
    }

    /// The query, account and folder last searched, for asking again.
    private var lastSearch: (query: String, account: SiftId, folder: Int64)?

    /// Run the last search again, both halves — the retry a failed search offers.
    func retrySearch() {
        guard let app, let last = lastSearch else { return }
        search(last.query, app: app, account: last.account, folder: last.folder)
    }

    private func report(
        _ interpretation: String, _ caveats: String, _ server: SearchOutcome.Server
    ) {
        guard let last = lastSearch else { return }
        var asking = false
        if case .asking = server { asking = true }
        updateEmptyState(query: last.query, asking: asking)
        var outcome = SearchOutcome(
            query: last.query, count: base.count, interpretation: interpretation,
            caveats: caveats, server: server, localFailed: false)
        outcome.more = nextPage != nil
        lastReport = (interpretation, caveats, server)
        onSearchReport?(outcome)
    }

    /// What the last report said beside the rows, so a next page reports the same words with
    /// its new count.
    private var lastReport: (String, String, SearchOutcome.Server)?

    // MARK: - The next page (#293)

    /// Where the next page of results starts, while more local matches exist past `base`.
    private var nextPage: SiftSearchCursor?
    /// A next page was asked for and not yet run: reaching the end asks once, not once per
    /// redraw of the last row.
    private var pageRequested = false
    /// The layer refused a next page. Not asked again by scrolling, which would ask on every
    /// redraw of the last row; the next search starts over, and the count stays incomplete.
    private var pagingFailed = false

    /// The list reached its last row: ask for the next page on the next turn of the loop,
    /// never from inside the table's own drawing.
    ///
    /// Not while the server half is out. Its answer is the first page again, merged, and it
    /// replaces the list; the next page is asked for after it, with the cursor it carries.
    private func requestNextPage() {
        guard searching, nextPage != nil, pendingServer == nil, !pageRequested, !pagingFailed
        else { return }
        pageRequested = true
        DispatchQueue.main.async { [weak self] in self?.loadNextPage() }
    }

    /// Ask for the next page when the last row is already on screen, for a path that changes
    /// what may be asked without redrawing the rows.
    private func requestNextPageIfAtEnd() {
        guard !rows.isEmpty else { return }
        let visible = table.rows(in: table.visibleRect)
        if visible.length > 0, NSMaxRange(visible) >= rows.count { requestNextPage() }
    }

    /// Append the next page in the same D-79 order. A row already drawn is not drawn twice.
    private func loadNextPage() {
        pageRequested = false
        guard searching, pendingServer == nil, let app, let last = lastSearch,
            let after = nextPage
        else { return }
        var found = SiftSearch()
        let ok = SiftText.withBytes(last.query) { ptr, len in
            sift_search_more(
                UnsafeMutablePointer(app), ptr, len, last.account, last.folder, after,
                Self.searchLimit, &found) == Ok
        }
        guard ok else {
            pagingFailed = true
            return
        }
        let held = Set(base.map(\.id.key))
        let page = Self.copy(found).filter { !held.contains($0.id.key) }
        nextPage = found.more != 0 ? found.next : nil
        let previous = currentPick()
        base += page
        rebuild()
        table.reloadData()
        // The layer's selection is already every hit, this page's included; only the drawing
        // has to catch up with it.
        if everyHitSelected { selectEveryRow() } else { restore(previous) }
        if let said = lastReport { report(said.0, said.1, said.2) }
    }

    // MARK: - Every hit (#294)

    /// Select All over search results selected every hit of the query, not only the rows
    /// drawn. Cleared by the next selection the person makes, and by the next search.
    private(set) var everyHitSelected = false
    /// The table's selection is being redrawn to match every hit, so the change it reports is
    /// not a selection the person made and must not replace the layer's.
    private var selectingEveryHit = false

    /// Told how many messages Select All over search results selected — what the next action
    /// applies to, for the window to say.
    var onEveryHit: ((Int) -> Void)?

    /// FR-17's Select All over search results: the layer selects every hit of the query,
    /// however many pages that is and with the server's results among them, marked as search
    /// results so permanent delete is absent over it. Every row drawn is shown selected.
    ///
    /// `false` where there is no search on screen or the layer refused, so the table's own
    /// Select All runs instead and the drawn rows cross as picked hits.
    @discardableResult
    func selectEveryHit() -> Bool {
        guard searching, let app, let last = lastSearch else { return false }
        var shown = base.map(\.id)
        let shownCount = shown.count
        var count: UInt32 = 0
        let ok = SiftText.withBytes(last.query) { ptr, len in
            sift_select_every_hit(
                UnsafeMutablePointer(app), ptr, len, last.account, last.folder, &shown,
                shownCount, &count) == Ok
        }
        guard ok else { return false }
        selectEveryRow()
        everyHitSelected = true
        onEveryHit?(Int(count))
        return true
    }

    /// Draw every row as selected without telling anyone the selection changed.
    private func selectEveryRow() {
        selectingEveryHit = true
        defer { selectingEveryHit = false }
        table.selectRowIndexes(IndexSet(integersIn: 0..<rows.count), byExtendingSelection: false)
    }

    /// How many results either half shows.
    private static let searchLimit: UInt32 = 200

    /// The server half this list is waiting for, if any.
    private var pendingServer: UInt64?

    /// The rows of one search result, each with its source, copied out of the borrow.
    private static func copy(_ found: SiftSearch) -> [MessageRow] {
        guard let ptr = found.rows.ptr else { return [] }
        let sources = found.sources
        return (0..<found.rows.len).map { index in
            let source =
                index < sources.len
                ? sources.ptr.map { RowSource(crossing: $0[index]) } ?? .local : .local
            return MessageRow(ptr[index], source: source)
        }
    }

    /// The server half arrived. It is the whole result — the local rows merged with what the
    /// providers found — so it replaces the list rather than adding to it.
    private func serverAnswered(
        generation: UInt64, rows answered: [MessageRow]?, next: SiftSearchCursor?,
        interpretation: String, caveats: String, failed: UInt32
    ) {
        guard searching, pendingServer == generation else { return }
        pendingServer = nil
        guard let answered else {
            // The store refused. The local rows are still right; the report says the rest is
            // missing and offers to ask again.
            report(interpretation, "", .couldNotAsk)
            // Nothing is redrawn on this path, so a last row already on screen — whose drawing
            // asked while the server was out, and was turned away — would never ask again.
            requestNextPageIfAtEnd()
            return
        }
        let previous = currentPick()
        base = answered
        nextPage = next
        rebuild()
        table.reloadData()
        // Every hit now includes what the server found, which the layer only knows from the
        // rows this list holds — so it is asked again with them.
        if !(everyHitSelected && selectEveryHit()) {
            everyHitSelected = false
            restore(previous)
        }
        report(interpretation, caveats, failed > 0 ? .failed(failed) : .answered)
    }

    /// Where the outcome goes. The list draws rows; the window draws sentences about them.
    var onSearchReport: ((SearchOutcome) -> Void)?
    var onSearchCleared: (() -> Void)?

    /// `Escape` in the list while it shows results: back to the folder.
    override func cancelOperation(_ sender: Any?) {
        if searching { clearSearch() } else { super.cancelOperation(sender) }
    }

    // MARK: - The empty result

    /// One quiet line where the rows would be (#263). An empty table under a search is
    /// otherwise indistinguishable from a list that has not loaded; everything else about the
    /// search — how it was read, what it could not look at — is beside the search field, where
    /// the question was asked, rather than stacked in the middle of the window.
    private let emptyState = NSTextField(labelWithString: "")

    private func updateEmptyState(query: String, asking: Bool) {
        let show = searching && base.isEmpty
        emptyState.isHidden = !show
        guard show else { return }
        emptyState.stringValue =
            asking
            ? "No messages here yet \u{2014} asking the server\u{2026}"
            : "No messages match \u{201C}\(query)\u{201D}"
    }

    /// Stop waiting for a server half. Synchronous: once this returns, no answer arrives, so
    /// the context handed with the request is never reached again.
    private func cancelServerSearch() {
        guard let app, pendingServer != nil else { return }
        _ = sift_cancel_search(UnsafeMutablePointer(app))
        pendingServer = nil
    }

    func clearSearch() {
        guard searching else { return }
        cancelServerSearch()
        searching = false
        everyHitSelected = false
        lastSearch = nil
        lastReport = nil
        nextPage = nil
        openThread = nil
        base = []
        rebuild()
        table.reloadData()
        emptyState.isHidden = true
        onSearchCleared?()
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
        everyHitSelected = false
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
        let registered = observation
        DispatchQueue.main.asyncAfter(deadline: .now() + Self.staleRowsStand) { [weak self] in
            guard let self, self.awaitingFirst, self.observation == registered else { return }
            self.received([])
        }
    }

    /// How long another mailbox's rows may stand while this one's are read.
    private static let staleRowsStand: TimeInterval = 0.2

    /// Whether the current observation has yet to deliver. Its first delivery is a whole
    /// mailbox replacing another, not an update to the one on screen.
    private var awaitingFirst = false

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
        // The server half holds this controller as its context, unretained.
        cancelServerSearch()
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
        table.reloadData()
        restore(previous)
        // Another mailbox: a message it does not hold is not selected in it. Left alone, the
        // table keeps the old index, which now names some other message while the reader goes
        // on showing the old one. Cleared first so the reader is told even where the new first
        // row sits at the index the old selection had.
        if replacing, let caret = previous.caret, !rows.contains(where: { $0 == caret }) {
            table.deselectAll(nil)
            if !rows.isEmpty { selectOnItsOwn(0) }
        }
        // An open thread's messages may have changed with the list — read, archived, or
        // joined by a reply. Asked again on the next turn of the loop, because asking from
        // inside a delivery is what D-48 forbids.
        if openThread != nil {
            DispatchQueue.main.async { [weak self] in self?.refreshThread() }
        }

        // The newest message, on first fill. A reader that opens on "nothing selected" makes
        // a person click before the product does anything, and the top of the list is what
        // they were going to click. Selected on the list's own account, so the reader shows it
        // and never marks it read: D-52's dwell is for a message the person chose.
        if wasEmpty, previous.caret == nil, !rows.isEmpty {
            selectOnItsOwn(0)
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
    private typealias Pick = (rows: [MessageRow], caret: MessageRow?)

    private func currentPick() -> Pick { (selectedRows, selectedRow()) }

    /// A pick being redrawn before its caret's row: not a change to report yet.
    private var restoringPick = false

    /// Put back every row of a pick by identity, not only the caret's: every picked row crosses
    /// as the selection (#294), so a redraw that kept one would shrink what a gesture acts on.
    /// The rest go first and quietly, then the caret's, so the reader keeps it and the whole
    /// selection crosses once. A picked row no longer drawn is not selected.
    private func restore(_ pick: Pick) {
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
        table.reloadData()
        restore(row)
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
        table.reloadData()
        restore(open.anchor)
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
        table.reloadData()
        restore(previous)
    }

    /// Lay out what the table draws: the delivered rows, with the open thread's messages
    /// directly beneath the row it was opened from.
    private func rebuild() {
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
        guard !selectingEveryHit, !restoringPick else { return }
        everyHitSelected = false
        onSelect?(selectedRow())
    }
}

extension MessageListViewController {
    /// Every row selected, in list order — what crosses as D-99's selection, so a gesture acts
    /// on each message picked rather than on the one the caret is on.
    var selectedRows: [MessageRow] {
        table.selectedRowIndexes.compactMap { $0 < rows.count ? rows[$0] : nil }
    }
}

/// The list's table, asking the list first when Select All arrives (#294).
private final class ListTable: NSTableView {
    /// Whether the list handled Select All itself; where it did not, the table selects every
    /// row it draws, as any table does.
    var onSelectAll: (() -> Bool)?

    override func selectAll(_ sender: Any?) {
        if onSelectAll?() == true { return }
        super.selectAll(sender)
    }
}

extension SiftObservation {
    var rawValue: UInt64 { self }
}
