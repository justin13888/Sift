import AppKit
import WebKit

/// The page a message's document is shown on (D-157), apart from [`BodyView`] so that it can be
/// tested in a web view with no core behind it.
enum BodyPage {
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
    ///
    /// **No rule here gives `html` or `body` a background.** One on `html` would leave a sender's
    /// `body` colour behind its own box alone, and off the rest of the page, and one on `body`
    /// would hide what they gave `html`. The white beneath both is [`setPaper`]'s. A `body` in
    /// `html` gives its attributes to the one here, which is how the sender's page colours arrive.
    static func document(for html: String, scheme: String) -> String {
        """
            <!doctype html><html><head><meta charset="utf-8">
            <meta http-equiv="Content-Security-Policy" content="\
            default-src 'none'; \
            img-src \(scheme):; \
            font-src \(scheme):; \
            style-src 'unsafe-inline'; \
            form-action 'none'; \
            base-uri 'none'">
            <style>
              :root{color-scheme:light}
              html{color:#000000}
              html,body{margin:0;padding:16px;font:-apple-system-body;\
              word-break:break-word;overflow-wrap:anywhere}
              img{max-width:100%;height:auto}
              table{max-width:100%}
            </style></head><body>\(html)</body></html>
            """
    }

    /// Whether `web` paints the engine's own opaque page beneath the document: white, or the
    /// system's where the document asks for its scheme. Without it whatever of the document is
    /// transparent shows the window, which may be dark under a sender's dark text.
    ///
    /// [`PaperedView`] says when. A view that has loaded nothing has none.
    static func setPaper(_ isOn: Bool, beneath web: WKWebView) {
        web.setValue(isOn, forKey: "drawsBackground")
    }
}

/// The part of [`BodyView`] that loads a document and puts the page beneath it, apart so that it
/// can be tested in a web view with no core behind it.
///
/// Whoever holds the web view makes itself its navigation delegate. That it is told of a commit is
/// inherited, so a body view cannot be without it.
class PaperedView: NSView {
    /// The latest load, and whether it is of a message rather than of the empty document.
    private var opening: (navigation: WKNavigation, isMessage: Bool)?

    /// Load `document` in `web`, in place of whatever it was loading.
    func open(
        _ document: String, at address: URL?, isMessage: Bool, in web: WKWebView
    ) -> WKNavigation? {
        let navigation = web.loadHTMLString(document, baseURL: address)
        opening = navigation.map { (navigation: $0, isMessage: isMessage) }
        return navigation
    }

    /// D-157: a message has the engine's opaque page beneath it, and an empty view has the
    /// window. Changed as the document it is for replaces the one on screen, so neither is seen
    /// on the other's.
    @objc(webView:didCommitNavigation:)
    final func webView(_ webView: WKWebView, didCommit navigation: WKNavigation!) {
        guard let opening, opening.navigation === navigation else { return }
        BodyPage.setPaper(opening.isMessage, beneath: webView)
    }
}
