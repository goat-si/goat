import Foundation
import Testing
@testable import GoatMobileiOSCore

@MainActor
@Suite("Settings GOAT Bot home resolution")
struct SettingsBotHomeResolutionTests {
    @Test func unknownResolutionShowsLoadingAndBlocksSelection() async {
        var writes: [String] = []
        let model = SettingsBotHomeModel(
            load: { .init(supported: true, homeID: nil, targets: [
                .init(id: "a", label: "Studio", connected: true, supportsHome: true, supportsBot: true, writable: true),
            ], resolutionKnown: false) },
            changeHome: { writes.append($0) }
        )
        await model.refresh()
        #expect(model.homeStatus == "Loading…")
        #expect(!model.canSelectHome("a"))
        await model.selectHome("a")
        #expect(writes.isEmpty)
    }
}
