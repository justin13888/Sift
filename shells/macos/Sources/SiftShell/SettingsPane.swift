import AppKit

/// One tab of the settings window: a scrolling column of sections, each a two-column form.
///
/// **A form, as the platform lays one out.** Each section is a grid whose first column holds the
/// labels, aligned to their trailing edge, and whose second holds the controls, aligned to their
/// leading edge, with checkboxes in the control column carrying their own titles. That is the
/// layout of the system's own settings panes, and it is what lets a row's label be read with its
/// control at a glance.
final class SettingsPane: NSViewController {
    let topic: SettingsTopic
    private let stack = NSStackView()

    /// The width a wrapping line may take before it wraps. A label in a grid has no width of its
    /// own to wrap at; without this it is one line as wide as its text.
    static let wrapWidth: CGFloat = 400

    /// Every tab is the same size, so switching tabs does not resize the window under the
    /// pointer that chose the tab.
    static let size = NSSize(width: 620, height: 460)

    init(topic: SettingsTopic) {
        self.topic = topic
        super.init(nibName: nil, bundle: nil)
        title = topic.title
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { nil }

    override func loadView() {
        stack.orientation = .vertical
        stack.alignment = .leading
        stack.spacing = 8
        stack.edgeInsets = NSEdgeInsets(top: 20, left: 24, bottom: 20, right: 24)
        stack.translatesAutoresizingMaskIntoConstraints = false

        let scroll = NSScrollView(frame: NSRect(origin: .zero, size: SettingsPane.size))
        scroll.hasVerticalScroller = true
        scroll.drawsBackground = false

        // **A scroll view does not lay out what it scrolls.** A document view left translating
        // its autoresizing mask keeps the zero frame it was created with, so a stack pinned to
        // its four edges is pinned to nothing, and every row's own width constraint then
        // contradicts a container that is zero wide. That is what the empty settings window
        // was: nineteen rows, all present, laid out into 0x0 and reported by nobody.
        //
        // Every other scroll view in this shell holds a table or a text view, which size
        // themselves. This one holds a plain view, so it is sized here — pinned to the clip
        // view's width, with its height coming from the stack.
        //
        // **Flipped**, because a scroll view's origin is the bottom-left of an ordinary view.
        // With the default geometry the first row lands at the bottom of the document and the
        // tab opens showing the end of its list — which reads as a different bug from the one
        // above and has the same fix nowhere near it.
        let document = FlippedView()
        document.translatesAutoresizingMaskIntoConstraints = false
        document.addSubview(stack)
        scroll.documentView = document
        NSLayoutConstraint.activate([
            document.topAnchor.constraint(equalTo: scroll.contentView.topAnchor),
            document.leadingAnchor.constraint(equalTo: scroll.contentView.leadingAnchor),
            document.trailingAnchor.constraint(equalTo: scroll.contentView.trailingAnchor),
            document.widthAnchor.constraint(equalTo: scroll.contentView.widthAnchor),
            stack.topAnchor.constraint(equalTo: document.topAnchor),
            stack.leadingAnchor.constraint(equalTo: document.leadingAnchor),
            stack.trailingAnchor.constraint(equalTo: document.trailingAnchor),
            stack.bottomAnchor.constraint(equalTo: document.bottomAnchor),
        ])
        view = scroll
        preferredContentSize = SettingsPane.size
    }

    /// Empty the tab, for a redraw from the layer.
    func clear() {
        stack.arrangedSubviews.forEach { $0.removeFromSuperview() }
    }

    /// Start a section: an optional heading and an explanatory line, then a form to fill.
    ///
    /// A section after the first is set apart by space, which is how the platform separates
    /// groups in a settings pane without drawing a box round each.
    func section(_ heading: String? = nil, note: String? = nil) -> NSGridView {
        if let last = stack.arrangedSubviews.last {
            stack.setCustomSpacing(22, after: last)
        }
        if let heading {
            let label = NSTextField(labelWithString: heading)
            label.font = .preferredFont(forTextStyle: .headline)
            stack.addArrangedSubview(label)
        }
        if let note { stack.addArrangedSubview(SettingsPane.note(note)) }

        let grid = NSGridView(numberOfColumns: 2, rows: 0)
        grid.rowSpacing = 8
        grid.columnSpacing = 10
        grid.rowAlignment = .firstBaseline
        grid.column(at: 0).xPlacement = .trailing
        grid.column(at: 1).xPlacement = .leading
        stack.addArrangedSubview(grid)
        return grid
    }

    /// A line in the tab that is not a form — what the tab holds when it has nothing else.
    func message(_ text: String) {
        stack.addArrangedSubview(SettingsPane.note(text))
    }

    /// A secondary line that wraps.
    static func note(_ text: String) -> NSTextField {
        let label = NSTextField(wrappingLabelWithString: text)
        label.font = .preferredFont(forTextStyle: .caption1)
        label.textColor = .secondaryLabelColor
        label.preferredMaxLayoutWidth = wrapWidth
        return label
    }
}

/// A form row's label: the setting's words, followed by a colon, as a Mac form writes them.
func formLabel(_ words: String) -> NSTextField {
    NSTextField(labelWithString: words + ":")
}

extension NSGridView {
    /// A row whose control speaks for itself — a checkbox, a button, a line under the one above.
    func addRow(control: NSView) {
        addRow(with: [NSGridCell.emptyContentView, control])
    }

    /// A row with a label before its control.
    func addRow(label: String, control: NSView) {
        addRow(with: [formLabel(label), control])
    }
}

/// A view whose origin is its top-left.
///
/// AppKit's is the bottom-left, which is the right answer for a canvas and the wrong one for a
/// list inside a scroll view: the content is laid out upwards from the bottom and the scroll
/// opens at the end of it.
final class FlippedView: NSView {
    override var isFlipped: Bool { true }
}
