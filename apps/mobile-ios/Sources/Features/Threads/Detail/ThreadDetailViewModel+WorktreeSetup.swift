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
        "unknown frame",
        "unknown method",
        "unknown_method",
        "unknown command",
        "unsupported",
        "not_implemented",
        "not implemented",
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
            if !normalized.isEmpty {
                // When the host returns an explicit structured reason code (e.g. `not_found`, `not_authorized`),
                // trust the code instead of falling through to free-text substring matching.
                return fallbackReasons.contains(normalized)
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

private func scopedStopThreadID(threadID: String, machineID: String?) -> String {
    let trimmed = threadID.trimmingCharacters(in: .whitespacesAndNewlines)
    if HostScopedThreadID.parse(trimmed) != nil {
        return trimmed
    }
    if let env = machineID?.trimmingCharacters(in: .whitespacesAndNewlines), !env.isEmpty, !trimmed.isEmpty {
        return HostScopedThreadID.format(environmentID: env, threadID: trimmed)
    }
    return trimmed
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
                // Dispatch canonical GOAT 2 `stop_thread` directly on the resolved target so unscoped thread IDs
                // with explicit `machineID` and remote fleet targets keep exact routing without redundant reloads.
                _ = try await performCanonicalRPC(
                    environmentID: target.transportEnvironmentID,
                    method: "stop_thread",
                    paramsJSON: paramsJSON,
                    clientRequestID: UUID().uuidString
                )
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
            _ = try await underlying.stopThreadRun(threadID: scopedStopThreadID(threadID: threadID, machineID: machineID))
        }
    }
}

extension DeferredLiveGoatCoreClient: ThreadWorktreeSetupClient {
    public func cancelWorktreeSetup(threadID: String, machineID: String?) async throws {
        let resolved = resolveForPenPairing()
        if let target = resolved as? any ThreadWorktreeSetupClient {
            try await target.cancelWorktreeSetup(threadID: threadID, machineID: machineID)
        } else {
            _ = try await resolved.stopThreadRun(threadID: scopedStopThreadID(threadID: threadID, machineID: machineID))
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
            _ = try await client.stopThreadRun(threadID: scopedStopThreadID(threadID: threadID, machineID: envID))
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
    @ObservationIgnored private var cancelGeneration: UInt64 = 0
    @ObservationIgnored private var isHeldFromLog = false

    public init() {}

    /// Synchronizes held worktree setup state against the latest `ThreadDetailSnapshot`.
    public func sync(with detail: ThreadDetailSnapshot?, threadID: String) {
        if activeThreadID != threadID {
            cancelGeneration &+= 1
            activeThreadID = threadID
            heldSnapshot = nil
            isHeldFromLog = false
            isSheetPresented = false
            isCancelling = false
            cancelErrorMessage = nil
        }
        guard let detail else { return }
        let derived = WorktreeSetupLogic.deriveSnapshot(from: detail)
        // What the log said before is replaced by what it says now: a retry follows a failure, and a finished setup leaves the
        // screen. Only a streamed snapshot is newer than the log.
        if isHeldFromLog, detail.feed != nil { heldSnapshot = nil }
        let resolved = WorktreeSetupLogic.resolveSnapshot(
            threadID: threadID,
            latest: derived,
            held: heldSnapshot
        )
        isHeldFromLog = resolved != nil && resolved == derived
        heldSnapshot = resolved
    }

    /// Directly applies a streamed/parsed `WorktreeSetupSnapshot` (preserving monotonic sequence ordering).
    public func applySnapshot(_ snapshot: WorktreeSetupSnapshot) {
        if activeThreadID.isEmpty {
            activeThreadID = snapshot.threadID
        }
        let resolved = WorktreeSetupLogic.resolveSnapshot(
            threadID: activeThreadID,
            latest: snapshot,
            held: heldSnapshot
        )
        if resolved == snapshot { isHeldFromLog = false }
        heldSnapshot = resolved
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

    /// Cancels the active worktree setup, fenced by `(cancelGeneration, activeThreadID)` so switching threads
    /// mid-request never corrupts another thread's state, sheet presentation, or error banner.
    @discardableResult
    public func cancelSetup(viewModel: ThreadDetailViewModel) async -> Bool {
        guard !isCancelling else { return false }
        let requestedThreadID = viewModel.threadID
        if activeThreadID.isEmpty {
            activeThreadID = requestedThreadID
        }
        guard activeThreadID == requestedThreadID else { return false }
        cancelGeneration &+= 1
        let generation = cancelGeneration
        isCancelling = true
        cancelErrorMessage = nil
        defer {
            if cancelGeneration == generation && activeThreadID == requestedThreadID {
                isCancelling = false
            }
        }
        do {
            try await viewModel.cancelWorktreeSetup()
            guard cancelGeneration == generation && activeThreadID == requestedThreadID else { return false }
            if let current = heldSnapshot {
                heldSnapshot = current.markedCancelled()
            }
            isSheetPresented = false
            await viewModel.refreshSilently(afterSave: false)
            return cancelGeneration == generation && activeThreadID == requestedThreadID
        } catch {
            guard cancelGeneration == generation && activeThreadID == requestedThreadID else { return false }
            if ThreadDetailViewModel.isCancellation(error) { return false }
            cancelErrorMessage = GoatCoreError.userFacingMessage(
                for: error,
                fallback: GoatL10n.sourceText("Could not cancel worktree setup.")
            )
            return false
        }
    }
}
