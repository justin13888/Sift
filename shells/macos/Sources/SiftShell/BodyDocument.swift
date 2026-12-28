// No import at all, and no core (D-155), so the `SiftShellTests` bundle compiles this file alone
// and tests the page `BodyView` puts a message in.

/// The document a body is shown in.
enum BodyDocument {
    /// The CSP backstop, then a base stylesheet, then `html`. `scheme` is the internal one.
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
    /// The colours here are on `html` alone. On `body` as well, they would cover the background of
    /// a sender's `html` where the core has decided that it may show (D-155).
    static func page(for html: String, scheme: String) -> String {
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
              html{color:#000000;background-color:#ffffff}
              html,body{margin:0;padding:16px;font:-apple-system-body;\
              word-break:break-word;overflow-wrap:anywhere}
              img{max-width:100%;height:auto}
              table{max-width:100%}
            </style></head><body>\(html)</body></html>
            """
    }
}
