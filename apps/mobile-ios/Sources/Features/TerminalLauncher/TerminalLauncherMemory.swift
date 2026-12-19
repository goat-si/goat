import Foundation

/// Session-only per-machine folder memory (RN `terminalLauncherMemory.ts`).
@MainActor
public final class TerminalLauncherFolderMemory {
    public static let shared = TerminalLauncherFolderMemory()

    private var folderByMachine: [String: String] = [:]

    public init() {}

    public func lastFolder(for machineId: String) -> String? {
        folderByMachine[machineId]
    }

    public func remember(machineId: String, folder: String) {
        folderByMachine[machineId] = folder
    }

    public func reset() {
        folderByMachine.removeAll()
    }
}

/// Persisted last execution machine per primary environment (RN `lastExecutionMachine.ts`).
@MainActor
public final class LastExecutionMachineStore {
    public static let shared = LastExecutionMachineStore()

    private let defaults: UserDefaults

    public init(defaults: UserDefaults = .standard) {
        self.defaults = defaults
    }

    public func lastMachine(primary: String?) -> String? {
        guard let primary else { return nil }
        let raw = defaults.string(forKey: storageKey(for: primary))
        return TerminalLauncherLogic.normalizeLastExecutionMachine(raw)
    }

    public func remember(primary: String?, environmentId: String) {
        guard let primary else { return }
        let nodeId = TerminalLauncherLogic.parseRemoteMachineKey(environmentId)?.nodeId ?? environmentId
        defaults.set(nodeId == primary ? "" : nodeId, forKey: storageKey(for: primary))
    }

    public func reset(primary: String) {
        defaults.removeObject(forKey: storageKey(for: primary))
    }

    private func storageKey(for primary: String) -> String {
        "goat.lastExecutionMachine.v1.\(primary)"
    }
}

/// Pending terminal launch metadata handed off from the launcher to the terminal screen
/// (RN `terminalLaunchContext.ts`).
@MainActor
public struct PendingTerminalLaunch {
    public let cwd: String
    public let worktreePath: String?
    public let initialInput: String?
    public let onOpened: (@MainActor () -> Void)?

    public init(
        cwd: String,
        worktreePath: String? = nil,
        initialInput: String? = nil,
        onOpened: (@MainActor () -> Void)? = nil
    ) {
        self.cwd = cwd
        self.worktreePath = worktreePath
        self.initialInput = initialInput
        self.onOpened = onOpened
    }
}

/// Single-consume store for staged terminal launches keyed by `(environmentId, threadId, terminalId)`
/// (RN `terminalLaunchContext.ts`).
@MainActor
public final class PendingTerminalLaunchStore {
    public static let shared = PendingTerminalLaunchStore()

    private var launchesByKey: [String: PendingTerminalLaunch] = [:]

    public init() {}

    public func stage(
        environmentId: String,
        threadId: String,
        terminalId: String,
        launch: PendingTerminalLaunch
    ) {
        launchesByKey[launchKey(environmentId: environmentId, threadId: threadId, terminalId: terminalId)] = launch
    }

    public func take(
        environmentId: String,
        threadId: String,
        terminalId: String
    ) -> PendingTerminalLaunch? {
        launchesByKey.removeValue(
            forKey: launchKey(environmentId: environmentId, threadId: threadId, terminalId: terminalId)
        )
    }

    public func reset() {
        launchesByKey.removeAll()
    }

    private func launchKey(environmentId: String, threadId: String, terminalId: String) -> String {
        "\(environmentId):\(threadId):\(terminalId)"
    }
}
