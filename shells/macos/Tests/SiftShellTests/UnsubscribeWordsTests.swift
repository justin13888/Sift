import XCTest

/// FR-42, D-138: what a person is told before an unsubscribe address is opened.
final class UnsubscribeWordsTests: XCTestCase {
    private func words(
        wrapper: String? = nil, mail: Bool = false, unencrypted: Bool = false,
        unattested: Bool = false
    ) -> UnsubscribeWords {
        UnsubscribeWords(
            host: "list.test", displayed: "https://list.test/u/9f2c", wrapper: wrapper,
            needsAMailHandler: mail, unencrypted: unencrypted, unattested: unattested)
    }

    func testTheQuestionNamesTheHost() {
        XCTAssertTrue(words().question.contains("list.test"))
        XCTAssertTrue(words(mail: true).question.contains("list.test"))
    }

    func testAnAttestedSecureAddressIsShownWithNoWarning() {
        XCTAssertEqual(words().detail, "https://list.test/u/9f2c")
    }

    func testAnUnattestedSenderIsWarnedAboutBeforeTheAddress() throws {
        for mail in [false, true] {
            let detail = words(mail: mail, unattested: true).detail
            let warning = try XCTUnwrap(detail.range(of: "your address is in use"))
            let address = try XCTUnwrap(detail.range(of: "https://list.test/u/9f2c"))
            XCTAssertLessThan(warning.lowerBound, address.lowerBound)
        }
    }

    func testAnUnencryptedAddressSaysSo() {
        XCTAssertTrue(words(unencrypted: true).detail.contains("not encrypted"))
        XCTAssertFalse(words(unattested: true).detail.contains("not encrypted"))
    }

    func testAMailAddressSaysSiftDoesNotSendAndAWrapperIsShown() {
        XCTAssertTrue(words(mail: true).detail.contains("Sift does not send mail"))
        XCTAssertTrue(words(mail: true).button.contains("mail app"))
        XCTAssertTrue(
            words(wrapper: "https://click.test/c").detail.contains("https://click.test/c"))
    }
}
