import Foundation
import Observation

/// Classifies RPC failures from `cancel_worktree_setup` to decide when to fall back to canonical GOAT 2
/// `stop_thread` (matching Android `42adc6d522`: `bad_frame` / `"not a valid ..."` / `unknown_method`).
public enum ThreadWorktreeSetupCancelClassifier {
    private static let fallbackReasons: Set<String> = [
        "bad_frame",
        "unknown_method",
        "unsupported",
        "not_implemented",
        "invalid_frame",
    ]

    private static let fallbackMessageTokens: [String] = [
        "bad_frame",
        "not a valid ",
        "unknown",
        "unsupported",
        "not_implemented",
        "invalid_frame",
        "unrecognized",
    ]

    public static func shouldFallbackToStopThread(error: any Error) -> Bool {
        if let structured = error as? LiveStructuredRPCError {
            return shouldFallbackToStopThread(reason: structured.reason, message: structured.message)
        }
        if case let GoatCoreError.rpcFailure(message) = error {
            return shouldFallbackToStopThread(reason: nil, message: message)
        }
        return false
    }

    public static func shouldFallbackToStopThread(reason: String?, message: String) -> Bool {
        if let reason {
            let normalized = reason.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
            if fallbackReasons.contains(normalized) {
                return true
            }
        }
        let lowerMessage = message.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        guard !lowerMessage.isEmpty else { return false }
        return fallbackMessageTokens.contains { lowerMessage.contains($0) }
    }
}

/// Optional host RPC seam for cancelling an active worktree setup (`B18-THR-01`).
public protocol ThreadWorktreeSetupClient: Sendable {
    func cancelWorktreeSetup(threadID: String, machineID: String?) async throws
}

extension LiveGoatCoreClient: ThreadWorktreeSetupClient {
    public func cancelWorktreeSetup(threadID: String, machineID: String?) async throws {
        let trimmed = threadID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else {
            throw GoatCoreError.rpcFailure(message: "Thread ID is required to cancel worktree setup.")
        }
        let target = try resolveReadPageTarget(threadID: trimmed, machineID: machineID)
        var payload: [String: Any] = ["threadId": target.wireThreadID]
        if let machine = target.remoteMachineWire {
            payload["machine"] = machine
        }
        let paramsJSON = LiveGoatCoreClientProjections.encodeJSON(payload)
        do {
            _ = try await performCanonicalRPCWithStructuredError(
                environmentID: target.transportEnvironmentID,
                method: "cancel_worktree_setup",
                paramsJSON: paramsJSON,
                clientRequestID: UUID().uuidString
            )
        } catch {
            if ThreadWorktreeSetupCancelClassifier.shouldFallbackToStopThread(error: error) {
                _ = try await stopThreadRun(threadID: trimmed)
                return
            }
            if let structured = error as? LiveStructuredRPCError {
                throw GoatCoreError.rpcFailure(message: structured.message)
            }
            throw error
        }
    }
}

extension CutoverGatedGoatCoreClient: ThreadWorktreeSetupClient {
    public func cancelWorktreeSetup(threadID: String, machineID: String?) async throws {
        try await ensureCutoverAllowed(operation: "cancelling worktree setup")
        if let target = underlying as? any ThreadWorktreeSetupClient {
            try await target.cancelWorktreeSetup(threadID: threadID, machineID: machineID)
        } else {
            _ = try await underlying.stopThreadRun(threadID: threadID)
        }
    }
}

extension DeferredLiveGoatCoreClient: ThreadWorktreeSetupClient {
    public func cancelWorktreeSetup(threadID: String, machineID: String?) async throws {
        let resolved = resolveForPenPairing()
        if let target = resolved as? any ThreadWorktreeSetupClient {
            try await target.cancelWorktreeSetup(threadID: threadID, machineID: machineID)
        } else {
            _ = try await resolved.stopThreadRun(threadID: threadID)
        }
    }
}

@MainActor
extension ThreadDetailViewModel {
    /// Cancels an active worktree setup via `cancel_worktree_setup`, automatically falling back to
    /// canonical GOAT 2 `stop_thread` when the host rejects `cancel_worktree_setup` with `bad_frame` / unknown method.
    public func cancelWorktreeSetup() async throws {
        let envID: String? = {
            if let explicit = machineID?.trimmingCharacters(in: .whitespacesAndNewlines), !explicit.isEmpty {
                return explicit
            }
            if case .loaded(let detail) = loadState {
                let loaded = detail.summary.machineID.trimmingCharacters(in: .whitespacesAndNewlines)
                if !loaded.isEmpty { return loaded }
            }
            return HostScopedThreadID.environmentID(from: threadID)
        }()
        if let setupClient = client as? any ThreadWorktreeSetupClient {
            try await setupClient.cancelWorktreeSetup(threadID: threadID, machineID: envID)
        } else {
            _ = try await client.stopThreadRun(threadID: threadID)
        }
    }
}

/// Stateful controller for Worktree Setup progress, sheet presentation, and cancellation in `ThreadDetailView`,
/// matching the `@State` controller architecture of `ThreadChromeViewModel` and `ThreadFloatingControlModel`.
@Observable
@MainActor
public final class ThreadWorktreeSetupController {
    public private(set) var activeThreadID: String = ""
    public private(set) var heldSnapshot: WorktreeSetupSnapshot?
    public var isSheetPresented: Bool = false
    public private(set) var isCancelling: Bool = false
    public var cancelErrorMessage: String?

    public init() {}

    /// Synchronizes held worktree setup state against the latest `ThreadDetailSnapshot`.
    public func sync(with detail: ThreadDetailSnapshot?, threadID: String) {
        if activeThreadID != threadID {
            activeThreadID = threadID
            heldSnapshot = nil
            isSheetPresented = false
            isCancelling = false
            cancelErrorMessage = nil
        }
        guard let detail else { return }
        let derived = WorktreeSetupLogic.deriveSnapshot(from: detail)
        heldSnapshot = WorktreeSetupLogic.resolveSnapshot(
            threadID: detail.summary.id,
            latest: derived,
            held: heldSnapshot
        )
    }

    /// Directly applies a streamed/parsed `WorktreeSetupSnapshot` (preserving monotonic sequence ordering).
    public func applySnapshot(_ snapshot: WorktreeSetupSnapshot) {
        if activeThreadID.isEmpty {
            activeThreadID = snapshot.threadID
        }
        heldSnapshot = WorktreeSetupLogic.resolveSnapshot(
            threadID: activeThreadID,
            latest: snapshot,
            held: heldSnapshot
        )
    }

    /// Computes the visible inline card snapshot for the current thread detail state.
    public func visibleSnapshot(for detail: ThreadDetailSnapshot?) -> WorktreeSetupSnapshot? {
        let userMessageCount = (detail?.messages.filter { $0.role == .user }.count ?? 0)
            + (detail?.outboxEntries.count ?? 0)
        return WorktreeSetupLogic.resolveVisible(
            live: heldSnapshot,
            latestRun: detail?.feed?.latestRun,
            followUpSent: userMessageCount > 1
        )
    }

    /// Cancels the active worktree setup, updating held state optimistically on acceptance and surfacing
    /// any non-fallback error without swallowing it.
    @discardableResult
    public func cancelSetup(viewModel: ThreadDetailViewModel) async -> Bool {
        guard !isCancelling else { return false }
        isCancelling = true
        cancelErrorMessage = nil
        defer { isCancelling = false }
        do {
            try await viewModel.cancelWorktreeSetup()
            if let current = heldSnapshot {
                heldSnapshot = current.markedCancelled()
            }
            isSheetPresented = false
            await viewModel.refreshSilently(afterSave: false)
            return true
        } catch {
            if ThreadDetailViewModel.isCancellation(error) { return false }
            cancelErrorMessage = GoatCoreError.userFacingMessage(
                for: error,
                fallback: "Could not cancel worktree setup."
            )
            return false
        }
    }
}
