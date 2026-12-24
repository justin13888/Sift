import XCTest

/// #344: the settings window's key-to-tab mapping, the grouping inside a tab, and the words
/// each control carries for VoiceOver (D-101), which were covered only by the QA rows SET-1 to
/// SET-5 until now.

/// Every key `sift_settings` reports, with the tab D-101's *Tab* column assigns it
/// (`docs/architecture/ui-surface.md`). Written out from the table rather than from
/// `SettingsTopic.of`, so a key moved in one and not the other fails here.
private let assigned: [(key: String, tab: SettingsTopic)] = [
    ("cache.budget-bytes", .general),
    ("cache.budget-days", .general),
    ("index.envelope-budget-bytes", .general),
    ("notify.quiet-mode", .general),
    ("notify.new-mail-in-inbox", .general),
    ("debug.message-view", .general),
    ("debug.runtime-panel", .general),
    ("sync.watched-folders", .accounts),
    ("notify.per-folder-rules", .accounts),
    ("sync.paused", .accounts),
    ("render.dark-transform", .reading),
    ("read.mark-read-dwell-millis", .reading),
    ("render.sender-dark-choices", .reading),
    ("blocking.standard-lists", .privacy),
    ("blocking.email-list", .privacy),
    ("privacy.image-delay", .privacy),
    ("render.sender-allowlist", .privacy),
    ("network.single-fetch-ceiling-bytes", .network),
    ("network.data-cap-bytes", .network),
    ("network.accounting-window-days", .network),
    ("network.image-proxy", .network),
]

final class SettingsTopicMappingTests: XCTestCase {
    func testEveryKeyLandsInTheTabD101Assigns() {
        for (key, tab) in assigned {
            XCTAssertEqual(SettingsTopic.of(key), tab, key)
        }
    }

    func testEveryTabHoldsSomething() {
        let used = Set(assigned.map(\.tab))
        XCTAssertEqual(used, Set(SettingsTopic.allCases))
    }

    func testAnUnassignedKeyIsShownUnderGeneralRatherThanNowhere() {
        XCTAssertEqual(SettingsTopic.of("someday.new-setting"), .general)
        XCTAssertEqual(SettingsTopic.of(""), .general)
    }

    func testTheTabsAreInTheWindowsOrder() {
        XCTAssertEqual(
            SettingsTopic.allCases.map(\.title),
            ["General", "Accounts", "Reading", "Privacy", "Network"])
    }
}

/// A stand-in for `SiftSetting`: the grouping reads only its key and its scope.
private struct Row: Equatable {
    let key: String
    let scoped: Bool
}

final class SettingsGroupingTests: XCTestCase {
    private let rows = [
        Row(key: "cache.budget-bytes", scoped: false),
        Row(key: "render.dark-transform", scoped: false),
        Row(key: "render.sender-allowlist", scoped: true),
        Row(key: "blocking.standard-lists", scoped: false),
        Row(key: "sync.paused", scoped: true),
        Row(key: "render.sender-dark-choices", scoped: true),
        Row(key: "blocking.email-list", scoped: false),
        Row(key: "network.data-cap-bytes", scoped: false),
    ]

    private func groups(_ topic: SettingsTopic, accounts: [String]) -> [SettingsGroup<Row, String>] {
        topic.groups(rows, accounts: accounts, key: \.key, accountScoped: \.scoped)
    }

    func testPartitionKeepsOnlyThisTabSplitByScope() {
        let privacy = SettingsTopic.privacy.partition(rows, key: \.key, accountScoped: \.scoped)
        XCTAssertEqual(privacy.installation.map(\.key), ["blocking.standard-lists", "blocking.email-list"])
        XCTAssertEqual(privacy.perAccount.map(\.key), ["render.sender-allowlist"])

        let accounts = SettingsTopic.accounts.partition(rows, key: \.key, accountScoped: \.scoped)
        XCTAssertEqual(accounts.installation, [])
        XCTAssertEqual(accounts.perAccount.map(\.key), ["sync.paused"])

        let network = SettingsTopic.network.partition(rows, key: \.key, accountScoped: \.scoped)
        XCTAssertEqual(network.installation.map(\.key), ["network.data-cap-bytes"])
        XCTAssertEqual(network.perAccount, [])
    }

    func testInstallationFirstThenOneGroupPerAccountInOrder() {
        let privacy = groups(.privacy, accounts: ["work", "home"])
        XCTAssertEqual(privacy.map(\.owner), [nil, "work", "home"])
        XCTAssertEqual(privacy[0].rows.map(\.key), ["blocking.standard-lists", "blocking.email-list"])
        // Each account's group holds every account setting of the tab, never another's split.
        XCTAssertEqual(privacy[1].rows.map(\.key), ["render.sender-allowlist"])
        XCTAssertEqual(privacy[2].rows.map(\.key), ["render.sender-allowlist"])
    }

    func testInstallationAndAccountSettingsNeverShareAGroup() {
        for topic in SettingsTopic.allCases {
            for group in groups(topic, accounts: ["work", "home"]) {
                XCTAssertTrue(
                    group.rows.allSatisfy { $0.scoped == (group.owner != nil) },
                    "\(topic) mixes scopes in one group")
            }
        }
    }

    func testNoAccountsMeansNoAccountGroups() {
        let reading = groups(.reading, accounts: [])
        XCTAssertEqual(reading.map(\.owner), [nil])
        XCTAssertEqual(reading[0].rows.map(\.key), ["render.dark-transform"])
    }

    func testATabWithNoInstallationSettingsHasNoInstallationGroup() {
        let onlyScoped = [Row(key: "render.sender-dark-choices", scoped: true)]
        let reading = SettingsTopic.reading.groups(
            onlyScoped, accounts: ["work"], key: \.key, accountScoped: \.scoped)
        XCTAssertEqual(reading.map(\.owner), ["work"])
    }

    func testATabWithNoAccountSettingsHasNoAccountGroups() {
        XCTAssertEqual(groups(.general, accounts: ["work", "home"]).map(\.owner), [nil])
        XCTAssertEqual(groups(.general, accounts: ["work"])[0].rows.map(\.key), ["cache.budget-bytes"])
    }
}

final class SettingsLabelTests: XCTestCase {
    func testEveryKeyHasWordsRatherThanItsIdentifier() {
        for (key, _) in assigned {
            let words = SettingsTopic.words(key)
            XCTAssertNotEqual(words, key, "\(key) shows its key")
            XCTAssertFalse(words.isEmpty, key)
            XCTAssertNil(
                words.range(of: #"\b(FR|NFR|D|L)-\d+"#, options: .regularExpression),
                "\(key) shows an identifier")
        }
    }

    func testAnUnknownKeyIsStillLabelled() {
        XCTAssertEqual(SettingsTopic.words("someday.new-setting"), "someday.new-setting")
    }

    func testEveryControlCarriesItsWordsForVoiceOver() {
        for (key, _) in assigned {
            let words = SettingsTopic.words(key)
            for (flag, security) in [(false, false), (true, false), (false, true)] {
                let control = SettingsControl.of(key: key, value: "", flag: flag, securityState: security)
                XCTAssertTrue(
                    control.accessibilityLabel.hasPrefix(words),
                    "\(key) reads \"\(control.accessibilityLabel)\"")
            }
        }
    }

    func testAFlagIsACheckboxTitledByItsWords() {
        XCTAssertEqual(
            SettingsControl.of(key: "sync.paused", value: "true", flag: true, securityState: false),
            .toggle(title: "Pause syncing", on: true))
        XCTAssertEqual(
            SettingsControl.of(key: "sync.paused", value: "false", flag: true, securityState: false),
            .toggle(title: "Pause syncing", on: false))
    }

    func testAValueIsAFieldNamedByItsWords() {
        XCTAssertEqual(
            SettingsControl.of(key: "cache.budget-days", value: "90", flag: false, securityState: false),
            .field(value: "90", label: "Keep downloaded mail for, in days"))
    }

    func testSecurityStateIsARecordThatReadsItsCount() {
        let key = "render.sender-allowlist"
        XCTAssertEqual(
            SettingsControl.of(key: key, value: "", flag: false, securityState: true),
            .record(
                text: "Nothing recorded",
                label: "Senders whose images you chose to load: Nothing recorded"))
        XCTAssertEqual(
            SettingsControl.of(key: key, value: "a@x,b@y", flag: false, securityState: true),
            .record(text: "2 recorded", label: "Senders whose images you chose to load: 2 recorded"))
        // Security state is never offered as an editable control, whatever its kind.
        if case .toggle = SettingsControl.of(key: key, value: "true", flag: true, securityState: true) {
            XCTFail("a security-state flag became a checkbox")
        }
    }
}
