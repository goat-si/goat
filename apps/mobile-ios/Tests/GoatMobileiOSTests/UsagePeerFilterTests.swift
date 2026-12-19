import Testing
@testable import GoatMobileiOSCore

@Suite @MainActor
struct UsagePeerFilterTests {
    @Test func peersMakeInitialEnvironmentChoiceExclusive() {
        let environments = [
            UsageEnvironmentRecord(id: "a", label: "A", enabled: true, connected: true),
            UsageEnvironmentRecord(id: "b", label: "B", enabled: true, connected: true),
        ]
        let peer = UsagePeer(id: "peer", name: "Peer", viaEnvironmentID: "a", online: true)
        let model = UsageViewModel(initialSnapshot: .init(environments: environments, peers: [peer]))
        model.toggleEnvironment("a")
        #expect(model.selectedEnvironmentIDs == ["a"])
        model.toggleEnvironment("a")
        #expect(model.selectedEnvironmentIDs == ["a"])
        model.toggleEnvironment("b")
        // RN usageEnvironmentSelection.ts:9-15 collapses every selected environment to nil.
        #expect(model.selectedEnvironmentIDs == nil)
        model.selectTab(.limits)
        model.selectPeer(peer)
        #expect(model.tab == .limits)
        #expect(model.selectedPeer == peer)
        #expect(model.selectedEnvironmentIDs == nil)
        #expect(!model.environmentIsOn("a"))
        #expect(model.limitsMessage == "No reading")
        model.toggleEnvironment("b")
        #expect(model.selectedPeer == nil)
        #expect(model.selectedEnvironmentIDs == ["b"])
    }
}
