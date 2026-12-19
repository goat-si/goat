import Testing
@testable import GoatMobileiOSCore

@Suite @MainActor
struct UsageFleetSelectionTests {
    @Test func selectingPeerClearsEnvironmentFilterAndOpensTokens() {
        let environment = UsageEnvironmentRecord(id: "a", label: "A", enabled: true, connected: true)
        let peer = UsagePeer(id: "peer", name: "Peer", viaEnvironmentID: "a", online: true)
        let model = UsageViewModel(initialSnapshot: .init(environments: [environment], peers: [peer]))
        #expect(model.fleetVisible)
        #expect(model.tab == .limits)
        model.toggleEnvironment("a")
        model.selectFleetPeer(peer)
        #expect(model.selectedEnvironmentIDs == nil)
        #expect(model.selectedPeer == peer)
        #expect(model.tab == .usage)
        #expect(model.tokensPhase == .message("Peer didn't answer. It may be offline or asleep."))
        model.selectAllEnvironments()
        #expect(model.selectedPeer == nil)
    }

    @Test func peerTotalsComeFromThatMachinesReport() {
        let environment = UsageEnvironmentRecord(id: "a", label: "A", enabled: true, connected: true,
                                                 totals: .init(totalTokens: 999))
        let peer = UsagePeer(id: "peer", name: "Peer", viaEnvironmentID: "a", online: true)
        let report = UsageMachineLedgerRow(id: "peer", name: "Peer", status: .reporting, totals: .init(totalTokens: 42))
        let ledger = UsageEnvironmentRecord(id: "peer", label: "Peer", enabled: true, connected: true, totals: .init(totalTokens: 42))
        let model = UsageViewModel(initialSnapshot: .init(environments: [environment], peers: [peer], fleetLedgerMachines: [report], peerLedgers: ["peer": ledger]))
        model.selectFleetPeer(peer)
        #expect(model.tokensPhase == .content)
        #expect(model.mergedTokens == 42)
    }
}
