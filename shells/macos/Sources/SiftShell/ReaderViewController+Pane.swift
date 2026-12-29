import AppKit
import CSift

/// A message's identity, as the pane compares it.
struct ShownMessage: Equatable {
    let id: SiftId
    static func == (one: Self, other: Self) -> Bool { one.id.same(as: other.id) }
}

/// What is on screen from one message to the next (#492): `PaneHold` decides, and this draws.
extension ReaderViewController {
    /// L-61, in seconds — `sift_foundation::limits::L61_READER_LOADING_DELAY`. The register and
    /// this line change together.
    static let loadingDelay: TimeInterval = 0.15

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
            forgetDocument()
            dark = false
            plain = false
            raw = false
            pane.empty()
            stopWaiting()
            showNothing()
            return
        }
        // A different message starts from the shipped default: the transform is a decision
        // about one message, and carrying it into the next one silently would make it a mode.
        if showing?.id.same(as: row.id) != true {
            dark = false
            plain = false
            raw = false
        }
        showing = row
        empty.isHidden = true

        guard let app else {
            forgetDocument()
            plain = false
            raw = false
            links = []
            unsubscribeDestination = nil
            drawWords(nil)
            return
        }
        let contrast = ReaderViewController.increasedContrast
        // Kept whether or not this open succeeds: a failed render is still the message on
        // screen, and a change of the preference is as good a reason to try it again as any.
        openApp = app
        openContrast = contrast
        ask(for: row, app: app, contrast: contrast)
    }

    /// Ask for `row`'s document, with the pane as `PaneHold` has it meanwhile. What a throttled
    /// open's retry calls too, so that it is waited for as the open was.
    func ask(for row: MessageRow, app: OpaquePointer, contrast: Bool) {
        let drawn = opened?.message.same(as: row.id) == true
        // The previous message's token dies now, before the next document exists (D-90), and
        // with it everything a control on screen could act through.
        if !drawn { revokeShown() }
        let (step, waits) = pane.ask(for: ShownMessage(id: row.id), drawn: drawn)
        if case .head(let keepsWords) = step {
            // Made now, so that it is ready for the document.
            _ = body
            drawEnvelopeAlone()
            if !keepsWords { failure.isHidden = true }
        }
        if waits { waitToSayLoading() }
        requestDocument(row, app: app, contrast: contrast)
    }

    /// Let go of everything that ties the reader to a document or to an answer. One still on
    /// its way is one nobody is waiting for; it is closed on arrival.
    private func forgetDocument() {
        pendingTicket = nil
        sourceTicket = nil
        opened = nil
        openToken = nil
        openApp = nil
        openContrast = nil
    }

    /// The document on screen is over, and stays drawn: a picture of a message, with no token
    /// under it and nothing a click on it can reach. Its links are not opened, its images not
    /// loaded, its attachments not saved, and its unsubscribe address not offered — neither
    /// for it nor for the message now chosen.
    private func revokeShown() {
        liveBody?.closeCurrent()
        opened = nil
        openToken = nil
        sourceTicket = nil
        verdictTicket = nil
        links = []
        unsubscribeDestination = nil
        attachments.hold()
    }

    /// The chosen message's envelope over an empty body. The words are the caller's to change.
    private func drawEnvelopeAlone() {
        closeFindBar()
        sealedNotice.isHidden = true
        hidePlainText()
        hideBars()
        attachments.clear()
        unsubscribe.isHidden = true
        liveBody?.clear()
        liveBody?.isHidden = false
        drawEnvelope()
        onFocusTargetMoved?()
    }

    /// Whether the message on screen can take an action, and a beep where it cannot: what is
    /// drawn is one message and what is chosen is another, so a press means neither for sure.
    func acts() -> Bool {
        if pane.isHolding { NSSound.beep() }
        return !pane.isHolding
    }

    /// The chosen message's envelope, in place of whatever was held. A find is about one
    /// message, so the bar closes with the one it was opened over.
    func drawEnvelope() {
        guard let row = showing else { return }
        if pane.isHolding { closeFindBar() }
        empty.isHidden = true
        subject.isHidden = false
        sender.isHidden = false
        received.isHidden = false
        showEnvelope(row)
    }

    /// Draw `words` in place of the chosen message, or nothing where there is no layer to have
    /// opened it. Whatever was on screen of it, or of the message before it, goes.
    func drawWords(_ words: String?) {
        drawEnvelopeAlone()
        if let row = showing { pane.stated(ShownMessage(id: row.id)) }
        stopWaiting()
        failure.isHidden = words == nil
        failure.stringValue = words ?? ""
    }

    /// Begin L-61's wait. One at a time: moving on does not begin another.
    private func waitToSayLoading() {
        stopWaiting()
        let wait = DispatchWorkItem { [weak self] in
            guard let self else { return }
            self.loadingWait = nil
            self.drawLoading()
        }
        loadingWait = wait
        DispatchQueue.main.asyncAfter(
            deadline: .now() + ReaderViewController.loadingDelay, execute: wait)
    }

    /// FR-9: a body that cannot be rendered degrades to a stated absence rather than to a
    /// blank pane, because a blank pane is indistinguishable from a bug.
    func showFailure(_ words: String) {
        // A message that failed to open is not being read, whatever an earlier render said.
        leave()
        // No text either: the failure stands in for every view, so the toggles are off. The
        // menu acts on an open message, and a body that failed to open is not one.
        plain = false
        raw = false
        opened = nil
        links = []
        unsubscribeDestination = nil
        // Cleared with the document it named. Nothing can reach the consent buttons while the
        // bar is hidden, so this is not the only guard — but a field that outlives its token is
        // one an added code path could use without noticing.
        openToken = nil
        drawWords(words)
        // NFR-27: a message that failed to open is a change the person did not cause and
        // cannot see from the list, where the keyboard is.
        announce(words, priority: .high, from: failure)
    }

    func stopWaiting() {
        loadingWait?.cancel()
        loadingWait = nil
    }

    /// The chosen message is taking long enough to say so.
    private func drawLoading() {
        guard pane.waited() else { return }
        drawEnvelopeAlone()
        failure.isHidden = false
        failure.stringValue = "Loading\u{2026}"
        // NFR-27: the pane changed under a selection made elsewhere — the list has the
        // keyboard — so the change is said aloud, quietly.
        announce("Loading message", priority: .low, from: failure)
    }

    /// The chosen message's document, in place of whatever was on screen: the envelope, the
    /// bars and the body in one turn of the loop.
    ///
    /// The engine draws a page a moment after it is given one, so the body is the last of them
    /// to change on screen. That moment is the web view's, and only a second one beside it
    /// would hide it, which D-54 does not allow.
    func draw(_ document: Opened, row: MessageRow, app: OpaquePointer) {
        drawEnvelope()
        stopWaiting()
        let loaded = pane.drew(ShownMessage(id: row.id))
        opened = document
        // Whatever hid the body was a view of what was held; this document's own view of it, if
        // it has one, hides it again.
        body.isHidden = false
        present(document, row: row, app: app)
        onFocusTargetMoved?()
        // Once for each message chosen: a transform, allowed images or a verdict draw the same
        // message again, and it has been heard.
        if loaded { announce("Message loaded", priority: .low, from: view) }
    }
}
