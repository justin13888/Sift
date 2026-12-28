import AppKit
import XCTest

/// #453: the menu-bar item offers the verb that would change something, and a refusal is said.
final class PauseGestureTests: XCTestCase {
    /// Stands for the shell, whose own selectors reach the core.
    private final class Target: NSObject {
        @objc func pause() {}
        @objc func resume() {}
        @objc func quit() {}
    }

    private func selector(_ gesture: PauseGesture) -> Selector {
        switch gesture {
        case .pause: return #selector(Target.pause)
        case .resume: return #selector(Target.resume)
        }
    }

    /// Each pair of offers, over one menu, so an item hidden by one answer comes back with the
    /// next. The second row is the issue's case: every account paused, whatever outranks it.
    func testTheMenuShowsExactlyTheVerbsOffered() {
        let menu = NSMenu()
        menu.addItem(withTitle: "Pause", action: #selector(Target.pause), keyEquivalent: "")
        menu.addItem(withTitle: "Resume", action: #selector(Target.resume), keyEquivalent: "")
            .isHidden = true
        menu.addItem(.separator())
        menu.addItem(withTitle: "Quit", action: #selector(Target.quit), keyEquivalent: "")

        for (pause, resume, wanted) in [
            (true, false, ["Pause", "Quit"]), (false, true, ["Resume", "Quit"]),
            (true, true, ["Pause", "Resume", "Quit"]), (true, false, ["Pause", "Quit"]),
            (false, false, ["Quit"]),
        ] {
            PauseGesture.show(
                PauseGesture.shown(offersPause: pause, offersResume: resume), in: menu,
                sending: selector)
            let visible = menu.items.filter { !$0.isHidden && !$0.isSeparatorItem }.map(\.title)
            XCTAssertEqual(visible, wanted, "offers pause \(pause), resume \(resume)")
        }
    }

    func testOnlyARefusalIsSaid() {
        for gesture in PauseGesture.allCases {
            XCTAssertNil(gesture.alert(stored: true))
        }
        XCTAssertEqual(
            PauseGesture.pause.alert(stored: false)?.message, "Sift could not pause syncing")
        XCTAssertEqual(
            PauseGesture.resume.alert(stored: false)?.message, "Sift could not resume syncing")
    }

    /// The register's identifiers (D-98): the gesture is what is sent across the boundary.
    func testEachVerbIsItsOwnAction() {
        XCTAssertEqual(PauseGesture(rawValue: "app.pause-sync"), .pause)
        XCTAssertEqual(PauseGesture(rawValue: "app.resume-sync"), .resume)
    }
}
