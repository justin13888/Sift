import AppKit
import CSift

/// The context a reader's body, source and verdict requests hand the layer (#98).
///
/// **The layer holds it, and it holds the reader weakly.** A request is answered exactly once,
/// but not necessarily soon: a verdict or a body queued behind an account waits for whatever
/// has that account. Retaining the reader itself for that wait made the layer an owner of the
/// reader and of its body view, so L3 closed the window and the WebKit content process lived
/// on until some later answer let go. An answer that arrives for a reader nobody holds is
/// dropped, and a document in it closed.
final class ReaderRelay {
    weak var reader: ReaderViewController?
    /// The layer the last request went to, so a document answered after the reader went can
    /// still be closed.
    var app: OpaquePointer?

    init(_ reader: ReaderViewController) {
        self.reader = reader
    }
}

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
    let failure = NSTextField(labelWithString: "")
    /// D-39's state, in place of a body Sift cannot read. The words are this shell's: the
    /// layer says only which state and which scheme (D-56).
    let sealedNotice = NSTextField(wrappingLabelWithString: "")
    let unsubscribe = NSButton()
    /// FR-45's event, above the message that carried it.
    let invitation = InvitationCard(frame: .zero)
    let blockedBar = BlockedContentBar(frame: .zero)
    let attachments = AttachmentBar(frame: .zero)
    private let empty = NSTextField(labelWithString: "No message selected")
    /// D-3's body view, **made for the first message shown, and torn down L-18 after the
    /// reader last showed one** (#98).
    ///
    /// Its web view is a WebKit content process outside this one, the largest single
    /// allocation a window has, and NFR-9's state — a window open with no reader visible — is
    /// stated without it. A body view made with the reader would be resident before anything
    /// was selected, so that state could never occur. NFR-46 tears it down after L-18 with no
    /// reader visible rather than at once, because D-90 reuses it across messages: a folder
    /// change empties the reader for a moment and fills it again, and that must not respawn a
    /// content process.
    private(set) var liveBody: BodyView?
    /// The body view, made now where there is none, and kept from any teardown pending. Only a
    /// path that is about to show a message reads this; a path that only hides or clears reads
    /// `liveBody`.
    var body: BodyView {
        idleTeardown?.cancel()
        idleTeardown = nil
        return liveBody ?? makeBody()
    }
    /// The teardown L-18 schedules once the reader shows nothing.
    private var idleTeardown: DispatchWorkItem?
    /// Why the body view went while a message stayed on screen, or `nil` (#359). Its envelope
    /// stays, and the message is shown again by `reopenBody` rather than by a list delivery.
    private(set) var closedBody: BodyClosure?
    /// L2's way back to the message on screen, shown only while its body is closed for memory.
    let reopen = NSButton()

    /// What closed the body view of a message still on screen.
    enum BodyClosure {
        /// L2 in memory pressure: the window is on screen, and the person asks for it back.
        case memory
        /// NFR-46: the window was off screen for L-18, and coming back shows it again.
        case offScreen
    }
    /// The teardown L-18 schedules once the window leaves the screen with a body view in it.
    /// Its own item rather than `idleTeardown`, because showing a message cancels that one and
    /// a message shown in a minimized window is still not visible.
    private var offScreenTeardown: DispatchWorkItem?
    /// L-18, in seconds — `sift_foundation::limits::L18_BODY_VIEW_IDLE`. The register and this
    /// line change together.
    static let bodyViewIdle: TimeInterval = 30
    /// The band the body sits in, so it can be put back in its place when it is made again.
    private let column = NSStackView()
    /// FR-9's plain-text view, in place of the body when asked for. **A native text view, never
    /// the body view**: the text crosses the boundary as inert text and is drawn as text, so it
    /// reaches no engine, runs nothing and fetches nothing — N-1 and the no-script rule hold
    /// by construction rather than by escaping.
    let plainScroll = NSTextView.scrollableTextView()
    var plainText: NSTextView { plainScroll.documentView as! NSTextView }
    /// FR-24's find-in-message, as native chrome above the body — D-116. Hidden until asked
    /// for, and hidden again with every new message: a find is about one message.
    let findField = NSSearchField()
    let findReport = NSTextField(labelWithString: "")
    private let findDone = NSButton()
    lazy var findBar = NSStackView(views: [findField, findReport, findDone])
    /// This document's links, copied out of the layer while the document is open.
    ///
    /// Copied rather than read at click time because the rows borrow from the document, and
    /// the document can be revoked between the render and the click. A dangling read is not a
    /// risk worth taking to save four strings.
    var links: [Link] = []

    /// What the layer holds while one of this reader's requests is out (#98). One per reader,
    /// so the layer's supersession — keyed on the context — still sees every request from
    /// this reader as one asker.
    lazy var relay = ReaderRelay(self)

    /// One navigation target, as FR-30 requires it be shown.
    struct Link {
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
        reopen.title = "Show Message"
        reopen.bezelStyle = .rounded
        reopen.controlSize = .small
        reopen.target = self
        reopen.action = #selector(reopenBody)
        reopen.isHidden = true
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
        plainText.font = .monospaced(.body)
        plainText.textColor = .labelColor
        plainText.drawsBackground = false
        plainText.textContainerInset = NSSize(width: 20, height: 16)
        plainText.setAccessibilityLabel("Message as plain text")
        plainScroll.drawsBackground = false
        plainScroll.translatesAutoresizingMaskIntoConstraints = false
        plainScroll.isHidden = true

        let header = NSStackView(views: [subject, sender, received, failure, reopen, unsubscribe])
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

        // The body goes between the sealed notice and the text view when it is made.
        column.orientation = .vertical
        for band in [
            header, invitation, blockedBar, findBar, sealedNotice, plainScroll, attachments,
        ] {
            column.addArrangedSubview(band)
        }
        column.alignment = .leading
        column.spacing = 0
        column.translatesAutoresizingMaskIntoConstraints = false
        column.setHuggingPriority(.defaultLow, for: .vertical)
        // The body takes what is left; the bars take what they need.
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
            invitation.widthAnchor.constraint(equalTo: column.widthAnchor),
            blockedBar.widthAnchor.constraint(equalTo: column.widthAnchor),
            findBar.widthAnchor.constraint(equalTo: column.widthAnchor),
            sealedNotice.leadingAnchor.constraint(equalTo: column.leadingAnchor, constant: 24),
            sealedNotice.trailingAnchor.constraint(equalTo: column.trailingAnchor, constant: -24),
            attachments.widthAnchor.constraint(equalTo: column.widthAnchor),
            plainScroll.widthAnchor.constraint(equalTo: column.widthAnchor),
            empty.centerXAnchor.constraint(equalTo: container.centerXAnchor),
            empty.centerYAnchor.constraint(equalTo: container.centerYAnchor),
        ])

        // The dwell runs only while this window is key: losing it pauses, regaining resumes.
        NotificationCenter.default.addObserver(
            self, selector: #selector(windowKeyChanged),
            name: NSWindow.didBecomeKeyNotification, object: nil)
        NotificationCenter.default.addObserver(
            self, selector: #selector(windowKeyChanged),
            name: NSWindow.didResignKeyNotification, object: nil)
        // NFR-46 — off screen in D-90's sense is minimized or hidden, and AppKit announces both.
        for name in [
            NSWindow.didMiniaturizeNotification, NSWindow.didDeminiaturizeNotification,
            NSApplication.didHideNotification, NSApplication.didUnhideNotification,
        ] {
            NotificationCenter.default.addObserver(
                self, selector: #selector(screenPresenceChanged), name: name, object: nil)
        }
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
        // The document goes now (D-90: its token dies with the navigation away from it); the
        // view goes after L-18 unless a message is shown first.
        if let liveBody {
            liveBody.clear()
            liveBody.isHidden = true
            if idleTeardown == nil {
                let teardown = DispatchWorkItem { [weak self] in
                    self?.idleTeardown = nil
                    self?.tearDownBody()
                }
                idleTeardown = teardown
                DispatchQueue.main.asyncAfter(
                    deadline: .now() + ReaderViewController.bodyViewIdle, execute: teardown)
            }
        }
        subject.isHidden = true
        sender.isHidden = true
        received.isHidden = true
        failure.isHidden = true
        sealedNotice.isHidden = true
        unsubscribe.isHidden = true
        hideBars()
        attachments.clear()
        hidePlainText()
        empty.isHidden = false
        links = []
        closeFindBar()
    }

    /// Make the body view and put it in its place in the band — on the way to showing a message.
    private func makeBody() -> BodyView {
        _ = view
        let made = BodyView(frame: .zero)
        made.translatesAutoresizingMaskIntoConstraints = false
        // FR-30: a link is never followed to find out where it goes — following a wrapper is
        // itself the tracking event. The destination shown is the one the document declared.
        made.onLink = { [weak self] url in self?.confirmOpen(url) }
        // D-52 (#261): the body finished loading the whole document — the start of the dwell,
        // where this is the message's readable body and the person chose it.
        made.onRendered = { [weak self] token in self?.bodyRendered(token: token) }
        // Chrome, then what was withheld, then the body, then what is attached.
        let place = column.arrangedSubviews.firstIndex(of: plainScroll) ?? column.arrangedSubviews.count
        column.insertArrangedSubview(made, at: place)
        // The body takes what is left; the bars take what they need.
        column.setVisibilityPriority(.mustHold, for: made)
        made.widthAnchor.constraint(equalTo: column.widthAnchor).isActive = true
        liveBody = made
        // A message shown while the window is off screen — a sync moving the selection under a
        // minimized window — is still a body nobody can see, so L-18 counts for it too.
        armOffScreenTeardown()
        return made
    }

    /// Whether this reader is off screen in D-90's sense: its window minimized, or the whole
    /// application hidden. **Not occlusion** — D-90 rejects that, because a window drag would
    /// tear the body view down and make it again.
    var isOffScreen: Bool {
        NSApp.isHidden || view.window?.isMiniaturized == true
    }

    /// The window was minimized or restored, or the application hidden or shown (#359).
    ///
    /// Leaving the screen arms L-18's one-shot teardown; coming back cancels it, and shows the
    /// message again where the teardown already ran. Notifications rather than a poll, which
    /// would be a wakeup counted against NFR-11 for a state AppKit already announces.
    @objc func screenPresenceChanged(_ notification: Notification) {
        if let window = notification.object as? NSWindow, window !== view.window { return }
        if isOffScreen {
            armOffScreenTeardown()
            return
        }
        offScreenTeardown?.cancel()
        offScreenTeardown = nil
        if closedBody == .offScreen, let row = showing { render(row, app: openApp) }
    }

    /// Arm L-18's teardown for a body view off screen, once.
    private func armOffScreenTeardown() {
        guard offScreenTeardown == nil, liveBody != nil, isOffScreen else { return }
        let teardown = DispatchWorkItem { [weak self] in
            guard let self else { return }
            self.offScreenTeardown = nil
            if self.isOffScreen { self.closeBody(.offScreen) }
        }
        offScreenTeardown = teardown
        DispatchQueue.main.asyncAfter(
            deadline: .now() + ReaderViewController.bodyViewIdle, execute: teardown)
    }

    /// Tear the body view down, revoking its document's token first (D-90). Its web view goes
    /// with it, and the WebKit content process with the last web view.
    private func tearDownBody() {
        guard let gone = liveBody else { return }
        liveBody = nil
        gone.closeCurrent()
        column.removeArrangedSubview(gone)
        gone.removeFromSuperview()
    }

    /// Close the body view **now**, keeping the envelope of the message on screen (#359).
    ///
    /// The document is closed with the view, so its token dies with it, and a body still on
    /// its way is one nobody is waiting for. Where the reader shows nothing the view simply
    /// goes, ahead of L-18. A reader with no body view has nothing to give back.
    func closeBody(_ reason: BodyClosure) {
        _ = view
        idleTeardown?.cancel()
        idleTeardown = nil
        guard liveBody != nil else { return }
        guard showing != nil else {
            tearDownBody()
            return
        }
        // A message whose body went is not being read, whatever the dwell had counted.
        leave()
        pendingTicket = nil
        sourceTicket = nil
        opened = nil
        openToken = nil
        links = []
        tearDownBody()
        closedBody = reason
        sealedNotice.isHidden = true
        hidePlainText()
        hideBars()
        attachments.clear()
        unsubscribe.isHidden = true
        unsubscribeDestination = nil
        closeFindBar()
        // Off screen nobody can read a notice, and coming back shows the message again at once.
        guard reason == .memory else {
            failure.isHidden = true
            return
        }
        // A stated absence, never a blank pane — and said aloud, quietly, because the person
        // did not cause it and the keyboard is elsewhere (NFR-27).
        let words = "This message was closed to free memory."
        failure.stringValue = words
        failure.isHidden = false
        reopen.isHidden = false
        announce(words, priority: .low, from: failure)
    }

    /// Show the closed message again, in a new body view. Every render reopens, so this is
    /// only the gesture that asks for one with the same message selected.
    @objc func reopenBody() {
        guard closedBody != nil, let row = showing else { return }
        render(row, app: openApp)
    }

    /// Where the keyboard was before the find bar took it, so closing the bar returns it there.
    /// Weak, because a find is not a reason to keep a view alive.
    weak var findReturn: NSResponder?

    /// FR-31's transform, per message. **Off by default and per message**, because a transform
    /// applied over a message a sender already styled is how a readable message becomes
    /// unreadable — which is why D-101 ships the installation default off and why this is a
    /// gesture rather than a mode.
    var dark = false
    /// What is on screen, so the transform can be applied without asking the list again.
    var showing: MessageRow?

    /// FR-9's plain-text view, per message, like the transform: a different message opens
    /// rendered, because carrying the choice into the next one would make it a mode.
    var plain = false

    /// FR-9's raw source view, per message like the plain-text view.
    var raw = false

    /// The message whose source the text view holds now, `nil` whenever it holds anything
    /// else or nothing. A `render` of that same message with `raw` still on — a change of
    /// display options (a list delivery no longer renders at all) — keeps the text drawn rather
    /// than fetching it again: D-126 fetches a source only when the person asks for it, and a
    /// re-selection nobody made is not asking. Cleared by every path that empties or replaces
    /// the text, so the next request a person makes fetches afresh.
    var sourceShown: SiftId?

    /// The layer the document on screen was opened against, so a change of display options
    /// can open it again without the caller that showed it. Cleared with the document.
    var openApp: OpaquePointer?
    /// The increased-contrast preference the document on screen was opened with. The
    /// notification fires for every display option (reduce motion, reduce transparency,
    /// invert colours), and only a change to this one alters what the transform renders.
    var openContrast: Bool?

    /// The token of the document on screen, for the consent calls above.
    var openToken: String?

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
    ///
    /// `chosen` is whether the person picked this message. One the list selected on its own —
    /// the newest row on a first fill — is shown but never marked read: the presentation layer
    /// forbids a dwell on a message nobody chose. It is read only when the message changes.
    func show(_ row: MessageRow?, app: OpaquePointer?, chosen: Bool = true) {
        _ = view
        if let row {
            if showing?.id.same(as: row.id) != true { attentive = chosen }
        } else {
            attentive = false
        }
        // A body still on its way counts as open (#258): asking again for it on every delivery
        // would supersede the request that is about to be answered, for as long as a sync
        // kept delivering. A body closed while its message stayed on screen counts too (#359):
        // a delivery making it again would undo the shed that closed it.
        if let row, let app, let current = showing, current.id.same(as: row.id),
            openToken != nil || pendingTicket != nil || closedBody != nil, openApp == app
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
    func render(_ row: MessageRow?, app: OpaquePointer?) {
        // Force the load *first*, so it cannot happen part-way through this method and undo
        // it on the way out. `loadViewIfNeeded()` says this more clearly and is macOS 14; the
        // deployment target is 13 under D-46, and reading `view` is the same gesture.
        _ = view
        // Every render opens a body view again, so whatever closed the last one is over.
        closedBody = nil
        reopen.isHidden = true
        // A different message, or none: the reader has left the one it was attending to.
        if let attending, row.map({ attending.message.same(as: $0.id) }) != true {
            leave()
        }
        guard let row else {
            showing = nil
            dark = false
            plain = false
            raw = false
            // An answer still on its way is one nobody is waiting for; it is closed on arrival.
            pendingTicket = nil
            sourceTicket = nil
            opened = nil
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
            hideBars()
            attachments.clear()
            body.clear()
            pendingTicket = nil
            sourceTicket = nil
            opened = nil
            openToken = nil
            openApp = nil
            openContrast = nil
            return
        }
        let contrast = ReaderViewController.increasedContrast
        // Kept whether or not this open succeeds: a failed render is still the message on
        // screen, and a change of the preference is as good a reason to try it again as any.
        openApp = app
        openContrast = contrast
        requestDocument(row, app: app, contrast: contrast)
    }

    /// The body requested and not yet answered, by the ticket the layer issued (#258). An
    /// answer to any other ticket is one the reader has moved on from.
    var pendingTicket: UInt64?
    /// The source requested and not yet answered, by ticket.
    var sourceTicket: UInt64?
    /// How many times in a row the provider has asked Sift to wait for the message on screen.
    var throttles = 0
    /// What an answered document said, copied out of the callback, so a view of it can be drawn
    /// again — the source arriving, or failing — without opening it again.
    var opened: Opened?
    /// The verdict asked about and not yet answered, by ticket (#269).
    var verdictTicket: UInt64?

    /// One answered document: everything a view of it is drawn from.
    struct Opened {
        let message: SiftId
        let html: String
        let token: String
        let blocked: UInt32
        /// The longest its images are held before they are asked for, in seconds (D-134).
        let imagesHeld: UInt32
        let mayAlwaysAllow: Bool
        let hasUnsubscribe: Bool
        let hasInvitation: Bool
        let sealed: UInt32
        let scheme: UInt32
        /// Drawn from the cache before the sender's verdict was stored, and the verdict is being
        /// read behind it (#269) — or drawn while the filter engine was still being built, and
        /// refused something for that alone (#120).
        let verifying: Bool

        /// The same document, with what its verdict decides decided again.
        func allowing(_ mayAlwaysAllow: Bool, hasUnsubscribe: Bool) -> Opened {
            Opened(
                message: message, html: html, token: token, blocked: blocked, imagesHeld: imagesHeld,
                mayAlwaysAllow: mayAlwaysAllow, hasUnsubscribe: hasUnsubscribe,
                hasInvitation: hasInvitation, sealed: sealed, scheme: scheme, verifying: false)
        }
    }

    // MARK: - D-52's dwell (#261)

    /// Whether the message on screen may be marked read once it has been read: the person
    /// chose it. See `show`.
    var attentive = true
    /// The message the layer has been told about, and the layer it was told — so it can be
    /// told the reader left, whatever happens to `showing` and `openApp` in between.
    var attending: (message: SiftId, app: OpaquePointer)?

    /// FR-9: a body that cannot be rendered degrades to a stated absence rather than to a
    /// blank pane, because a blank pane is indistinguishable from a bug.
    func showFailure(_ words: String) {
        // A message that failed to open is not being read, whatever an earlier render said.
        leave()
        failure.isHidden = false
        failure.stringValue = words
        // NFR-27: a message that failed to open is a change the person did not cause and
        // cannot see from the list, where the keyboard is.
        announce(words, priority: .high, from: failure)
        sealedNotice.isHidden = true
        // No text either: the failure stands in for every view, so the toggles are off. The
        // menu acts on an open message, and a body that failed to open is not one.
        plain = false
        raw = false
        opened = nil
        hidePlainText()
        hideBars()
        attachments.clear()
        unsubscribe.isHidden = true
        unsubscribeDestination = nil
        liveBody?.clear()
        links = []
        // Cleared with the document it named. Nothing can reach the consent buttons while the
        // bar is hidden, so this is not the only guard — but a field that outlives its token is
        // one an added code path could use without noticing.
        openToken = nil
    }

    /// Close a document nobody will draw.
    static func close(token: String, app: OpaquePointer?) {
        guard let app else { return }
        _ = SiftText.withBytes(token) { ptr, len in
            sift_close_document(UnsafeMutablePointer(app), ptr, len)
        }
    }

    /// Draw an answered document, in whichever view the reader is in.
    func present(_ document: Opened, row: MessageRow, app: OpaquePointer) {
        failure.isHidden = true
        let html = document.html
        let token = document.token
        openToken = token
        let wantedPlain = plain
        defer {
            // A plain view asked for and not drawable — a sealed message has no text — says
            // so, as the toggle always has. A source that cannot be shown beeps on its own
            // answer, in `sourceArrived`.
            if wantedPlain && !plain {
                NSSound.beep()
            }
        }

        // FR-9's raw view, D-126: the whole source, fetched now because it was asked for and
        // drawn as text, so the sender's markup and script are shown and never run or loaded.
        // Ahead of the sealed state, because a message Sift cannot read still has a source.
        // The body view gets an empty document under this token, as for the plain-text view.
        // The same message already showing its source keeps the text on screen (see
        // `sourceShown`): only a request the person made fetches it.
        if raw {
            sealedNotice.isHidden = true
            links = []
            hideBars()
            unsubscribe.isHidden = true
            unsubscribeDestination = nil
            let held = sourceShown?.same(as: row.id) == true
            if !held {
                showText("Loading source\u{2026}", label: "Message source")
                requestSource(row, app: app)
            }
            attachments.show(app: app, message: row.id)
            body.show(html: "", token: token, app: app)
            if held { body.isHidden = true }
            return
        }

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
            hideBars()
            unsubscribe.isHidden = true
            unsubscribeDestination = nil
            attachments.show(app: app, message: row.id)
            body.show(html: "", token: token, app: app)
            return
        }
        sealedNotice.isHidden = true
        invitation.show(app: app, token: token, declared: document.hasInvitation)

        // FR-9's plain-text view. The body view is handed an empty document under this token,
        // as for a sealed message, so the token is revoked at the next navigation like any
        // other and nothing is fetched for a rendering nobody sees — which is also why the
        // blocked-content bar is hidden: there is nothing on screen to load images into.
        if plain, let text = ReaderViewController.documentText(app: app, token: token) {
            links = []
            blockedBar.isHidden = true
            showText(text, label: "Message as plain text")
            attachments.show(app: app, message: row.id)
            showUnsubscribe(app: app, token: token, declared: document.hasUnsubscribe)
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
            app: app, token: token, blocked: document.blocked, held: document.imagesHeld,
            mayAlwaysAllow: document.mayAlwaysAllow)
        attachments.show(app: app, message: row.id)
        showUnsubscribe(app: app, token: token, declared: document.hasUnsubscribe)
        body.show(html: html, token: token, app: app)
    }

    /// Where the unsubscribe button goes, and what its confirmation says.
    var unsubscribeDestination: (target: String, words: UnsubscribeWords)?

    /// A borrowed UTF-8 pointer-and-length, copied. **Never NUL-terminated.**
    static func string(_ s: SiftStr) -> String {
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
