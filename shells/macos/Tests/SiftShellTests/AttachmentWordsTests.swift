import XCTest

/// #456: an attachment's warning crosses as bits, and every combination of them has its words.
final class AttachmentWordsTests: XCTestCase {
    /// Each combination the core can hand over, in the header's order. A bit of no value stops
    /// the shell, which a test in the same process cannot survive, so that is not tested here.
    func testEachCombinationOfBitsIsItsValuesInOrder() {
        let expected: [[AttachmentWarning]] = [
            [], [.declared], [.extension], [.declared, .extension], [.disagrees],
            [.declared, .disagrees], [.extension, .disagrees],
            [.declared, .extension, .disagrees],
        ]
        XCTAssertEqual(expected.count, 1 << AttachmentWarning.allCases.count)
        for (bits, values) in expected.enumerated() {
            XCTAssertEqual(AttachmentWarning.members(of: UInt32(bits)), values, "\(bits)")
        }
    }

    /// The disagreement comes first, and being a program is said only where nothing else is.
    func testEachCombinationIsWorded() {
        let program = "it is a program"
        let named = "its name ends in an extension the system will execute"
        let disagrees = "its declared type and its name disagree"
        let both = "\(disagrees), and \(named)"
        let expected: [(UInt32, String)] = [
            (1, program), (2, named), (3, named), (4, disagrees), (5, disagrees), (6, both),
            (7, both),
        ]
        for (bits, reasons) in expected {
            XCTAssertEqual(AttachmentWords.warning(bits), "Careful — \(reasons).", "\(bits)")
        }
    }
}
