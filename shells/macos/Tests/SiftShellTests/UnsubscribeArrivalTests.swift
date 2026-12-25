import XCTest

/// FR-42, D-138: the unsubscribe button when the header is read behind an open document.
final class UnsubscribeArrivalTests: XCTestCase {
    private func arrival(
        opensAgain: Bool = false, known: Bool = false, declared: Bool = true, raw: Bool = false,
        sealed: Bool = false
    ) -> UnsubscribeArrival {
        UnsubscribeArrival(
            opensAgain: opensAgain, known: known, declared: declared, raw: raw, sealed: sealed)
    }

    func testAnAddressFoundLaterIsDrawn() {
        XCTAssertEqual(arrival().step, .redraw)
        XCTAssertTrue(arrival().offers)
    }

    func testAButtonAlreadyShownIsReadAgainAndKept() {
        let answer = arrival(known: true, declared: false)
        XCTAssertEqual(answer.step, .redraw)
        XCTAssertTrue(answer.offers)
    }

    func testNothingKnownAndNothingDeclaredOffersNothing() {
        XCTAssertFalse(arrival(declared: false).offers)
    }

    func testTheRawAndSealedViewsDrawNoButtonButRememberTheAddress() {
        for answer in [arrival(raw: true), arrival(sealed: true), arrival(raw: true, sealed: true)] {
            XCTAssertEqual(answer.step, .remember)
            XCTAssertTrue(answer.offers)
        }
    }

    func testABodyOpenedAgainDrawsItsOwnButton() {
        XCTAssertEqual(arrival(opensAgain: true).step, .openAgain)
        XCTAssertEqual(arrival(opensAgain: true, raw: true, sealed: true).step, .openAgain)
    }
}
