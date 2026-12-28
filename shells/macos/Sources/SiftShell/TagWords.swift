/// What the tag sheet says it will do (#312), apart from the sheet so it can be tested with no
/// core and no window.
enum TagWords {
    /// `listed` is whether the account's tags have been read. An empty list that says nothing
    /// would read as an account with no tags (D-152).
    static func adding(listed: Bool) -> String {
        "The tag is applied to every message in the selection. "
            + (listed
                ? "Choose one or type a new one."
                : "Sift could not read this account\u{2019}s tags, so none is listed. You can still "
                    + "type one, new or existing.")
    }

    static let removing = "The tag is removed from every message in the selection that has it."
}
