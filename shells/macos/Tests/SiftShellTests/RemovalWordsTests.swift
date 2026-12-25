import XCTest

/// #430: a refused removal is said to be unfinished, and the account is never said to have gone.
final class RemovalWordsTests: XCTestCase {
    private let all = RemovalWords.unfinished + " " + RemovalWords.unfinishedDetail

    func testItSaysTheRemovalDidNotFinish() {
        XCTAssertTrue(RemovalWords.unfinished.contains("did not finish removing"))
    }

    /// FR-4: the account is still there to be removed again.
    func testItSaysTheAccountIsStillListedAndCanBeRemovedAgain() {
        XCTAssertTrue(RemovalWords.unfinishedDetail.contains("still listed"))
        XCTAssertTrue(RemovalWords.unfinishedDetail.contains("remove it again"))
    }

    /// Items before the refused one may already be deleted, so neither *nothing was removed*
    /// nor *it has gone* is known.
    func testItClaimsNeitherThatNothingWentNorThatAllOfItDid() {
        for claim in ["nothing was removed", "gone", "if the account is still listed"] {
            XCTAssertNil(all.range(of: claim, options: .caseInsensitive), claim)
        }
        XCTAssertTrue(RemovalWords.unfinishedDetail.contains("may already be erased"))
    }
}
