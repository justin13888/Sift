import AppKit
import CSift

/// #283: what one account's sidebar dot opens — where the account stands, why, when it last
/// synced, and the one thing to do about it.
///
/// D-49 draws the worst condition once, in the annunciator, and the sidebar's status line says
/// each account's in a few words. Neither has room for the cause or a way to act on it, which
/// is what left *needs attention* and *can't connect* saying nothing anyone could use. This is
/// that room, opened on demand, so nothing is drawn or polled while it is closed.
///
/// **Transient**, so it closes on the next click elsewhere, and redrawn in place while open when
/// the account's status changes, so it never explains a condition that has already cleared.
final class AccountStatusPopover: NSViewController {
    private let app: OpaquePointer?
    private(set) var account: Account
    private let headline = NSTextField(labelWithString: "")
    private let cause = NSTextField(wrappingLabelWithString: "")
    private let synced = NSTextField(labelWithString: "")
    private let dot = NSImageView()
    private let action = NSButton(title: "", target: nil, action: nil)
    private let popover = NSPopover()

    /// The popover open now, if any: one at a time, because a second account's would cover the
    /// first's.
    private(set) static var shown: AccountStatusPopover?

    init(account: Account, app: OpaquePointer?) {
        self.account = account
        self.app = app
        super.init(nibName: nil, bundle: nil)
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("not used") }

    /// Open `account`'s popover beside `anchor`, closing any other first.
    static func show(for account: Account, app: OpaquePointer?, relativeTo anchor: NSView) {
        shown?.popover.performClose(nil)
        let controller = AccountStatusPopover(account: account, app: app)
        controller.popover.contentViewController = controller
        controller.popover.behavior = .transient
        controller.popover.delegate = controller
        shown = controller
        controller.popover.show(relativeTo: anchor.bounds, of: anchor, preferredEdge: .maxX)
    }

    override func loadView() {
        headline.font = .preferredFont(forTextStyle: .headline)
        headline.lineBreakMode = .byWordWrapping
        headline.maximumNumberOfLines = 0
        cause.font = .preferredFont(forTextStyle: .body)
        cause.preferredMaxLayoutWidth = 300
        cause.isSelectable = true
        synced.font = .preferredFont(forTextStyle: .callout)
        synced.textColor = .secondaryLabelColor
        dot.setAccessibilityElement(false)
        action.bezelStyle = .rounded
        action.keyEquivalent = "\r"
        action.target = self
        action.action = #selector(act)

        let title = NSStackView(views: [dot, headline])
        title.orientation = .horizontal
        title.alignment = .firstBaseline
        title.spacing = 6
        let stack = NSStackView(views: [title, cause, synced, action])
        stack.orientation = .vertical
        stack.alignment = .leading
        stack.spacing = 8
        stack.edgeInsets = NSEdgeInsets(top: 14, left: 14, bottom: 14, right: 14)
        stack.setCustomSpacing(12, after: synced)
        stack.translatesAutoresizingMaskIntoConstraints = false
        let container = NSView()
        container.addSubview(stack)
        NSLayoutConstraint.activate([
            stack.topAnchor.constraint(equalTo: container.topAnchor),
            stack.leadingAnchor.constraint(equalTo: container.leadingAnchor),
            stack.trailingAnchor.constraint(equalTo: container.trailingAnchor),
            stack.bottomAnchor.constraint(equalTo: container.bottomAnchor),
            stack.widthAnchor.constraint(equalToConstant: 328),
        ])
        view = container
        fill()
    }

    /// Redraw for the account's latest record — the sidebar calls this when its status changes.
    func update(_ latest: Account) {
        guard latest.id.same(as: account.id) else { return }
        account = latest
        if isViewLoaded { fill() }
    }

    private func fill() {
        let diagnosis = AccountDiagnosis.of(account)
        headline.stringValue = "\(account.name): \(diagnosis.headline)"
        cause.stringValue = diagnosis.cause
        synced.stringValue = AccountDiagnosis.lastSyncedText(account.lastSynced)
        dot.image = NSImage(systemSymbolName: "circle.fill", accessibilityDescription: nil)
        dot.symbolConfiguration = NSImage.SymbolConfiguration(textStyle: .caption1)
        dot.contentTintColor = diagnosis.standing.colour
        action.title = diagnosis.remedy.title
    }

    @objc private func act() {
        let remedy = AccountDiagnosis.of(account).remedy
        popover.performClose(nil)
        Self.perform(remedy, for: account, app: app)
    }

    /// Carry out `remedy` for `account`, through the path the shell already has for each.
    static func perform(_ remedy: AccountRemedy, for account: Account, app: OpaquePointer?) {
        switch remedy {
        case .tryAgain, .syncNow:
            // Asked, not waited on: the sync runs on the layer's worker, and what it changes
            // about the account arrives as a condition, which redraws the dot (D-19, D-48).
            guard let app else { return }
            _ = SiftText.withBytes(account.name) { ptr, len in
                sift_sync_account(UnsafeMutablePointer(app), ptr, len)
            }
        case .signInAgain:
            ApplicationShell.shared.raiseReauthenticationPrompt(for: account.id)
        case .resume:
            resume(account, app: app)
        case .openSettings:
            ApplicationShell.shared.invoke("app.open-settings")
        case .showQueue:
            // D-110 puts the queue and the control that releases it in FR-34's runtime surface;
            // where that surface is turned off, opening it says where to turn it on.
            ApplicationShell.shared.invoke("app.open-runtime-panel")
        case .showLog:
            Diagnostics.reveal()
        }
    }

    /// Resume this one account. D-95 puts the pause on the account, so resuming here leaves any
    /// other account the person paused as it is — the menu bar's *Resume Syncing* is the one over
    /// all of them.
    private static func resume(_ account: Account, app: OpaquePointer?) {
        guard let app else { return }
        let status = SiftText.withBytes(account.name) { namePtr, nameLen in
            SiftText.withBytes("sync.paused") { keyPtr, keyLen in
                SiftText.withBytes("false") { valuePtr, valueLen in
                    sift_set_account_setting(
                        UnsafeMutablePointer(app), namePtr, nameLen, keyPtr, keyLen, valuePtr,
                        valueLen)
                }
            }
        }
        for window in ApplicationShell.shared.windows { window.refreshAccounts() }
        ApplicationShell.shared.refreshAnnunciator()
        if status != Ok { ApplicationShell.shared.pauseNotStored(pausing: false) }
    }
}

extension AccountStatusPopover: NSPopoverDelegate {
    func popoverDidClose(_ notification: Notification) {
        if Self.shown === self { Self.shown = nil }
    }
}
