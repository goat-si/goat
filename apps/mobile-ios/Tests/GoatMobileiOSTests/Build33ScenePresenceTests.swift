import XCTest
@testable import GoatMobileiOSCore

/// Build 33, lane L6: how the windows of the app join into one presence.
final class Build33ScenePresenceTests: XCTestCase {
    private let registry = ScenePresenceRegistry(), store = ForegroundPresenceStore()

    private func window() -> ScenePresence { ScenePresence(client: PreviewGoatCoreClient(), registry: registry, store: store) }

    private func shows(_ thread: String, focused: Bool = true, visible: Bool = true, mode: String = "threads", bot: String? = nil) -> ResolvedOnScreenPresence {
        ResolvedOnScreenPresence(
            presence: ClientPresenceState(focused: focused, visible: visible, mode: mode, activeThreadIDs: visible ? [thread] : []),
            foregroundSnapshot: ForegroundPresenceSnapshot(
                isAppActive: focused, isVisible: visible, mode: mode, activeThreadIDs: visible ? [thread] : [], activeBotID: bot, activeEnvironmentID: "env"
            )
        )
    }

    func testOneWindowIsReportedAsItIs() {
        let only = window()
        for state in [shows("env:a"), shows("env:a", focused: false), shows("env:a", focused: false, visible: false)] {
            only.report(state)
            XCTAssertEqual(store.snapshot, state.foregroundSnapshot)
            XCTAssertEqual(ScenePresenceRegistry.joined([state]), state)
        }
    }

    func testTheAppIsVisibleWhileAnyWindowIs() {
        let left = window(), right = window()
        left.report(shows("env:a", mode: "threads"))
        right.report(shows("env:b", mode: "bots", bot: "goat"))
        XCTAssertEqual(store.snapshot.activeThreadIDs, ["env:b", "env:a"], "Both conversations are on screen")
        XCTAssertEqual(store.snapshot.activeBotID, "goat")

        right.report(shows("env:b", focused: false, visible: false, mode: "bots", bot: "goat"))
        XCTAssertEqual(store.snapshot, shows("env:a", mode: "threads").foregroundSnapshot, "Only the open window counts")

        left.report(shows("env:a", focused: false))
        XCTAssertTrue(store.snapshot.isVisible)
        XCTAssertFalse(store.snapshot.isAppActive)
        left.report(shows("env:a", focused: false, visible: false))
        XCTAssertFalse(store.snapshot.isVisible, "Every window is hidden")
    }

    /// A window in front keeps its place when the one behind it repeats itself.
    func testAWindowThatIsOnlyVisibleClaimsNoThreadNextToAFocusedOne() {
        let front = window(), behind = window()
        behind.report(shows("env:b", focused: false, mode: "bots"))
        front.report(shows("env:a"))
        behind.report(shows("env:b", focused: false, mode: "bots"))
        XCTAssertEqual(store.snapshot.activeThreadIDs, ["env:a"])
        XCTAssertEqual(store.snapshot.mode, "threads")
    }

    /// iPadOS can end a window without telling it that it went to the background.
    func testAWindowThatEndsLeavesNothingBehind() {
        let left = window()
        var right: ScenePresence? = window()
        left.report(shows("env:a", focused: false, visible: false))
        right?.report(shows("env:b"))
        XCTAssertTrue(store.snapshot.isVisible)
        right = nil
        XCTAssertFalse(store.snapshot.isVisible)
        XCTAssertEqual(store.snapshot.activeThreadIDs, [])
    }
}
