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
/// Keychain cutover migration status, appearance theme preference, and stable per-thread detail ViewModels.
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

    public var selectedTab: WorkspaceTab = .threads
    public var selectedThreadID: String?
    public var isPairingSheetPresented: Bool = false
    public var isMachinePickerPresented: Bool = false
    public var appearancePreference: AppearancePreference = .system
    public private(set) var loadState: WorkspaceLoadState = .idle
    public private(set) var cutoverState: KeychainCutoverMigrationState = .idle
    public private(set) var connectionBannerMessage: String?

    private var detailViewModels: [ThreadDetailKey: ThreadDetailViewModel] = [:]

    public init(
        client: any GoatCoreClientProtocol,
        identity: GoatAppIdentity = .current(),
        protectedDataGate: ProtectedDataGate? = nil,
        migrator: LegacyExpoSecureStoreMigrator? = nil
    ) {
        self.client = client
        self.identity = identity
        self.protectedDataGate = protectedDataGate
        self.migrator = migrator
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
    /// view body recomputation never discards in-progress composer drafts or scroll state.
    public func detailViewModel(for threadID: String) -> ThreadDetailViewModel {
        let key = ThreadDetailKey(machineID: snapshot?.activeMachine?.id, threadID: threadID)
        if let existing = detailViewModels[key] {
            return existing
        }
        let created = ThreadDetailViewModel(threadID: threadID, client: client)
        detailViewModels[key] = created
        return created
    }

    public func refresh() async {
        if case .idle = loadState {
            loadState = .loading
        }
        do {
            if let protectedDataGate {
                try await protectedDataGate.waitUntilAvailable()
            }
            if let migrator, case .idle = cutoverState {
                cutoverState = await migrator.runMigration(waitForUnlock: false)
            }
            let next = try await client.loadWorkspaceSnapshot()
            loadState = .loaded(next)
            connectionBannerMessage = nil
        } catch is CancellationError {
            if case .loading = loadState {
                loadState = .idle
            }
            return
        } catch {
            loadState = .failed(error.localizedDescription)
        }
    }

    public func retryCutoverMigration() async {
        guard let migrator else { return }
        cutoverState = .migrating
        cutoverState = await migrator.runMigration(waitForUnlock: true)
    }

    public func selectMachine(id: String) async {
        let previousMachineID = snapshot?.activeMachine?.id
        do {
            let next = try await client.selectMachine(id: id)
            loadState = .loaded(next)
            connectionBannerMessage = nil
            if previousMachineID != next.activeMachine?.id {
                selectedThreadID = nil
            }
            isMachinePickerPresented = false
        } catch let error as GoatCoreError {
            if case .authExpired = error {
                connectionBannerMessage = error.localizedDescription
            } else {
                loadState = .failed(error.localizedDescription)
            }
        } catch {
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
        do {
            let next = try await client.removeMachine(id: id)
            loadState = .loaded(next)
        } catch {
            connectionBannerMessage = error.localizedDescription
        }
    }

    public func resolveDecision(id: String, action: InboxDecisionAction) async {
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
}
