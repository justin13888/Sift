import AppKit
import CSift

/// FR-45 — the event an invitation describes, drawn above the message that carried it.
///
/// **Native, and it answers nothing.** Drawn inside the body it would be markup a sender could
/// counterfeit. There is no Accept and no Decline because a response is a message, and Sift
/// sends none; there is no calendar behind it either. Every value is the sender's, normalized
/// and bounded by the layer as a subject is, and drawn as text: a location that is an address
/// on the web can be selected and copied, and is never a link that skips FR-30's confirmation.
final class InvitationCard: NSView {
    private let stack = NSStackView()

    override init(frame: NSRect) {
        super.init(frame: frame)
        translatesAutoresizingMaskIntoConstraints = false
        isHidden = true
        stack.orientation = .vertical
        stack.alignment = .leading
        stack.spacing = 4
        stack.edgeInsets = NSEdgeInsets(top: 0, left: 24, bottom: 16, right: 24)
        stack.translatesAutoresizingMaskIntoConstraints = false
        addSubview(stack)
        NSLayoutConstraint.activate([
            stack.topAnchor.constraint(equalTo: topAnchor),
            stack.bottomAnchor.constraint(equalTo: bottomAnchor),
            stack.leadingAnchor.constraint(equalTo: leadingAnchor),
            stack.trailingAnchor.constraint(equalTo: trailingAnchor),
        ])
        setAccessibilityElement(true)
        setAccessibilityRole(.group)
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { nil }

    /// Draw the open document's invitation, or hide where it has none.
    func show(app: OpaquePointer, token: String, declared: Bool) {
        stack.arrangedSubviews.forEach { $0.removeFromSuperview() }
        isHidden = true
        guard declared else { return }
        var event = SiftInvitation()
        let ok = SiftText.withBytes(token) { ptr, len in
            sift_document_invitation(UnsafeMutablePointer(app), ptr, len, &event) == Ok
        }
        guard ok else { return }

        let kind: InvitationWords.Kind =
            switch event.kind {
            case UInt32(SIFT_INVITATION_UPDATE): .update
            case UInt32(SIFT_INVITATION_CANCELLATION): .cancellation
            default: .request
            }
        let heading = InvitationWords.heading(kind)
        add(heading, font: .preferredFont(forTextStyle: .caption1), color: .secondaryLabelColor)
        add(text(event.title) ?? "(no title)", font: .preferredFont(forTextStyle: .headline))
        add(
            InvitationWords.when(
                start: moment(event.start), end: moment(event.end), repeats: event.repeats != 0))
        add(text(event.location))
        add(
            InvitationWords.organizer(
                name: text(event.organizer_name), address: text(event.organizer_address)),
            color: .secondaryLabelColor)
        setAccessibilityLabel(heading)
        isHidden = false
    }

    private func add(
        _ words: String?, font: NSFont = .preferredFont(forTextStyle: .body),
        color: NSColor = .labelColor
    ) {
        guard let words else { return }
        let line = NSTextField(wrappingLabelWithString: words)
        line.font = font
        line.textColor = color
        line.isSelectable = true
        // The body is what the window is for: a value the sender wrote long is cut here, and
        // the calendar part it came from is still in the message.
        line.maximumNumberOfLines = 3
        line.cell?.truncatesLastVisibleLine = true
        line.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        stack.addArrangedSubview(line)
        line.widthAnchor.constraint(lessThanOrEqualTo: stack.widthAnchor, constant: -48)
            .isActive = true
    }

    private func text(_ value: SiftStr) -> String? {
        let words = ReaderViewController.string(value)
        return words.isEmpty ? nil : words
    }

    private func moment(_ value: SiftMoment) -> InvitationWords.Moment? {
        let date = Date(timeIntervalSince1970: TimeInterval(value.millis) / 1000)
        switch value.form {
        case UInt32(SIFT_MOMENT_INSTANT): return .instant(date)
        case UInt32(SIFT_MOMENT_DAY): return .day(date)
        case UInt32(SIFT_MOMENT_CLOCK): return .clock(date, zone: text(value.zone))
        default: return nil
        }
    }
}
