import XCTest

/// #405: *server unreachable* is said the same way everywhere, and never says more than is known.
final class UnreachableWordsTests: XCTestCase {
    /// The badge and the menu-bar item carry no cause, so they claim none: an untrusted
    /// certificate is an answer, and no VPN fixes it.
    func testTheBadgeClaimsNoCause() {
        for accounts: UInt32 in [1, 2] {
            let title = UnreachableWords.title(accounts: accounts)
            let detail = UnreachableWords.detail(accounts: accounts)
            for words in [title, detail] {
                for claim in ["answer", "VPN", "address", "certificate"] {
                    XCTAssertNil(words.range(of: claim, options: .caseInsensitive), words)
                }
                XCTAssertTrue(words.contains("reach"), words)
            }
            XCTAssertTrue(detail.contains("The account list says why"), detail)
        }
    }

    func testTheBadgeCountsTheServers() {
        XCTAssertEqual(UnreachableWords.title(accounts: 1), "Server can't be reached")
        XCTAssertEqual(UnreachableWords.title(accounts: 3), "3 servers can't be reached")
        XCTAssertTrue(UnreachableWords.detail(accounts: 1).contains("this account's server."))
        XCTAssertTrue(UnreachableWords.detail(accounts: 3).contains("these accounts' servers."))
    }

    /// The badge sends the person to the account list, so the list has a reason for every cause.
    func testEveryCauseHasItsOwnReason() {
        let reasons = Set(UnreachableCause.allCases.map(UnreachableWords.reason))
        XCTAssertEqual(reasons.count, UnreachableCause.allCases.count)
    }

    func testAnUntrustedCertificateIsNamedAndNotCalledSilence() {
        let cause = UnreachableCause.certificateUntrusted
        for words in [
            UnreachableWords.reason(cause), UnreachableWords.headline(cause),
            UnreachableWords.explanation(cause),
        ] {
            XCTAssertTrue(words.contains("certificate"), words)
            XCTAssertFalse(words.contains("answer"), words)
            XCTAssertFalse(words.contains("VPN"), words)
        }
    }

    func testEveryOtherCauseIsHeadedAsNoAnswer() {
        for cause in UnreachableCause.allCases where cause != .certificateUntrusted {
            XCTAssertEqual(UnreachableWords.headline(cause), "No answer from the server")
        }
    }

    /// Every other explanation carries its reason, and names the VPN exactly once.
    func testTheOtherCausesExplainThemselvesAndNameTheVPNOnce() {
        for cause in UnreachableCause.allCases where cause != .certificateUntrusted {
            let words = UnreachableWords.explanation(cause)
            XCTAssertTrue(words.contains(UnreachableWords.reason(cause)), words)
            XCTAssertEqual(
                words.replacingOccurrences(of: "the VPN or network", with: "a VPN, is the VPN on?")
                    .components(separatedBy: "a VPN, is the VPN on?").count, 2, words)
        }
    }

    /// #415, D-96: macOS reports no captive portal, so the causes one can look like offer it, as a
    /// possibility. The others do not, and neither does anything shorter than the explanation.
    func testOnlyTheCausesAPortalCanLookLikeSuggestSigningInToTheNetwork() {
        let hint = "This network may need you to sign in first; open a web page to check."
        for cause in UnreachableCause.allCases {
            let expected = cause == .certificateUntrusted || cause == .secureConnectionFailed
            let words = UnreachableWords.explanation(cause)
            XCTAssertEqual(words.contains(hint), expected, words)
            XCTAssertEqual(words.contains("sign in"), expected, words)
            XCTAssertFalse(UnreachableWords.reason(cause).contains("sign in"))
            XCTAssertFalse(UnreachableWords.headline(cause).contains("sign in"))
        }
    }
}
