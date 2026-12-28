import XCTest

/// D-155: the base page of a body view, beneath the one the core states.
///
/// That `BodyView` loads what this makes is not tested here, because it links the core. It has no
/// style of its own to load instead.
final class BodyDocumentTests: XCTestCase {
    private let document = BodyDocument.page(for: "<p>x</p>", scheme: "test-scheme")

    /// White on `body` would cover the background a sender gives `html`, whatever the core states.
    func testThePagesColoursAreOnHtmlAndNothingElse() throws {
        var coloured: [String] = []
        for (selectors, declarations) in try rules() {
            let properties = declarations.split(separator: ";").compactMap {
                $0.split(separator: ":").first?.trimmingCharacters(in: .whitespaces)
            }
            if properties.contains(where: { $0 == "color" || $0.hasPrefix("background") }) {
                coloured.append(selectors)
            }
        }
        XCTAssertEqual(coloured, ["html"])
        XCTAssertTrue(document.contains("html{color:#000000;background-color:#ffffff}"))
    }

    func testThePolicyComesBeforeTheStyleAndTheStyleBeforeTheMessage() throws {
        let policy = try XCTUnwrap(document.range(of: "default-src 'none'; img-src test-scheme:;"))
        let style = try XCTUnwrap(document.range(of: "<style>"))
        let message = try XCTUnwrap(document.range(of: "<body><p>x</p></body>"))
        XCTAssertLessThan(policy.upperBound, style.lowerBound)
        XCTAssertLessThan(style.upperBound, message.lowerBound)
    }

    /// Each rule of the base style: its selectors, and what is between its braces.
    private func rules() throws -> [(String, String)] {
        let start = try XCTUnwrap(document.range(of: "<style>")).upperBound
        let end = try XCTUnwrap(document.range(of: "</style>")).lowerBound
        let rules = document[start..<end].split(separator: "}").compactMap { rule in
            let parts = rule.split(separator: "{", maxSplits: 1)
            return parts.count == 2
                ? (parts[0].trimmingCharacters(in: .whitespacesAndNewlines), String(parts[1]))
                : nil
        }
        XCTAssertGreaterThan(rules.count, 3)
        return rules
    }
}
