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

    private let table = NSTableView()
    private let scroll = NSScrollView()
    private var app: OpaquePointer?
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
        openThread = nil
        base = Self.copy(found)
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
        // this loop, so this call returns at once; but the worker holds the session for the
        // round trip, so the next keystroke's local search waits for a slow server (#182).
        // The layer drops the answer if another search is made first, so a slow server never
        // replaces fresher rows.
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
        onSearchReport?(
            SearchOutcome(
                query: last.query, count: base.count, interpretation: interpretation,
                caveats: caveats, server: server, localFailed: false))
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
                index < sources.len ? (sources.ptr?[index] ?? UInt32(SIFT_SOURCE_LOCAL))
                : UInt32(SIFT_SOURCE_LOCAL)
            return MessageRow(ptr[index], source: source)
        }
    }

    /// The server half arrived. It is the whole result — the local rows merged with what the
    /// providers found — so it replaces the list rather than adding to it.
    private func serverAnswered(
        generation: UInt64, rows answered: [MessageRow]?, interpretation: String,
        caveats: String, failed: UInt32
    ) {
        guard searching, pendingServer == generation else { return }
        pendingServer = nil
        guard let answered else {
            // The store refused. The local rows are still right; the report says the rest is
            // missing and offers to ask again.
            report(interpretation, "", .couldNotAsk)
            return
        }
        let previous = selection
        base = answered
        rebuild()
        table.reloadData()
        restore(previous)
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

    /// Said in the list itself, where the rows would be. An empty table under a search is
    /// otherwise indistinguishable from a list that has not loaded.
    private let emptyTitle = NSTextField(labelWithString: "")
    private let emptyDetail = NSTextField(wrappingLabelWithString: "")
    private let emptyState = NSStackView()

    private func updateEmptyState(query: String, asking: Bool) {
        let show = searching && base.isEmpty
        emptyState.isHidden = !show
        guard show else { return }
        emptyTitle.stringValue = "No messages match \u{201C}\(query)\u{201D}"
        emptyDetail.stringValue =
            asking
            ? "Nothing in the mail Sift holds. Asking the server\u{2026}"
            : "The bar above says how the search was read and what it could not look at."
        emptyState.setAccessibilityLabel(
            "\(emptyTitle.stringValue). \(emptyDetail.stringValue)")
    }

    // MARK: - The status strip's slot

    /// The view the window puts its search status in, above the rows. It takes its own
    /// height in the column rather than floating over the list, and is absent when hidden.
    let statusSlot = NSStackView()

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
        lastSearch = nil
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

        // The search status strip above the rows, then the rows. A column, not an overlay:
        // the strip used to be a label floated over the list, and over a full list it was
        // text on text.
        let stack = NSStackView(views: [statusSlot, scroll])
        stack.orientation = .vertical
        stack.spacing = 0
        stack.alignment = .leading
        stack.setHuggingPriority(.defaultLow, for: .vertical)
        statusSlot.orientation = .vertical
        statusSlot.spacing = 0
        // Nothing in it is shown: it detaches the hidden strip and hugs down to no height, so
        // the rows start where they always did.
        statusSlot.setHuggingPriority(.required, for: .vertical)

        emptyTitle.font = .preferredFont(forTextStyle: .title3)
        emptyTitle.textColor = .secondaryLabelColor
        emptyTitle.alignment = .center
        emptyTitle.lineBreakMode = .byTruncatingMiddle
        emptyDetail.font = .preferredFont(forTextStyle: .callout)
        emptyDetail.textColor = .tertiaryLabelColor
        emptyDetail.alignment = .center
        emptyState.orientation = .vertical
        emptyState.spacing = 6
        emptyState.addArrangedSubview(emptyTitle)
        emptyState.addArrangedSubview(emptyDetail)
        emptyState.isHidden = true
        emptyState.setAccessibilityElement(true)
        emptyState.setAccessibilityRole(.staticText)

        let container = NSView()
        for v in [stack, emptyState] as [NSView] {
            v.translatesAutoresizingMaskIntoConstraints = false
            container.addSubview(v)
        }
        NSLayoutConstraint.activate([
            stack.topAnchor.constraint(equalTo: container.safeAreaLayoutGuide.topAnchor),
            stack.leadingAnchor.constraint(equalTo: container.leadingAnchor),
            stack.trailingAnchor.constraint(equalTo: container.trailingAnchor),
            stack.bottomAnchor.constraint(equalTo: container.bottomAnchor),
            statusSlot.widthAnchor.constraint(equalTo: stack.widthAnchor),
            scroll.widthAnchor.constraint(equalTo: stack.widthAnchor),
            emptyState.centerXAnchor.constraint(equalTo: scroll.centerXAnchor),
            emptyState.centerYAnchor.constraint(equalTo: scroll.centerYAnchor),
            emptyState.widthAnchor.constraint(lessThanOrEqualTo: scroll.widthAnchor, constant: -48),
            emptyTitle.widthAnchor.constraint(lessThanOrEqualTo: emptyState.widthAnchor),
            emptyDetail.widthAnchor.constraint(equalTo: emptyState.widthAnchor),
        ])
        view = container
    }

    /// Register the observation. **Anchored, not a range** — D-18.
    ///
    /// `folder` narrows an account's list to one of its folders, and zero is the whole account
    /// (#196).
    func observe(app: OpaquePointer, account: SiftId, folder: Int64 = 0, window: UInt32 = 500) {
        self.app = app
        cancel()
        // Another list: a thread open in the last one is not open in this one.
        openThread = nil

        var handle = SiftObservation(SiftObservation_NONE)
        // The context is this controller, unretained: the layer never dereferences it and
        // hands it straight back, and cancellation in `cancel()` is what guarantees no
        // delivery outlives the controller.
        let context = Unmanaged.passUnretained(self).toOpaque()
        let status = sift_observe_messages(
            UnsafeMutablePointer(app),
            account,
            folder,
            window,
            { context, _, _, rows in
                guard let context else { return }
                let me = Unmanaged<MessageListViewController>
                    .fromOpaque(context).takeUnretainedValue()
                // **Receive, record, return.** Calling back into the layer from here is what
                // D-48 forbids; anything this triggers happens on the next turn of the loop.
                var copied: [MessageRow] = []
                if let ptr = rows.ptr, rows.len > 0 {
                    copied.reserveCapacity(rows.len)
                    for i in 0..<rows.len { copied.append(MessageRow(ptr[i])) }
                }
                me.received(copied)
            },
            context,
            &handle
        )
        if status == Ok { observation = handle }

        // **The rows on screen belong to the observation just cancelled (#249).** The layer's
        // first delivery is a diff against an empty window, and an empty diff is not delivered
        // — so an account with nothing synced yet, or a folder with nothing in it, delivers
        // nothing at all, and a list that kept its rows went on showing the last mailbox as if
        // the sidebar click had done nothing.
        //
        // Emptied after the first delivery's turn rather than now: the hop that carries it was
        // posted to this loop inside the call above, so a scope that has rows replaces the list
        // in one step instead of blanking it for a frame first.
        awaitingFirst = true
        let registered = observation
        DispatchQueue.main.async { [weak self] in
            guard let self, self.awaitingFirst, self.observation == registered else { return }
            self.received([])
        }
    }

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
        let previous = selectedRow()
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
        if replacing, let previous, !rows.contains(where: { $0 == previous }) {
            table.deselectAll(nil)
            if !rows.isEmpty { table.selectRowIndexes([0], byExtendingSelection: false) }
        }
        // An open thread's messages may have changed with the list — read, archived, or
        // joined by a reply. Asked again on the next turn of the loop, because asking from
        // inside a delivery is what D-48 forbids.
        if openThread != nil {
            DispatchQueue.main.async { [weak self] in self?.refreshThread() }
        }

        // The newest message, on first fill. A reader that opens on "nothing selected" makes
        // a person click before the product does anything, and the top of the list is what
        // they were going to click. It is safe to do here because opening a message is not
        // marking it read — D-52 puts a dwell between those, and nothing has dwelled.
        if wasEmpty, previous == nil, !rows.isEmpty {
            table.selectRowIndexes([0], byExtendingSelection: false)
        }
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
        guard let row else { return }
        guard
            let index = rows.firstIndex(where: { $0 == row && $0.threadMember == row.threadMember })
                ?? rows.firstIndex(where: { $0 == row })
        else { return }
        table.selectRowIndexes([index], byExtendingSelection: false)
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
        let previous = selectedRow()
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
        return cell
    }

    func tableViewSelectionDidChange(_ notification: Notification) {
        onSelect?(selectedRow())
    }
}

extension SiftObservation {
    var rawValue: UInt64 { self }
}
