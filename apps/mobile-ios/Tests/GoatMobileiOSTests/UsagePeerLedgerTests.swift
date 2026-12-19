import Testing
@testable import GoatMobileiOSCore

@Suite @MainActor
struct UsagePeerLedgerTests {
    @Test func machineTotalsAloneAreNotACompleteLedger() {
        let peer = UsagePeer(id: "p", name: "Studio", viaEnvironmentID: "a", online: true)
        let model = UsageViewModel(initialSnapshot: .init(peers: [peer], fleetLedgerMachines: [
            .init(id: "p", name: "Studio", status: .reporting, totals: .init(totalTokens: 12))
        ]))
        model.selectPeer(peer)
        #expect(model.tokensPhase == .message("Studio didn't answer. It may be offline or asleep."))
    }
    @Test func peerLedgerSuppliesCompleteScopedSeries() {
        let peer = UsagePeer(id: "p", name: "Studio", viaEnvironmentID: "a", online: true)
        let ledger = UsageEnvironmentRecord(id: "p", label: "Studio", enabled: true, connected: true,
            daily: [.init(key: "2026-12-19", totalTokens: 12, costUsd: 3)],
            totals: .init(totalTokens: 12, costUsd: 3),
            providers: [.init(provider: .codex, totalTokens: 12, costUsd: 3)],
            models: [.init(id: "m", provider: .codex, model: "m", totalTokens: 12, costUsd: 3)])
        let model = UsageViewModel(initialSnapshot: .init(peers: [peer], peerLedgers: ["p": ledger]))
        model.selectPeer(peer)
        #expect(model.tokensPhase == .content)
        #expect(model.merged.totals.totalTokens == 12)
        #expect(model.merged.daily == ledger.daily)
        #expect(model.merged.providers == ledger.providers)
        #expect(model.merged.models == ledger.models)
    }

}
