import Testing
@testable import GoatMobileiOSCore

/// P15A-02. RN writeToAll runs one settings write at a time (writeInFlight, SettingsThreadsRouteScreen.tsx:97-118),
/// hides "Across environments" while a write is pending (:241), and the settings query re-reads afterwards, so the
/// mismatch row reflects the host once the apply lands.
@MainActor
private final class HeldThreadHost: SettingsThreadHostSettingsServing {
    var snapshot: SettingsThreadHostSnapshot
    var applyCalls = 0
    var loads = 0
    private var release: CheckedContinuation<Void, Never>?
    init(snapshot: SettingsThreadHostSnapshot) { self.snapshot = snapshot }
    func load() async -> SettingsThreadHostSnapshot? { loads += 1; return snapshot }
    func update(_ snapshot: SettingsThreadHostSnapshot) async { self.snapshot = snapshot }
    func applyAutoSettleDefaults() async {
        applyCalls += 1
        // Only the first call is held; a call made while one is held returns at once, so the old code fails here
        // instead of hanging.
        guard release == nil else { return }
        await withCheckedContinuation { release = $0 }
        snapshot.mismatchLabels = []
    }
    var isHeld: Bool { release != nil }
    func finish() { release?.resume(); release = nil }
}

@MainActor
@Suite("Settings auto-settle apply")
struct SettingsAutoSettleApplyTests {
    private func waitUntil(_ condition: () -> Bool) async {
        for _ in 0..<200 where !condition() { await Task.yield() } // bounded: at most 200 scheduler turns
    }

    @Test func applyRunsOnceAtATimeHidesTheRowAndRereadsTheHost() async {
        let host = HeldThreadHost(snapshot: SettingsThreadHostSnapshot(
            autoResumeLimitedThreads: false, snoozeLimitedThreads: false, autoSettleOnMerge: true,
            inactiveDays: 7, mismatchLabels: ["Mini"]))
        let model = SettingsThreadBehaviorPageModel(preferences: SettingsPreferences(storage: MemoryPreferenceStorage()), hostSettings: host)
        await model.loadHostSettings()
        #expect(model.showsAcrossEnvironments)

        let first = Task { await model.applyAutoSettleDefaults() }
        await waitUntil { host.isHeld }
        #expect(host.isHeld)
        #expect(!model.showsAcrossEnvironments, "RN hides the row while a write is pending")
        #expect(model.hostControlsDisabled, "P17B-10: the Usage limits and Auto-settle controls are disabled while writing")
        await model.applyAutoSettleDefaults()
        #expect(host.applyCalls == 1, "a second tap while the first apply is in flight does nothing")

        let loadsBefore = host.loads
        host.finish()
        await first.value
        #expect(host.loads == loadsBefore + 1, "the page re-reads the host after the apply")
        #expect(model.hostSnapshot?.mismatchLabels == [])
        #expect(!model.showsAcrossEnvironments)
    }
}
