import Foundation
import Observation

/// Thin presentation load state following UX-STATE-01 (explicit loading, loaded, and recoverable error states).
public enum WorkspaceLoadState: Sendable, Equatable {
    case idle
    case loading
    case loaded(WorkspaceSnapshot)
    case failed(String)
}

/// Root coordinator ViewModel owning the 4 workspace tabs, startup protected-data gating,
/// Keychain cutover migration status, biometric approval gate, appearance theme preference,
/// generation-checked machine transitions, and stable machine-scoped per-thread detail ViewModels.
@Observable
@MainActor
public final class WorkspaceViewModel {
    private struct ThreadDetailKey: Hashable {
        let machineID: String?
        let threadID: String
    }

    public let client: any GoatCoreClientProtocol
    public let identity: GoatAppIdentity
    public let protectedDataGate: ProtectedDataGate?
    public let migrator: LegacyExpoSecureStoreMigrator?
    public let biometricAuthorizer: any BiometricApprovalAuthorizer

    public var selectedTab: WorkspaceTab = .threads
    public var selectedThreadID: String?
    public var isPairingSheetPresented: Bool = false
    public var isMachinePickerPresented: Bool = false
    public var appearancePreference: AppearancePreference = .system
    public private(set) var loadState: WorkspaceLoadState = .idle
    public private(set) var cutoverState: KeychainCutoverMigrationState = .idle
    public private(set) var connectionBannerMessage: String?

    private var detailViewModels: [ThreadDetailKey: ThreadDetailViewModel] = [:]
    private var workspaceGeneration: UInt64 = 0

    public init(
        client: any GoatCoreClientProtocol,
        identity: GoatAppIdentity = .current(),
        protectedDataGate: ProtectedDataGate? = nil,
        migrator: LegacyExpoSecureStoreMigrator? = nil,
        biometricAuthorizer: (any BiometricApprovalAuthorizer)? = nil
    ) {
        self.client = client
        self.identity = identity
        self.protectedDataGate = protectedDataGate
        self.migrator = migrator
        #if canImport(LocalAuthentication)
        self.biometricAuthorizer = biometricAuthorizer ?? LocalAuthenticationBiometricAuthorizer()
        #else
        self.biometricAuthorizer = biometricAuthorizer ?? FailClosedBiometricAuthorizer()
        #endif
    }

    public var snapshot: WorkspaceSnapshot? {
        if case .loaded(let snapshot) = loadState {
            return snapshot
        }
        return nil
    }

    public var needsYouCount: Int {
        snapshot?.needsYouCount ?? 0
    }

    public var accountInitials: String {
        snapshot?.accountInitials ?? "G"
    }

    /// Returns a stable `ThreadDetailViewModel` scoped by active machine + thread ID so SwiftUI
    /// view body recomputation never discards in-progress composer drafts or scroll state,
    /// while switching machines never reuses stale thread context.
    public func detailViewModel(for threadID: String) -> ThreadDetailViewModel {
        let activeMachineID = snapshot?.activeMachine?.id
        let key = ThreadDetailKey(machineID: activeMachineID, threadID: threadID)
        if let existing = detailViewModels[key] {
            return existing
        }
        let created = ThreadDetailViewModel(
            threadID: threadID,
            machineID: activeMachineID,
            client: client,
            biometricAuthorizer: biometricAuthorizer
        )
        detailViewModels[key] = created
        return created
    }

    public func refresh() async {
        workspaceGeneration &+= 1
        let requestGen = workspaceGeneration
        let previousMachineID = snapshot?.activeMachine?.id

        if case .idle = loadState {
            loadState = .loading
        }
        do {
            if let protectedDataGate {
                try await protectedDataGate.waitUntilAvailable()
            }
            if let migrator, case .idle = cutoverState {
                let result = await migrator.runMigration(waitForUnlock: false)
                if requestGen == workspaceGeneration {
                    cutoverState = result
                }
            }
            let next = try await client.loadWorkspaceSnapshot()
            guard requestGen == workspaceGeneration else { return }
            applySnapshot(next, previousMachineID: previousMachineID)
        } catch is CancellationError {
            if requestGen == workspaceGeneration, case .loading = loadState {
                loadState = .idle
            }
            return
        } catch {
            guard requestGen == workspaceGeneration else { return }
            loadState = .failed(error.localizedDescription)
        }
    }

    public func retryCutoverMigration() async {
        guard let migrator else { return }
        cutoverState = .migrating
        cutoverState = await migrator.runMigration(waitForUnlock: true)
    }

    public func selectMachine(id: String) async {
        workspaceGeneration &+= 1
        let requestGen = workspaceGeneration
        let previousMachineID = snapshot?.activeMachine?.id
        do {
            let next = try await client.selectMachine(id: id)
            guard requestGen == workspaceGeneration else { return }
            applySnapshot(next, previousMachineID: previousMachineID)
            isMachinePickerPresented = false
        } catch let error as GoatCoreError {
            guard requestGen == workspaceGeneration else { return }
            if case .authExpired = error {
                connectionBannerMessage = error.localizedDescription
            } else {
                loadState = .failed(error.localizedDescription)
            }
        } catch {
            guard requestGen == workspaceGeneration else { return }
            loadState = .failed(error.localizedDescription)
        }
    }

    public func reconnectMachine(id: String) async {
        do {
            _ = try await client.reconnectMachine(id: id)
            await refresh()
        } catch {
            connectionBannerMessage = error.localizedDescription
        }
    }

    public func removeMachine(id: String) async {
        workspaceGeneration &+= 1
        let requestGen = workspaceGeneration
        let previousMachineID = snapshot?.activeMachine?.id
        do {
            let next = try await client.removeMachine(id: id)
            guard requestGen == workspaceGeneration else { return }
            detailViewModels = detailViewModels.filter { $0.key.machineID != id }
            applySnapshot(next, previousMachineID: previousMachineID)
        } catch {
            guard requestGen == workspaceGeneration else { return }
            connectionBannerMessage = error.localizedDescription
        }
    }

    public func resolveDecision(id: String, action: InboxDecisionAction) async {
        guard let item = snapshot?.inboxItems.first(where: { $0.id == id }) else {
            connectionBannerMessage = "Cannot resolve unknown decision \(id)."
            return
        }
        if action == .approve && item.requiresBiometricApproval {
            let authOutcome = await biometricAuthorizer.authorizeApproval(
                reason: "Authenticate to approve: \(item.title)"
            )
            switch authOutcome {
            case .authorized:
                break
            case .cancelled:
                connectionBannerMessage = "Approval cancelled."
                return
            case .denied(let reason), .unavailable(let reason):
                connectionBannerMessage = reason
                return
            }
            // Revalidate decision identity after suspension before dispatching resolution.
            guard snapshot?.inboxItems.first(where: { $0.id == id }) == item else {
                connectionBannerMessage = "Decision \(id) changed before approval completed."
                return
            }
        }
        do {
            try await client.resolveDecision(decisionID: id, action: action)
            await refresh()
        } catch {
            loadState = .failed(error.localizedDescription)
        }
    }

    public func openThread(id: String) {
        selectedThreadID = id
    }

    public func presentPairing() {
        isPairingSheetPresented = true
    }

    public func applyAppearance(_ preference: AppearancePreference) {
        appearancePreference = preference
    }

    private func applySnapshot(_ next: WorkspaceSnapshot, previousMachineID: String?) {
        loadState = .loaded(next)
        connectionBannerMessage = nil
        let nextMachineID = next.activeMachine?.id
        if previousMachineID != nextMachineID {
            selectedThreadID = nil
        }
        let validMachineIDs = Set(next.machines.map(\.id))
        detailViewModels = detailViewModels.filter { key, _ in
            guard let machineID = key.machineID else { return true }
            return validMachineIDs.contains(machineID)
        }
    }
}
