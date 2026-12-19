import Foundation
import Testing
@testable import GoatMobileiOSCore

@MainActor
@Suite("Settings GOAT Bot home status")
struct SettingsBotHomeStatusTests {
    @Test func unclaimedAndConnectedHomeHaveDistinctStatus() async {
        let target = SettingsBotHomeTarget(id: "a", label: "Studio", connected: true,
                                           supportsHome: true, supportsBot: true, writable: true)
        let model = SettingsBotHomeModel(
            load: { .init(supported: true, homeID: nil, targets: [target], resolutionKnown: true) },
            changeHome: { _ in }
        )
        await model.refresh()
        #expect(model.homeStatus == "Not chosen yet")
        let claimed = SettingsBotHomeModel(
            load: { .init(supported: true, homeID: "a", targets: [target], resolutionKnown: true) },
            changeHome: { _ in }
        )
        await claimed.refresh()
        #expect(claimed.homeStatus == "Studio")
    }

    @Test func unrecognizedClaimIsNotPresentedAsUnchosen() async {
        let model = SettingsBotHomeModel(
            load: { .init(supported: true, homeID: "abcdefgh1234", targets: [], resolutionKnown: true) },
            changeHome: { _ in }
        )
        await model.refresh()
        #expect(model.homeStatus == "Not connected (abcdefgh)")
    }

    @Test func offlineClaimNamesItsComputer() async {
        let model = SettingsBotHomeModel(
            load: { .init(supported: true, homeID: "a", targets: [
                .init(id: "a", label: "Studio", connected: false, supportsHome: true, supportsBot: true, writable: true),
            ], resolutionKnown: true) },
            changeHome: { _ in }
        )
        await model.refresh()
        #expect(model.homeStatus == "Waiting for Studio")
    }
}
