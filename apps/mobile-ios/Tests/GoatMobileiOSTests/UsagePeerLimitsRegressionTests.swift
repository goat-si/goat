import Testing
@testable import GoatMobileiOSCore

@Suite @MainActor
struct UsagePeerLimitsRegressionTests {
    @Test func missingOnlinePeerReadingUsesNativeCopy() {
        let peer = UsagePeer(id: "p", name: "Studio", viaEnvironmentID: "a", online: true)
        let model = UsageViewModel(initialSnapshot: .init(peers: [peer]))
        model.selectPeer(peer)
        #expect(model.limitsMessage == "No reading")
    }
    @Test func readingsStayWithTheirMachineAndRespectTheFilter() {
        let peer = UsagePeer(id: "p", name: "Studio", viaEnvironmentID: "a", online: true)
        let account = UsageLimitAccount(id: "c", provider: .codex, name: "Codex",
            windows: [.init(id: "week", label: "Week", usedPercent: 30)])
        let model = UsageViewModel(initialSnapshot: .init(
            environments: [.init(id: "a", label: "A", enabled: true, connected: true)],
            peers: [peer], peerLimits: ["p": [account]]))
        #expect(model.visibleLimitPeers == [peer])
        model.selectPeer(peer)
        #expect(model.limitsMessage == nil)
        #expect(model.snapshot.peerLimits["p"] == [account])
        model.toggleEnvironment("a")
        #expect(model.visibleLimitPeers.isEmpty)
    }

}
