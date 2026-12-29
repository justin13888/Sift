import AppKit
import WebKit
import XCTest

/// D-157: a message is on the page an ordinary browser would show it on. Read off the pixels, in
/// a dark window, because what is asked is what is painted and not what a rule says.
final class BodyPageTests: XCTestCase {
    /// What the core puts ahead of a message whose colours are the sender's.
    private static let light = "<style>:root{color-scheme:light}html{color:#000000}</style>"

    private final class Finished: NSObject, WKNavigationDelegate {
        let done: XCTestExpectation
        init(_ done: XCTestExpectation) { self.done = done }
        func webView(_ webView: WKWebView, didFinish navigation: WKNavigation!) { done.fulfill() }
    }

    private enum Shade { case light, dark, neither }

    /// The shade of the last corner of the page, far from anything in the message.
    private func corner(_ message: String, paper: Bool = true) throws -> Shade {
        let frame = NSRect(x: 0, y: 0, width: 300, height: 200)
        let web = WKWebView(frame: frame)
        BodyPage.setPaper(paper, beneath: web)
        let window = NSWindow(
            contentRect: frame, styleMask: [.borderless], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.appearance = NSAppearance(named: .darkAqua)
        window.contentView = web
        let loaded = Finished(expectation(description: "loaded"))
        web.navigationDelegate = loaded
        web.loadHTMLString(
            BodyPage.document(for: Self.light + message, scheme: "sift-test"), baseURL: nil)
        wait(for: [loaded.done], timeout: 60)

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
        // It is the view's. With none the window would be behind the text.
        XCTAssertEqual(try corner("<p>x</p>", paper: false), .neither)
    }
}
