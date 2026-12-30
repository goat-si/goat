import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Build 24, lane 1: the rules behind the bot screens.
extension Build24BotsTests {

    // MARK: - A removed computer ends its call (E2E-24)

    func testRemovingTheComputerEndsItsCall() async {
        let rig = Build23VoiceRig(), paired = Build24Box<Set<String>?>(nil)
        rig.consent.accept(environmentID: "env-1")
        let store = rig.makeStore()
        let watch = GoatBotLiveVoiceMachineWatch(store: store)
        watch.follow(paired: { paired.value })
        store.openOrResume(target: rig.bot, computerName: "Studio", client: rig)
        await rig.waitUntil { store.isConnected }
        paired.value = []
        watch.check()
        paired.value = ["env-1", "env-2"]
        watch.check()
        paired.value = ["env-1"]
        watch.check()
        for _ in 0..<50 { await Task.yield() }
        XCTAssertTrue(store.isSessionActive, "Neither an unread list nor another computer ends it")

        paired.value = []
        NotificationCenter.default.post(name: .goatLiveTerminalsDidChange, object: nil)
        await waitUntil("The call ended") { !store.hasContent }
        XCTAssertFalse(store.isSessionActive)
        withExtendedLifetime(watch) {}
    }

    // MARK: - An untitled child (UX-16)

    /// A failed send is sorted by the words of its error, and those must not change with the app's language.
    func testAFailedSendIsSortedTheSameInEveryLanguage() {
        let before = GoatL10n.activeLocale
        defer { GoatL10n.setActiveLocale(before) }
        let gone = GoatCoreError.rpcFailure(message: "This bot is no longer available on that computer.")
        for language in GoatSupportedLocale.allCases {
            let locale = Locale(identifier: language.rawValue)
            GoatL10n.setActiveLocale(locale)
            XCTAssertEqual(GoatBotFullViewModel.classifySendFailure(gone).1, .preparing, language.rawValue)
            XCTAssertEqual(GoatBotFullViewModel.message(for: gone), BotL10n.botUnavailable(locale))
            XCTAssertEqual(GoatBotFullViewModel.classifySendFailure(GoatCoreError.transportBackpressure).1, .connection, language.rawValue)
            guard language != .en else { continue }
            for error in [GoatCoreError.rpcFailure(message: "Permission required to steer a queued message."), .environmentOffline(environmentID: "Studio")] {
                XCTAssertNotEqual(GoatBotFullViewModel.message(for: error), error.localizedDescription, language.rawValue)
                XCTAssertEqual(GoatBotFullViewModel.parityMessage(error), GoatBotFullViewModel.message(for: error))
            }
        }
    }

    func waitUntil(_ what: String, _ condition: @escaping () -> Bool) async {
        let deadline = ContinuousClock.now.advanced(by: .seconds(10))
        // discipline-allow: test-fixed-sleep looks again until the condition holds, with a deadline
        while !condition(), ContinuousClock.now < deadline { try? await Task.sleep(for: .milliseconds(2)) }
        let met = condition()
        XCTAssertTrue(met, what)
    }
}

final class Build24Box<Value>: @unchecked Sendable {
    private let lock = NSLock()
    private var stored: Value
    init(_ value: Value) { stored = value }
    var value: Value {
        get { lock.withLock { stored } }
        set { lock.withLock { stored = newValue } }
    }
}
