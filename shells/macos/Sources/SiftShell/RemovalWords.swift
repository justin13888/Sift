import Foundation

/// The words for a removal that was refused part-way (#430, D-147), apart from the alert that
/// draws them so they can be tested with no core and no window.
///
/// **The shell is not told how far the removal got**, so these hold for all of it: some of the
/// account may be erased, it is listed again, and Sift may finish at its next launch.
enum RemovalWords {
    static let unfinished = "Sift did not finish removing this account."
    static let unfinishedDetail =
        "Part of what Sift holds for it, such as its sign-in, may already be erased. The "
        + "account is still listed, so you can remove it again. Otherwise Sift may finish "
        + "removing it the next time it opens."
}
