import AppKit

/// FR-19's search status, as a compact item beside the search field, with its detail in a
/// popover anchored there (#263).
///
/// **It used to be a strip in the list's column, and before that a label over the list.** Both
/// put the answer to "what did my search do" a pane away from the field the question was asked
/// in, and the strip's sentences, stacked above an empty-state paragraph, read as a wall of text
/// in the middle of the window. Now the field's neighbour says the scope and the count, and
/// everything else — how the query was read, what in it was not understood, what the search
/// could not look at, and the retry — is one click or one press away, anchored to it.
///
/// The view draws what it is given and decides nothing: the window puts the outcome into words.
final class SearchStatusBar: NSView {
    /// What kind of line a detail is. The colour is never the only signal — every line carries
    /// its own words, and the item's symbol repeats the worst of them — so it reads the same to
    /// VoiceOver and in any appearance.
    enum Tone: Int, Comparable {
        case note, warning, failure
        static func < (a: Tone, b: Tone) -> Bool { a.rawValue < b.rawValue }
    }

    private let button = NSButton()
    private let popover = NSPopover()
    private let detail = SearchStatusDetail()
    var onRetry: (() -> Void)?
    var onClose: (() -> Void)?
    /// The stop in the window's Tab order — the button, which is what opens the detail.
    var keyView: NSView { button }

    override init(frame: NSRect) {
        super.init(frame: frame)
        button.bezelStyle = .recessed
        button.showsBorderOnlyWhileMouseInside = true
        button.controlSize = .regular
        button.font = .preferredFont(forTextStyle: .callout)
        button.imagePosition = .imageLeading
        button.lineBreakMode = .byTruncatingMiddle
        button.target = self
        button.action = #selector(toggleDetail)
        button.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        button.toolTip = "How the search was read, and what it could not look at"
        button.setAccessibilityHelp("Shows how the search was read, and what it could not look at.")
        button.translatesAutoresizingMaskIntoConstraints = false
        addSubview(button)
        NSLayoutConstraint.activate([
            button.topAnchor.constraint(equalTo: topAnchor),
            button.bottomAnchor.constraint(equalTo: bottomAnchor),
            button.leadingAnchor.constraint(equalTo: leadingAnchor),
            button.trailingAnchor.constraint(equalTo: trailingAnchor),
            button.widthAnchor.constraint(lessThanOrEqualToConstant: 260),
        ])

        let controller = NSViewController()
        controller.view = detail
        popover.contentViewController = controller
        // Transient: a click anywhere else, or Escape, puts it away — it is a disclosure, not a
        // place to work.
        popover.behavior = .transient
        detail.onRetry = { [weak self] in
            self?.popover.performClose(nil)
            self?.onRetry?()
        }
        detail.onClose = { [weak self] in
            self?.popover.performClose(nil)
            self?.onClose?()
        }
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { nil }

    /// Draw one state.
    ///
    /// `compact` is the few words beside the field and `count` the number after them (`nil` where
    /// nothing has run); `headline` opens the popover. `announce` asks VoiceOver to read it.
    /// `closable` is false where there is no search to clear.
    func show(
        compact: String, count: String?, headline: String, lines: [(String, Tone)],
        retry offer: Bool, closable: Bool, announce shouldAnnounce: Bool
    ) {
        let tone = lines.map(\.1).max() ?? .note
        let text = [compact, count].compactMap { $0 }.joined(separator: " \u{00B7} ")
        button.title = text
        switch tone {
        case .note:
            button.image = nil
        case .warning:
            button.image = NSImage(
                systemSymbolName: "exclamationmark.triangle.fill",
                accessibilityDescription: "Warning")
            button.contentTintColor = .systemOrange
        case .failure:
            button.image = NSImage(
                systemSymbolName: "exclamationmark.circle.fill", accessibilityDescription: "Problem")
            button.contentTintColor = .systemRed
        }
        if tone == .note { button.contentTintColor = nil }
        detail.show(headline: headline, lines: lines, retry: offer, closable: closable)

        let spoken = ([headline] + lines.map(\.0)).filter { !$0.isEmpty }.joined(separator: ". ")
        button.setAccessibilityLabel("Search status: \(text)")
        button.setAccessibilityValue(spoken)
        // A search's outcome is announced when it changes, because the caret stays in the
        // search field and nothing else would tell a VoiceOver user that the list behind it was
        // replaced. Notes about the text being typed are not: they change per keystroke, and
        // the field's own help carries them.
        if shouldAnnounce, spoken != lastSpoken {
            announce(spoken, from: self)
        }
        lastSpoken = spoken
    }

    private var lastSpoken = ""

    func hide() {
        popover.performClose(nil)
        lastSpoken = ""
    }

    /// Open the detail — the button's action, and what Return does on it with full keyboard
    /// access.
    @objc private func toggleDetail() {
        if popover.isShown {
            popover.performClose(nil)
        } else {
            popover.show(relativeTo: button.bounds, of: button, preferredEdge: .minY)
        }
    }
}

/// The popover's content: the headline, each line in its tone, and the two buttons.
private final class SearchStatusDetail: NSView {
    private let headline = NSTextField(wrappingLabelWithString: "")
    private let lines = NSStackView()
    private let retry = NSButton()
    private let close = NSButton()
    var onRetry: (() -> Void)?
    var onClose: (() -> Void)?

    override init(frame: NSRect) {
        super.init(frame: frame)
        headline.font = .preferredFont(forTextStyle: .headline)
        headline.textColor = .labelColor
        headline.isSelectable = true

        lines.orientation = .vertical
        lines.alignment = .leading
        lines.spacing = 4

        retry.title = "Try Again"
        retry.bezelStyle = .rounded
        retry.controlSize = .small
        retry.target = self
        retry.action = #selector(tapRetry)
        retry.toolTip = "Ask the mail Sift holds, and the servers, again"

        close.title = "Clear Search"
        close.bezelStyle = .rounded
        close.controlSize = .small
        close.target = self
        close.action = #selector(tapClose)
        close.toolTip = "Clear the search and go back to the folder (Escape)"

        let buttons = NSStackView(views: [NSView(), retry, close])
        buttons.orientation = .horizontal
        buttons.spacing = 8

        let stack = NSStackView(views: [headline, lines, buttons])
        stack.orientation = .vertical
        stack.alignment = .leading
        stack.spacing = 8
        stack.edgeInsets = NSEdgeInsets(top: 12, left: 14, bottom: 12, right: 14)
        stack.translatesAutoresizingMaskIntoConstraints = false
        addSubview(stack)
        NSLayoutConstraint.activate([
            stack.topAnchor.constraint(equalTo: topAnchor),
            stack.bottomAnchor.constraint(equalTo: bottomAnchor),
            stack.leadingAnchor.constraint(equalTo: leadingAnchor),
            stack.trailingAnchor.constraint(equalTo: trailingAnchor),
            widthAnchor.constraint(equalToConstant: 380),
            headline.widthAnchor.constraint(equalTo: stack.widthAnchor, constant: -28),
            lines.widthAnchor.constraint(equalTo: stack.widthAnchor, constant: -28),
            buttons.widthAnchor.constraint(equalTo: stack.widthAnchor, constant: -28),
        ])
        setAccessibilityElement(true)
        setAccessibilityRole(.group)
        setAccessibilityLabel("Search status")
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { nil }

    func show(
        headline text: String, lines detail: [(String, SearchStatusBar.Tone)], retry offer: Bool,
        closable: Bool
    ) {
        headline.stringValue = text
        headline.isHidden = text.isEmpty
        retry.isHidden = !offer
        close.isHidden = !closable
        lines.arrangedSubviews.forEach { $0.removeFromSuperview() }
        for (line, tone) in detail {
            let label = NSTextField(wrappingLabelWithString: line)
            label.font = .preferredFont(forTextStyle: .callout)
            label.isSelectable = true
            label.textColor =
                switch tone {
                case .note: .secondaryLabelColor
                case .warning: .systemOrange
                case .failure: .systemRed
                }
            label.preferredMaxLayoutWidth = 352
            lines.addArrangedSubview(label)
            label.widthAnchor.constraint(equalTo: lines.widthAnchor).isActive = true
        }
        lines.isHidden = detail.isEmpty
        retry.superview?.isHidden = !offer && !closable
    }

    @objc private func tapRetry() { onRetry?() }
    @objc private func tapClose() { onClose?() }
}
