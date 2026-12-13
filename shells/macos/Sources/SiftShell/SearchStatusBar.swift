import AppKit

/// FR-19's search status, as a strip that takes its own place above the list.
///
/// **It used to be a bare label floated over the list**, and over a full list it was text on
/// text: the interpretation, the caveats and the server's failures all landed on top of the
/// rows they described, with nothing behind them. This is a strip with a background, in the
/// list's column, that pushes the rows down rather than covering them.
///
/// It says, in this order: what is being shown (the query as a scope, the count, and where the
/// results came from); what in the query was not understood; what the search could not look
/// at. A retry is offered where asking again may help, and the close button is the way back to
/// the folder.
///
/// The view draws what it is given and decides nothing: the window puts the outcome into words.
final class SearchStatusBar: NSView {
    /// What kind of line a detail is. The colour is never the only signal — every line carries
    /// its own words — so it reads the same to VoiceOver and in any appearance.
    enum Tone { case note, warning, failure }

    private let title = NSTextField(labelWithString: "")
    private let details = NSStackView()
    private let retry = NSButton()
    private let close = NSButton()
    var onRetry: (() -> Void)?
    var onClose: (() -> Void)?

    override init(frame: NSRect) {
        super.init(frame: frame)
        // The header material is the platform's own for a strip under a toolbar: opaque
        // enough to read on in either appearance, and it follows the window's state.
        let background = NSVisualEffectView()
        background.material = .headerView
        background.blendingMode = .withinWindow
        background.state = .followsWindowActiveState
        let separator = NSBox()
        separator.boxType = .separator

        title.font = .preferredFont(forTextStyle: .headline)
        title.textColor = .labelColor
        title.lineBreakMode = .byTruncatingMiddle
        title.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)

        details.orientation = .vertical
        details.alignment = .leading
        details.spacing = 3

        retry.title = "Try Again"
        retry.bezelStyle = .rounded
        retry.controlSize = .small
        retry.target = self
        retry.action = #selector(tapRetry)
        retry.isHidden = true

        close.image = NSImage(
            systemSymbolName: "xmark.circle.fill", accessibilityDescription: "Clear Search")
        close.isBordered = false
        close.contentTintColor = .secondaryLabelColor
        close.target = self
        close.action = #selector(tapClose)
        close.toolTip = "Clear the search and go back to the folder (Escape)"
        close.setAccessibilityLabel("Clear Search")

        let header = NSStackView(views: [title, retry, close])
        header.orientation = .horizontal
        header.alignment = .centerY
        header.spacing = 8
        title.setContentHuggingPriority(.defaultLow, for: .horizontal)

        let stack = NSStackView(views: [header, details])
        stack.orientation = .vertical
        stack.alignment = .leading
        stack.spacing = 4
        stack.edgeInsets = NSEdgeInsets(top: 8, left: 14, bottom: 9, right: 10)

        for v in [background, stack, separator] as [NSView] {
            v.translatesAutoresizingMaskIntoConstraints = false
            addSubview(v)
        }
        NSLayoutConstraint.activate([
            background.topAnchor.constraint(equalTo: topAnchor),
            background.bottomAnchor.constraint(equalTo: bottomAnchor),
            background.leadingAnchor.constraint(equalTo: leadingAnchor),
            background.trailingAnchor.constraint(equalTo: trailingAnchor),
            stack.topAnchor.constraint(equalTo: topAnchor),
            stack.bottomAnchor.constraint(equalTo: separator.topAnchor),
            stack.leadingAnchor.constraint(equalTo: leadingAnchor),
            stack.trailingAnchor.constraint(equalTo: trailingAnchor),
            header.widthAnchor.constraint(equalTo: stack.widthAnchor, constant: -24),
            details.widthAnchor.constraint(equalTo: stack.widthAnchor, constant: -24),
            separator.leadingAnchor.constraint(equalTo: leadingAnchor),
            separator.trailingAnchor.constraint(equalTo: trailingAnchor),
            separator.bottomAnchor.constraint(equalTo: bottomAnchor),
        ])

        // One group for VoiceOver, so the strip is read as a unit and its buttons are found
        // inside it.
        setAccessibilityElement(true)
        setAccessibilityRole(.group)
        setAccessibilityLabel("Search status")
        isHidden = true
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { nil }

    /// Draw one state. `announce` asks VoiceOver to read it. An empty title hides the header's
    /// text (the strip then carries only notes about a query not yet run); `closable` is false
    /// in that case too, because there is no search to clear.
    func show(
        title text: String, lines: [(String, Tone)], retry offer: Bool, closable: Bool,
        announce: Bool
    ) {
        title.stringValue = text
        title.isHidden = text.isEmpty
        retry.isHidden = !offer
        close.isHidden = !closable
        details.arrangedSubviews.forEach { $0.removeFromSuperview() }
        for (line, tone) in lines {
            let label = NSTextField(wrappingLabelWithString: line)
            label.font = .preferredFont(forTextStyle: .callout)
            label.isSelectable = true
            label.textColor =
                switch tone {
                case .note: .secondaryLabelColor
                case .warning: .systemOrange
                case .failure: .systemRed
                }
            label.preferredMaxLayoutWidth = 0
            details.addArrangedSubview(label)
            label.widthAnchor.constraint(equalTo: details.widthAnchor).isActive = true
        }
        details.isHidden = lines.isEmpty
        let spoken = ([text] + lines.map(\.0)).filter { !$0.isEmpty }.joined(separator: ". ")
        setAccessibilityValue(spoken)
        let wasHidden = isHidden
        isHidden = false
        // A search's outcome is announced when it changes, because the caret stays in the
        // search field and nothing else would tell a VoiceOver user that the list behind it was
        // replaced. Notes about the text being typed are not: they change per keystroke, and
        // the field's own help carries them.
        if announce, wasHidden || spoken != lastSpoken {
            NSAccessibility.post(
                element: self, notification: .announcementRequested,
                userInfo: [
                    .announcement: spoken,
                    .priority: NSAccessibilityPriorityLevel.medium.rawValue,
                ])
        }
        lastSpoken = spoken
    }

    private var lastSpoken = ""

    func hide() {
        isHidden = true
        lastSpoken = ""
    }

    @objc private func tapRetry() { onRetry?() }
    @objc private func tapClose() { onClose?() }
}
