import AppKit
import CSift

/// D-97's reader: the envelope in native chrome, the body in its own hardened document.
///
/// **The chrome is native and the body is not, and that split is the security boundary.** The
/// blocked-content count, the sender, the date and every affordance are drawn here, where a
/// sender cannot reach them. D-3's body view holds only what the message said, in a document
/// with no network capability, no script and no persistent storage.
///
/// A control drawn *inside* the body would be one a sender could counterfeit — which is why
/// the resource broker requires every affordance be native, and why "12 images not loaded" is
/// a label in this file rather than markup in that one.
final class ReaderViewController: NSViewController {
    private let sender = NSTextField(labelWithString: "")
    private let subject = NSTextField(labelWithString: "")
    private let received = NSTextField(labelWithString: "")
    private let failure = NSTextField(labelWithString: "")
    /// D-39's state, in place of a body Sift cannot read. The words are this shell's: the
    /// layer says only which state and which scheme (D-56).
    private let sealedNotice = NSTextField(wrappingLabelWithString: "")
    private let unsubscribe = NSButton()
    private let blockedBar = BlockedContentBar(frame: .zero)
    private let attachments = AttachmentBar(frame: .zero)
    private let empty = NSTextField(labelWithString: "No message selected")
    private let body = BodyView(frame: .zero)
    /// FR-9's plain-text view, in place of the body when asked for. **A native text view, never
    /// the body view**: the text crosses the boundary as inert text and is drawn as text, so it
    /// reaches no engine, runs nothing and fetches nothing — N-1 and the no-script rule hold
    /// by construction rather than by escaping.
    private let plainScroll = NSTextView.scrollableTextView()
    private var plainText: NSTextView { plainScroll.documentView as! NSTextView }
    /// FR-24's find-in-message, as native chrome above the body — D-116. Hidden until asked
    /// for, and hidden again with every new message: a find is about one message.
    private let findField = NSSearchField()
    private let findReport = NSTextField(labelWithString: "")
    private let findDone = NSButton()
    private lazy var findBar = NSStackView(views: [findField, findReport, findDone])
    /// This document's links, copied out of the layer while the document is open.
    ///
    /// Copied rather than read at click time because the rows borrow from the document, and
    /// the document can be revoked between the render and the click. A dangling read is not a
    /// risk worth taking to save four strings.
    private var links: [Link] = []

    /// One navigation target, as FR-30 requires it be shown.
    private struct Link {
        /// Punycode-decoded and bidi-stripped **by the layer**. The shell does not have its
        /// own opinion about how a URL reads: one implementation of that rule, below the
        /// boundary, where it is asserted by test.
        let displayed: String
        let target: String
        let wrapper: String?
        let needsAMailHandler: Bool

        /// What the document's markup says, which is the wrapper where there was one.
        var asWritten: String { wrapper ?? target }
    }

    override func loadView() {
        subject.font = .preferredFont(forTextStyle: .title2)
        subject.lineBreakMode = .byTruncatingTail
        sender.font = .preferredFont(forTextStyle: .body)
        sender.textColor = .secondaryLabelColor
        received.font = .preferredFont(forTextStyle: .caption1)
        received.textColor = .secondaryLabelColor
        failure.font = .preferredFont(forTextStyle: .caption1)
        failure.textColor = .secondaryLabelColor

        unsubscribe.bezelStyle = .rounded
        unsubscribe.controlSize = .small
        unsubscribe.target = self
        unsubscribe.action = #selector(tapUnsubscribe)
        unsubscribe.isHidden = true
        empty.font = .preferredFont(forTextStyle: .title3)
        empty.textColor = .tertiaryLabelColor
        sealedNotice.font = .preferredFont(forTextStyle: .body)
        sealedNotice.textColor = .secondaryLabelColor
        sealedNotice.translatesAutoresizingMaskIntoConstraints = false
        sealedNotice.isHidden = true

        // Read-only, plain, and with nothing detected: a link the view turned clickable would
        // be a navigation that skipped FR-30's confirmation, and data detectors read the text
        // for things to act on, which is the body view's job and not this one's.
        plainText.isEditable = false
        plainText.isSelectable = true
        plainText.isRichText = false
        plainText.importsGraphics = false
        plainText.isAutomaticLinkDetectionEnabled = false
        plainText.isAutomaticDataDetectionEnabled = false
        plainText.usesFindBar = true
        plainText.font = .monospacedSystemFont(
            ofSize: NSFont.systemFontSize, weight: .regular)
        plainText.textColor = .labelColor
        plainText.drawsBackground = false
        plainText.textContainerInset = NSSize(width: 20, height: 16)
        plainText.setAccessibilityLabel("Message as plain text")
        plainScroll.drawsBackground = false
        plainScroll.translatesAutoresizingMaskIntoConstraints = false
        plainScroll.isHidden = true

        let header = NSStackView(views: [subject, sender, received, failure, unsubscribe])
        header.orientation = .vertical
        header.alignment = .leading
        header.spacing = 6
        header.translatesAutoresizingMaskIntoConstraints = false
        header.edgeInsets = NSEdgeInsets(top: 20, left: 24, bottom: 20, right: 24)

        // Find is a native field, never markup: a find control drawn inside the body would be
        // one a sender could counterfeit. Return finds the next match and Shift-Return the
        // previous one; Escape closes the bar and hands the keyboard back to where it was.
        findField.placeholderString = "Find in Message"
        findField.sendsWholeSearchString = true
        findField.delegate = self
        findField.setAccessibilityLabel("Find in message")
        findField.widthAnchor.constraint(greaterThanOrEqualToConstant: 220).isActive = true
        findReport.font = .preferredFont(forTextStyle: .caption1)
        findReport.textColor = .secondaryLabelColor
        findDone.title = "Done"
        findDone.bezelStyle = .rounded
        findDone.controlSize = .small
        findDone.target = self
        findDone.action = #selector(endFind)
        findBar.orientation = .horizontal
        findBar.spacing = 8
        findBar.edgeInsets = NSEdgeInsets(top: 6, left: 24, bottom: 6, right: 24)
        findBar.translatesAutoresizingMaskIntoConstraints = false
        findBar.isHidden = true

        // The order is the security argument made visible: chrome, then what was withheld,
        // then the body, then what is attached. Everything a sender wrote is in the one band
        // in the middle, and every control is outside it.
        blockedBar.translatesAutoresizingMaskIntoConstraints = false
        attachments.translatesAutoresizingMaskIntoConstraints = false
        body.translatesAutoresizingMaskIntoConstraints = false

        let column = NSStackView(views: [
            header, blockedBar, findBar, sealedNotice, body, plainScroll, attachments,
        ])
        column.orientation = .vertical
        column.alignment = .leading
        column.spacing = 0
        column.translatesAutoresizingMaskIntoConstraints = false
        column.setHuggingPriority(.defaultLow, for: .vertical)
        // The body takes what is left; the bars take what they need.
        column.setVisibilityPriority(.mustHold, for: body)
        column.setVisibilityPriority(.mustHold, for: plainScroll)

        let container = NSView()
        container.addSubview(column)
        empty.translatesAutoresizingMaskIntoConstraints = false
        container.addSubview(empty)

        NSLayoutConstraint.activate([
            // The safe area, not the edge: the main window's content runs under its unified
            // toolbar (#235), and the envelope drawn beneath the toolbar could not be read.
            // In a window with no toolbar the safe area is the edge.
            column.topAnchor.constraint(equalTo: container.safeAreaLayoutGuide.topAnchor),
            column.leadingAnchor.constraint(equalTo: container.leadingAnchor),
            column.trailingAnchor.constraint(equalTo: container.trailingAnchor),
            column.bottomAnchor.constraint(equalTo: container.bottomAnchor),
            header.widthAnchor.constraint(equalTo: column.widthAnchor),
            blockedBar.widthAnchor.constraint(equalTo: column.widthAnchor),
            findBar.widthAnchor.constraint(equalTo: column.widthAnchor),
            sealedNotice.leadingAnchor.constraint(equalTo: column.leadingAnchor, constant: 24),
            sealedNotice.trailingAnchor.constraint(equalTo: column.trailingAnchor, constant: -24),
            attachments.widthAnchor.constraint(equalTo: column.widthAnchor),
            body.widthAnchor.constraint(equalTo: column.widthAnchor),
            plainScroll.widthAnchor.constraint(equalTo: column.widthAnchor),
            empty.centerXAnchor.constraint(equalTo: container.centerXAnchor),
            empty.centerYAnchor.constraint(equalTo: container.centerYAnchor),
        ])

        // FR-30: a link is never followed to find out where it goes — following a wrapper is
        // itself the tracking event. The destination shown is the one the document declared.
        body.onLink = { [weak self] url in self?.confirmOpen(url) }
        // The UI shell: the system's increased-contrast preference raises the threshold the
        // transform repairs toward, and it can change while a message is open. Posted on the
        // workspace's own centre rather than the default one. Selector-based, so the centre
        // drops it when this controller goes.
        NSWorkspace.shared.notificationCenter.addObserver(
            self, selector: #selector(displayOptionsChanged),
            name: NSWorkspace.accessibilityDisplayOptionsDidChangeNotification, object: nil)
        view = container
        // **Not `show(nil:)`.** `show` reads `view`, and reading `view` is what runs this
        // method — so a `show(nil:)` here runs *after* the `show(row:)` that triggered the
        // load and wipes the message that was just drawn. The reader then says "No message
        // selected" about a row the list has selected. Setting the state directly is the
        // whole fix, and `show` calls `loadViewIfNeeded()` so the ordering cannot recur.
        showNothing()
    }

    /// The empty state, which is a *stated* one rather than a blank pane — a blank pane is
    /// indistinguishable from something that failed to draw.
    private func showNothing() {
        body.clear()
        subject.isHidden = true
        sender.isHidden = true
        received.isHidden = true
        failure.isHidden = true
        sealedNotice.isHidden = true
        unsubscribe.isHidden = true
        blockedBar.isHidden = true
        attachments.isHidden = true
        body.isHidden = true
        hidePlainText()
        empty.isHidden = false
        links = []
        closeFindBar()
    }

    /// `read.find-in-message` — FR-24's keyboard route to finding text in the open message.
    ///
    /// Shows the bar and gives it the keyboard. Invoked again while the bar is open, it selects
    /// the query so a new one can be typed over it, which is what the platform's own find does.
    func beginFind() {
        _ = view
        // The plain-text view finds with the text system's own bar: the text is native, so
        // the platform's find applies to it directly and the body's bar has nothing to search.
        if !plainScroll.isHidden {
            view.window?.makeFirstResponder(plainText)
            let show = NSMenuItem()
            show.tag = NSTextFinder.Action.showFindInterface.rawValue
            plainText.performTextFinderAction(show)
            return
        }
        guard showing != nil, !body.isHidden else {
            NSSound.beep()
            return
        }
        // Remembered only when the bar opens: a second ⌘F while it is open would otherwise
        // remember the find field itself, and closing would hand the keyboard straight back
        // to the bar it just hid.
        if findBar.isHidden {
            findReturn = ReaderViewController.owner(of: view.window?.firstResponder)
        }
        findBar.isHidden = false
        view.window?.makeFirstResponder(findField)
        findField.currentEditor()?.selectAll(nil)
    }

    /// Where the keyboard was before the find bar took it, so closing the bar returns it there.
    /// Weak, because a find is not a reason to keep a view alive.
    private weak var findReturn: NSResponder?

    /// The view that takes the keyboard when the reader is focused — the body, which accepts
    /// it, rather than this controller's container, which refuses it. `nil` while no message
    /// is shown: there is nothing in the reader to put the keyboard on.
    var focusTarget: NSView? {
        _ = view
        if !plainScroll.isHidden { return plainText }
        return body.isHidden ? nil : body.keyboardTarget
    }

    /// The responder a first responder stands for. A text field being edited is first
    /// responder through the window's shared field editor, and the field editor belongs to
    /// whichever field is edited next — the field is what has to be given the keyboard back.
    private static func owner(of responder: NSResponder?) -> NSResponder? {
        if let editor = responder as? NSTextView, editor.isFieldEditor,
            let field = editor.delegate as? NSResponder
        {
            return field
        }
        return responder
    }

    /// Find the query again, forwards or backwards, reporting only whether there was a match —
    /// the engine's find answers that and not a count.
    private func findAgain(backwards: Bool) {
        let query = findField.stringValue
        guard !query.isEmpty else {
            findReport.stringValue = ""
            return
        }
        body.find(query, backwards: backwards) { [weak self] found in
            // A later query may have been typed while this one was answered; the report is
            // about what the field says now or it is about nothing.
            guard let self, self.findField.stringValue == query else { return }
            self.findReport.stringValue = found ? "" : "Not found"
            if !found {
                NSAccessibility.post(
                    element: self.findReport, notification: .announcementRequested,
                    userInfo: [.announcement: "Not found", .priority: NSAccessibilityPriorityLevel.high.rawValue])
            }
        }
    }

    @objc private func endFind() {
        closeFindBar()
    }

    /// Hide the bar, and where it had the keyboard, hand the keyboard back rather than leave
    /// it in a hidden field or with the window (FR-24).
    ///
    /// It goes to whatever had it before the bar opened, where that is still an on-screen view
    /// that takes it; otherwise to the body. **Not to this controller's view**, a plain
    /// container that refuses first responder, so the window would take the keyboard and
    /// nothing a person could see would have it. A bar closed while the keyboard is elsewhere —
    /// Done clicked after focusing the list, or the message changing under a list selection —
    /// leaves the keyboard where it is.
    private func closeFindBar() {
        let hadKeyboard = !findBar.isHidden && findBarHasKeyboard
        findBar.isHidden = true
        findReport.stringValue = ""
        let back = findReturn
        findReturn = nil
        guard hadKeyboard, let window = view.window else { return }
        if let back = back as? NSView, back.window === window, !back.isHiddenOrHasHiddenAncestor,
            back.acceptsFirstResponder, window.makeFirstResponder(back)
        {
            return
        }
        // With no message there is nothing to give it to, and the window holding it is still
        // better than a hidden field that would go on taking keystrokes.
        window.makeFirstResponder(focusTarget)
    }

    /// Whether the keyboard is in the find bar — in the field, through the field editor, or on
    /// Done under full keyboard access.
    private var findBarHasKeyboard: Bool {
        guard let view = ReaderViewController.owner(of: view.window?.firstResponder) as? NSView
        else { return false }
        return view.isDescendant(of: findBar)
    }

    /// FR-31's transform, per message. **Off by default and per message**, because a transform
    /// applied over a message a sender already styled is how a readable message becomes
    /// unreadable — which is why D-101 ships the installation default off and why this is a
    /// gesture rather than a mode.
    private var dark = false
    /// What is on screen, so the transform can be applied without asking the list again.
    private var showing: MessageRow?

    /// Re-render the open message with the transform flipped.
    func toggleDarkTransform(app: OpaquePointer?) {
        dark.toggle()
        render(showing, app: app)
    }

    /// FR-9's plain-text view, per message, like the transform: a different message opens
    /// rendered, because carrying the choice into the next one would make it a mode.
    private var plain = false

    /// `read.show-plain-text` — show the open message as plain text, or back as rendered.
    ///
    /// The document is opened again either way, so the text and the rendering always describe
    /// the same open, and the token on screen is the one the view was drawn from.
    ///
    /// Where no plain view can be drawn — a sealed message, a body that failed to render, a
    /// layer that refused the text — `show` puts `plain` back to false, and the request beeps
    /// as it does with no message open: a shortcut that silently changes nothing on screen
    /// would also leave the next press meaning the opposite of what it says.
    func togglePlainText(app: OpaquePointer?) {
        _ = view
        guard showing != nil else {
            NSSound.beep()
            return
        }
        let wanted = !plain
        plain = wanted
        // One text view serves both, so asking for one view leaves the other.
        if wanted { raw = false }
        closeFindBar()
        render(showing, app: app)
        if wanted && !plain {
            NSSound.beep()
        }
    }

    /// FR-9's raw source view, per message like the plain-text view.
    private var raw = false

    /// The message whose source the text view holds now, `nil` whenever it holds anything
    /// else or nothing. A `render` of that same message with `raw` still on — a change of
    /// display options (a list delivery no longer renders at all) — keeps the text drawn rather
    /// than fetching it again: D-126 fetches a source only when the person asks for it, and a
    /// re-selection nobody made is not asking. Cleared by every path that empties or replaces
    /// the text, so the next request a person makes fetches afresh.
    private var sourceShown: SiftId?

    /// `read.show-raw-source` — show the open message's whole source, or back as rendered.
    ///
    /// The source is fetched by message each time it is asked for (D-126) and kept nowhere but
    /// the text view, so a sealed message has a source like any other. The document is opened
    /// again either way, as for the plain-text view, so the token on screen is the one the
    /// view was drawn under and the open message the menu acts on stays open.
    ///
    /// Where no source can be shown — the provider has no whole-message form, the source is
    /// past L-36, the fetch failed, or the body itself failed to open — `show` puts `raw`
    /// back to false and the request beeps, for the reason the plain-text toggle does.
    func toggleRawSource(app: OpaquePointer?) {
        _ = view
        guard showing != nil else {
            NSSound.beep()
            return
        }
        let wanted = !raw
        raw = wanted
        if wanted { plain = false }
        closeFindBar()
        render(showing, app: app)
        if wanted && !raw {
            NSSound.beep()
        }
    }

    /// The text view in place of the body, holding `text` and named for what it holds.
    private func showText(_ text: String, label: String) {
        sourceShown = nil
        body.isHidden = true
        plainText.string = text
        plainText.setAccessibilityLabel(label)
        plainScroll.isHidden = false
        plainText.scrollToBeginningOfDocument(nil)
    }

    /// A message's whole source, as `sift_message_source` hands it over, copied out of the
    /// layer's one slot at once. `nil` where the layer refused.
    private static func messageSource(app: OpaquePointer, message: SiftId) -> String? {
        var text = SiftStr()
        guard sift_message_source(UnsafeMutablePointer(app), message, &text) == Ok else {
            return nil
        }
        return ReaderViewController.string(text)
    }

    /// Put the rendered view back, emptying the text so nothing of a message outlives it.
    private func hidePlainText() {
        sourceShown = nil
        plainScroll.isHidden = true
        plainText.string = ""
    }

    /// The open document's text, as `sift_document_text` hands it over. `nil` where the layer
    /// refused, which a revoked token is the only way to cause.
    private static func documentText(app: OpaquePointer, token: String) -> String? {
        var text = SiftStr()
        let ok = SiftText.withBytes(token) { ptr, len in
            sift_document_text(UnsafeMutablePointer(app), ptr, len, &text) == Ok
        }
        return ok ? ReaderViewController.string(text) : nil
    }

    /// The system's increased-contrast preference, read at every open rather than cached, so
    /// a document always reflects the setting as it was when it was rendered.
    private static var increasedContrast: Bool {
        NSWorkspace.shared.accessibilityDisplayShouldIncreaseContrast
    }

    /// The layer the document on screen was opened against, so a change of display options
    /// can open it again without the caller that showed it. Cleared with the document.
    private var openApp: OpaquePointer?
    /// The increased-contrast preference the document on screen was opened with. The
    /// notification fires for every display option (reduce motion, reduce transparency,
    /// invert colours), and only a change to this one alters what the transform renders.
    private var openContrast: Bool?

    /// Re-open the message on screen when the display options change, where the preference
    /// has anything to act on: it only moves the transform's threshold, so with the transform
    /// off, or with the preference unchanged since the open, the document would render byte
    /// for byte the same and re-opening would only mint a token and redraw.
    @objc private func displayOptionsChanged(_: Notification) {
        guard dark, let app = openApp, let row = showing,
              openContrast != ReaderViewController.increasedContrast else { return }
        render(row, app: app)
    }

    /// FR-8 — the user accepted the withheld content, once or for this sender.
    ///
    /// **Re-rendering is the whole of the effect**, and it is deliberate rather than lazy: the
    /// document is opened again, so the layer decides afresh what may be fetched and the bar
    /// redraws from what it now says. Reaching into the open view to unblock things would put
    /// a second copy of the policy on this side of the boundary, where it could disagree with
    /// the first.
    private func allowRemoteContent(durable: Bool, app: OpaquePointer?) {
        guard let app, let token = openToken else { return }
        let ok = SiftText.withBytes(token) { ptr, len in
            sift_allow_remote_content(UnsafeMutablePointer(app), ptr, len, durable ? 1 : 0) == Ok
        }
        guard ok else {
            // The layer refused — a revoked token, or a sender nothing authenticated. Saying
            // nothing would leave a button that visibly does nothing, which is the defect
            // this method exists to fix arriving by a different door.
            NSSound.beep()
            return
        }
        render(showing, app: app)
    }

    /// `read.allow-remote-content-for-sender` — the bar's *Always Load From This Sender*,
    /// from the menu and the palette (#198). The same call, so the two cannot disagree; the
    /// layer offers the action only where the open sender is attested, and refuses it anyway
    /// where it is not.
    func allowRemoteContentForSender(app: OpaquePointer?) {
        _ = view
        guard openToken != nil else {
            NSSound.beep()
            return
        }
        allowRemoteContent(durable: true, app: app)
    }

    /// The token of the document on screen, for the consent calls above.
    private var openToken: String?

    /// D-122 — `account` is back from the job a call was refused for (#233). A message of that
    /// account whose body could not be opened is asked for again; a body on screen is left
    /// alone, so this never re-renders what is already showing.
    func accountReturned(_ account: SiftId) {
        _ = view
        guard let showing, showing.account.same(as: account), let openApp, openToken == nil
        else { return }
        show(showing, app: openApp)
    }

    /// The list's selection, handed to the reader — every time the list delivers, not only
    /// when the person picks a row.
    ///
    /// **The same message, still open, is not opened again (#234).** A delivery replaces the
    /// list and restores its selection, and restoring a selection is a selection change: each
    /// sync and each read-state change used to reach here and re-open the document, which
    /// reloaded the body view and threw its scroll position away — so the body could not be
    /// scrolled while anything was syncing. What a delivery can change about a message on
    /// screen is its envelope, so that is all it redraws. The document, its token, the
    /// per-message toggles and the open find bar stay as they are.
    ///
    /// Only where a document is actually open: a message whose open failed, or one shown with
    /// no layer, is tried again, as it always was. A re-render the person asked for — the
    /// transform, a contrast change, loading withheld content, the plain or raw view — goes
    /// through `render` and opens the document again.
    func show(_ row: MessageRow?, app: OpaquePointer?) {
        _ = view
        if let row, let app, let current = showing, current.id.same(as: row.id),
            openToken != nil, openApp == app
        {
            showing = row
            showEnvelope(row)
            return
        }
        render(row, app: app)
    }

    /// The envelope in the native chrome above the body.
    private func showEnvelope(_ row: MessageRow) {
        subject.stringValue = row.subject.isEmpty ? "(no subject)" : row.subject
        // NFR-54 requires the address be shown beside the display name rather than instead of
        // it: a display name alone is a sender's own claim about who they are.
        sender.stringValue = row.sender
        received.stringValue = ReaderViewController.absolute(row.receivedMillis)
        view.setAccessibilityLabel("\(row.subject), from \(row.sender)")
    }

    /// Open `row`'s document and draw everything from it — the one path that reloads the body.
    private func render(_ row: MessageRow?, app: OpaquePointer?) {
        // Force the load *first*, so it cannot happen part-way through this method and undo
        // it on the way out. `loadViewIfNeeded()` says this more clearly and is macOS 14; the
        // deployment target is 13 under D-46, and reading `view` is the same gesture.
        _ = view
        guard let row else {
            showing = nil
            dark = false
            plain = false
            raw = false
            openToken = nil
            openApp = nil
            openContrast = nil
            showNothing()
            return
        }
        // A different message starts from the shipped default: the transform is a decision
        // about one message, and carrying it into the next one silently would make it a mode.
        // A find is about one message too, so the bar closes with it.
        if showing?.id.same(as: row.id) != true {
            dark = false
            plain = false
            raw = false
            closeFindBar()
        }
        showing = row
        empty.isHidden = true
        subject.isHidden = false
        sender.isHidden = false
        received.isHidden = false
        body.isHidden = false

        showEnvelope(row)

        guard let app else {
            failure.isHidden = true
            sealedNotice.isHidden = true
            plain = false
            raw = false
            hidePlainText()
            blockedBar.isHidden = true
            attachments.isHidden = true
            body.clear()
            openToken = nil
            openApp = nil
            openContrast = nil
            return
        }
        var document = SiftDocument()
        let contrast = ReaderViewController.increasedContrast
        let status = sift_open_document(
            UnsafeMutablePointer(app), row.id, dark ? 1 : 0, contrast ? 1 : 0, &document)
        // Kept whether or not this open succeeded: a failed render is still the message on
        // screen, and a change of the preference is as good a reason to try it again as any.
        openApp = app
        openContrast = contrast
        guard status == Ok else {
            // FR-9: a body that cannot be rendered degrades to a stated absence rather than
            // to a blank pane, because a blank pane is indistinguishable from a bug.
            failure.isHidden = false
            // D-122: Busy is a refusal, not a failure. The account is mid-sync, and
            // `accountReturned` opens the message again as soon as the job gives it back.
            failure.stringValue = status == Busy
                ? "Syncing this account. The message will appear in a moment."
                : "This message could not be displayed."
            sealedNotice.isHidden = true
            // No text either: the failure stands in for every view, so the toggles are off.
            // The menu acts on an open message, and a body that failed to open is not one.
            plain = false
            raw = false
            hidePlainText()
            blockedBar.isHidden = true
            attachments.isHidden = true
            body.clear()
            links = []
            // Cleared with the document it named. Nothing can reach the consent buttons while
            // the bar is hidden, so this is not the only guard — but a field that outlives its
            // token is one an added code path could use without noticing.
            openToken = nil
            return
        }
        failure.isHidden = true
        let html = ReaderViewController.string(document.html)
        let token = ReaderViewController.string(document.token)
        openToken = token

        // FR-9's raw view, D-126: the whole source, fetched now because it was asked for and
        // drawn as text, so the sender's markup and script are shown and never run or loaded.
        // Ahead of the sealed state, because a message Sift cannot read still has a source.
        // The body view gets an empty document under this token, as for the plain-text view.
        // The same message already showing its source keeps the text on screen (see
        // `sourceShown`): only a request the person made fetches it.
        let held = raw && sourceShown?.same(as: row.id) == true
        let source = raw && !held
            ? ReaderViewController.messageSource(app: app, message: row.id) : nil
        if held || source != nil {
            sealedNotice.isHidden = true
            links = []
            blockedBar.isHidden = true
            unsubscribe.isHidden = true
            unsubscribeDestination = nil
            if let source {
                showText(source, label: "Message source")
                sourceShown = row.id
            } else {
                body.isHidden = true
            }
            attachments.show(app: app, message: row.id)
            body.show(html: "", token: token, app: app)
            return
        }
        raw = false

        // D-39: a message Sift cannot read says so, rather than drawing a blank body. The
        // document is still shown — empty — so its token is revoked at the next navigation like
        // any other, and the attachment list still lists what is attached.
        if let notice = ReaderViewController.sealedWords(
            state: document.sealed, scheme: document.scheme)
        {
            sealedNotice.stringValue = notice
            sealedNotice.isHidden = false
            // Nothing of the message is readable, so there is no text to show either: the
            // notice stands in for both views, and the toggle is off.
            plain = false
            hidePlainText()
            links = []
            blockedBar.isHidden = true
            unsubscribe.isHidden = true
            unsubscribeDestination = nil
            attachments.show(app: app, message: row.id)
            body.show(html: "", token: token, app: app)
            return
        }
        sealedNotice.isHidden = true

        // FR-9's plain-text view. The body view is handed an empty document under this token,
        // as for a sealed message, so the token is revoked at the next navigation like any
        // other and nothing is fetched for a rendering nobody sees — which is also why the
        // blocked-content bar is hidden: there is nothing on screen to load images into.
        if plain, let text = ReaderViewController.documentText(app: app, token: token) {
            links = []
            blockedBar.isHidden = true
            showText(text, label: "Message as plain text")
            attachments.show(app: app, message: row.id)
            showUnsubscribe(app: app, token: token, declared: document.has_unsubscribe != 0)
            body.show(html: "", token: token, app: app)
            return
        }
        plain = false
        hidePlainText()
        body.isHidden = false

        // Native chrome, never markup. Every number here comes from the layer, and a number a
        // sender could write would not be a number.
        links = ReaderViewController.links(app: app, token: token)
        // **Assigned here rather than at construction**, because the closures capture `app`
        // and the bar outlives any one document. Declared and never assigned is what these
        // were: the bar drew two buttons, named exactly what withholding had happened, and
        // clicking either did nothing at all.
        blockedBar.onLoadOnce = { [weak self] in
            self?.allowRemoteContent(durable: false, app: app)
        }
        blockedBar.onAlwaysAllow = { [weak self] in
            self?.allowRemoteContent(durable: true, app: app)
        }
        blockedBar.show(
            app: app, token: token, blocked: document.blocked,
            mayAlwaysAllow: document.may_always_allow != 0)
        attachments.show(app: app, message: row.id)
        showUnsubscribe(app: app, token: token, declared: document.has_unsubscribe != 0)
        body.show(html: html, token: token, app: app)
    }

    /// D-39's state in this shell's words, or `nil` where the message is readable.
    ///
    /// An opaque S/MIME signature is **not** called encryption: the message is merely wrapped
    /// in a form Sift does not open, and saying it is encrypted would misdescribe it. Nothing
    /// here claims a signature was checked, because none is.
    static func sealedWords(state: UInt32, scheme: UInt32) -> String? {
        let name: String
        switch scheme {
        case UInt32(SIFT_SCHEME_SMIME): name = "S/MIME"
        case UInt32(SIFT_SCHEME_OPENPGP): name = "OpenPGP"
        default: name = ""
        }
        let rest = "You can still view its raw source and save its attachments."
        switch state {
        case UInt32(SIFT_SEALED_ENCRYPTED):
            let with = name.isEmpty ? "" : " with \(name)"
            return "This message is encrypted\(with), and Sift can't decrypt it. \(rest)"
        case UInt32(SIFT_SEALED_SIGNED):
            let kind = name.isEmpty ? "a signature" : "an \(name) signature"
            return "This message is wrapped in \(kind) that Sift can't open. \(rest)"
        default:
            return nil
        }
    }

    /// FR-42. Shown where the message declares one, and **never requested**.
    ///
    /// A `mailto:` destination says so on the button rather than being omitted: a user who
    /// cannot see that an unsubscribe address exists cannot know it existed. Sift will not
    /// send it either way — the historical form is a message, which is forbidden outright, and
    /// the modern form is a request to an address carrying a per-recipient token, which is
    /// exactly what the blocker treats as evidence of tracking.
    private func showUnsubscribe(app: OpaquePointer, token: String, declared: Bool) {
        guard declared else {
            unsubscribe.isHidden = true
            unsubscribeDestination = nil
            return
        }
        var link = SiftLink()
        let read = SiftText.withBytes(token) { ptr, len in
            sift_document_unsubscribe(UnsafeMutablePointer(app), ptr, len, &link) == Ok
        }
        guard read else {
            unsubscribe.isHidden = true
            unsubscribeDestination = nil
            return
        }
        let destination = Link(
            displayed: SiftText.string(link.displayed),
            target: SiftText.string(link.target),
            wrapper: link.wrapper.ptr == nil ? nil : SiftText.string(link.wrapper),
            needsAMailHandler: link.needs_a_mail_handler != 0)
        unsubscribeDestination = destination
        unsubscribe.isHidden = false
        unsubscribe.title =
            destination.needsAMailHandler
            ? "Unsubscribe… (opens your mail app)" : "Unsubscribe…"
    }

    private var unsubscribeDestination: Link?

    @objc private func tapUnsubscribe() {
        guard let destination = unsubscribeDestination else { return }
        confirm(destination, verb: "Unsubscribe")
    }

    /// This document's links, copied out of the layer.
    private static func links(app: OpaquePointer, token: String) -> [Link] {
        var rows = SiftRows_SiftLink()
        let ok = SiftText.withBytes(token) { ptr, len in
            sift_document_links(UnsafeMutablePointer(app), ptr, len, &rows) == Ok
        }
        guard ok, let ptr = rows.ptr, rows.len > 0 else { return [] }
        return (0..<rows.len).map { index in
            let row = ptr[index]
            return Link(
                displayed: SiftText.string(row.displayed),
                target: SiftText.string(row.target),
                wrapper: row.wrapper.ptr == nil ? nil : SiftText.string(row.wrapper),
                needsAMailHandler: row.needs_a_mail_handler != 0)
        }
    }

    /// The link-confirmation sheet — D-97 puts it on the window that raised it.
    ///
    /// Nothing opens without it, and **the shell has no opinion about how a URL reads**. The
    /// displayed form comes from the layer, where punycode decoding and bidi stripping are one
    /// implementation asserted by test. A second implementation here would be a second answer
    /// to "what does this link say", and the two would disagree on exactly the inputs that
    /// matter.
    private func confirmOpen(_ url: URL) {
        let written = url.absoluteString
        guard let link = links.first(where: { $0.asWritten == written || $0.target == written })
        else {
            // A navigation the layer never listed. The document is sender-controlled and the
            // link table is not, so the honest answer is to refuse rather than to fall back on
            // the shell's own reading of an address the layer did not vouch for.
            return
        }
        confirm(link, verb: "Open")
    }

    private func confirm(_ link: Link, verb: String) {
        guard let window = view.window else { return }
        let alert = NSAlert()
        alert.messageText = link.needsAMailHandler ? "Open this in your mail app?" : "Open this link?"

        var text = link.displayed
        if let wrapper = link.wrapper {
            // FR-30 keeps the wrapper available on request rather than discarding it: a user
            // who cannot see that a link was wrapped cannot judge who wrapped it. Sift
            // recovered the destination from the wrapper's own text and never followed it,
            // because following the redirect *is* the tracking event.
            text += "\n\nThis link was wrapped by a tracker:\n\(wrapper)"
        }
        if link.needsAMailHandler {
            text += "\n\nThis needs a mail app. Sift does not send mail."
        }
        alert.informativeText = text
        alert.addButton(withTitle: link.needsAMailHandler ? "\(verb) in Mail App" : "\(verb) in Browser")
        alert.addButton(withTitle: "Cancel")
        let target = link.target
        alert.beginSheetModal(for: window) { response in
            guard response == .alertFirstButtonReturn, let url = URL(string: target) else {
                return
            }
            NSWorkspace.shared.open(url)
        }
    }

    /// A borrowed UTF-8 pointer-and-length, copied. **Never NUL-terminated.**
    private static func string(_ s: SiftStr) -> String {
        guard let ptr = s.ptr, s.len > 0 else { return "" }
        return String(decoding: UnsafeBufferPointer(start: ptr, count: s.len), as: UTF8.self)
    }

    /// NFR-51, and the reader shows the absolute time rather than the list's relative one:
    /// "2 hours ago" is what a list needs and is not what a person checking a receipt does.
    private static let formatter: DateFormatter = {
        let f = DateFormatter()
        f.dateStyle = .medium
        f.timeStyle = .short
        return f
    }()

    private static func absolute(_ millis: UInt64) -> String {
        formatter.string(from: Date(timeIntervalSince1970: TimeInterval(millis) / 1000))
    }
}

extension ReaderViewController: NSSearchFieldDelegate {
    /// Return and Shift-Return step through matches; Escape closes the bar.
    func control(
        _ control: NSControl, textView: NSTextView, doCommandBy selector: Selector
    ) -> Bool {
        guard control === findField else { return false }
        switch selector {
        case #selector(NSResponder.insertNewline(_:)):
            let shift = NSApp.currentEvent?.modifierFlags.contains(.shift) == true
            findAgain(backwards: shift)
            return true
        case #selector(NSResponder.cancelOperation(_:)):
            endFind()
            return true
        default:
            return false
        }
    }

    /// A query that changed is a query nothing has been found for yet.
    func controlTextDidChange(_ notification: Notification) {
        guard (notification.object as? NSSearchField) === findField else { return }
        findReport.stringValue = ""
    }
}
