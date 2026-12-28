import AppKit
import CSift
import WebKit

/// D-3's body view: message HTML in its own document, with **no network capability at all**.
///
/// # N-1, in WebKit terms
///
/// The invariant is that only the internal scheme is registered and every other scheme is
/// rejected at the engine's policy layer. Five things enforce it here:
///
/// 1. A `WKURLSchemeHandler` is registered for the internal scheme and nothing else. WebKit will
///    not let a page load a scheme it has no handler for and no built-in support for.
/// 2. **A content rule list blocks every subresource load whose scheme is not the internal
///    one**, compiled once per process and installed before the first document is shown
///    ([`BodyViewIsolation`]). This is the policy layer for http, https, websockets and blob:
///    WebKit has built-in support for all four, so a missing handler does not stop them, and
///    the navigation callback in 3 never sees a subresource. A body view whose rule list failed
///    to compile **renders nothing** rather than rendering without it. It refuses every blob
///    address a document names, but **not** the blob addresses WebKit mints for its own use:
///    a bare `<video>` makes it load several past the list. Those resolve in the engine's
///    in-process blob registry rather than the network, and a document cannot mint one
///    without script; the probe reports them and does not count them as egress.
/// 3. `decidePolicyFor` admits exactly one navigation per document — the main-frame load this
///    view itself started, at an address minted for that load and consumed by it — and cancels
///    every other. Subframes, refreshes, reloads, and links never proceed in place.
/// 4. The data store is **non-persistent** and minted per view, so two views share no cookie
///    jar, no cache and no local storage — NFR-25's correlation channel, closed.
/// 5. A `default-src 'none'` content security policy is injected as the first element of the
///    document. It is a backstop for everything the other four cover, and — measured by the P0
///    probe (`BodyViewProbe`) rather than assumed — **the only engine layer that refuses a
///    `data:` or `file:` subresource**: content rule lists do not match `data:`, and WebKit
///    resolves both schemes internally without consulting a registered handler. A `data:`
///    resource is bytes the document already carries rather than egress, and the sanitizer
///    rewrites every fetching position before the document gets here; the probe holds the CSP
///    to refusing them anyway, because a backstop nobody checks is not one.
///
/// # Script is off at the engine, not at the page — D-50
///
/// WebKit offers both settings and NFR-20's words are satisfied by either. The narrow one
/// disables script that arrives with the document and leaves host-injected evaluation running;
/// the wide one disables the engine's script support outright. This uses the wide one, because
/// the sanitizer invariants list "JavaScript disabled at the engine level" as I1's
/// *independent* backstop — and that sentence is only true under the wide setting. Under the
/// narrow one the backstop is a policy about where script came from, enforced by the same
/// engine whose parser disagreeing with Sift's is the entire mutation-XSS class it exists to
/// catch.
///
/// # Content height, without script
///
/// D-50 removes the obvious route: there is no `evaluateJavaScript` here to ask the document
/// how tall it is. So the body view **owns its own scrolling** rather than participating in an
/// outer one, and never needs to know. That is compatible with D-54's native rows above one
/// body view. D-116 records this as the answer to the P0 sizing spike: the container is sized
/// by the pane, never by the document, and the probe checks that a long document leaves the
/// web view's frame exactly where the pane put it.
///
/// # Find, without script — D-116
///
/// FR-24's find-in-message uses the engine's own find (`WKWebView.find`, macOS 11 and later,
/// inside D-46's floor), which runs in WebCore rather than in the document's script context, so
/// it works with script disabled engine-wide. The field it is driven from is native chrome in
/// the reader, never markup in the body: a find control drawn inside the body would be one a
/// sender could counterfeit. The probe checks that it finds text that is there, does not find
/// text that is not, and causes no load and no navigation.
///
/// # The layout width is pinned — Q-15
///
/// The sanitized document keeps the sender's media queries, and the engine evaluates them
/// against its own viewport. The dark transform resolved those same queries once, in the core,
/// at one width — so a web view that reflowed with the reader pane would apply the sender's
/// colours for one width underneath overrides computed for another, and step 5's contrast
/// repair would describe a pair that no longer exists. The web view is therefore **always
/// exactly `layoutWidth` points wide**, whatever the pane does: centred when the pane is wider,
/// scrolled sideways when it is narrower. Resizing the reader moves the column; it never
/// reflows the document.
final class BodyView: NSView {
    /// The width every body is laid out at. **This is the cascade's pinned viewport** —
    /// `sift_css::cascade::Viewport::default()` in the core — and the two must agree, or the
    /// engine evaluates the sender's media queries at a width the transform never saw.
    static let layoutWidth: CGFloat = 800

    private var web: WKWebView!
    /// Carries the pinned column sideways when the pane is narrower than it. Vertical
    /// scrolling stays the web view's own, as it was before the width was pinned.
    private let scroller = NSScrollView()
    private let column = NSView()
    private var app: OpaquePointer?
    /// The document currently loaded. Revoked before the next one is opened — D-90.
    private var token: String?

    /// The one navigation this view will admit: the main-frame load it started itself, at an
    /// address minted for that load. Consumed by the policy decision that admits it, so a
    /// refresh, a reload, or a subframe naming the same address is cancelled like any other.
    private var admitted: URL?
    /// Whether [`BodyViewIsolation`]'s rule list is installed. Nothing is loaded before it is.
    private var isolated = false
    /// The document waiting for the rule list, if `show` arrived first. Only the latest is
    /// kept: an earlier one was superseded before it could be shown.
    private var pending: String?
    /// Whether a document is being held for the rule list — for the probe, which checks that
    /// a document shown before the list exists waits for it.
    var holding: Bool { pending != nil }

    /// The P0 probe's recorder, when this view is being measured rather than read in.
    /// Always `nil` in the application: see [`BodyViewInstrument`].
    private let instrument: BodyViewInstrument?

    /// Told when a link is activated, so the confirmation sheet can be raised.
    var onLink: ((URL) -> Void)?

    /// Told, with the document's token, when the **whole** document a `show` asked for has
    /// finished loading — D-52's "rendered" (#261). Never for a load that failed, was
    /// superseded by a later one, or was `clear()`'s empty document.
    var onRendered: ((String) -> Void)?
    /// The navigation that loads the current document, and the token it is for — `nil` for
    /// `clear()`'s, which renders no message. Only this navigation's finish is reported.
    private var loading: (navigation: WKNavigation, token: String?)?

    override convenience init(frame: NSRect) {
        self.init(frame: frame, instrument: nil)
    }

    /// A body view whose every attempted load, navigation and script execution is reported
    /// to `instrument`. The configuration is otherwise the application's own, byte for byte,
    /// which is the point: the probe measures the view that ships, not a copy of it.
    init(frame: NSRect, instrument: BodyViewInstrument?) {
        self.instrument = instrument
        super.init(frame: frame)
        // NFR-27: the body is a group a screen reader enters, named for what it holds — the
        // message's own content, apart from the native chrome around it.
        setAccessibilityLabel("Message body")

        let configuration = WKWebViewConfiguration()

        // NFR-25: its own store, non-persistent, minted for this view. Two messages cannot
        // correlate through it and neither can observe application state.
        configuration.websiteDataStore = .nonPersistent()

        // D-50, the wide setting. `allowsContentJavaScript` alone would be the narrow one.
        configuration.defaultWebpagePreferences.allowsContentJavaScript = false
        configuration.preferences.javaScriptCanOpenWindowsAutomatically = false
        configuration.preferences.isFraudulentWebsiteWarningEnabled = false
        configuration.preferences.setValue(false, forKey: "javaScriptEnabled")
        // Nothing in a body plays itself; media that could would be a fetch nobody asked for.
        configuration.mediaTypesRequiringUserActionForPlayback = .all

        // N-1's one registered scheme. Everything else has no handler here, and whatever the
        // engine supports natively is refused by the rule list installed below.
        configuration.setURLSchemeHandler(
            ResourceSchemeHandler(
                app: { [weak self] _ in self?.app },
                observe: instrument.map { i in { request in i.attempted(request) } }
            ),
            forURLScheme: BodyView.internalScheme
        )
        instrument?.install(on: configuration)

        web = WKWebView(frame: frame, configuration: configuration)
        web.navigationDelegate = self
        web.uiDelegate = self
        // Q-15: sized by `layout()`, never by autoresizing — its width is a constant.
        web.autoresizingMask = []
        // No back-forward gestures: there is nothing to go back to, and a swipe that appeared
        // to do something would be a navigation this design does not have.
        web.allowsBackForwardNavigationGestures = false
        // Magnification scales the rendered page without laying it out again, so it leaves
        // the viewport — and with it every media query — where Q-15 pinned it.
        web.allowsMagnification = true
        web.setValue(false, forKey: "drawsBackground")

        column.addSubview(web)
        scroller.documentView = column
        scroller.drawsBackground = false
        scroller.hasHorizontalScroller = true
        scroller.hasVerticalScroller = false
        scroller.autohidesScrollers = true
        // The outer view only ever moves sideways; a vertical bounce here would drag the whole
        // column away from the chrome above it.
        scroller.verticalScrollElasticity = .none
        scroller.frame = bounds
        scroller.autoresizingMask = [.width, .height]
        addSubview(scroller)

        // The rule list is added to the live controller, so it binds this web view whether it
        // arrives now or after a first compile. Until it does, `show` holds the document.
        let controller = configuration.userContentController
        BodyViewIsolation.whenReady { [weak self] list in
            guard let self, let list else { return }
            controller.add(list)
            self.isolated = true
            if let html = self.pending {
                self.pending = nil
                self.load(BodyView.document(for: html), token: self.token)
            }
        }
    }

    override func setFrameSize(_ newSize: NSSize) {
        super.setFrameSize(newSize)
        needsLayout = true
    }

    /// Lay the pinned column out inside whatever the pane currently is.
    override func layout() {
        super.layout()
        let visible = scroller.contentSize
        let width = max(BodyView.layoutWidth, visible.width)
        column.frame = NSRect(x: 0, y: 0, width: width, height: visible.height)
        // Centred when there is room; flush at the origin, and scrolled to, when there is not.
        // In the narrow case the web view's own vertical scroll bar sits at x = layoutWidth,
        // outside the visible pane until scrolled to: a recorded cost of the pin (dark-mode.md),
        // because no public API exposes the body's scroll position to mirror in a native bar.
        let inset = ((width - BodyView.layoutWidth) / 2).rounded(.down)
        web.frame = NSRect(
            x: inset, y: 0, width: BodyView.layoutWidth, height: visible.height)
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("not loaded from a nib") }

    /// The one scheme this view registers — D-28, and the core's to name: the addresses in the
    /// documents it is handed are written with it.
    static let internalScheme = fromCore(sift_internal_scheme)

    /// A fixed string the core states across the boundary.
    ///
    /// The call fails only where the core panicked, and then so does this: a view with a scheme
    /// of its own guessing, or without its rule list, is not one to show mail in.
    fileprivate static func fromCore(
        _ call: (UnsafeMutablePointer<SiftStr>?) -> SiftStatus
    ) -> String {
        var out = SiftStr()
        guard call(&out) == Ok, let bytes = out.ptr else {
            fatalError("the core did not say how a body view is isolated")
        }
        return String(decoding: UnsafeBufferPointer(start: bytes, count: out.len), as: UTF8.self)
    }

    /// Render a document, revoking the previous one first.
    func show(html: String, token: String, app: OpaquePointer) {
        self.app = app
        // D-90: the previous document's addresses die **before** the next document exists.
        // Doing this after would leave a window in which one token served two messages, which
        // is exactly the property D-28 rests on.
        closeCurrent()
        self.token = token
        present(html)
    }

    /// Put `html` in the body, or hold it until the rule list is installed.
    ///
    /// The part of `show` that has nothing to do with tokens, so the probe can drive it with
    /// no application behind the view.
    func present(_ html: String) {
        guard isolated else {
            // Held rather than loaded without the rule list. If the list never compiles, the
            // view never renders — N-1 is not a property to trade for a visible body.
            pending = html
            return
        }
        load(BodyView.document(for: html), token: token)
    }

    /// Load an assembled document at an address minted for this load alone, for the document
    /// `token` names.
    private func load(_ document: String, token: String?) {
        // Unguessable, so a document cannot name the address its successor will be admitted
        // at; single-use, so it cannot re-enter its own.
        let address = URL(string: "\(BodyView.internalScheme)://document/\(UUID().uuidString)")!
        admitted = address
        // Loaded under the internal scheme so the document's own origin is one nothing else
        // shares — never `about:blank`, which several origins can end up sharing.
        // Whatever was loading before is superseded: its finish, if it comes, is not reported.
        loading = web.loadHTMLString(document, baseURL: address)
            .map { (navigation: $0, token: token) }
    }

    /// The document a body is shown in: the CSP backstop, then a base stylesheet, then `html`.
    ///
    /// `default-src 'none'` with the internal scheme permitted for images and fonts, and
    /// inline styles allowed because the sanitizer's output *is* inline style. The policy is
    /// the first thing in the head, so nothing the body carries is parsed before it applies —
    /// and a second policy the body declares can only narrow it, never widen it.
    ///
    /// The base page is light, never the window's: FR-31 shows a body with no background of
    /// its own on a light page, and a sender's dark text on a dark window is the defect that
    /// rule removes. The core's render stage states the page it chose at the top of `html`,
    /// which comes later and so wins — dark only where the transform ran and stayed legible.
    /// Its colours are on `html` alone, as the core's are: on `body` as well, they would cover the
    /// background of a sender who gives `html` one (D-155).
    static func document(for html: String) -> String {
        """
            <!doctype html><html><head><meta charset="utf-8">
            <meta http-equiv="Content-Security-Policy" content="\
            default-src 'none'; \
            img-src \(BodyView.internalScheme):; \
            font-src \(BodyView.internalScheme):; \
            style-src 'unsafe-inline'; \
            form-action 'none'; \
            base-uri 'none'">
            <style>
              :root{color-scheme:light}
              html{color:#000000;background-color:#ffffff}
              html,body{margin:0;padding:16px;font:-apple-system-body;\
              word-break:break-word;overflow-wrap:anywhere}
              img{max-width:100%;height:auto}
              table{max-width:100%}
            </style></head><body>\(html)</body></html>
            """
    }

    /// The web view's own data store — NFR-25's per-view store, for the probe to inspect.
    var dataStore: WKWebsiteDataStore { web.configuration.websiteDataStore }

    /// Where the web view sits inside this view — for the probe, which checks that the
    /// document never sizes its container (D-116).
    var documentFrame: NSRect { web.frame }

    /// The view that takes the keyboard when the reader is focused: the web view, which
    /// accepts first responder and scrolls the body from the keyboard with script off. This
    /// container is a plain `NSView` and refuses it, so handing it the keyboard would leave
    /// the window holding it instead (FR-24).
    var keyboardTarget: NSView { web }

    /// Find `text` in the document on screen, selecting and scrolling to the next match —
    /// or the previous one when `backwards` — and wrapping at either end. `found` is told
    /// whether there was a match at all.
    ///
    /// D-116: the engine's own find, which needs no script and loads nothing. Case-insensitive,
    /// because a person finding a word in a message is looking for the word.
    func find(_ text: String, backwards: Bool, found: @escaping (Bool) -> Void) {
        guard !text.isEmpty else {
            found(false)
            return
        }
        let configuration = WKFindConfiguration()
        configuration.backwards = backwards
        configuration.caseSensitive = false
        configuration.wraps = true
        web.find(text, configuration: configuration) { result in found(result.matchFound) }
    }

    /// Revoke the current document's token.
    func closeCurrent() {
        guard let app, let token else { return }
        let bytes = Array(token.utf8)
        _ = bytes.withUnsafeBufferPointer { p in
            sift_close_document(UnsafeMutablePointer(app), p.baseAddress, p.count)
        }
        self.token = nil
    }

    /// Show nothing, and stop answering for whatever was there.
    ///
    /// An empty document through the same admission as any other, rather than a bare
    /// `about:blank`: the policy admits nothing it did not mint, and an exception for the
    /// blank page would be an exception a document could aim at.
    func clear() {
        closeCurrent()
        pending = nil
        loading = nil
        if isolated { load("", token: nil) }
    }

    deinit { closeCurrent() }
}

extension BodyView: WKNavigationDelegate, WKUIDelegate {
    func webView(
        _ webView: WKWebView,
        decidePolicyFor navigationAction: WKNavigationAction,
        decisionHandler: @escaping (WKNavigationActionPolicy) -> Void
    ) {
        let url = navigationAction.request.url

        // The load this view started, in the main frame, at the address minted for it —
        // once. Scheme alone is not enough: a refresh to the internal scheme, a subframe
        // under it, or a reload of the current document all share the scheme and are all
        // navigations the document caused rather than the view.
        if let admitted, let url, url == admitted,
            navigationAction.navigationType == .other,
            navigationAction.targetFrame?.isMainFrame == true
        {
            self.admitted = nil
            instrument?.navigated(url, allowed: true)
            decisionHandler(.allow)
            return
        }

        // **Every** other navigation is cancelled. Not filtered, not sanitized — cancelled.
        // A link activation is handed up so the confirmation sheet can show the real
        // destination; anything else is simply refused and nothing is told about it, because
        // a document that could provoke a message is a document with a channel.
        instrument?.navigated(url, allowed: false)
        decisionHandler(.cancel)
        if navigationAction.navigationType == .linkActivated, let url {
            onLink?(url)
        }
    }

    /// D-52's "rendered" (#261): the whole document — its subresources through the broker
    /// included — finished loading, for the navigation that loads the current document. A
    /// stale navigation's finish is ignored, and so is `clear()`'s.
    func webView(_ webView: WKWebView, didFinish navigation: WKNavigation!) {
        guard let loading, loading.navigation === navigation else { return }
        self.loading = nil
        guard let token = loading.token, token == self.token else { return }
        onRendered?(token)
    }

    /// A load that failed never reports rendered: a body that was not shown was not read.
    func webView(
        _ webView: WKWebView, didFail navigation: WKNavigation!, withError error: Error
    ) {
        if loading?.navigation === navigation { loading = nil }
    }

    func webView(
        _ webView: WKWebView, didFailProvisionalNavigation navigation: WKNavigation!,
        withError error: Error
    ) {
        if loading?.navigation === navigation { loading = nil }
    }

    /// A body may not open a window, ever.
    func webView(
        _ webView: WKWebView,
        createWebViewWith configuration: WKWebViewConfiguration,
        for navigationAction: WKNavigationAction,
        windowFeatures: WKWindowFeatures
    ) -> WKWebView? {
        nil
    }
}

/// The internal scheme's handler: the body view's **only** channel out.
///
/// This is a decision function in Sift's own fetch path rather than an interception of
/// somebody else's. A browser extension must intercept requests it does not control; Sift owns
/// every byte, which is the structural claim the whole content-blocking design rests on.
private final class ResourceSchemeHandler: NSObject, WKURLSchemeHandler {
    private let app: (URL) -> OpaquePointer?
    /// Told of **every** attempted load before it is answered — NFR-40's method 2 records
    /// here, and FR-33 item 5 will read the same stream. `nil` in the application today.
    private let observe: ((URLRequest) -> Void)?

    /// Where a granted load's fetch runs: **never the thread the engine asked on** (D-91), and
    /// at most L-29 at once, so a message with several hundred allowed images queues here
    /// rather than parking a thread per image inside the broker's own slot wait.
    private let loads: OperationQueue = {
        let queue = OperationQueue()
        queue.name = "sift.body-view.resources"
        queue.maxConcurrentOperationCount = max(1, Int(sift_resource_concurrency()))
        queue.qualityOfService = .userInitiated
        return queue
    }()

    /// Every load in flight, by task. Main thread only.
    private var inFlight: [ObjectIdentifier: Load] = [:]

    init(app: @escaping (URL) -> OpaquePointer?, observe: ((URLRequest) -> Void)?) {
        self.app = app
        self.observe = observe
    }

    func webView(_ webView: WKWebView, start task: WKURLSchemeTask) {
        observe?(task.request)
        guard let url = task.request.url, let app = app(url) else {
            task.didFailWithError(URLError(.badURL))
            return
        }
        let bytes = Array(url.absoluteString.utf8)
        // Start at unavailable: a resolve that never ran must not read as one that succeeded.
        var answer = ResourceAnswer.unavailable.rawValue
        var stream: UnsafeMutablePointer<SiftResourceStream>?
        let status = bytes.withUnsafeBufferPointer { p in
            sift_resource_open(UnsafeMutablePointer(app), p.baseAddress, p.count, &answer, &stream)
        }

        // Blocked and unavailable are both "no bytes", and they are deliberately not the same
        // fact: FR-12 keeps "Sift refused this" and "this did not arrive" distinct, and the
        // count the reader draws comes from the layer rather than from what happened here.
        // Either way the body view is told nothing about which — a document that could tell
        // them apart could probe.
        let granted: Bool
        switch ResourceAnswer(crossing: answer) {
        case .bytes: granted = true
        case .blocked, .unavailable: granted = false
        }
        guard status == Ok, granted,
            let stream
        else {
            if let stream { sift_resource_close(stream) }
            task.didFailWithError(URLError(.resourceUnavailable))
            return
        }

        // Granted. The fetch, its validation and every byte happen off this thread; each
        // answer to the engine is made back on it, and only while the engine still wants one.
        let load = Load(task: task, url: url, stream: stream)
        let key = ObjectIdentifier(task)
        inFlight[key] = load
        loads.addOperation {
            load.run { [weak self] in self?.inFlight[key] = nil }
        }
    }

    /// The engine no longer wants this load — the document navigated, or the view went.
    ///
    /// Nothing more is said to the task after this: a task told anything once stopped raises
    /// an exception in the engine. The fetch notices at its next read and releases its stream,
    /// and with it the document's slot.
    func webView(_ webView: WKWebView, stop task: WKURLSchemeTask) {
        inFlight.removeValue(forKey: ObjectIdentifier(task))?.stop()
    }
}

/// One granted load: a stream read on the handler's queue, answered to the engine on the main
/// thread.
///
/// **Every call on the task is made on the main thread, and only while it is live.** The
/// handler is called there, `stop` arrives there, and a task answered after it was stopped is
/// an exception in WebKit rather than a no-op — so "live" is a main-thread fact, checked where
/// it cannot change underneath the answer.
private final class Load {
    private let task: WKURLSchemeTask
    private let url: URL
    /// Owned by the queue's operation from `run` on. Closed exactly once, by it.
    private let stream: UnsafeMutablePointer<SiftResourceStream>
    /// Set on the main thread by `stop`; read by the operation between reads. A lock rather
    /// than main-thread confinement, because the operation must not wait on the main thread
    /// just to learn it has nothing left to do.
    private let lock = NSLock()
    private var cancelled = false
    /// Main thread only. Whether the engine still wants answers for this task.
    private var live = true

    /// How much one read hands over. The stream never holds more than one read's worth, so
    /// neither does this.
    private static let chunk = 64 * 1024

    init(task: WKURLSchemeTask, url: URL, stream: UnsafeMutablePointer<SiftResourceStream>) {
        self.task = task
        self.url = url
        self.stream = stream
    }

    /// Main thread.
    func stop() {
        live = false
        lock.lock()
        cancelled = true
        lock.unlock()
    }

    private var isCancelled: Bool {
        lock.lock()
        defer { lock.unlock() }
        return cancelled
    }

    /// On the handler's queue. Blocks on the network; never called on the main thread.
    func run(finished: @escaping () -> Void) {
        defer { sift_resource_close(stream) }

        var mime = SiftStr()
        guard !isCancelled, sift_resource_begin(stream, &mime) == Ok, let type = mime.ptr else {
            answer(finished) { $0.didFailWithError(URLError(.resourceUnavailable)) }
            return
        }
        // The type the bytes established, never the one the server claimed: the engine is not
        // left to sniff past what the broker validated.
        let mimeType = String(
            decoding: UnsafeBufferPointer(start: type, count: mime.len), as: UTF8.self)
        let response = URLResponse(
            url: url, mimeType: mimeType, expectedContentLength: -1, textEncodingName: nil)
        answer(nil) { $0.didReceive(response) }

        var buffer = [UInt8](repeating: 0, count: Load.chunk)
        while !isCancelled {
            var count = 0
            let status = buffer.withUnsafeMutableBufferPointer { p in
                sift_resource_read(stream, p.baseAddress, p.count, &count)
            }
            guard status == Ok else {
                // Ended without its bytes — revoked, past its deadline, over a bound, or cut
                // short. Failed rather than finished, so what was already handed over is not
                // drawn as though it were the whole image.
                answer(finished) { $0.didFailWithError(URLError(.resourceUnavailable)) }
                return
            }
            if count == 0 {
                answer(finished) { $0.didFinish() }
                return
            }
            let data = Data(buffer[0..<count])
            answer(nil) { $0.didReceive(data) }
        }
        answer(finished) { _ in }
    }

    /// At most one answer on its way to the main thread at a time — the backpressure (#262).
    /// Taken on the handler's queue before an answer is posted, and given back on the main
    /// thread once the answer has been made.
    private let outstanding = DispatchSemaphore(value: 1)

    /// Tell the task something on the main thread, if it is still live; then, where given,
    /// report the load finished.
    ///
    /// **Posted, never waited for** (#262). This used to hop with `DispatchQueue.main.sync`
    /// for every 64 KB chunk, which made each read wait for a turn of the main loop — and made
    /// the main loop the thing a load's pace depended on. Now the queue posts the answer and
    /// goes on, and **the backpressure is one outstanding answer**: before posting the next,
    /// the queue waits for the main thread to have made the previous one. So a slow main
    /// thread still cannot make a load hold its whole body in the main queue — at most one
    /// chunk is ever in flight there — and the main thread never waits on this queue, so the
    /// wait cannot deadlock. Answers keep their order, because each is posted only after the
    /// one before it ran.
    private func answer(_ finished: (() -> Void)?, _ call: @escaping (WKURLSchemeTask) -> Void) {
        outstanding.wait()
        DispatchQueue.main.async { [self] in
            if live {
                call(task)
                if finished != nil { live = false }
            }
            finished?()
            outstanding.signal()
        }
    }
}

/// N-1's policy layer for the schemes WebKit supports natively.
///
/// A scheme handler only decides what the engine does not already know how to load. http,
/// https, websockets and blob are built in, so registering nothing for them refuses nothing;
/// and the navigation callback never sees a subresource. A content rule list is the engine's
/// own per-load policy, applied in the content process before a request leaves it, so this is
/// the layer at which those schemes are rejected — except the blob addresses WebKit mints for
/// itself, which it loads past the list (see 2 on [`BodyView`]).
///
/// **The core writes the list and this compiles it** (N-1): block everything, then except the
/// internal scheme, so a scheme nobody thought of is refused rather than admitted. The policy
/// is one text for every shell, and the core's tests hold it to refusing every other scheme.
///
/// Compiled once per process and shared by every body view: the compiled form is immutable
/// and D-54 keeps at most one view per window anyway. It is recompiled at every launch rather
/// than looked up, so a list stored by an older build can never be the one in force.
enum BodyViewIsolation {
    static let identifier = "net.justinchung.sift.body-view.n1"

    static let rules = BodyView.fromCore(sift_body_view_rules)

    private enum State {
        case idle, compiling, ready(WKContentRuleList), failed
    }
    private static var state = State.idle
    private static var waiting: [(WKContentRuleList?) -> Void] = []

    /// Hand `body` the compiled list — now if it exists, when it does if not, and `nil` if
    /// compiling failed. A `nil` is final: the view that receives it never renders.
    static func whenReady(_ body: @escaping (WKContentRuleList?) -> Void) {
        switch state {
        case .ready(let list):
            body(list)
        case .failed:
            body(nil)
        case .compiling:
            waiting.append(body)
        case .idle:
            waiting.append(body)
            state = .compiling
            WKContentRuleListStore.default().compileContentRuleList(
                forIdentifier: identifier, encodedContentRuleList: rules
            ) { list, error in
                if let list {
                    state = .ready(list)
                } else {
                    state = .failed
                    NSLog("sift: the body view's rule list did not compile, so no body will render: %@",
                          String(describing: error))
                }
                let ready = waiting
                waiting = []
                for each in ready { each(list) }
            }
        }
    }
}

/// NFR-40 method 2's recorder: every load a body view attempts, every navigation it is asked
/// to make, and any script that executes in it.
///
/// This is the instrumentation the P0 spike built and the differential test reuses — "a
/// scheme handler that records **every** attempted load and a bridge that records **any**
/// execution" — and FR-33 items 5 and 9 read the same stream. It is one class so that the
/// three consumers cannot come to disagree about what was observed.
///
/// **The application never constructs one.** A body view holding a recorder registers a
/// message handler that only script could reach, and handlers for schemes the engine would
/// otherwise load itself; neither belongs in a view somebody reads mail in.
///
/// What it records is exactly what reached it. A foreign scheme's loads reach it only once the
/// probe has made the engine willing to hand that scheme to a handler at all (see
/// `BodyViewProbe`), and `data:` and `file:` never do — WebKit resolves both internally. The
/// probe detects those two by what they chain to rather than by this.
final class BodyViewInstrument: NSObject {
    enum Event: Equatable {
        /// A load reached a scheme handler: the internal one, or a foreign one the probe
        /// registered to catch egress the policy layer should have refused.
        case load(URL?)
        /// A navigation was put to the policy callback, and whether it was admitted.
        case navigation(URL?, allowed: Bool)
        /// Script ran and reached the bridge.
        case execution(String)
    }

    /// The message handler name only script can reach.
    static let bridge = "siftProbe"

    /// The schemes whose loads are recorded as egress when the engine can be made to hand
    /// them over. `data` and `file` are listed because the attempt is harmless and the day
    /// WebKit starts consulting a handler for them is a day the probe should see.
    static let foreignSchemes = ["http", "https", "ws", "wss", "blob", "data", "file"]

    /// Bounded, as every buffer here is: a hostile document can attempt loads without end.
    /// Past the bound events are counted rather than kept, and the count is a failure in
    /// itself for anything judging a document by what it did.
    static let capacity = 4096

    private(set) var events: [Event] = []
    private(set) var dropped = 0

    /// The events since the last drain, and how many were dropped past the bound.
    func drain() -> (events: [Event], dropped: Int) {
        defer {
            events = []
            dropped = 0
        }
        return (events, dropped)
    }

    func attempted(_ request: URLRequest) { record(.load(request.url)) }

    func navigated(_ url: URL?, allowed: Bool) { record(.navigation(url, allowed: allowed)) }

    private func record(_ event: Event) {
        if events.count < BodyViewInstrument.capacity {
            events.append(event)
        } else {
            dropped += 1
        }
    }

    /// Register the bridge and every foreign scheme the engine will let a handler take.
    func install(on configuration: WKWebViewConfiguration) {
        configuration.userContentController.add(self, name: BodyViewInstrument.bridge)
        for scheme in BodyViewInstrument.foreignSchemes
        where !WKWebView.handlesURLScheme(scheme) {
            configuration.setURLSchemeHandler(self, forURLScheme: scheme)
        }
    }
}

extension BodyViewInstrument: WKScriptMessageHandler {
    func userContentController(
        _ userContentController: WKUserContentController,
        didReceive message: WKScriptMessage
    ) {
        record(.execution(String(describing: message.body)))
    }
}

extension BodyViewInstrument: WKURLSchemeHandler {
    func webView(_ webView: WKWebView, start task: WKURLSchemeTask) {
        attempted(task.request)
        task.didFailWithError(URLError(.resourceUnavailable))
    }

    func webView(_ webView: WKWebView, stop task: WKURLSchemeTask) {}
}
