import AppKit
import CSift

extension ReaderViewController {
    /// Re-render the open message with the transform flipped.
    func toggleDarkTransform(app: OpaquePointer?) {
        guard acts() else { return }
        dark.toggle()
        render(showing, app: app)
    }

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
        guard acts() else { return }
        let wanted = !plain
        plain = wanted
        // One text view serves both, so asking for one view leaves the other.
        if wanted { raw = false }
        closeFindBar()
        // The document arrives later (#258); where the plain view cannot be drawn from it,
        // `present` puts the toggle back and beeps then.
        render(showing, app: app)
    }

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
        guard acts() else { return }
        let wanted = !raw
        raw = wanted
        if wanted { plain = false }
        closeFindBar()
        // As the plain view: a source that cannot be shown beeps when its answer arrives.
        render(showing, app: app)
    }

    /// The text view in place of the body, holding `text` and named for what it holds.
    func showText(_ text: String, label: String) {
        sourceShown = nil
        liveBody?.isHidden = true
        plainText.string = text
        plainText.setAccessibilityLabel(label)
        plainScroll.isHidden = false
        plainText.scrollToBeginningOfDocument(nil)
    }

    /// Hide what is said about a document above its body: what was withheld, and its event.
    func hideBars() {
        blockedBar.isHidden = true
        invitation.isHidden = true
    }

    /// Put the rendered view back, emptying the text so nothing of a message outlives it.
    func hidePlainText() {
        sourceShown = nil
        plainScroll.isHidden = true
        plainText.string = ""
    }

    /// The open document's text, as `sift_document_text` hands it over. `nil` where the layer
    /// refused, which a revoked token is the only way to cause.
    static func documentText(app: OpaquePointer, token: String) -> String? {
        var text = SiftStr()
        let ok = SiftText.withBytes(token) { ptr, len in
            sift_document_text(UnsafeMutablePointer(app), ptr, len, &text) == Ok
        }
        return ok ? ReaderViewController.string(text) : nil
    }

    /// The system's increased-contrast preference, read at every open rather than cached, so
    /// a document always reflects the setting as it was when it was rendered.
    static var increasedContrast: Bool {
        NSWorkspace.shared.accessibilityDisplayShouldIncreaseContrast
    }

    /// Re-open the message on screen when the display options change, where the preference
    /// has anything to act on: it only moves the transform's threshold, so with the transform
    /// off, or with the preference unchanged since the open, the document would render byte
    /// for byte the same and re-opening would only mint a token and redraw.
    @objc func displayOptionsChanged(_: Notification) {
        guard dark, let app = openApp, let row = showing,
              openContrast != ReaderViewController.increasedContrast else { return }
        render(row, app: app)
    }

    /// Ask for `row`'s whole source — D-126, through the same queue as the body (#258).
    func requestSource(_ row: MessageRow, app: OpaquePointer) {
        relay.app = app
        let context = Unmanaged.passRetained(relay).toOpaque()
        var ticket: UInt64 = 0
        let status = sift_request_source(
            UnsafeMutablePointer(app), row.id,
            { context, ticket, status, _, source in
                guard let context else { return }
                let relay = Unmanaged<ReaderRelay>.fromOpaque(context).takeRetainedValue()
                guard let me = relay.reader else { return }
                // Copied out at once: the text is the callback's alone (D-66).
                me.sourceArrived(
                    ticket: ticket, source: status == Ok ? ReaderViewController.string(source) : nil)
            },
            context, &ticket)
        guard status == Ok else {
            Unmanaged<ReaderRelay>.fromOpaque(context).release()
            sourceTicket = nil
            sourceArrived(ticket: 0, source: nil)
            return
        }
        sourceTicket = ticket
    }

    /// The answer to `requestSource`. Where no source can be shown — the provider has no
    /// whole-message form, the source is past L-36, the fetch failed — the view goes back to the
    /// rendered body and the request beeps, for the reason the plain-text toggle does.
    private func sourceArrived(ticket: UInt64, source: String?) {
        guard ticket == 0 || ticket == sourceTicket else { return }
        sourceTicket = nil
        guard raw, let row = showing, let app = openApp else { return }
        guard let source else {
            raw = false
            NSSound.beep()
            // Opened again rather than redrawn under the token on screen: the body view closes
            // the token it holds before it shows one, and that would be this one.
            render(row, app: app)
            return
        }
        showText(source, label: "Message source")
        sourceShown = row.id
    }
}
