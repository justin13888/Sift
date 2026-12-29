import AppKit
import CSift

/// Searching in the list: asking, drawing what is answered, the next page, and every hit.
///
/// **Nothing here waits for a store (#464, D-158).** Each of the three is asked of the layer, which
/// makes it off this loop and answers on it, and the layer keeps only the last one asked for: a
/// newer request takes the older one's place, and the older one is never answered. `pending` is
/// this list's copy of that one place.
///
/// Every answer is copied in its callback and used on the next turn of the loop, because using it
/// calls the layer and D-48 forbids that from inside a callback.
extension MessageListViewController {
    /// What a search covers.
    struct SearchScope {
        let query: String
        let account: SiftId
        /// One of `account`'s folders, and zero for the whole account (#196).
        let folder: Int64
    }

    /// The request the layer has yet to answer.
    struct PendingRequest {
        enum What {
            case search(SearchScope)
            case page
            case everyHit
        }
        let ticket: UInt64
        let what: What
    }

    /// One half's answer, copied out of the borrow.
    struct SearchAnswer {
        let answered: Bool
        let rows: [MessageRow]
        let next: SiftSearchCursor?
        let interpretation: String
        let caveats: String
        let delegable: UInt32
        let failed: UInt32

        init(_ status: SiftStatus, _ result: SiftSearch) {
            answered = status == Ok
            let sources = result.sources
            rows =
                result.rows.ptr.map { ptr in
                    (0..<result.rows.len).map { index in
                        let source =
                            index < sources.len
                            ? sources.ptr.map { RowSource(crossing: $0[index]) } ?? .local : .local
                        return MessageRow(ptr[index], source: source)
                    }
                } ?? []
            next = result.more != 0 ? result.next : nil
            interpretation = SiftText.string(result.interpretation)
            caveats = SiftText.string(result.caveats)
            delegable = result.delegable_accounts
            failed = result.failed_accounts
        }
    }

    /// How many results either half shows.
    private static let searchLimit: UInt32 = 200

    /// Whether a search was asked for and is not answered, so what is drawn is not its answer.
    var isSearchPending: Bool {
        if case .search = pending?.what { return true }
        return false
    }

    /// Whether every hit is being gathered, so nothing is selected yet.
    var isEveryHitPending: Bool {
        if case .everyHit = pending?.what { return true }
        return false
    }

    /// Ask the layer for one of the three. `false` where it refused, and then nothing has changed.
    private func ask(
        _ what: PendingRequest.What, _ query: String,
        _ call: (UnsafePointer<UInt8>?, Int, UnsafeMutableRawPointer, UnsafeMutablePointer<UInt64>)
            -> SiftStatus
    ) -> Bool {
        var ticket: UInt64 = 0
        // Unretained: the layer hands it back and nothing else, and `cancelSearches` in `deinit`
        // is what guarantees that no answer outlives this controller.
        let context = Unmanaged.passUnretained(self).toOpaque()
        let asked = SiftText.withBytes(query) { ptr, len in
            call(ptr, len, context, &ticket) == Ok
        }
        if asked { pending = PendingRequest(ticket: ticket, what: what) }
        return asked
    }

    private static let onAnswer: SiftSearchCallback = { context, ticket, status, result in
        guard let context else { return }
        let me = Unmanaged<MessageListViewController>.fromOpaque(context).takeUnretainedValue()
        let answer = SearchAnswer(status, result)
        DispatchQueue.main.async { [weak me] in me?.answered(ticket, answer) }
    }

    private static let onServerAnswer: SiftSearchCallback = { context, generation, status, result in
        guard let context else { return }
        let me = Unmanaged<MessageListViewController>.fromOpaque(context).takeUnretainedValue()
        let answer = SearchAnswer(status, result)
        DispatchQueue.main.async { [weak me] in me?.serverAnswered(generation, answer) }
    }

    private static let onEveryHitAnswer: SiftSelectionCallback = {
        context, ticket, status, selected in
        guard let context else { return }
        let me = Unmanaged<MessageListViewController>.fromOpaque(context).takeUnretainedValue()
        let rows = selected.ptr.map { UnsafeBufferPointer(start: $0, count: selected.len) }
        let ids = status == Ok ? Set((rows.map(Array.init) ?? []).map(\.words)) : nil
        DispatchQueue.main.async { [weak me] in me?.everyHitAnswered(ticket, ids) }
    }

    // MARK: - The search

    /// `folder` narrows to one of `account`'s folders, and zero is the whole account (#196).
    ///
    /// What is drawn stands until the answer replaces it, and the status beside the field says that
    /// a search is being made: an answer is usually a frame or two away, and a list emptied for
    /// that long would blink at every key.
    func search(_ query: String, app: OpaquePointer, account: SiftId = .zero, folder: Int64 = 0) {
        guard !query.trimmingCharacters(in: .whitespaces).isEmpty else {
            clearSearch()
            return
        }
        self.app = app
        let scope = SearchScope(query: query, account: account, folder: folder)
        let asked = ask(.search(scope), query) { ptr, len, context, ticket in
            sift_search(
                UnsafeMutablePointer(app), ptr, len, account, folder, Self.searchLimit,
                Self.onAnswer, context, ticket)
        }
        guard asked else {
            // An older one still being made would answer another query than the field's.
            cancelSearches()
            couldNotSearch(scope)
            return
        }
        // The layer will not deliver a server half that this overtook.
        giveUpServerHalf()
        updateEmptyState()
        onSearchReport?(
            SearchOutcome(
                query: query, count: 0, interpretation: "", caveats: "", server: .notAsked,
                localFailed: false, pending: true))
    }

    /// **Said, not swallowed.** A list left as it was would make a search that could not run look
    /// like one that matched what is drawn. The list stands, and the report says that the search
    /// did not happen and offers it again.
    private func couldNotSearch(_ scope: SearchScope) {
        unanswered = scope
        updateEmptyState()
        onSearchReport?(
            SearchOutcome(
                query: scope.query, count: base.count, interpretation: "", caveats: "",
                server: .notAsked, localFailed: true))
    }

    /// Run the last search again, both halves — the retry a failed search offers.
    func retrySearch() {
        guard let app, let last = unanswered ?? lastSearch else { return }
        search(last.query, app: app, account: last.account, folder: last.folder)
    }

    private func answered(_ ticket: UInt64, _ answer: SearchAnswer) {
        guard let asked = pending, asked.ticket == ticket else { return }
        pending = nil
        switch asked.what {
        case .search(let scope):
            if answer.answered { show(answer, of: scope) } else { couldNotSearch(scope) }
        case .page: append(answer)
        case .everyHit: break
        }
    }

    private func show(_ answer: SearchAnswer, of scope: SearchScope) {
        // The observation keeps delivering while a search is on screen, and its batches would
        // fight the results for the same table. Cancelling is synchronous: when it returns, no
        // further delivery for it can arrive on any thread.
        cancel()
        drawn = nil
        searching = true
        unanswered = nil
        lastSearch = scope
        everyHit = nil
        openThread = nil
        base = answer.rows
        nextPage = answer.next
        pagingFailed = false
        rebuild()
        table.redraw()
        // `base`, not `rows`: an open thread's members are drawn rows, not results.
        let asking = answer.delegable
        report(answer.interpretation, answer.caveats, asking > 0 ? .asking(asking) : .notAsked)
        onSelect?(nil)

        // FR-21's second half, once the first is on screen: only where some account's server
        // can say what the local index cannot. The layer drops the answer if another search is
        // asked for first, so a slow server never replaces fresher rows.
        guard asking > 0, let app else { return }
        var generation: UInt64 = 0
        let context = Unmanaged.passUnretained(self).toOpaque()
        let asked = SiftText.withBytes(scope.query) { ptr, len in
            sift_search_server(
                UnsafeMutablePointer(app), ptr, len, scope.account, scope.folder, Self.searchLimit,
                Self.onServerAnswer, context, &generation) == Ok
        }
        if asked {
            pendingServer = generation
        } else {
            // Not asked after all: the local rows stand, and the report says why there is no
            // second half rather than leaving "asking" on screen forever.
            report(answer.interpretation, answer.caveats, .couldNotAsk)
        }
    }

    /// The server half arrived. It is the whole result — the local rows merged with what the
    /// providers found — so it replaces the list rather than adding to it.
    private func serverAnswered(_ generation: UInt64, _ answer: SearchAnswer) {
        guard searching, pendingServer == generation else { return }
        pendingServer = nil
        guard answer.answered else {
            // The store refused. The local rows are still right; the report says the rest is
            // missing and offers to ask again.
            report(answer.interpretation, "", .couldNotAsk)
            // Nothing is redrawn on this path, so a last row already on screen — whose drawing
            // asked while the server was out, and was turned away — would never ask again.
            requestNextPageIfAtEnd()
            return
        }
        let every = everyHit != nil || isEveryHitPending
        let previous = currentPick()
        base = answer.rows
        nextPage = answer.next
        rebuild()
        table.redraw {
            // Every hit now includes what the server found, which the layer only knows from the
            // rows this list holds — so it is asked again with them.
            if !(every && selectEveryHit()) {
                everyHit = nil
                restore(previous)
            }
        }
        report(
            answer.interpretation, answer.caveats,
            answer.failed > 0 ? .failed(answer.failed) : .answered)
    }

    /// Stop waiting for either half, a next page or every hit. Synchronous: once this returns, no
    /// answer arrives, so the context handed with the requests is never reached again.
    func cancelSearches() {
        guard let app, pendingServer != nil || pending != nil else { return }
        _ = sift_cancel_search(UnsafeMutablePointer(app))
        giveUpServerHalf()
        pending = nil
    }

    /// No server half is coming. The rows of the search it was for may stand after this, where
    /// what overtook it fails, so what is said beside them stops saying that a server is asked.
    private func giveUpServerHalf() {
        pendingServer = nil
        if let said = lastReport { lastReport = (said.0, said.1, said.2.givenUp) }
    }

    /// Back to the folder. Where a first search is still being made the folder is what is drawn,
    /// and only the asking ends.
    func clearSearch() {
        let waiting = isSearchPending
        cancelSearches()
        unanswered = nil
        guard searching else {
            if waiting { onSearchCleared?() }
            return
        }
        searching = false
        everyHit = nil
        lastSearch = nil
        lastReport = nil
        nextPage = nil
        openThread = nil
        base = []
        rebuild()
        table.redraw()
        updateEmptyState()
        onSearchCleared?()
    }

    // MARK: - The next page (#293)

    /// The list reached its last row: ask for the next page on the next turn of the loop,
    /// never from inside the table's own drawing.
    ///
    /// Not while the server half is out. Its answer is the first page again, merged, and it
    /// replaces the list; the next page is asked for after it, with the cursor it carries. Nor
    /// while anything else is being made, whose place it would take.
    func requestNextPage() {
        guard searching, nextPage != nil, pendingServer == nil, pending == nil, !pageRequested,
            !pagingFailed
        else { return }
        pageRequested = true
        DispatchQueue.main.async { [weak self] in self?.askForNextPage() }
    }

    /// Ask for the next page when the last row is already on screen, for a path that changes
    /// what may be asked without redrawing the rows.
    func requestNextPageIfAtEnd() {
        guard !rows.isEmpty else { return }
        let visible = table.rows(in: table.visibleRect)
        if visible.length > 0, NSMaxRange(visible) >= rows.count { requestNextPage() }
    }

    private func askForNextPage() {
        pageRequested = false
        guard searching, pendingServer == nil, pending == nil, let app, let last = lastSearch,
            let after = nextPage
        else { return }
        let asked = ask(.page, last.query) { ptr, len, context, ticket in
            sift_search_more(
                UnsafeMutablePointer(app), ptr, len, last.account, last.folder, after,
                Self.searchLimit, Self.onAnswer, context, ticket)
        }
        if !asked { pagingFailed = true }
    }

    /// Append the next page in the same D-79 order. A row already drawn is not drawn twice.
    private func append(_ answer: SearchAnswer) {
        guard answer.answered else {
            pagingFailed = true
            return
        }
        let held = Set(base.map(\.id.words))
        nextPage = answer.next
        let previous = currentPick()
        base += answer.rows.filter { !held.contains($0.id.words) }
        rebuild()
        table.redraw {
            // The layer's selection already holds this page's hits; only the drawing has to
            // catch up.
            if everyHit != nil { drawEveryHit() } else { restore(previous) }
        }
        if let said = lastReport { report(said.0, said.1, said.2) }
    }

    // MARK: - Every hit (#294)

    /// FR-17's Select All over search results: the layer selects every hit of the query,
    /// however many pages that is and with the server's results among them, marked as search
    /// results so permanent delete is absent over it.
    ///
    /// **Nothing is selected until it answers**, here or in the layer, so no gesture is made over
    /// part of what was asked for.
    ///
    /// `false` where there is no search on screen or the layer refused, so the table's own
    /// Select All runs instead and the drawn rows cross as picked hits.
    @discardableResult
    func selectEveryHit() -> Bool {
        guard searching, let app, let last = lastSearch else { return false }
        // The rows drawn are another query's than the one in the field, and are about to go.
        guard !isSearchPending else {
            NSSound.beep()
            return true
        }
        // By who found each: the layer asks what it found itself the query again (#484).
        let local = base.filter { !$0.fromServer }.map(\.id)
        let server = base.filter(\.fromServer).map(\.id)
        let asked = ask(.everyHit, last.query) { ptr, len, context, ticket in
            sift_select_every_hit(
                UnsafeMutablePointer(app), ptr, len, last.account, last.folder,
                local, local.count, server, server.count, Self.onEveryHitAnswer, context, ticket)
        }
        guard asked else { return false }
        everyHit = nil
        drawEveryHit()
        return true
    }

    /// `ids` is what the layer has selected, or `nil` where it could not and nothing is.
    private func everyHitAnswered(_ ticket: UInt64, _ ids: Set<SIMD2<UInt64>>?) {
        guard isEveryHitPending, pending?.ticket == ticket else { return }
        pending = nil
        everyHit = ids
        drawEveryHit()
        onEveryHit?(ids?.count)
        // One asked for before this took its place, and turned away since.
        requestNextPageIfAtEnd()
    }

    /// Draw the rows the layer has selected as selected, without telling anyone the selection
    /// changed.
    private func drawEveryHit() {
        drawingEveryHit = true
        defer { drawingEveryHit = false }
        let selected = everyHit ?? []
        let drawn = rows.indices.filter { selected.contains(rows[$0].id.words) }
        table.selectRowIndexes(IndexSet(drawn), byExtendingSelection: false)
    }

    /// The person made a selection of their own, which is the layer's from here on.
    func leaveEveryHit() {
        everyHit = nil
        if isEveryHitPending {
            pending = nil
            requestNextPageIfAtEnd()
        }
    }
}
