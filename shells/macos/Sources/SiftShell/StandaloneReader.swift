import AppKit
import CSift

/// D-97's third window kind: one message, on its own.
///
/// **Its own reader, and therefore its own body view.** D-54 allows at most one body view per
/// window, and this is a window — so it gets one rather than borrowing the main window's. The
/// alternative, moving the main window's view here, would mean opening a message in a second
/// window silently emptied the first, which is a thing a user watches happen.
///
/// The document it opens is its own too, with its own D-28 token. Two windows showing two
/// messages share no address space, which is the property the token exists to hold — and it
/// holds across windows for the same reason it holds across navigations in one.
final class StandaloneReader: NSWindowController, NSWindowDelegate {
    private let reader = ReaderViewController()
    private let app: OpaquePointer
    /// The message this window shows — so a second activation of the same notification raises
    /// this window rather than opening another over the same message.
    let message: SiftId
    /// The application shell forgets this window when it closes (#358). Without it a reader the
    /// person closed by hand stayed in `standaloneReaders`, holding its body view and WebKit
    /// content process until the next L3 or quit.
    var onClose: (() -> Void)?

    init(app: OpaquePointer, row: MessageRow) {
        self.app = app
        self.message = row.id
        let window = NSWindow(
            contentRect: NSRect(x: 0, y: 0, width: 720, height: 860),
            styleMask: [.titled, .closable, .miniaturizable, .resizable],
            backing: .buffered, defer: false)
        window.title = row.subject.isEmpty ? "(no subject)" : row.subject
        window.isReleasedWhenClosed = false
        super.init(window: window)
        window.delegate = self
        window.contentViewController = reader
        window.setContentSize(NSSize(width: 720, height: 860))
        window.center()
        reader.show(row, app: app)
    }

    /// NFR-46 — **the reader goes with the window, whoever keeps the window** (#358).
    ///
    /// The same release `MainWindowController.windowWillClose` makes (#98): AppKit holds a
    /// closed window object past its close, and a window holds its content — here the whole
    /// of it is the reader, its body view and that view's WebKit content process. Detached on
    /// the next turn, once the close has drawn its last frame, so what AppKit keeps is an
    /// empty window. The delegate goes first, synchronously: the window outlives this
    /// controller once the shell forgets it, and must not call back into a freed one.
    func windowWillClose(_ notification: Notification) {
        if let closing = window {
            closing.delegate = nil
            DispatchQueue.main.async { closing.contentViewController = nil }
        }
        onClose?()
    }

    /// D-122 — an account a call was refused for is back; this window's reader asks again for
    /// a body whose open failed. Its body is otherwise queued, never refused (#258).
    func accountReturned(_ account: SiftId) {
        reader.accountReturned(account)
    }

    /// L2 — this window's body view goes now, and the window stays (#359).
    func closeBodyForMemory() {
        reader.closeBody(.memory)
    }

    /// `read.find-in-message` — FR-24, in this window's own reader (D-116).
    func findInMessage() {
        reader.beginFind()
    }

    /// `read.show-plain-text` — FR-9, in this window's own reader.
    func showPlainText() {
        reader.togglePlainText(app: app)
    }

    /// `read.show-raw-source` — FR-9 and D-126, in this window's own reader.
    func showRawSource() {
        reader.toggleRawSource(app: app)
    }

    /// `read.allow-remote-content-for-sender` — FR-8, in this window's own reader (#198).
    func allowRemoteContentForSender() {
        reader.allowRemoteContentForSender(app: app)
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { nil }
}

/// FR-33's per-message debug view, available in release builds behind a preference.
///
/// # What it is for
///
/// The pipeline makes decisions a user cannot see the reasons for: this alternative rather than
/// that one, this resource withheld under that rule, this link unwrapped from that wrapper.
/// When a message renders wrongly — or renders and should not have — this is the difference
/// between a bug report that says "it looked odd" and one that names the stage.
///
/// It is **preference-gated and off by default**, per D-101, and the gate is checked here
/// rather than in the menu so that a keyboard shortcut cannot reach past it.
final class MessageDebugWindow: NSWindowController {
    private let app: OpaquePointer
    private let text = NSTextView()

    init(app: OpaquePointer) {
        self.app = app
        let window = NSWindow(
            contentRect: NSRect(x: 0, y: 0, width: 760, height: 640),
            styleMask: [.titled, .closable, .miniaturizable, .resizable],
            backing: .buffered, defer: false)
        window.title = "Message Details"
        window.isReleasedWhenClosed = false
        super.init(window: window)

        text.isEditable = false
        text.font = .monospaced(.body)
        let scroll = NSScrollView()
        scroll.documentView = text
        scroll.hasVerticalScroller = true
        window.contentView = scroll
        window.center()
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { nil }

    /// Show what the pipeline did to one message.
    ///
    /// Opens its own document rather than reading the reader's: the reader's is revoked when
    /// its view navigates, and a debug window holding a revoked token would show a message the
    /// user has already moved on from — or nothing, with no way to tell which.
    func present(_ row: MessageRow) {
        // Asked, not waited for (#258): the window opens at once and fills when the layer
        // answers on the main loop. Retained for the request, and released by its one answer.
        text.string = "Loading\u{2026}"
        showWindow(nil)
        window?.makeKeyAndOrderFront(nil)
        let context = Unmanaged.passRetained(self).toOpaque()
        var ticket: UInt64 = 0
        let status = sift_request_document(
            UnsafeMutablePointer(app), row.id, 0, 0,
            { context, ticket, status, _, document in
                guard let context else { return }
                let me = Unmanaged<MessageDebugWindow>.fromOpaque(context).takeRetainedValue()
                me.opened(ticket: ticket, document: status == Ok ? document?.pointee : nil)
            },
            context, &ticket)
        guard status == Ok else {
            Unmanaged<MessageDebugWindow>.fromOpaque(context).release()
            text.string = "This message could not be rendered, so there is nothing to show."
            return
        }
        self.ticket = ticket
        self.row = row
    }

    /// The request `present` made, and the message it was for. An answer to any other ticket
    /// is for a message this window has moved on from, and its document is closed unread.
    private var ticket: UInt64?
    private var row: MessageRow?

    /// The answer to `present`, on the main loop.
    private func opened(ticket: UInt64, document: SiftDocument?) {
        guard ticket == self.ticket, let row else {
            if let document { close(SiftText.string(document.token)) }
            return
        }
        self.ticket = nil
        guard let document else {
            text.string = "This message could not be rendered, so there is nothing to show."
            return
        }
        let token = SiftText.string(document.token)
        var lines: [String] = [
            "subject   \(row.subject)",
            "from      \(row.sender)",
            "token     \(token)",
            "",
            "STAGES",
        ]
        lines.append(contentsOf: stages(token).map { "  \($0)" })

        lines.append("")
        lines.append("FETCHING POSITIONS — \(document.fetching_positions) found, \(document.blocked) withheld")
        var withheld = SiftRows_SiftWithheld()
        if SiftText.withBytes(token, { ptr, len in
            sift_document_withheld(UnsafeMutablePointer(app), ptr, len, &withheld) == Ok
        }), let ptr = withheld.ptr {
            for index in 0..<withheld.len {
                let row = ptr[index]
                lines.append(
                    "  \(SiftText.string(row.element))@\(SiftText.string(row.attribute))  "
                        + "\(SiftText.string(row.displayed))")
                // FR-33 item 4: a rule identifier next to every removal.
                lines.append("      rule: \(SiftText.string(row.rule))")
            }
        }

        lines.append("")
        lines.append("LINKS — displayed, resolved, and the wrapper each came from")
        var links = SiftRows_SiftLink()
        if SiftText.withBytes(token, { ptr, len in
            sift_document_links(UnsafeMutablePointer(app), ptr, len, &links) == Ok
        }), let ptr = links.ptr {
            for index in 0..<links.len {
                let link = ptr[index]
                lines.append("  shown     \(SiftText.string(link.displayed))")
                lines.append("  resolves  \(SiftText.string(link.target))")
                if link.wrapper.ptr != nil {
                    lines.append("  wrapper   \(SiftText.string(link.wrapper))")
                }
                if link.needs_a_mail_handler != 0 {
                    lines.append("  needs a mail handler; Sift will not send it")
                }
                lines.append("")
            }
        }

        lines.append("SANITIZED DOCUMENT")
        lines.append(SiftText.string(document.html))

        text.string = lines.joined(separator: "\n")
        // Closed as soon as it has been read from. The token is per document and revoked at
        // navigation, and holding one open here would keep an address space alive for a
        // message nobody is looking at.
        close(token)
    }

    private func close(_ token: String) {
        _ = SiftText.withBytes(token) { ptr, len in
            sift_close_document(UnsafeMutablePointer(app), ptr, len)
        }
    }

    private func stages(_ token: String) -> [String] {
        var rows = SiftRows_SiftStr()
        guard SiftText.withBytes(token, { ptr, len in
            sift_document_stages(UnsafeMutablePointer(app), ptr, len, &rows) == Ok
        }), let ptr = rows.ptr else { return [] }
        return (0..<rows.len).map { SiftText.string(ptr[$0]) }
    }
}
