import AppKit
import WebKit
import XCTest

/// D-157: a message is on the page an ordinary browser would show it on. Read off the pixels, in
/// a dark window, because what is asked is what is painted and not what a rule says.
final class BodyPageTests: XCTestCase {
    /// What the core puts ahead of a message whose colours are the sender's.
    private static let light = "<style>:root{color-scheme:light}html{color:#000000}</style>"

    /// The part of the body view that has no core behind it, with a web view of its own.
    private final class Page: PaperedView, WKNavigationDelegate {
        static let size = NSRect(x: 0, y: 0, width: 300, height: 200)
        let web = WKWebView(frame: Page.size)
        var finished: XCTestExpectation?

        init() {
            super.init(frame: Page.size)
            web.navigationDelegate = self
            BodyPage.setPaper(false, beneath: web)
            addSubview(web)
        }

        @available(*, unavailable)
        required init?(coder: NSCoder) { fatalError("not loaded from a nib") }

        func webView(_ webView: WKWebView, didFinish navigation: WKNavigation!) {
            finished?.fulfill()
        }
    }

    private enum Shade { case light, dark, neither }

    /// The shade of the last corner of the page, far from anything in the message.
    private func corner(_ message: String) throws -> Shade {
        let page = Page()
        let window = window(around: page)
        defer { window.close() }
        return try corner(message, on: page)
    }

    private func window(around page: Page) -> NSWindow {
        let window = NSWindow(
            contentRect: Page.size, styleMask: [.borderless], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.appearance = NSAppearance(named: .darkAqua)
        window.contentView = page
        return window
    }

    /// The same once `message` is what `page` shows.
    private func corner(_ message: String, isMessage: Bool = true, on page: Page) throws -> Shade {
        let web = page.web
        let loaded = expectation(description: "loaded")
        page.finished = loaded
        let document = BodyPage.document(for: Self.light + message, scheme: "sift-test")
        XCTAssertNotNil(page.open(document, at: nil, isMessage: isMessage, in: web))
        wait(for: [loaded], timeout: 60)

        let drawn = expectation(description: "drawn")
        var image: NSImage?
        web.takeSnapshot(with: nil) { taken, _ in
            image = taken
            drawn.fulfill()
        }
        wait(for: [drawn], timeout: 60)
        let data = try XCTUnwrap(image?.tiffRepresentation)
        let bitmap = try XCTUnwrap(NSBitmapImageRep(data: data))
        let pixel = bitmap.colorAt(x: bitmap.pixelsWide - 2, y: bitmap.pixelsHigh - 2)
        let colour = try XCTUnwrap(pixel?.usingColorSpace(.sRGB))
        guard colour.alphaComponent > 0.99 else { return .neither }
        // Far enough from either end that a display's own profile does not matter.
        switch colour.brightnessComponent {
        case 0.85...: return .light
        case ...0.3: return .dark
        default: return .neither
        }
    }

    func testTheSendersPageIsUnderAllOfIt() throws {
        // Each fails where a rule of the shell's gives `html` or `body` a background.
        for message in [
            "<body bgcolor=\"#111111\" text=\"#ffffff\"><p>x</p></body>",
            "<body style=\"background-color:#111;color:#fff\"><p>x</p></body>",
            "<style>html{background-color:#111;color:#fff}</style><p>x</p>",
            "<style>body{background-color:#111;color:#fff}</style><p>x</p>",
        ] {
            XCTAssertEqual(try corner(message), .dark, message)
        }
    }

    func testWhiteIsBeneathWhatTheSenderLeavesClear() throws {
        for message in [
            "<p>x</p>",
            "<style>html{background-color:transparent}</style><p>x</p>",
            "<body style=\"background-color:rgba(0,0,0,.05)\"><p>x</p></body>",
        ] {
            XCTAssertEqual(try corner(message), .light, message)
        }
    }

    func testAViewThatIsClearedShowsTheWindowUntilTheNextMessage() throws {
        // Fails where a commit does not put the page there, or does not take it away.
        let page = Page()
        let window = window(around: page)
        defer { window.close() }
        for _ in 0..<2 {
            XCTAssertEqual(try corner("<p>x</p>", on: page), .light)
            XCTAssertEqual(try corner("", isMessage: false, on: page), .neither)
        }
    }
}
