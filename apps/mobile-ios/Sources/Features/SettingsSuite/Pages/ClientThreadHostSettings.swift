import Foundation

/// Settings > Threads host sections through the core client (P17B-11). RN takes the selected connected environments,
/// uses the first as the reference, lists the others whose auto-settle values differ, and writes each change to all
/// of them (SettingsThreadsRouteScreen.tsx:67-141, autoSettleSettingsSync.ts:15-38). The client has no project
/// groups yet, so project overrides are not offered.
@MainActor
public final class ClientThreadHostSettings: SettingsThreadHostSettingsServing {
    private struct Target {
        let id: String
        let label: String
        let settings: SettingsThreadServerSettings
    }

    private let client: any GoatCoreClientProtocol
    private let machines: @MainActor () -> [SettingsMachineRecord]
    private let scope: @MainActor () -> SettingsScopeSelection
    private var targets: [Target] = []
    private var reference: SettingsThreadHostSnapshot?

    public init(client: any GoatCoreClientProtocol, machines: @escaping @MainActor () -> [SettingsMachineRecord],
                scope: @escaping @MainActor () -> SettingsScopeSelection) {
        self.client = client
        self.machines = machines
        self.scope = scope
    }

    public func load() async -> SettingsThreadHostSnapshot? {
        let selection = scope()
        let connected = machines().filter { ($0.status == .online || $0.status == .degraded) && selection.includes($0.id) }
        var loaded: [Target] = []
        for machine in connected {
            // A computer that does not answer is not a sync target (RN keeps targets whose settings loaded).
            if let settings = try? await client.loadThreadServerSettings(environmentID: machine.id) {
                loaded.append(Target(id: machine.id, label: machine.label, settings: settings))
            }
        }
        targets = loaded
        guard let first = loaded.first?.settings else {
            reference = nil
            return nil
        }
        let mismatches = loaded.dropFirst().filter {
            $0.settings.autoSettleOnMerge != first.autoSettleOnMerge || $0.settings.autoSettleAfterDays != first.autoSettleAfterDays
        }
        let snapshot = SettingsThreadHostSnapshot(
            autoResumeLimitedThreads: first.autoResumeLimitedThreads, snoozeLimitedThreads: first.snoozeLimitedThreads,
            autoSettleOnMerge: first.autoSettleOnMerge, inactiveDays: first.autoSettleAfterDays,
            mismatchLabels: mismatches.map(\.label), canWrite: loaded.allSatisfy(\.settings.canWrite)
        )
        reference = snapshot
        return snapshot
    }

    /// Writes only what changed against the last read, to every target (RN writeToAll).
    public func update(_ snapshot: SettingsThreadHostSnapshot) async {
        guard let reference, reference.canWrite else { return }
        var patch = SettingsThreadServerSettingsPatch()
        if snapshot.autoResumeLimitedThreads != reference.autoResumeLimitedThreads { patch.autoResumeLimitedThreads = snapshot.autoResumeLimitedThreads }
        if snapshot.snoozeLimitedThreads != reference.snoozeLimitedThreads { patch.snoozeLimitedThreads = snapshot.snoozeLimitedThreads }
        if snapshot.autoSettleOnMerge != reference.autoSettleOnMerge { patch.autoSettleOnMerge = snapshot.autoSettleOnMerge }
        if snapshot.inactiveDays != reference.inactiveDays { patch.autoSettleAfterDays = .some(snapshot.inactiveDays) }
        await write(patch, to: targets)
    }

    /// "Apply auto-settle defaults": the reference's auto-settle values to every target (planAutoSettleSettingsSync).
    public func applyAutoSettleDefaults() async {
        guard let first = targets.first?.settings, reference?.canWrite == true else { return }
        await write(SettingsThreadServerSettingsPatch(autoSettleOnMerge: first.autoSettleOnMerge,
                                                      autoSettleAfterDays: .some(first.autoSettleAfterDays)), to: targets)
    }

    /// A failed write shows on the next read, which the page makes right after (the host's values win).
    private func write(_ patch: SettingsThreadServerSettingsPatch, to targets: [Target]) async {
        guard !patch.isEmpty else { return }
        for target in targets {
            do { try await client.updateThreadServerSettings(environmentID: target.id, patch: patch) } catch { continue }
        }
    }
}
