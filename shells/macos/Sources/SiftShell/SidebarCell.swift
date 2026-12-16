import AppKit

/// One sidebar row: a symbol and a title — on an account's row its status beneath the title
/// (#250), on a folder's its unread count at the trailing edge (#285), and on a smart folder's
/// its match count there (FR-44).
final class SidebarCell: NSTableCellView {
    private let stack: NSStackView
    private let statusIcon = NSImageView()
    private let statusText = NSTextField(labelWithString: "")
    private let statusLine: NSStackView
    private let unreadText = NSTextField(labelWithString: "")
    /// #283's coloured dot at the trailing edge of an account's row, which opens its popover.
    private let dot = NSButton()
    /// What clicking the dot does — the sidebar opens the account's popover.
    var onDot: (() -> Void)?

    /// Where an account's popover points.
    var statusAnchor: NSView? { dot.isHidden ? nil : dot }

    /// Show the account's dot in its standing's colour, or nothing on a row that is not an
    /// account. Labelled in words, so the colour is never the only thing that says it.
    func show(dot diagnosis: AccountDiagnosis?, account: String) {
        guard let diagnosis else {
            dot.isHidden = true
            return
        }
        dot.isHidden = false
        dot.contentTintColor = diagnosis.standing.colour
        dot.setAccessibilityLabel("Status of \(account): \(diagnosis.headline)")
        dot.toolTip = diagnosis.headline
    }

    @objc private func dotClicked() { onDot?() }

    /// Show an account's status beneath its title, or nothing on a row that is not an account.
    func show(status: AccountStatus?) {
        guard let status else {
            statusLine.isHidden = true
            return
        }
        statusLine.isHidden = false
        statusText.stringValue = status.text
        statusIcon.image = NSImage(systemSymbolName: status.symbol, accessibilityDescription: nil)
        statusIcon.contentTintColor = status.tint
    }

    /// Show a folder's unread count, or nothing where there is none.
    func show(unread: Int) {
        show(count: unread == 0 ? "" : unread.formatted())
    }

    /// Show a count already in words at the trailing edge — a smart folder's `99+` — or
    /// nothing where it is empty.
    func show(count: String) {
        unreadText.isHidden = count.isEmpty
        unreadText.stringValue = count
    }

    init(identifier: NSUserInterfaceItemIdentifier) {
        let image = NSImageView()
        let text = NSTextField(labelWithString: "")
        text.font = .preferredFont(forTextStyle: .body)
        text.lineBreakMode = .byTruncatingTail
        text.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        statusText.font = .preferredFont(forTextStyle: .caption1)
        statusText.textColor = .secondaryLabelColor
        statusText.lineBreakMode = .byTruncatingTail
        statusIcon.symbolConfiguration = NSImage.SymbolConfiguration(textStyle: .caption1)
        unreadText.font = .monospacedDigitSystemFont(
            ofSize: NSFont.preferredFont(forTextStyle: .callout).pointSize, weight: .regular)
        unreadText.textColor = .secondaryLabelColor
        unreadText.alignment = .right
        unreadText.isHidden = true
        unreadText.setContentCompressionResistancePriority(.required, for: .horizontal)
        unreadText.setContentHuggingPriority(.required, for: .horizontal)
        unreadText.translatesAutoresizingMaskIntoConstraints = false
        dot.isBordered = false
        dot.bezelStyle = .regularSquare
        dot.imagePosition = .imageOnly
        dot.image = NSImage(systemSymbolName: "circle.fill", accessibilityDescription: nil)
        dot.symbolConfiguration = NSImage.SymbolConfiguration(pointSize: 8, weight: .regular)
        dot.setButtonType(.momentaryChange)
        dot.isHidden = true
        dot.setContentCompressionResistancePriority(.required, for: .horizontal)
        dot.setContentHuggingPriority(.required, for: .horizontal)
        dot.translatesAutoresizingMaskIntoConstraints = false
        // The row speaks for itself as one sentence; its parts are not read twice.
        statusIcon.setAccessibilityElement(false)
        statusText.setAccessibilityElement(false)
        unreadText.setAccessibilityElement(false)
        statusLine = NSStackView(views: [statusIcon, statusText])
        statusLine.orientation = .horizontal
        statusLine.spacing = 3
        statusLine.isHidden = true
        let lines = NSStackView(views: [text, statusLine])
        lines.orientation = .vertical
        lines.alignment = .leading
        lines.spacing = 1
        stack = NSStackView(views: [image, lines])
        stack.orientation = .horizontal
        stack.alignment = .centerY
        stack.spacing = 6
        stack.translatesAutoresizingMaskIntoConstraints = false
        super.init(frame: .zero)
        self.identifier = identifier
        addSubview(stack)
        addSubview(unreadText)
        addSubview(dot)
        dot.target = self
        dot.action = #selector(dotClicked)
        textField = text
        imageView = image
        NSLayoutConstraint.activate([
            stack.leadingAnchor.constraint(equalTo: leadingAnchor, constant: 4),
            stack.centerYAnchor.constraint(equalTo: centerYAnchor),
            stack.topAnchor.constraint(greaterThanOrEqualTo: topAnchor, constant: 3),
            stack.bottomAnchor.constraint(lessThanOrEqualTo: bottomAnchor, constant: -3),
            stack.trailingAnchor.constraint(lessThanOrEqualTo: unreadText.leadingAnchor, constant: -4),
            unreadText.trailingAnchor.constraint(equalTo: trailingAnchor, constant: -6),
            unreadText.centerYAnchor.constraint(equalTo: centerYAnchor),
            stack.trailingAnchor.constraint(lessThanOrEqualTo: dot.leadingAnchor, constant: -4),
            dot.trailingAnchor.constraint(equalTo: trailingAnchor, constant: -6),
            dot.centerYAnchor.constraint(equalTo: centerYAnchor),
            dot.widthAnchor.constraint(equalToConstant: 16),
            dot.heightAnchor.constraint(equalToConstant: 16),
        ])
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("not used") }
}
