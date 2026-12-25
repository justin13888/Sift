import AppKit
import CSift

/// FR-34's runtime panel, and the reason it is not a developer toy.
///
/// **This is the surface that makes the read-only posture checkable.** An account Sift is only
/// watching accumulates triage in the queue and sends none of it, and being able to open this,
/// see every intent sitting at `Pending`, and count them is the difference between a user being
/// *told* nothing was sent and being able to see it. That is the whole reason the first run
/// against a real mailbox is something a person can watch rather than something they have to
/// trust.
///
/// It refreshes on demand rather than on a timer. A resident process that polls its own state
/// to draw a panel nobody is looking at is exactly the idle wakeup NFR-11 counts.
final class RuntimePanel: NSWindowController {
    private let app: OpaquePointer
    /// **Chosen, not typed.** This was a free-text field, because nothing across the boundary
    /// said what the accounts were called — so the one surface that exists to show a person
    /// their queue asked them to guess its name first.
    private let accountPicker = NSPopUpButton(frame: .zero, pullsDown: false)
    private var accounts: [Account] = []
    /// The one control that changes what Sift may do to a mailbox.
    ///
    /// **It lives here rather than in Settings, and rather than in the action register.** This
    /// is the surface that shows the queue, and authorizing writes is only meaningful beside
    /// the thing it releases — a person turns it on because they have looked at what is
    /// waiting and are satisfied nothing was sent. D-98's action set has no entry for it and
    /// does not grow one: this is a posture, not a gesture.
    private let writesToggle = NSButton(
        checkboxWithTitle: "Sift may change this mailbox", target: nil, action: nil)
    private let sendButton = NSButton(title: "Send Queued Changes", target: nil, action: nil)
    private let queue = QueueList()
    private let memoryTable = NSTextView()
    private let summary = NSTextField(labelWithString: "")
    /// NFR-55's log against its budget, whether a D-114 report is waiting, and Q-20's answer
    /// for this process — including the half of it Sift cannot change.
    private let diagnostics = NSTextField(wrappingLabelWithString: "")

    init(app: OpaquePointer) {
        self.app = app
        let window = NSWindow(
            contentRect: NSRect(x: 0, y: 0, width: 720, height: 780),
            styleMask: [.titled, .closable, .miniaturizable, .resizable],
            backing: .buffered, defer: false)
        window.title = "Runtime"
        window.isReleasedWhenClosed = false
        super.init(window: window)
        window.contentView = build()
        window.center()
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { nil }

    private func build() -> NSView {
        accountPicker.target = self
        accountPicker.action = #selector(refresh)
        accountPicker.setAccessibilityLabel("Account")
        accountPicker.toolTip = "The account whose queue and posture are shown"

        let refreshButton = NSButton(title: "Refresh", target: self, action: #selector(refresh))
        refreshButton.bezelStyle = .rounded
        refreshButton.toolTip = "Read the queue, the memory and the diagnostics again"

        writesToggle.target = self
        writesToggle.action = #selector(setWrites)
        sendButton.bezelStyle = .rounded
        sendButton.target = self
        sendButton.action = #selector(send)
        sendButton.toolTip = "Send this account's queued changes to its server now"
        writesToggle.toolTip = "Allow Sift to apply queued changes to this mailbox"
        connectQueue()
        memoryTable.setAccessibilityLabel("Live bytes, by subsystem")

        summary.font = .preferredFont(forTextStyle: .callout)
        summary.lineBreakMode = .byWordWrapping
        summary.preferredMaxLayoutWidth = 660

        let controls = NSStackView(views: [accountPicker, refreshButton])
        controls.orientation = .horizontal
        controls.spacing = 10
        accountPicker.widthAnchor.constraint(equalToConstant: 220).isActive = true

        let posture = NSStackView(views: [writesToggle, sendButton])
        posture.orientation = .horizontal
        posture.spacing = 14

        let actions = NSStackView(views: [queue.retryButton, queue.dismissButton])
        actions.orientation = .horizontal
        actions.spacing = 10

        diagnostics.font = .preferredFont(forTextStyle: .callout)
        diagnostics.preferredMaxLayoutWidth = 660
        let reveal = NSButton(
            title: "Show Diagnostics in Finder", target: self, action: #selector(showDiagnostics))
        reveal.bezelStyle = .rounded
        reveal.toolTip = "Open the folder that holds the diagnostic log and reports"

        let stack = NSStackView(views: [
            controls,
            summary,
            posture,
            heading("The mutation queue"),
            bordered(queue.table),
            queue.remedy,
            actions,
            heading("Live bytes, by subsystem"),
            scrolling(memoryTable),
            heading("Diagnostics"),
            diagnostics,
            reveal,
        ])
        stack.orientation = .vertical
        stack.alignment = .leading
        stack.spacing = 10
        stack.edgeInsets = NSEdgeInsets(top: 16, left: 18, bottom: 16, right: 18)
        stack.translatesAutoresizingMaskIntoConstraints = false

        let container = NSView()
        container.addSubview(stack)
        NSLayoutConstraint.activate([
            stack.topAnchor.constraint(equalTo: container.topAnchor),
            stack.leadingAnchor.constraint(equalTo: container.leadingAnchor),
            stack.trailingAnchor.constraint(equalTo: container.trailingAnchor),
            stack.bottomAnchor.constraint(equalTo: container.bottomAnchor),
        ])
        return container
    }

    private func heading(_ text: String) -> NSTextField {
        let label = NSTextField(labelWithString: text)
        label.font = .preferredFont(forTextStyle: .headline)
        return label
    }

    private func scrolling(_ view: NSTextView) -> NSScrollView {
        view.isEditable = false
        view.font = .monospaced(.subheadline)
        return bordered(view)
    }

    private func bordered(_ view: NSView) -> NSScrollView {
        let scroll = NSScrollView()
        scroll.documentView = view
        scroll.hasVerticalScroller = true
        scroll.borderType = .bezelBorder
        scroll.translatesAutoresizingMaskIntoConstraints = false
        scroll.heightAnchor.constraint(greaterThanOrEqualToConstant: 200).isActive = true
        scroll.widthAnchor.constraint(equalToConstant: 660).isActive = true
        return scroll
    }

    func present() {
        refresh()
        showWindow(nil)
        window?.makeKeyAndOrderFront(nil)
    }

    /// Refill the picker from the layer, holding whatever was chosen.
    private func reloadAccounts() {
        let chosen = selected()?.name
        accounts = Account.all(app: app)
        accountPicker.removeAllItems()
        accountPicker.addItems(withTitles: accounts.map(\.name))
        if let chosen, let index = accounts.firstIndex(where: { $0.name == chosen }) {
            accountPicker.selectItem(at: index)
        }
    }

    private func selected() -> Account? {
        let index = accountPicker.indexOfSelectedItem
        guard index >= 0, index < accounts.count else { return nil }
        return accounts[index]
    }

    @objc private func showDiagnostics() {
        Diagnostics.reveal()
    }

    /// What the diagnostics directory holds, in sentences. Read from disk on refresh, like the
    /// rest of this panel, rather than watched.
    private func diagnosticsSentence() -> String {
        let bytes = ByteCountFormatter.string(
            fromByteCount: Diagnostics.logBytes(), countStyle: .file)
        let budget = ByteCountFormatter.string(
            fromByteCount: Diagnostics.logBudgetBytes, countStyle: .file)
        let report =
            Diagnostics.reportExists
            ? "A crash report from an earlier run is waiting."
            : "There is no crash report."
        return [
            "The diagnostic log holds \(bytes) of its \(budget) budget, and keeps nothing longer "
                + "than \(Diagnostics.logRetentionDays) days. It records no mail, addresses, "
                + "subjects or passwords.",
            report,
            Diagnostics.coreDumpSentence,
            Diagnostics.platformReporterSentence,
        ].joined(separator: "\n")
    }

    @objc private func refresh() {
        memoryTable.string = memory()
        diagnostics.stringValue = diagnosticsSentence()
        reloadAccounts()
        guard let chosen = selected() else {
            queue.show([], of: nil)
            summary.stringValue = "There are no accounts yet."
            writesToggle.isEnabled = false
            sendButton.isEnabled = false
            return
        }
        writesToggle.isEnabled = true
        writesToggle.state = chosen.writesEnabled ? .on : .off
        // Nothing to send is not a fault, and neither is an account that may not send. Both
        // are states the user can see and change, so the control says which by being off
        // rather than by an alert appearing when it is pressed.
        sendButton.isEnabled = chosen.writesEnabled
        let account = chosen.name
        var rows = SiftRows_SiftQueued()
        let ok = SiftText.withBytes(account) { ptr, len in
            sift_queue(UnsafeMutablePointer(app), ptr, len, &rows) == Ok
        }
        guard ok, let ptr = rows.ptr else {
            queue.show([], of: nil)
            summary.stringValue = "No account named \"\(account)\"."
            return
        }
        queue.show((0..<rows.len).map { QueuedChange(ptr[$0]) }, of: account)

        // The sentence a person opens this window to read.
        summary.stringValue = QueueWords.summary(queue.changes.map(\.state))
    }

    /// Authorize, or withdraw authorization for, writes to the chosen account.
    @objc private func setWrites(_ sender: NSButton) {
        guard let chosen = selected() else { return }
        let enabled: UInt8 = sender.state == .on ? 1 : 0
        let ok = SiftText.withBytes(chosen.name) { ptr, len in
            sift_set_writes_enabled(UnsafeMutablePointer(app), ptr, len, enabled) == Ok
        }
        // A refusal is redrawn rather than reported: the layer holds the posture, and putting
        // the control back where the layer says it is says so more clearly than an alert.
        if !ok { NSSound.beep() }
        refresh()
    }

    /// The flush asked for and not yet answered (#262). An answer to any other ticket is for
    /// a flush this panel has stopped waiting for.
    private var flushing: UInt64?

    /// Send what is queued for the chosen account, once.
    ///
    /// **Asked, not made** (#262). The flush is a provider round trip, so it runs on the
    /// layer's worker and this returns at once; the answer arrives through the callback on a
    /// later turn of the loop. The panel is retained for the request and released by the one
    /// answer the layer guarantees it.
    @objc private func send() {
        guard let chosen = selected() else { return }
        let context = Unmanaged.passRetained(self).toOpaque()
        var ticket: UInt64 = 0
        let status = SiftText.withBytes(chosen.name) { ptr, len in
            sift_request_flush(
                UnsafeMutablePointer(app), ptr, len,
                { context, ticket, status, flushed in
                    guard let context else { return }
                    let me = Unmanaged<RuntimePanel>.fromOpaque(context).takeRetainedValue()
                    // **Receive, record, return** — D-48. The counts are the callback's alone,
                    // so they are copied out here.
                    me.flushed(ticket: ticket, status: status, flushed: flushed?.pointee)
                },
                context, &ticket)
        }
        guard status == Ok else {
            Unmanaged<RuntimePanel>.fromOpaque(context).release()
            summary.stringValue = "Sift could not send anything for this account."
            return
        }
        flushing = ticket
        sendButton.isEnabled = false
        summary.stringValue = "Sending…"
    }

    /// The answer to `send`, on the main loop.
    private func flushed(ticket: UInt64, status: SiftStatus, flushed: SiftFlush?) {
        guard ticket == flushing else { return }
        flushing = nil
        refresh()
        guard status == Ok, let flushed else {
            // D-122: another job had the account's connection, and the flush did not queue a
            // second conversation behind it.
            summary.stringValue = status == Busy
                ? "This account is syncing. Nothing was sent; try again when it finishes."
                : "Sift could not send anything for this account."
            return
        }
        // D-56: the layer returns counts and identified states, and every word here is this
        // shell's. Said after the refresh so it is not overwritten by it.
        summary.stringValue = sentence(flushed)
    }

    /// What a flush did, in a sentence a person reads rather than a row of counters.
    private func sentence(_ flushed: SiftFlush) -> String {
        guard flushed.authorized != 0 else {
            return "Nothing was sent — this mailbox is only being watched. "
                + "\(flushed.held) change(s) are held, and they stay held until you say so."
        }
        var text = "\(flushed.issued) sent: \(flushed.applied) applied"
        if flushed.refused > 0 { text += ", \(flushed.refused) refused by the provider" }
        if flushed.deferred > 0 { text += ", \(flushed.deferred) to try again" }
        if flushed.reconciling > 0 {
            text += ", \(flushed.reconciling) sent with no answer back yet"
        }
        if flushed.quarantined > 0 {
            text += ", \(flushed.quarantined) held for a capability this build does not have"
        }
        text += ". \(flushed.queued) still queued."
        if flushed.failed != 0 {
            text += " The last attempt did not finish; what is still queued is safe."
        }
        return text
    }

    private func memory() -> String {
        var rows = SiftRows_SiftSubsystemBytes()
        guard sift_memory(UnsafeMutablePointer(app), &rows) == Ok, let ptr = rows.ptr else {
            return "unavailable"
        }
        var lines: [String] = []
        for index in 0..<rows.len {
            let row = ptr[index]
            lines.append(
                String(
                    format: "%-16@ %12lld",
                    SiftText.string(row.name) as NSString, row.live_bytes))
        }
        return lines.joined(separator: "\n") + "\n\n" + caches()
    }

    /// FR-34's *every cache's statistics*: what each one holds, against the budget it declared.
    private func caches() -> String {
        var rows = SiftRows_SiftCache()
        guard sift_caches(UnsafeMutablePointer(app), &rows) == Ok, let ptr = rows.ptr else {
            return "caches unavailable"
        }
        var lines = ["Declared caches: live bytes, budget, hits, misses, evicted"]
        for index in 0..<rows.len {
            let row = ptr[index]
            lines.append(
                String(
                    format: "%-16@ %12llu %12llu %8llu %8llu %8llu",
                    SiftText.string(row.name) as NSString, row.live_bytes, row.budget_bytes,
                    row.hits, row.misses, row.evictions))
        }
        return lines.joined(separator: "\n")
    }
}

extension QueuedChange {
    init(_ row: SiftQueued) {
        self.init(
            key: row.id.key, message: row.message.key, intent: SiftText.string(row.intent),
            state: SiftText.string(row.state), sequence: row.sequence, attempts: row.attempts,
            canRetry: row.can_retry != 0)
    }
}

// #406 — what a person decided about a stopped change, put to the layer.
extension RuntimePanel {
    private func connectQueue() {
        queue.retry = { [app] account, change, confirmed in
            guard let id = SiftId(key: change.key) else { return false }
            return SiftText.withBytes(account) { ptr, len in
                sift_retry_intent(UnsafeMutablePointer(app), ptr, len, id, confirmed ? 1 : 0) == Ok
            }
        }
        queue.dismiss = { [app] account, change in
            guard let id = SiftId(key: change.key) else { return false }
            return SiftText.withBytes(account) { ptr, len in
                sift_dismiss_intent(UnsafeMutablePointer(app), ptr, len, id) == Ok
            }
        }
        queue.acted = { [weak self] said in
            guard let self else { return }
            refresh()
            summary.stringValue = said + " " + summary.stringValue
            announce(said, from: queue.table)
        }
    }
}
