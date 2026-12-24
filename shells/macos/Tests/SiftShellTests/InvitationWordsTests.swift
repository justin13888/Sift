import XCTest

/// FR-45: what the reader says about an invitation, and when it says it is.
final class InvitationWordsTests: XCTestCase {
    private let toronto = TimeZone(identifier: "America/Toronto")!
    private let locale = Locale(identifier: "en_US")
    /// 2026-03-10 00:00 UTC. Toronto is four hours behind UTC that week.
    private let day: TimeInterval = 1_773_100_800

    private func at(_ hours: Double) -> Date { Date(timeIntervalSince1970: day + hours * 3600) }

    /// The formatter's own spacing is the platform's to change, so it is not what is asserted.
    private func when(
        _ start: InvitationWords.Moment?, _ end: InvitationWords.Moment? = nil,
        repeats: Bool = false
    ) -> String? {
        InvitationWords.when(
            start: start, end: end, repeats: repeats, zone: toronto, locale: locale)?
            .replacingOccurrences(
                of: "[\\x{00A0}\\x{2009}\\x{202F} ]+", with: " ", options: .regularExpression)
    }

    func testAnInstantIsReadWhereThePersonIs() {
        XCTAssertEqual(
            when(.instant(at(13)), .instant(at(14.5))),
            "Tuesday, March 10, 2026, 9:00 \u{2013} 10:30 AM")
        XCTAssertEqual(
            when(.instant(at(13)), repeats: true), "Tuesday, March 10, 2026 at 9:00 AM, repeating")
    }

    func testAWholeDayIsTheSameDayInEveryZone() {
        XCTAssertEqual(when(.day(at(0))), "Tuesday, March 10, 2026")
        XCTAssertEqual(
            when(.day(at(0)), .day(at(48))),
            "Tuesday, March 10 \u{2013} Thursday, March 12, 2026")
    }

    func testAZoneThePlatformKnowsIsMovedAndOneItDoesNotIsShownAsWritten() {
        XCTAssertEqual(
            when(.clock(at(9), zone: "\u{2068}America/Vancouver\u{2069}")),
            "Tuesday, March 10, 2026 at 12:00 PM")
        // Not an identifier but an abbreviation, which more than one place uses.
        for name in ["Pacific Standard Time", "CST"] {
            XCTAssertEqual(
                when(.clock(at(9), zone: name), .clock(at(10), zone: name)),
                "Tuesday, March 10, 2026, 9:00 \u{2013} 10:00 AM (\(name))")
        }
        XCTAssertEqual(when(.clock(at(9), zone: nil)), "Tuesday, March 10, 2026 at 9:00 AM")
    }

    func testTimesOnTwoClocksAreEachSaidOnTheirOwn() {
        XCTAssertEqual(
            when(.instant(at(13)), .clock(at(18), zone: "Nowhere")),
            "Tuesday, March 10, 2026 at 9:00 AM \u{2013} "
                + "Tuesday, March 10, 2026 at 6:00 PM (Nowhere)")
        XCTAssertNil(when(nil, .instant(at(13))))
    }

    func testTheOrganizersAddressIsSaidBesideTheName() {
        XCTAssertEqual(
            InvitationWords.organizer(name: "Jane", address: "jane@example.test"),
            "Organized by Jane <jane@example.test>")
        XCTAssertEqual(
            InvitationWords.organizer(name: nil, address: "jane@example.test"),
            "Organized by jane@example.test")
        XCTAssertNil(InvitationWords.organizer(name: nil, address: nil))
    }

    func testEachKindSaysWhichItIs() {
        let kinds: [InvitationWords.Kind] = [.request, .update, .cancellation]
        XCTAssertEqual(
            kinds.map(InvitationWords.heading),
            ["Invitation", "Updated invitation", "Cancelled event"])
    }
}
