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
    /// On for a message, from when it is on screen, and off for a view that shows none.
    static func setPaper(_ isOn: Bool, beneath web: WKWebView) {
        web.setValue(isOn, forKey: "drawsBackground")
    }
}
