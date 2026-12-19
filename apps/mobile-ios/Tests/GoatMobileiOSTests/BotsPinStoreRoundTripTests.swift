import Foundation
import Observation
import XCTest
@testable import GoatMobileiOSCore

/// Review round 1 fixes for the Bots pin store and roster refresh.
@MainActor
final class BotsPinStoreRoundTripTests: XCTestCase {
    private func isolatedDefaults() -> UserDefaults {
        let name = "BotsPinStoreRoundTripTests." + UUID().uuidString
        addTeardownBlock { UserDefaults().removePersistentDomain(forName: name) }
        return UserDefaults(suiteName: name)!
    }

    /// Ids with quotes, backslashes, control characters and non-ASCII survive a write and a fresh read, and one
    /// computer's write never damages another's pins.
    func testEscapedIdsRoundTripAndKeepOtherComputers() {
        let defaults = isolatedDefaults()
        let tricky = ["q\"uote", "back\\slash", "tab\tnew\nline", "한글", "\u{1F410}"]
        UserDefaultsBotPinStore(defaults: defaults).setPinnedIDs(["a"], for: "machine \"one\"")
        UserDefaultsBotPinStore(defaults: defaults).setPinnedIDs(tricky, for: "machine\ttwo")
        let reread = UserDefaultsBotPinStore(defaults: defaults)
        XCTAssertEqual(reread.pinnedIDs(for: "machine\ttwo"), tricky)
        XCTAssertEqual(reread.pinnedIDs(for: "machine \"one\""), ["a"])
    }

    /// Recency survives a relaunch: the oldest computer is the one evicted past 64.
    func testRecencyOrderSurvivesRelaunch() {
        let defaults = isolatedDefaults()
        for index in 0..<64 {
            UserDefaultsBotPinStore(defaults: defaults).setPinnedIDs(["b"], for: "c\(index)")
        }
        UserDefaultsBotPinStore(defaults: defaults).setPinnedIDs(["b2"], for: "c0")
        UserDefaultsBotPinStore(defaults: defaults).setPinnedIDs(["b"], for: "c64")
        let store = UserDefaultsBotPinStore(defaults: defaults)
        XCTAssertEqual(store.pinnedIDs(for: "c0"), ["b2"], "c0 was rewritten, so it is newest and kept")
        XCTAssertNil(store.pinnedIDs(for: "c1"), "c1 is now the oldest and is evicted")
        XCTAssertEqual(store.pinnedIDs(for: "c64"), ["b"])
    }

    /// A pin change must invalidate views that read the sections (RN notifies subscribers, mobileBotPinned.ts:57).
    func testPinAndUnpinNotifyObservers() {
        let bots = [
            BotRosterItem(id: "bot-main", name: "GOAT", roleSummary: "", machineName: "m", activityState: .idle,
                          needsYou: false, unreadCount: 0, activeThreadID: nil),
        ] + (1...4).map {
            BotRosterItem(id: "b\($0)", name: "Bot \($0)", roleSummary: "", machineName: "m", activityState: .idle,
                          needsYou: false, unreadCount: 0, activeThreadID: nil)
        }
        let model = BotsViewModel(pinStore: UserDefaultsBotPinStore(defaults: isolatedDefaults()), computerID: "m")
        for action in [{ model.pin(botID: "b4", in: bots) }, { model.unpin(botID: "b1", in: bots) }] {
            let changed = ObservationFlag()
            withObservationTracking {
                _ = model.sections(for: bots)
            } onChange: {
                changed.set()
            }
            action()
            XCTAssertTrue(changed.value)
        }
        XCTAssertEqual(model.sections(for: bots).pinned.map(\.id), ["bot-main", "b2", "b4"])
    }
}

private final class ObservationFlag: @unchecked Sendable {
    private let lock = NSLock()
    private var fired = false
    func set() { lock.lock(); fired = true; lock.unlock() }
    var value: Bool { lock.lock(); defer { lock.unlock() }; return fired }
}
