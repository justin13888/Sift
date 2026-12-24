import XCTest

/// #321: what the reader's bar says of images held and images that did not come, and when the
/// proxy form's controls work.
final class ImageWordsTests: XCTestCase {
    private func bar(
        blocked: Int = 0, undelivered: Int = 0, held: UInt32 = 0, mayAlwaysAllow: Bool = true
    ) -> ImageWords.Bar {
        ImageWords.bar(
            blocked: blocked, undelivered: undelivered, heldSeconds: held,
            mayAlwaysAllow: mayAlwaysAllow)
    }

    /// D-134: that they are held, and the longest they can be. Gone once the document loaded.
    func testTheHoldIsSaidWithItsLongestWaitAndThenIsGone() {
        let holding = bar(held: 35)
        XCTAssertFalse(holding.isHidden)
        XCTAssertNil(holding.missing)
        XCTAssertTrue(holding.held?.contains("within 35 seconds") ?? false)

        XCTAssertTrue(bar().isHidden)
        let refused = bar(blocked: 2)
        XCTAssertNil(refused.held)
        XCTAssertFalse(refused.isHidden)
    }

    /// D-135: one count of what is not there, whoever is the reason.
    func testWhatWasRefusedAndWhatDidNotComeAreOneCount() {
        XCTAssertEqual(bar(undelivered: 1).missing, "1 remote resource not loaded")
        XCTAssertEqual(bar(blocked: 1).missing, "1 remote resource not loaded")
        XCTAssertEqual(bar(blocked: 2, undelivered: 3).missing, "5 remote resources not loaded")
    }

    /// With nothing refused there is nothing to allow, and asking again is what is left.
    func testTheButtonsOfferOnlyWhatWouldHelp() {
        let undelivered = bar(undelivered: 2)
        XCTAssertEqual(undelivered.load, "Try Again")
        XCTAssertFalse(undelivered.offersAlwaysAllow)

        let both = bar(blocked: 1, undelivered: 2)
        XCTAssertEqual(both.load, "Load Once")
        XCTAssertTrue(both.offersAlwaysAllow)
        XCTAssertNotEqual(both.loadHelp, undelivered.loadHelp)

        XCTAssertFalse(bar(blocked: 1, mayAlwaysAllow: false).offersAlwaysAllow)
    }

    /// Clearing the address asks for the login's removal, and the Keychain may refuse. The
    /// person is told to try again, so there has to be something to try again with.
    func testALoginCanBeRemovedAfterTheAddressIsGone() {
        XCTAssertTrue(ImageWords.canRemoveLogin(asking: false))
        XCTAssertFalse(ImageWords.canSaveLogin(inUse: "", asking: false))
        XCTAssertTrue(ImageWords.canSaveLogin(inUse: "socks5://127.0.0.1:1080", asking: false))
    }

    func testNothingCanBeAskedWhileAnAnswerIsAwaited() {
        XCTAssertFalse(ImageWords.canRemoveLogin(asking: true))
        XCTAssertFalse(ImageWords.canSaveLogin(inUse: "socks5://127.0.0.1:1080", asking: true))
    }

    func testARefusedAddressSaysWhichOneIsInUse() {
        XCTAssertTrue(ImageWords.proxyRefused(inUse: "").hasSuffix("No proxy is set."))
        XCTAssertTrue(
            ImageWords.proxyRefused(inUse: "http://127.0.0.1:3128")
                .hasSuffix("Still in use: http://127.0.0.1:3128."))
    }
}
