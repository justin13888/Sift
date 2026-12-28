import Foundation

/// FR-10's warning about an attachment, apart from the views that draw it so it can be tested
/// with no core and no window.
enum AttachmentWords {
    /// The three sources, said separately. "This is a program" and "this says it is a document
    /// and is named like a program" are different sentences, and the second is the one worth
    /// reading — a sender who labels an executable as a document has told you something.
    static func warning(_ bits: UInt32) -> String {
        let found = AttachmentWarning.members(of: bits)
        // The disagreement first: it is the one worth reading.
        let reasons: [String] = found.reversed().compactMap { warning in
            switch warning {
            case .disagrees: return "its declared type and its name disagree"
            case .extension: return "its name ends in an extension the system will execute"
            case .declared: return found.count == 1 ? "it is a program" : nil
            }
        }
        return "Careful — " + reasons.joined(separator: ", and ") + "."
    }
}
