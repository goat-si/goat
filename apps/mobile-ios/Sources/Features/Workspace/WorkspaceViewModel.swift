import Foundation
import Observation

/// Thin presentation load state following UX-STATE-01 (explicit loading, loaded, and recoverable error states).
public enum WorkspaceLoadState: Sendable, Equatable {
    case idle
    case loading
    case loaded(WorkspaceSnapshot)
    case failed(String)
}

/// Thin root ViewModel coordinating the 4 fixed workspace tabs and protocol-backed snapshots.
@Observable
@MainActor
public final class WorkspaceViewModel {
    public let client: any GoatCoreClientProtocol
    public let identity: GoatAppIdentity

    public var selectedTab: WorkspaceTab = .threads
    public var selectedThreadID: String?
    public var isPairingSheetPresented: Bool = false
    public var isMachinePickerPresented: Bool = false
    public private(set) var loadState: WorkspaceLoadState = .idle

    public init(
        client: any GoatCoreClientProtocol,
        identity: GoatAppIdentity = .current()
    ) {
        self.client = client
        self.identity = identity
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

    public func refresh() async {
        if case .idle = loadState {
            loadState = .loading
        }
        do {
            let next = try await client.loadWorkspaceSnapshot()
            loadState = .loaded(next)
        } catch {
            loadState = .failed(error.localizedDescription)
        }
    }

    public func selectMachine(id: String) async {
        do {
            let next = try await client.selectMachine(id: id)
            loadState = .loaded(next)
            isMachinePickerPresented = false
        } catch {
            loadState = .failed(error.localizedDescription)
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
}
