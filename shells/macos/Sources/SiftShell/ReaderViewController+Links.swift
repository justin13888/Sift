import AppKit
import CSift

extension ReaderViewController {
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
    func showUnsubscribe(app: OpaquePointer, token: String, declared: Bool) {
        guard declared else {
            unsubscribe.isHidden = true
            unsubscribeDestination = nil
            return
        }
        var offered = SiftUnsubscribe()
        let read = SiftText.withBytes(token) { ptr, len in
            sift_document_unsubscribe(UnsafeMutablePointer(app), ptr, len, &offered) == Ok
        }
        guard read else {
            unsubscribe.isHidden = true
            unsubscribeDestination = nil
            return
        }
        let link = offered.link
        let words = UnsubscribeWords(
            host: SiftText.string(offered.host),
            displayed: SiftText.string(link.displayed),
            wrapper: link.wrapper.ptr == nil ? nil : SiftText.string(link.wrapper),
            needsAMailHandler: link.needs_a_mail_handler != 0,
            unencrypted: offered.unencrypted != 0,
            unattested: offered.unattested != 0)
        unsubscribeDestination = (SiftText.string(link.target), words)
        unsubscribe.isHidden = false
        unsubscribe.title = words.button
    }

    @objc func tapUnsubscribe() {
        guard let (target, words) = unsubscribeDestination else { return }
        confirm(
            target, question: words.question, detail: words.detail, button: words.confirm)
    }

    /// This document's links, copied out of the layer.
    static func links(app: OpaquePointer, token: String) -> [Link] {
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
    func confirmOpen(_ url: URL) {
        let written = url.absoluteString
        guard let link = links.first(where: { $0.asWritten == written || $0.target == written })
        else {
            // A navigation the layer never listed. The document is sender-controlled and the
            // link table is not, so the honest answer is to refuse rather than to fall back on
            // the shell's own reading of an address the layer did not vouch for.
            return
        }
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
        confirm(
            link.target,
            question: link.needsAMailHandler ? "Open this in your mail app?" : "Open this link?",
            detail: text,
            button: link.needsAMailHandler ? "Open in Mail App" : "Open in Browser")
    }

    /// The one sheet every address leaves through, a body's link or FR-42's destination.
    private func confirm(_ target: String, question: String, detail: String, button: String) {
        guard let window = view.window else { return }
        let alert = NSAlert()
        alert.messageText = question
        alert.informativeText = detail
        alert.addButton(withTitle: button)
        alert.addButton(withTitle: "Cancel")
        alert.beginSheetModal(for: window) { response in
            guard response == .alertFirstButtonReturn, let url = URL(string: target) else {
                return
            }
            NSWorkspace.shared.open(url)
        }
    }
}
