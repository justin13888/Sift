import AppKit
import CSift

/// D-49's annunciator: **one badge, showing the single highest-precedence condition.**
///
/// Not a list, and not one badge per account. The conditions are ordered, the worst one wins,
/// and `healthy` draws nothing at all — a badge that is always present is a badge nobody
/// reads, which is the failure mode this design is avoiding rather than the tidiness it looks
/// like.
///
/// `recovering` is the case worth reading the code for. It is the only non-healthy condition
/// that asks nothing of the user, so it is drawn in a neutral colour and worded as progress.
/// Presenting a backfill as a fault would be dishonest, and a user who learns that the badge
/// sometimes means nothing stops reading it for the times it means something.
enum Annunciator {
    struct State {
        let condition: AccountCondition
        let accounts: UInt32
        /// Every reason the accounts in *attention* have, where that is the condition.
        let attention: AccountAttention
        /// D-95's two verbs, each offered where it would change something. Both are where only
        /// some accounts are paused.
        let offersPause: Bool
        let offersResume: Bool
        let asksSomething: Bool
        let reachesTheUserWithoutAWindow: Bool

        var isHealthy: Bool { condition == .healthy }
    }

    static func read(app: OpaquePointer) -> State? {
        var out = SiftAnnunciator()
        guard sift_annunciator(UnsafeMutablePointer(app), &out) == Ok else { return nil }
        return State(
            condition: AccountCondition(crossing: out.condition),
            accounts: out.accounts,
            attention: AccountAttention(crossing: out.attention),
            offersPause: out.offers_pause != 0,
            offersResume: out.offers_resume != 0,
            asksSomething: out.asks_something_of_the_user != 0,
            reachesTheUserWithoutAWindow: out.reaches_the_user_without_a_window != 0)
    }

    /// D-56: the layer returns identified states and **this shell supplies every word**.
    static func words(_ state: State) -> (title: String, detail: String) {
        let many = state.accounts > 1
        let subject = many ? "\(state.accounts) accounts" : "This account"
        switch state.condition {
        case .needsAuthentication:
            return (
                many ? "\(state.accounts) accounts need signing in again" : "Sign in again",
                "\(subject) can no longer reach the mail server. Sift will keep what it has until you sign in."
            )
        case .storageUnavailable:
            return (
                "Sift cannot write to disk",
                "Sift has stopped accepting changes rather than showing you ones it cannot save. Check free space."
            )
        case .pausedByUser:
            return ("Syncing is paused", "You paused it. It will not resume on its own.")
        case .pausedByDataCap:
            return (
                "Paused — data limit reached",
                "Syncing resumes on its own when the period rolls over, or when you raise the limit."
            )
        case .serverUnreachable:
            // Per account, and not offline: the network is up and this server was not reached.
            return (
                UnreachableWords.title(accounts: state.accounts),
                UnreachableWords.detail(accounts: state.accounts)
            )
        case .accessRefused:
            // The server answered and said no: nothing here fixes it, and the words say where.
            return (
                many ? "\(state.accounts) servers refused access" : "The server refused access",
                "\(many ? "These accounts' servers" : "This account's server") answered and refused Sift access to the mailbox. The account list says why."
            )
        case .recovering:
            // Progress, not a fault. The user action is nothing, and the words say so.
            return ("Catching up…", "Sift is fetching mail it does not have yet. Nothing to do.")
        case .degraded:
            return (
                "Working, with less than usual",
                "The server withdrew something Sift was using. Mail still arrives; it costs more to keep current."
            )
        case .attention:
            return (
                AttentionWords.title,
                AttentionWords.detail(state.attention, accounts: state.accounts)
            )
        case .healthy:
            return ("", "")
        }
    }

    /// The symbol and colour. `healthy` has neither, because it draws nothing.
    static func appearance(_ state: State) -> (symbol: String, colour: NSColor)? {
        switch state.condition {
        case .needsAuthentication: return ("person.crop.circle.badge.exclamationmark", .systemRed)
        case .storageUnavailable: return ("externaldrive.badge.xmark", .systemRed)
        case .pausedByUser: return ("pause.circle", .secondaryLabelColor)
        case .pausedByDataCap: return ("pause.circle", .systemOrange)
        case .serverUnreachable: return ("wifi.exclamationmark", .systemOrange)
        case .accessRefused: return ("lock.trianglebadge.exclamationmark", .systemOrange)
        case .recovering: return ("arrow.triangle.2.circlepath", .secondaryLabelColor)
        case .degraded: return ("exclamationmark.triangle", .systemOrange)
        case .attention: return ("exclamationmark.circle", .systemOrange)
        case .healthy: return nil
        }
    }
}

/// The in-window badge. Absent when healthy rather than present and blank.
///
/// **A button, to the mouse and to VoiceOver alike** (NFR-27): pressing it, either way, opens
/// the condition's detail — the sentence the tooltip carries, which a keyboard or a screen
/// reader would otherwise never reach. A condition that arrives or changes is announced, once.
final class AnnunciatorView: NSView {
    private let icon = NSImageView()
    private let label = NSTextField(labelWithString: "")
    private let popover = NSPopover()
    private let detail = NSTextField(wrappingLabelWithString: "")
    /// Replaces the default press — opening the detail — where a window wants another.
    var onClick: (() -> Void)?
    /// The condition last drawn, so a redraw that changes nothing says nothing.
    private var lastCondition: AccountCondition?

    override init(frame: NSRect) {
        super.init(frame: frame)
        label.font = .preferredFont(forTextStyle: .caption1)
        label.lineBreakMode = .byTruncatingTail
        // The badge speaks as one button; its parts are not read separately.
        icon.setAccessibilityElement(false)
        label.setAccessibilityElement(false)
        let stack = NSStackView(views: [icon, label])
        stack.orientation = .horizontal
        stack.alignment = .centerY
        stack.spacing = 6
        stack.translatesAutoresizingMaskIntoConstraints = false
        addSubview(stack)
        NSLayoutConstraint.activate([
            stack.leadingAnchor.constraint(equalTo: leadingAnchor, constant: 8),
            stack.trailingAnchor.constraint(lessThanOrEqualTo: trailingAnchor, constant: -8),
            stack.centerYAnchor.constraint(equalTo: centerYAnchor),
            heightAnchor.constraint(equalToConstant: 28),
        ])

        detail.font = .preferredFont(forTextStyle: .callout)
        detail.isSelectable = true
        detail.preferredMaxLayoutWidth = 300
        let content = NSView()
        detail.translatesAutoresizingMaskIntoConstraints = false
        content.addSubview(detail)
        NSLayoutConstraint.activate([
            detail.topAnchor.constraint(equalTo: content.topAnchor, constant: 12),
            detail.bottomAnchor.constraint(equalTo: content.bottomAnchor, constant: -12),
            detail.leadingAnchor.constraint(equalTo: content.leadingAnchor, constant: 14),
            detail.trailingAnchor.constraint(equalTo: content.trailingAnchor, constant: -14),
            detail.widthAnchor.constraint(equalToConstant: 300),
        ])
        let controller = NSViewController()
        controller.view = content
        popover.contentViewController = controller
        popover.behavior = .transient

        setAccessibilityElement(true)
        setAccessibilityRole(.button)
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { nil }

    func show(app: OpaquePointer) {
        guard let state = Annunciator.read(app: app), !state.isHealthy,
            let look = Annunciator.appearance(state)
        else {
            isHidden = true
            popover.performClose(nil)
            lastCondition = .healthy
            return
        }
        isHidden = false
        let words = Annunciator.words(state)
        icon.image = NSImage(systemSymbolName: look.symbol, accessibilityDescription: words.title)
        icon.contentTintColor = look.colour
        label.stringValue = words.title
        label.textColor = state.asksSomething ? .labelColor : .secondaryLabelColor
        toolTip = words.detail
        detail.stringValue = words.detail
        setAccessibilityLabel(words.title)
        setAccessibilityHelp(words.detail)
        // Announced when it arrives or changes, not on every redraw — and only from the window
        // in front, because every window draws the same badge and one condition is one
        // announcement. The first draw of a window says nothing: the badge was already true.
        if let lastCondition, lastCondition != state.condition, window?.isMainWindow == true {
            announce("\(words.title). \(words.detail)", from: self)
        }
        lastCondition = state.condition
    }

    override func mouseDown(with event: NSEvent) {
        press()
    }

    override func accessibilityPerformPress() -> Bool {
        press()
        return true
    }

    private func press() {
        if let onClick {
            onClick()
        } else if popover.isShown {
            popover.performClose(nil)
        } else {
            popover.show(relativeTo: bounds, of: self, preferredEdge: .minY)
        }
    }
}
