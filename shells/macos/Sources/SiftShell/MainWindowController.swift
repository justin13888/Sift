import AppKit
import CSift

/// D-97's main window: sidebar, list, reader.
///
/// **A window is a view onto the presentation layer, never an instance of it.** Several may
/// be open, each with its own observations over the same layer, and closing one destroys its
/// views and its observations and nothing else. That is why nothing here holds application
/// state — the rows a list has are the layer's window, borrowed.
final class MainWindowController: NSObject, NSWindowDelegate {
    private var window: NSWindow?
    let app: OpaquePointer
    private let split = NSSplitViewController()
    let sidebar = SidebarViewController()
    let list = MessageListViewController()
    let reader = ReaderViewController()
    /// Set by `letGoOfLayer` on the way out: closing then tells the layer nothing.
    var quitting = false
    /// Where a gesture from the undo toast goes. The toast does not invoke directly, because
    /// three ways to reach an action must not be three implementations of it.
    var onInvoke: ((String) -> Void)?
    private let annunciator = AnnunciatorView(frame: .zero)
    /// What the list is anchored on. D-4's zero identity is every account merged, and it is
    /// where a window starts.
    private(set) var account: SiftId = .zero
    /// One of that account's folders, or zero for the whole account (#196).
    private(set) var folder: Int64 = 0
    /// One of that account's tags, or `nil` where the list is not a tag's (#341).
    private(set) var tag: String?
    /// The account this window is showing, or D-4's zero identity for every account merged —
    /// what `app.remove-account` offers first, because it is the one the person is looking at.
    var shownAccount: SiftId { account }
    /// Accounts this process has already fetched for.
    ///
    /// **One round trip per account per run, and no more.** Nothing across this boundary runs
    /// periodically yet — the scheduler is not wired to it — so an account that is never synced
    /// from a gesture is never synced at all, and a person who signed in yesterday opens Sift
    /// to the mail they had yesterday. Until the scheduler is behind this, the gestures that
    /// mean *show me this mailbox* are what fetch it.
    private var synced: Set<String> = []
    let searchField = NSSearchField()
    /// FR-19's search status, beside the search field in the toolbar — see `SearchStatusBar`.
    let searchStatus = SearchStatusBar(frame: .zero)
    /// FR-20's completion and the query's reading as it is typed.
    private lazy var assistant = SearchAssistant(field: searchField, app: app)
    /// The last search's outcome, while one is on screen.
    private var outcome: MessageListViewController.SearchOutcome?
    /// What the query in the field will be misread as, as sentences.
    private var queryNotes: [String] = []
    private let undoBar = UndoBar(frame: .zero)
    /// D-38's notice of a refused write, in the window (#316).
    private let refusalBar = ReconciliationBar(frame: .zero)

    /// Told when the last window closes, so FR-25's distinction can be honoured: closing a
    /// window lowers Sift back to the menu bar and is **not** quitting.
    var onClose: (() -> Void)?

    init(app: OpaquePointer) {
        self.app = app
        super.init()
    }

    func show() {
        // Default and minimum both stated. The minimum is the point below which three panes
        // stop being three panes rather than a number that looked tidy.
        let window = NSWindow(
            contentRect: NSRect(x: 0, y: 0, width: 1280, height: 820),
            styleMask: [.titled, .closable, .miniaturizable, .resizable, .fullSizeContentView],
            backing: .buffered,
            defer: false
        )
        window.title = "Sift"
        // The window is still named for the switcher and the Window menu; the name is simply
        // not drawn, because the toolbar beside it holds the search field and the word "Sift"
        // over a mail client's own window says nothing.
        window.titleVisibility = .hidden
        window.minSize = NSSize(width: 900, height: 560)
        window.titlebarAppearsTransparent = false
        window.delegate = self
        // FR-25 again, from the other side: the window owns nothing, so releasing it when it
        // closes would free a controller the close handler is still running inside.
        window.isReleasedWhenClosed = false
        // **Not restorable (#360)**; the reason is in `WindowHolders`.
        WindowHolders.applyToMainWindow(window)

        let sidebarItem = NSSplitViewItem(sidebarWithViewController: sidebar)
        sidebarItem.minimumThickness = 180
        sidebarItem.maximumThickness = 360
        sidebarItem.canCollapse = true

        let listItem = NSSplitViewItem(contentListWithViewController: list)
        listItem.minimumThickness = 300
        listItem.canCollapse = false
        // The reader absorbs the surplus when the window grows: a list is a fixed-width
        // scanning column and a body is what benefits from the space. Holding priorities say
        // which pane yields, and without them all three sit at their minimums and the window
        // opens looking like it was laid out by accident.
        listItem.holdingPriority = .init(261)

        let readerItem = NSSplitViewItem(viewController: reader)
        readerItem.minimumThickness = 420
        readerItem.canCollapse = false
        readerItem.holdingPriority = .init(250)

        split.addSplitViewItem(sidebarItem)
        split.addSplitViewItem(listItem)
        split.addSplitViewItem(readerItem)

        // FR-19's search is in the window's own chrome rather than in a pane: it replaces
        // what the list shows, so it cannot live inside the thing it replaces. The toolbar's
        // search item is handed this field, so every reference to it here is to what is drawn.
        // Every operator named here is one the grammar accepts (`sift_query_operators`); the
        // rest are a Tab away once one is begun.
        searchField.placeholderString = "Search — from: to: subject: is:unread in: before:"
        searchField.target = self
        searchField.action = #selector(runSearch)
        searchField.sendsSearchStringImmediately = false
        searchField.delegate = assistant
        assistant.folderNames = { [weak self] in self?.folderVocabulary() ?? [] }
        assistant.onNotes = { [weak self] notes in
            guard let self, notes != self.queryNotes else { return }
            self.queryNotes = notes
            self.renderSearchStatus(announce: false)
        }
        // Escape with no suggestions showing: back to the folder, if a search is showing.
        assistant.onEscape = { [weak self] in
            guard let self, self.outcome != nil else { return false }
            self.clearSearch()
            return true
        }
        searchStatus.onRetry = { [weak self] in self?.list.retrySearch() }
        searchStatus.onClose = { [weak self] in self?.clearSearch() }

        // **FR-19's search field lives in a toolbar (#235).** It used to be a subview of the
        // content view, placed six points from the top of a full-size-content window with no
        // toolbar — inside the title bar's area, which takes the clicks, so the field could be
        // reached with ⌘F and never with the mouse. A unified toolbar holding the platform's
        // own search item is the macOS idiom, and the title bar is then a place controls live.
        // Installed after the field is configured, because installing it asks for the item.
        let toolbar = NSToolbar(identifier: "SiftMainWindow")
        toolbar.delegate = self
        toolbar.displayMode = .iconOnly
        toolbar.allowsUserCustomization = false
        window.toolbar = toolbar
        window.toolbarStyle = .unified

        list.onSearchReport = { [weak self] outcome in
            guard let self else { return }
            self.outcome = outcome
            // The notes describe the query that ran, caret or no caret.
            self.queryNotes = self.assistant.currentNotes()
            self.renderSearchStatus(announce: true)
        }
        list.onSearchCleared = { [weak self] in
            guard let self else { return }
            self.outcome = nil
            self.queryNotes = []
            self.assistant.dismiss()
            self.searchField.stringValue = ""
            self.renderSearchStatus(announce: false)
            // Back to what the sidebar is showing, not to the unified inbox — clearing a
            // search inside one account and landing in every account is a retarget the user
            // did not ask for.
            self.list.observe(app: self.app, account: self.account, folder: self.folder, tag: self.tag)
        }

        // The annunciator and the undo toast are window chrome, not panes: they sit over the
        // split view so that neither steals width from a pane, and both are absent rather than
        // blank when there is nothing to say.
        let container = NSView()
        let splitView = split.view
        for view in [splitView, annunciator, undoBar, refusalBar] as [NSView] {
            view.translatesAutoresizingMaskIntoConstraints = false
            // **Every one of them, before any constraint mentions one.** A constraint between
            // two views with no common ancestor raises, and AppKit catches that exception at
            // the top of the event loop and carries on — so the symptom is not a crash and not
            // a layout complaint. It is a window that is never ordered in, from a method that
            // simply stops running, with nothing on stderr. Two of these were missing.
            container.addSubview(view)
        }
        NSLayoutConstraint.activate([
            splitView.topAnchor.constraint(equalTo: container.topAnchor),
            splitView.leadingAnchor.constraint(equalTo: container.leadingAnchor),
            splitView.trailingAnchor.constraint(equalTo: container.trailingAnchor),
            splitView.bottomAnchor.constraint(equalTo: container.bottomAnchor),
            // The badge takes clicks, so it is kept below the title bar's area for the reason
            // the search field was moved.
            annunciator.topAnchor.constraint(
                equalTo: container.safeAreaLayoutGuide.topAnchor, constant: 6),
            annunciator.trailingAnchor.constraint(equalTo: container.trailingAnchor, constant: -12),
            undoBar.bottomAnchor.constraint(equalTo: container.bottomAnchor, constant: -20),
            undoBar.centerXAnchor.constraint(equalTo: container.centerXAnchor),
            // Above the undo toast's place rather than at the top, where the badge is: a
            // refusal often follows an undoable gesture, and both are read together.
            refusalBar.bottomAnchor.constraint(equalTo: undoBar.topAnchor, constant: -8),
            refusalBar.centerXAnchor.constraint(equalTo: container.centerXAnchor),
        ])

        let host = NSViewController()
        host.view = container
        host.addChild(split)
        window.contentViewController = host
        // **After** the content view controller, not before. Assigning one re-derives the
        // window's frame from the controller's own fitting size, and a split view with three
        // panes that have minimums and no preferred sizes fits to the sum of the minimums —
        // so a window created at 1280x820 opens at 900x560 and nothing says why.
        window.setContentSize(NSSize(width: 1280, height: 820))
        window.setFrameAutosaveName("SiftMainWindow")
        window.center()

        // Sidebar 240, list 380, reader the rest. Stated here because the spec deliberately
        // states no geometry, and a proportion nobody wrote down is one every future change
        // has to re-derive.
        split.splitView.setPosition(240, ofDividerAt: 0)
        split.splitView.setPosition(240 + 380, ofDividerAt: 1)

        // The reader follows the list's selection. D-54: native rows over one body view, and
        // the body view belongs to the reader rather than to the row.
        list.onSelect = { [weak self] row in
            guard let self else { return }
            // A row the list selected on its own is shown and never marked read (D-52).
            self.reader.show(row, app: self.app, chosen: !self.list.selectingOnItsOwn)
            // Moving on is when the message left behind has had its dwell (#285).
            self.sidebar.countsMayHaveChanged(app: self.app)
            // The reader's keyboard target is the body, or nothing with no message open.
            self.wireKeyViewLoop()
            // D-99's selection has to cross, or every message-scoped action stays hidden and
            // the whole Message menu is empty. Keyed on identity rather than index: a row that
            // moves under a selection is the same message, and a selection that followed the
            // index would silently retarget the gesture.
            //
            // Every row picked, not the one the caret is on, so a gesture acts on all of them;
            // and a list of search results says so, which is what withholds permanent delete
            // from several hits (FR-17, #294).
            var ids = self.list.selectedRows.map(\.id)
            if ids.isEmpty, let row { ids = [row.id] }
            let count = ids.count
            if self.list.isSearching {
                _ = sift_select_hits(UnsafeMutablePointer(self.app), &ids, count)
            } else {
                _ = sift_select(UnsafeMutablePointer(self.app), &ids, count)
            }
        }
        // Select All over search results selected every hit, most of them not drawn: the reader
        // shows none of them, and the count is said, since nothing on screen states it.
        list.onEveryHit = { [weak self] count in
            guard let self else { return }
            self.reader.show(nil, app: self.app, chosen: false)
            self.wireKeyViewLoop()
            let said = count.map(everyHitSentence) ?? SearchWords.everyHitFailed
            announce(said, from: self.list.focusTarget)
            if count == nil { self.showNotice(said) }
        }
        list.onSelectingEveryHit = { [weak self] in self?.selectingEveryHitChanged() }

        // D-4's unified inbox is the zero anchor: every account, merged on one comparator.
        list.observe(app: app, account: .zero)
        sidebar.onSelect = { [weak self] account, folder, tag in
            // Leaving a smart folder for the place the list already shows is still a move: the
            // smart folder's results are what is on screen.
            guard let self,
                self.savedShown != nil
                    || !(account.same(as: self.account) && folder == self.folder && tag == self.tag)
            else { return }
            let sameAccount = account.same(as: self.account)
            self.account = account
            self.folder = folder
            self.tag = tag
            // The window's clear, not the list's: a search that could not run has a strip to
            // take down and no results for the list to drop.
            self.clearSearch()
            self.list.observe(app: self.app, account: account, folder: folder, tag: tag)
            // A folder of the account already shown fetches nothing new: the walk is per
            // account, and this one has had its walk.
            if !sameAccount { self.fetchOnce(matching: account) }
        }
        sidebar.onSelectSaved = { [weak self] search in self?.show(saved: search) }
        sidebar.reload(app: app)
        annunciator.show(app: app)
        undoBar.onUndo = { [weak self] in self?.onInvoke?("undo.last-gesture") }

        window.makeKeyAndOrderFront(nil)
        self.window = window
        wireKeyViewLoop()
        // **After the window is on screen, not before it.** The fetch itself runs on the
        // layer's worker (#49) and never blocks this thread, but a person should see Sift and
        // then see it fill, rather than seeing nothing and wondering.
        DispatchQueue.main.async { [weak self] in self?.fetchOnce(matching: .zero) }
        // Every `Window`-scoped action in the register turns on this, so a layer that was
        // never told a window exists offers a menu to nobody.
        _ = sift_set_window_present(UnsafeMutablePointer(app), 1)
    }

    /// Close this shell's window — L3's shed, issued by the application shell.
    ///
    /// Goes through the window so that `windowWillClose` runs and the shell is forgotten the
    /// same way a user closing it would be forgotten. Tearing the view hierarchy down without
    /// that would leave this controller in the array `syncActivationPolicy` reads, holding
    /// Sift in the dock with nothing on screen.
    func close() {
        // **A window with a sheet attached is a user interaction in progress**, and on this
        // window that is almost always the add-account flow. The platform disables the close
        // button while a sheet is up, so `performClose` here is a beep and nothing else —
        // memory pressure making the machine chime. Forcing it would be worse: ending the
        // sheet cancels the flow through `windowWillClose`, and the user who then grants
        // consent in the browser comes back to nothing, which is D-71's failure arriving from
        // the memory governor.
        guard window?.attachedSheet == nil else { return }
        window?.performClose(nil)
    }

    /// Bring an existing window forward. "Open Sift" means *show me Sift*, not *make another*.
    func raise() {
        window?.makeKeyAndOrderFront(nil)
    }

    /// What a sheet attaches to. D-97 puts the add-account flow on *the window that started
    /// it*, and `NSApp.keyWindow` is nil when the gesture came from the tray.
    var hostWindow: NSWindow? { window }

    /// What the next search is scoped to — `search.narrow-to-account` and
    /// `search.narrow-to-folder`. FR-44's smart folder is a scope of its own, which it carries
    /// rather than taking the window's, with the query it held when this window last ran it.
    enum Narrowing {
        case none, account, folder
        case saved(id: Int64, name: String, query: String, account: SiftId, folder: Int64)
    }
    var narrowed = Narrowing.none

    @objc func runSearch() {
        let query = searchField.stringValue
        if query.trimmingCharacters(in: .whitespaces).isEmpty {
            list.clearSearch()
        } else {
            switch narrowed {
            case .none: list.search(query, app: app)
            case .account: list.search(query, app: app, account: account)
            case .folder: list.search(query, app: app, account: account, folder: folder)
            case .saved(_, _, _, let account, let folder):
                list.search(query, app: app, account: account, folder: folder)
            }
        }
    }

    /// Put the caret in the search field — `search.begin`.
    ///
    /// Through the toolbar item where there is one, because a toolbar too narrow for the field
    /// collapses it to a button, and a collapsed field is not in the window to be made first
    /// responder. The item expands it and gives it the keyboard.
    func focusSearch() {
        if let item = window?.toolbar?.items.first(where: {
            $0.itemIdentifier == MainWindowController.searchItem
        }) as? NSSearchToolbarItem {
            item.beginSearchInteraction()
        } else {
            window?.makeFirstResponder(searchField)
        }
    }

    /// `search.clear`: back to the list the observation maintains.
    func clearSearch() {
        narrowed = .none
        if outcome != nil, !(list.isSearching) {
            // A search that could not run left the folder on screen; there is nothing for the
            // list to clear, only the strip saying so and the field.
            outcome = nil
            queryNotes = []
            searchField.stringValue = ""
            renderSearchStatus(announce: false)
        }
        list.clearSearch()
    }

    /// The words `in:` completes to: each watched folder's role, then its name, across the
    /// accounts in the window — what the sidebar lists, read through the same ABI call.
    ///
    /// The role is offered lower-cased (`inbox`), because the search matches it in any case and
    /// it means the same thing in every locale and every provider (FR-5).
    private func folderVocabulary() -> [String] {
        let accounts =
            account.same(as: .zero)
            ? Account.all(app: app).map(\.id) : [account]
        var seen = Set<String>()
        var words: [String] = []
        for id in accounts {
            for folder in Folder.listed(app: app, account: id) ?? [] where folder.watched {
                for word in [folder.role.lowercased(), folder.name] where !word.isEmpty {
                    if seen.insert(word.lowercased()).inserted { words.append(word) }
                }
            }
        }
        return words
    }

    /// Put the search's state into words beside the search field.
    ///
    /// The item says the scope and the count; its popover opens with the whole of it — the
    /// query, the scope and the count — then what in the query was not understood, then the
    /// server's trouble in plain words with a way to ask again, then what the search could not
    /// look at.
    func renderSearchStatus(announce: Bool) {
        let notes = queryNotes.map { ($0, SearchStatusBar.Tone.warning) }
        guard let outcome else {
            if notes.isEmpty {
                searchStatus.hide()
                placeSearchStatus(false)
            } else {
                placeSearchStatus(true)
                searchStatus.show(
                    compact: "Check the search", count: nil, headline: "", lines: notes,
                    retry: false, closable: false, announce: false)
            }
            return
        }
        placeSearchStatus(true)
        if outcome.pending {
            searchStatus.show(
                compact: SearchWords.searching, count: nil,
                headline: SearchWords.searchingHeadline(outcome.query), lines: notes,
                retry: false, closable: true, announce: false)
            return
        }
        if outcome.localFailed {
            showSearchStatus(
                compact: "Search didn\u{2019}t run", count: nil,
                headline: "Search didn\u{2019}t run",
                lines: [
                    (
                        "Sift couldn\u{2019}t search the mail it holds, so the list still shows "
                            + "the folder. Try again, or change the search and press Return.",
                        .failure
                    )
                ] + notes,
                retry: true, announce: announce)
            return
        }

        let scope =
            switch narrowed {
            case .none: "all accounts"
            case .account: "this account"
            case .folder: "this folder"
            case .saved(_, let name, _, _, _): "the smart folder \u{201C}\(name)\u{201D}"
            }
        // A count with more past it is drawn as `200+` and said in words (#293): "200 messages"
        // read as all of them is what made the oldest matches look absent. The headline is
        // what VoiceOver hears as the item's value, so it carries the words, not the `+`.
        let count =
            outcome.more
            ? "\(outcome.count)+ messages"
            : outcome.count == 1 ? "1 message" : "\(outcome.count) messages"
        let spokenCount =
            outcome.more ? "the first \(outcome.count) messages, and more match" : count
        let title = "\u{201C}\(outcome.query)\u{201D} in \(scope) \u{2014} \(spokenCount)"

        var lines: [(String, SearchStatusBar.Tone)] = []
        if outcome.more {
            lines.append(
                ("More messages match. Scroll to the end of the list to show the next ones.", .note)
            )
        }
        var retry = false
        var asking = false
        switch outcome.server {
        case .notAsked:
            lines.append(("From the mail Sift holds.", .note))
        case .asking(let n):
            asking = true
            lines.append(
                (
                    "From the mail Sift holds so far \u{2014} asking "
                        + (n == 1 ? "the server" : "\(n) servers") + " for more\u{2026}", .note
                ))
        case .answered:
            lines.append(("From the mail Sift holds and the server.", .note))
        case .failed(let n):
            lines.append(
                (
                    (n == 1 ? "A server" : "\(n) servers")
                        + " didn\u{2019}t answer, so some results may be missing. "
                        + "What you see is from the mail Sift holds"
                        + (n == 1
                            ? " and any server that did answer." : " and the servers that did."),
                    .failure
                ))
            retry = true
        case .couldNotAsk:
            lines.append(
                (
                    "Sift couldn\u{2019}t ask the server, so these results are only from the mail "
                        + "Sift holds.", .failure
                ))
            retry = true
        }
        lines += notes
        if !outcome.interpretation.isEmpty {
            lines.append(("Read as: \(outcome.interpretation)", .note))
        }
        // The caveats are the layer's sentences; the backticks around account names are its
        // markup, not something to show.
        for caveat in outcome.caveats.split(separator: "\n") where !caveat.isEmpty {
            lines.append((SearchWords.unquote(String(caveat)), .note))
        }
        showSearchStatus(
            compact: scope.prefix(1).uppercased() + scope.dropFirst(),
            count: asking ? "\(count)\u{2026}" : count, headline: title, lines: lines,
            retry: retry, announce: announce)
    }

    /// Put the status item beside the field, or take it away. **Absent rather than blank**
    /// where there is nothing to say, as the annunciator is: an empty item in the toolbar would
    /// still take a Tab stop and a VoiceOver stop that read nothing.
    private func placeSearchStatus(_ present: Bool) {
        guard let toolbar = window?.toolbar else { return }
        let index = toolbar.items.firstIndex { $0.itemIdentifier == Self.statusItem }
        if present, index == nil {
            let field =
                toolbar.items.firstIndex { $0.itemIdentifier == Self.searchItem }
                ?? toolbar.items.count
            toolbar.insertItem(withItemIdentifier: Self.statusItem, at: field)
        } else if !present, let index {
            toolbar.removeItem(at: index)
        }
    }

    // MARK: - The gestures this window owns
    //
    // Every one of these is in D-98's register with no intent behind it, so invoking them
    // across the boundary returned success and did nothing. Where the caret is, which pane has
    // the keyboard, and which account a window is looking at are facts about this window; the
    // layer cannot answer them and should not be asked to.

    /// `read.next-message`, `read.previous-message`, and the two that skip to unread.
    func moveSelection(by step: Int, unreadOnly: Bool) {
        list.move(by: step, unreadOnly: unreadOnly)
    }

    /// Select nothing, as command-clicking the selected row does — Q-12's way to NFR-9's state.
    func clearSelection() { (list.focusTarget as? NSTableView)?.deselectAll(nil) }

    /// `read.expand-thread` and `read.collapse-thread` — D-54's native rows (#199). Whether a
    /// thread is open is this window's list's state; the layer lists what is in it.
    func expandThread() { list.expandThread() }
    func collapseThread() { list.collapseThread() }

    /// `navigate.focus-sidebar`, `navigate.focus-list`, `navigate.focus-reader`.
    func focus(_ pane: Pane) {
        switch pane {
        case .sidebar: window?.makeFirstResponder(sidebar.focusTarget)
        case .list: window?.makeFirstResponder(list.focusTarget)
        // The body, not the reader's container: the container refuses first responder, so the
        // window would take the keyboard and nothing visible would have it. With no message
        // open there is nothing to focus, and the keyboard stays where it was.
        case .reader:
            if let target = reader.focusTarget { window?.makeFirstResponder(target) }
        }
    }

    enum Pane { case sidebar, list, reader }

    /// NFR-27's Tab order, stated rather than derived: sidebar, list, reader, search, and round
    /// again — with the search status beside the field where one is showing.
    ///
    /// **Explicit, because the derived one is wrong.** AppKit computes a loop from geometry,
    /// and the search field sits in the toolbar above every pane, so a recalculated loop reaches
    /// it first and the reader last. The reader's link moves with what it shows — the body, the
    /// plain text, or nothing when no message is open — so this is rewired whenever it changes.
    private func wireKeyViewLoop() {
        guard let window else { return }
        window.autorecalculatesKeyViewLoop = false
        let sidebarView = sidebar.focusTarget
        let listView = list.focusTarget
        sidebarView.nextKeyView = listView
        if let readerView = reader.focusTarget {
            listView.nextKeyView = readerView
            readerView.nextKeyView = searchField
        } else {
            listView.nextKeyView = searchField
        }
        // A status item not in the toolbar is in no window, and the loop steps over it.
        searchField.nextKeyView = searchStatus.keyView
        // The sidebar is entered at its filter field (#285), which leads on into its rows.
        searchStatus.keyView.nextKeyView = sidebar.filterTarget
        window.initialFirstResponder = listView
    }

    /// `navigate.next-account` and `navigate.previous-account`.
    func stepAccount(by delta: Int) {
        sidebar.step(by: delta)
    }

    /// `navigate.next-folder` and `navigate.previous-folder` (#196).
    func stepFolder(by delta: Int) {
        sidebar.stepFolder(by: delta)
    }

    /// `navigate.unified-inbox` — D-4's merged stream, which is the zero anchor.
    func showUnifiedInbox() {
        sidebar.selectUnified()
    }

    /// `read.toggle-dark-transform` — FR-31, per message.
    func toggleDarkTransform() {
        reader.toggleDarkTransform(app: app)
    }

    /// D-122 — an account a call was refused for is back; the reader asks again (#233).
    func accountReturned(_ account: SiftId) {
        reader.accountReturned(account)
    }

    /// L2 — this window's body view goes now, and the window stays (#359).
    func closeBodyForMemory() {
        reader.closeBody(.memory)
    }

    /// Say that a change did not take: the provider refused it and its rows are back (D-38,
    /// #316), or it was never made (#469). Drawn in every window, whatever account it shows:
    /// the row may be in any of them.
    func showNotice(_ sentence: String) {
        refusalBar.show(sentence)
    }

    /// Whether this window is on screen to draw an in-window notice.
    var isOnScreen: Bool { window?.isVisible == true }

    /// `read.find-in-message` — FR-24, in this window's reader (D-116).
    func findInMessage() {
        reader.beginFind()
    }

    /// `read.show-plain-text` — FR-9, in this window's reader.
    func showPlainText() {
        reader.togglePlainText(app: app)
        wireKeyViewLoop()
    }

    /// `read.show-raw-source` — FR-9 and D-126, in this window's reader.
    func showRawSource() {
        reader.toggleRawSource(app: app)
        wireKeyViewLoop()
    }

    /// `read.allow-remote-content-for-sender` — FR-8, in this window's reader (#198).
    func allowRemoteContentForSender() {
        reader.allowRemoteContentForSender(app: app)
    }

    /// Whether this is the window the keyboard is in, so a reader action reaches the reader
    /// the user is looking at.
    var isKey: Bool { window?.isKeyWindow == true }

    /// `search.narrow-to-account`: search the account this window is looking at.
    ///
    /// **A scope, not a query term.** The boundary takes the same anchor the list observation
    /// does, so narrowing is a fact the window already holds rather than a word to spell,
    /// parse, translate and explain in FR-21's interpretation.
    func narrowSearchToAccount() {
        narrow(to: .account)
    }

    /// `search.narrow-to-folder`: search the folder this window is looking at (#196).
    ///
    /// A scope for the same reason the account is. Where the window shows a whole account or
    /// every account there is no folder to narrow to, and this narrows to what is shown.
    func narrowSearchToFolder() {
        narrow(to: folder != 0 ? .folder : .account)
    }

    private func narrow(to scope: Narrowing) {
        narrowed = scope
        if searchField.stringValue.trimmingCharacters(in: .whitespaces).isEmpty {
            focusSearch()
            return
        }
        runSearch()
    }

    /// Redraw what a gesture may have changed.
    ///
    /// Called after every invocation rather than on a timer: a resident process that polls its
    /// own state is exactly the idle wakeup NFR-11 counts, and neither of these changes without
    /// something happening.
    /// The row the user is looking at, for the surfaces that act on one.
    var selectedRow: MessageRow? { list.selection }

    /// D-156: a gesture over a long selection got further. Nothing else has changed.
    func refreshGesture() { undoBar.refresh(app: app) }

    func refreshChrome() {
        annunciator.show(app: app)
        undoBar.refresh(app: app)
        // A gesture was invoked or undone: a mark, a move, or an undo changes unread counts.
        sidebar.countsMayHaveChanged(app: app)
    }

    /// The account list changed — one was added, or its condition did.
    ///
    /// Called rather than polled: a resident process that watches its own state is the idle
    /// wakeup NFR-11 counts, and neither of those changes without something happening.
    /// Fetch the accounts this anchor covers, once each per run.
    ///
    /// Each call returns at once: the walk runs on the layer's worker (D-19, #49), and what it
    /// finds arrives through D-48's hop, with any condition it changed arriving as the host
    /// callback that refreshes the annunciator.
    private func fetchOnce(matching anchor: SiftId) {
        let unified = anchor.same(as: .zero)
        for account in Account.all(app: app) {
            guard unified || account.id.same(as: anchor) else { continue }
            guard synced.insert(account.name).inserted else { continue }
            _ = SiftText.withBytes(account.name) { ptr, len in
                sift_sync_account(UnsafeMutablePointer(app), ptr, len)
            }
        }
        sidebar.reload(app: app)
        refreshChrome()
    }

    func refreshAccounts() {
        sidebar.reload(app: app)
        refreshChrome()
    }

    /// An account's condition, or the status beside it, changed (#250): redraw the sidebar's
    /// status lines in place, leaving the selection and the list alone.
    func refreshAccountStatus() {
        sidebar.refreshStatus(app: app)
    }

    func windowWillClose(_ notification: Notification) {
        // Cancellation **first**, and it is synchronous: when it returns no delivery for
        // these observations can arrive, on any thread, ever. Tearing the views down first
        // would leave a delivery in flight with somewhere to land and nothing there.
        list.cancel()
        // FR-25: the window is gone and the process is not. The layer is told, so the actions
        // that need a window stop being offered — including through the tray, which is the
        // surface that is still there.
        if !quitting { _ = sift_set_window_present(UnsafeMutablePointer(app), 0) }
        // **The views go with the window, whoever keeps the window (#98).** AppKit holds a
        // closed window object past its close — `WindowHolders` says how, and ends it a second
        // later (#360) — and a window holds its content: the panes, the reader, the
        // body view and its WebKit content process. Detached on the next turn, once the close
        // has drawn its last frame, so what AppKit keeps is an empty window and nothing else.
        if let closing = window {
            DispatchQueue.main.async {
                closing.toolbar = nil
                closing.contentViewController = nil
            }
        }
        window = nil
        onClose?()
    }
}

// MARK: - The toolbar (#235)

extension MainWindowController: NSToolbarDelegate {
    fileprivate static let searchItem = NSToolbarItem.Identifier("net.justinchung.sift.search")
    /// FR-19's search status, directly before the field it describes (#263). Not a default
    /// item: it is inserted when a search has something to say and removed when it has not.
    fileprivate static let statusItem = NSToolbarItem.Identifier(
        "net.justinchung.sift.search-status")

    func toolbarDefaultItemIdentifiers(_ toolbar: NSToolbar) -> [NSToolbarItem.Identifier] {
        [.flexibleSpace, MainWindowController.searchItem]
    }

    func toolbarAllowedItemIdentifiers(_ toolbar: NSToolbar) -> [NSToolbarItem.Identifier] {
        [.flexibleSpace, MainWindowController.statusItem, MainWindowController.searchItem]
    }

    func toolbar(
        _ toolbar: NSToolbar, itemForItemIdentifier identifier: NSToolbarItem.Identifier,
        willBeInsertedIntoToolbar flag: Bool
    ) -> NSToolbarItem? {
        if identifier == MainWindowController.statusItem {
            let item = NSToolbarItem(itemIdentifier: identifier)
            item.view = searchStatus
            item.label = "Search Status"
            item.toolTip = "How the search was read, and what it could not look at"
            return item
        }
        guard identifier == MainWindowController.searchItem else { return nil }
        let item = NSSearchToolbarItem(itemIdentifier: identifier)
        // The window's one field, configured above — its target, its action, and searching
        // on Return rather than per keystroke all come with it.
        item.searchField = searchField
        // Asserted again after the hand-over, so nothing the item does to a field it adopts
        // turns FR-19's search-on-Return into a search per keystroke or drops the target.
        searchField.target = self
        searchField.action = #selector(runSearch)
        searchField.sendsSearchStringImmediately = false
        item.label = "Search"
        item.preferredWidthForSearchField = 320
        return item
    }
}
