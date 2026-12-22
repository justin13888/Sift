import XCTest

/// #361: the layer a dropped answer's document is closed against (#98). The pointers are never
/// dereferenced — the close is the test's own — so any distinct non-null value names a layer.
///
/// That `documentArrived` reaches `StaleAnswer.close` is not tested here; see `StaleAnswer.swift`.
final class StaleAnswerTests: XCTestCase {
    private let readerLayer = OpaquePointer(bitPattern: 0x1000)
    private let relayLayer = OpaquePointer(bitPattern: 0x2000)

    private func closes(
        token: String?, openApp: OpaquePointer?, relayApp: OpaquePointer?
    ) -> [(String, OpaquePointer?)] {
        var calls: [(String, OpaquePointer?)] = []
        StaleAnswer.close(token: token, openApp: openApp, relayApp: relayApp) {
            calls.append(($0, $1))
        }
        return calls
    }

    /// The reader still has a layer: the answer is stale because the selection moved on.
    func testClosesAgainstTheReadersLayerWhileItHasOne() {
        let calls = closes(token: "t1", openApp: readerLayer, relayApp: relayLayer)
        XCTAssertEqual(calls.count, 1)
        XCTAssertEqual(calls.first?.0, "t1")
        XCTAssertEqual(calls.first?.1, readerLayer)
    }

    /// `show(nil)` cleared `openApp` while the request was out: the relay's layer is the one the
    /// request went to, and closing against nil would leak the token.
    func testClosesAgainstTheRelaysLayerAfterShowNil() {
        let calls = closes(token: "t2", openApp: nil, relayApp: relayLayer)
        XCTAssertEqual(calls.count, 1)
        XCTAssertEqual(calls.first?.0, "t2")
        XCTAssertEqual(calls.first?.1, relayLayer)
        XCTAssertNotNil(calls.first?.1)
    }

    /// A stale answer with no document has no token, so nothing is closed.
    func testClosesNothingWithoutADocument() {
        XCTAssertTrue(closes(token: nil, openApp: readerLayer, relayApp: relayLayer).isEmpty)
        XCTAssertTrue(closes(token: nil, openApp: nil, relayApp: relayLayer).isEmpty)
    }
}
