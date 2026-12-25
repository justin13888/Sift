import AppKit
import CSift

extension ReaderViewController {
    /// FR-8 — the user accepted the withheld content, once or for this sender.
    ///
    /// **Re-rendering is the whole of the effect**, and it is deliberate rather than lazy: the
    /// document is opened again, so the layer decides afresh what may be fetched and the bar
    /// redraws from what it now says. Reaching into the open view to unblock things would put
    /// a second copy of the policy on this side of the boundary, where it could disagree with
    /// the first.
    func allowRemoteContent(durable: Bool, app: OpaquePointer?) {
        guard let app, let token = openToken else { return }
        let ok = SiftText.withBytes(token) { ptr, len in
            sift_allow_remote_content(UnsafeMutablePointer(app), ptr, len, durable ? 1 : 0) == Ok
        }
        guard ok else {
            // The layer refused — a revoked token, or a sender nothing authenticated. Saying
            // nothing would leave a button that visibly does nothing, which is the defect
            // this method exists to fix arriving by a different door.
            NSSound.beep()
            return
        }
        render(showing, app: app)
    }

    /// `read.allow-remote-content-for-sender` — the bar's *Always Load From This Sender*,
    /// from the menu and the palette (#198). The same call, so the two cannot disagree; the
    /// layer offers the action only where the open sender is attested, and refuses it anyway
    /// where it is not.
    func allowRemoteContentForSender(app: OpaquePointer?) {
        _ = view
        guard openToken != nil else {
            NSSound.beep()
            return
        }
        allowRemoteContent(durable: true, app: app)
    }

    /// D-122 — `account` is back from the job a call was refused for (#233). A body is no
    /// longer refused — it is queued behind the job (#258) — so this only asks again for a
    /// message of that account whose open failed outright; one on screen or on its way is left
    /// alone.
    func accountReturned(_ account: SiftId) {
        _ = view
        guard let showing, showing.account.same(as: account), let openApp, openToken == nil,
            pendingTicket == nil
        else { return }
        show(showing, app: openApp)
    }

    /// Ask the layer for `row`'s body, and show that it is being fetched (#258).
    ///
    /// **Never waits.** The layer answers from its cache, or queues the request for whatever
    /// has the account — a sync serves it between its pages — and the answer arrives on this
    /// loop through `documentArrived`. A different message clears the pane to a loading state
    /// at once; the same message re-rendered (the transform, a contrast change, loading withheld
    /// content) keeps what is on screen until its new document replaces it.
    func requestDocument(_ row: MessageRow, app: OpaquePointer, contrast: Bool) {
        if opened?.message.same(as: row.id) != true {
            opened = nil
            sourceTicket = nil
            failure.isHidden = false
            failure.stringValue = "Loading\u{2026}"
            // NFR-27: the pane changed under a selection made elsewhere — the list has the
            // keyboard — so the change is said aloud, quietly.
            announce("Loading message", priority: .low, from: failure)
            sealedNotice.isHidden = true
            hidePlainText()
            hideBars()
            attachments.clear()
            unsubscribe.isHidden = true
            unsubscribeDestination = nil
            links = []
            // The previous message's token dies now, before the next document exists (D-90).
            liveBody?.clear()
            openToken = nil
        }
        // The relay is retained for the request and released by the one answer the layer
        // guarantees it — never the reader itself (#98, see `ReaderRelay`).
        relay.app = app
        let context = Unmanaged.passRetained(relay).toOpaque()
        var ticket: UInt64 = 0
        let status = sift_request_document(
            UnsafeMutablePointer(app), row.id, dark ? 1 : 0, contrast ? 1 : 0,
            { context, ticket, status, retryAfter, document in
                guard let context else { return }
                let relay = Unmanaged<ReaderRelay>.fromOpaque(context).takeRetainedValue()
                guard let me = relay.reader else {
                    // Nobody is left to draw it, so no token outlives the answer.
                    if let document {
                        ReaderViewController.close(
                            token: ReaderViewController.string(document.pointee.token),
                            app: relay.app)
                    }
                    return
                }
                // **Receive, record, return** — D-48. The document's strings are copied here.
                me.documentArrived(
                    ticket: ticket, status: status, retryAfter: retryAfter,
                    document: document.map { ReaderViewController.opened($0.pointee, for: me) })
            },
            context, &ticket)
        guard status == Ok else {
            Unmanaged<ReaderRelay>.fromOpaque(context).release()
            pendingTicket = nil
            showFailure("This message could not be displayed.")
            return
        }
        pendingTicket = ticket
    }

    /// A document's record, copied out of the layer for the message the reader asked for.
    private static func opened(_ document: SiftDocument, for reader: ReaderViewController)
        -> Opened
    {
        Opened(
            message: reader.showing?.id ?? SiftId.zero,
            html: ReaderViewController.string(document.html),
            token: ReaderViewController.string(document.token),
            blocked: document.blocked,
            imagesHeld: document.images_held_seconds,
            mayAlwaysAllow: document.may_always_allow != 0,
            hasUnsubscribe: document.has_unsubscribe != 0,
            hasInvitation: document.has_invitation != 0,
            sealed: document.sealed,
            scheme: document.scheme,
            verifying: document.verifying != 0)
    }

    /// The answer to `requestDocument`, on the main loop.
    ///
    /// **An answer the reader has moved on from is dropped** — the selection changed, or the
    /// message was asked for again, while this one was fetched — and a document that came with
    /// it is closed at once, so no token outlives a render nobody sees.
    private func documentArrived(
        ticket: UInt64, status: SiftStatus, retryAfter: UInt64, document: Opened?
    ) {
        guard ticket == pendingTicket, let row = showing, let app = openApp else {
            // `show(nil)` clears `openApp`, so the layer the request went to is the relay's.
            StaleAnswer.close(
                token: document?.token, openApp: openApp, relayApp: relay.app,
                using: ReaderViewController.close)
            return
        }
        pendingTicket = nil
        guard status == Ok, let document else {
            if status == Throttled {
                waitForProvider(row, app: app, retryAfter: retryAfter)
            } else {
                showFailure("This message could not be displayed.")
            }
            return
        }
        throttles = 0
        opened = document
        present(document, row: row, app: app)
        announce("Message loaded", priority: .low, from: view)
        if document.verifying { requestVerdict(document, app: app) }
    }

    /// Ask what the sender's verdict, read behind a body drawn from the cache, changes (#269).
    /// The layer already queued the read; this asks to hear its answer. Asked too for a body
    /// drawn before the filter engine was built (#120), and answered when it has been.
    private func requestVerdict(_ document: Opened, app: OpaquePointer) {
        relay.app = app
        let context = Unmanaged.passRetained(relay).toOpaque()
        var ticket: UInt64 = 0
        let status = sift_request_verdict(
            UnsafeMutablePointer(app), document.message,
            { context, ticket, status, _, reconsidered in
                guard let context else { return }
                let relay = Unmanaged<ReaderRelay>.fromOpaque(context).takeRetainedValue()
                guard let me = relay.reader else { return }
                // Receive, record, return — D-48.
                let answer = status == Ok ? reconsidered.map { $0.pointee } : nil
                me.verdictArrived(
                    ticket: ticket,
                    mayAlwaysAllow: answer.map { $0.may_always_allow != 0 },
                    permitsMore: answer.map { $0.permits_more != 0 } ?? false,
                    declaresUnsubscribe: answer.map { $0.declares_unsubscribe != 0 } ?? false)
            },
            context, &ticket)
        guard status == Ok else {
            Unmanaged<ReaderRelay>.fromOpaque(context).release()
            verdictTicket = nil
            return
        }
        verdictTicket = ticket
    }

    /// The answer to `requestVerdict`, for the document still on screen only.
    ///
    /// **The body is opened again only where the answer permits content it withheld** — an
    /// allowed sender's images, which only a new document can load. Otherwise the bar is
    /// redrawn where the verdict changed whether the sender can be always allowed, and nothing
    /// else moves: the layer already judges the document on screen by the verdict.
    ///
    /// The unsubscribe button is read again on every answer: the same read brings the address
    /// the message's header declares, and the verdict decides the warning (D-138).
    private func verdictArrived(
        ticket: UInt64, mayAlwaysAllow: Bool?, permitsMore: Bool, declaresUnsubscribe: Bool
    ) {
        guard ticket == verdictTicket else { return }
        verdictTicket = nil
        guard let mayAlwaysAllow, let row = showing, let app = openApp, let opened,
            opened.message.same(as: row.id), opened.token == openToken
        else { return }
        let arrival = UnsubscribeArrival(
            opensAgain: permitsMore, known: opened.hasUnsubscribe, declared: declaresUnsubscribe,
            raw: raw, sealed: opened.sealed != UInt32(SIFT_SEALED_NONE))
        if arrival.step == .openAgain {
            render(row, app: app)
            return
        }
        self.opened = opened.allowing(mayAlwaysAllow, hasUnsubscribe: arrival.offers)
        if arrival.step == .redraw {
            showUnsubscribe(app: app, token: opened.token, declared: arrival.offers)
        }
        guard mayAlwaysAllow != opened.mayAlwaysAllow else { return }
        // The bar is drawn only over the rendered view; the plain, raw and sealed views hide it,
        // and leaving them opens the body again, under the verdict now stored.
        guard !raw, !plain, !blockedBar.isHidden else { return }
        blockedBar.show(
            app: app, token: opened.token, blocked: opened.blocked, held: blockedBar.heldSeconds,
            mayAlwaysAllow: mayAlwaysAllow)
    }

    /// The provider asked Sift to wait (#258): say so, and ask again after the delay it named
    /// — only while the same message is still the one on screen, and not forever.
    private func waitForProvider(_ row: MessageRow, app: OpaquePointer, retryAfter: UInt64) {
        throttles += 1
        guard throttles <= ReaderViewController.throttleRetries else {
            throttles = 0
            showFailure("The mail server is limiting requests. Select the message again to retry.")
            return
        }
        // At least a second, and never longer than a minute: a delay the server names is a
        // floor, and a reader that waits an hour on its word is one nobody watches.
        let seconds = min(max(Double(retryAfter) / 1000, 1), 60)
        failure.isHidden = false
        failure.stringValue =
            "The mail server asked Sift to wait. Trying again in \(Int(seconds.rounded(.up))) s\u{2026}"
        announce(failure.stringValue, from: failure)
        // A body closed in the meantime (#359) stays closed: only its reopen asks again.
        DispatchQueue.main.asyncAfter(deadline: .now() + seconds) { [weak self] in
            guard let self, let showing = self.showing, showing.id.same(as: row.id),
                self.openToken == nil, self.pendingTicket == nil, self.openApp == app,
                self.closedBody == nil
            else { return }
            self.requestDocument(showing, app: app, contrast: ReaderViewController.increasedContrast)
        }
    }

    /// How many times in a row a throttled open is asked again before the reader says so and
    /// stops.
    private static let throttleRetries = 3

    private func attend(_ state: UInt32) {
        guard let attending else { return }
        _ = sift_reader_attention(UnsafeMutablePointer(attending.app), attending.message, state)
    }

    /// The reader moved away from the message it was attending to, or closed: the dwell is
    /// cancelled.
    func leave() {
        attend(UInt32(SIFT_ATTENTION_LEFT))
        attending = nil
    }

    /// The body view finished loading `token`'s whole document. Reported only for the
    /// document of the rendered view — not the empty one the plain, raw and sealed views put
    /// under their token, and not one the reader has moved on from.
    func bodyRendered(token: String) {
        // The plain, raw and sealed views hide the bar, and what they load says nothing of it.
        if token == openToken, !raw, !plain, let app = openApp, let opened {
            blockedBar.imagesAnswered(
                app: app, token: token, blocked: opened.blocked,
                mayAlwaysAllow: opened.mayAlwaysAllow)
        }
        guard attentive, token == openToken, let row = showing, let app = openApp,
            let opened, opened.message.same(as: row.id), !raw, !plain,
            ReaderViewController.sealedWords(state: opened.sealed, scheme: opened.scheme) == nil
        else { return }
        if let attending, !attending.message.same(as: row.id) { leave() }
        attending = (row.id, app)
        // A render in a window that is not key starts nothing until it becomes key.
        if view.window?.isKeyWindow != true { attend(UInt32(SIFT_ATTENTION_UNFOCUSED)) }
        attend(UInt32(SIFT_ATTENTION_RENDERED))
    }

    @objc func windowKeyChanged(_ notification: Notification) {
        guard let window = notification.object as? NSWindow, window === view.window else { return }
        attend(
            UInt32(
                notification.name == NSWindow.didBecomeKeyNotification
                    ? SIFT_ATTENTION_FOCUSED : SIFT_ATTENTION_UNFOCUSED))
    }

    /// The window closed or the reader was taken out of it: whatever it was attending to, it
    /// has left.
    override func viewDidDisappear() {
        super.viewDidDisappear()
        leave()
    }
}
