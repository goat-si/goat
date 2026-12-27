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

    private let loadSettings: @MainActor (String) async throws -> SettingsThreadServerSettings
    private let writeSettings: @MainActor (String, SettingsThreadServerSettingsPatch) async throws -> Void
    private let machines: @MainActor () -> [SettingsMachineRecord]
    private let scope: @MainActor () -> SettingsScopeSelection
    private var targets: [Target] = []
    /// The selection the on-screen values were read from.
    private var readSelection: [String] = []
    private var reference: SettingsThreadHostSnapshot?
    private var generation = 0
    public private(set) var lastWriteFailure: String?

    public init(load: @escaping @MainActor (String) async throws -> SettingsThreadServerSettings,
                write: @escaping @MainActor (String, SettingsThreadServerSettingsPatch) async throws -> Void,
                machines: @escaping @MainActor () -> [SettingsMachineRecord],
                scope: @escaping @MainActor () -> SettingsScopeSelection) {
        self.loadSettings = load
        self.writeSettings = write
        self.machines = machines
        self.scope = scope
    }

    public convenience init(client: any GoatCoreClientProtocol, machines: @escaping @MainActor () -> [SettingsMachineRecord],
                            scope: @escaping @MainActor () -> SettingsScopeSelection) {
        self.init(load: { try await client.loadThreadServerSettings(environmentID: $0) },
                  write: { try await client.updateThreadServerSettings(environmentID: $0, patch: $1) },
                  machines: machines, scope: scope)
    }

    /// The selected connected computers now (RN syncTargets).
    private func selectedTargets() -> [SettingsMachineRecord] {
        let selection = scope()
        return machines().filter { ($0.status == .online || $0.status == .degraded) && selection.includes($0.id) }
    }

    public var targetKey: String { selectedTargets().map(\.id).joined(separator: ",") }

    public func load() async -> SettingsThreadHostSnapshot? {
        generation &+= 1
        let current = generation
        let selection = selectedTargets()
        var loaded: [Target] = []
        for machine in selection {
            // A computer that does not answer is not a sync target (RN keeps targets whose settings loaded).
            if let settings = try? await loadSettings(machine.id) {
                loaded.append(Target(id: machine.id, label: machine.label, settings: settings))
            }
        }
        // A newer read started while this one waited: its result stands.
        guard current == generation else { return reference }
        targets = loaded
        readSelection = selection.map(\.id)
        guard let first = loaded.first?.settings else {
            reference = nil
            return nil
        }
        let mismatches = loaded.dropFirst().filter {
            $0.settings.autoSettleOnMerge != first.autoSettleOnMerge || $0.settings.autoSettleAfterDays != first.autoSettleAfterDays
        }
        // RN uniformMobileSetting: a usage-limit switch reads on only when every target agrees
        // (settings-scoped-server.ts:101-109).
        let resume = loaded.allSatisfy { $0.settings.autoResumeLimitedThreads == first.autoResumeLimitedThreads } && first.autoResumeLimitedThreads
        let snooze = loaded.allSatisfy { $0.settings.snoozeLimitedThreads == first.snoozeLimitedThreads } && first.snoozeLimitedThreads
        let snapshot = SettingsThreadHostSnapshot(
            autoResumeLimitedThreads: resume, snoozeLimitedThreads: snooze,
            autoSettleOnMerge: first.autoSettleOnMerge, inactiveDays: first.autoSettleAfterDays,
            mismatchLabels: mismatches.map(\.label), canWrite: loaded.allSatisfy(\.settings.canWrite)
        )
        reference = snapshot
        return snapshot
    }

    /// Writes only what changed against the last read, to every target (RN writeToAll).
    public func update(_ snapshot: SettingsThreadHostSnapshot) async {
        lastWriteFailure = nil
        guard let reference, reference.canWrite, readTargetsAreSelected() else { return }
        var patch = SettingsThreadServerSettingsPatch()
        if snapshot.autoResumeLimitedThreads != reference.autoResumeLimitedThreads { patch.autoResumeLimitedThreads = snapshot.autoResumeLimitedThreads }
        if snapshot.snoozeLimitedThreads != reference.snoozeLimitedThreads { patch.snoozeLimitedThreads = snapshot.snoozeLimitedThreads }
        if snapshot.autoSettleOnMerge != reference.autoSettleOnMerge { patch.autoSettleOnMerge = snapshot.autoSettleOnMerge }
        if snapshot.inactiveDays != reference.inactiveDays { patch.autoSettleAfterDays = .some(snapshot.inactiveDays) }
        await write(patch)
    }

    /// "Apply auto-settle defaults": the reference's auto-settle values to every target (planAutoSettleSettingsSync).
    public func applyAutoSettleDefaults() async {
        lastWriteFailure = nil
        guard let first = targets.first?.settings, reference?.canWrite == true, readTargetsAreSelected() else { return }
        await write(SettingsThreadServerSettingsPatch(autoSettleOnMerge: first.autoSettleOnMerge,
                                                      autoSettleAfterDays: .some(first.autoSettleAfterDays)))
    }

    /// The values on screen came from these computers; if the selection changed since, nothing is written and the
    /// page reads the new selection (its task restarts on targetKey).
    private func readTargetsAreSelected() -> Bool {
        readSelection == selectedTargets().map(\.id)
    }

    /// Writes to every target and collects RN's per-computer failure lines (useSettingsWriter.ts:25-40).
    private func write(_ patch: SettingsThreadServerSettingsPatch) async {
        guard !patch.isEmpty else { return }
        var failures: [String] = []
        for target in targets {
            do {
                try await writeSettings(target.id, patch)
            } catch {
                failures.append("\(target.label): \(Self.reason(error))")
            }
        }
        lastWriteFailure = failures.isEmpty ? nil : failures.joined(separator: "\n\n")
    }

    private static func reason(_ error: any Error) -> String {
        if case let .rpcFailure(message) = error as? GoatCoreError,
           !message.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            return message
        }
        return GoatL10n.sourceText("Request failed.")
    }
}
