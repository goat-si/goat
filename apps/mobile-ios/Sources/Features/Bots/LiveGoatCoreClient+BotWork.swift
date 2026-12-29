import Foundation

// MARK: - Bot Work Ledger, Stall Control & Chat Approval Models

public enum BotWorkStateKind: String, Sendable, Equatable, Hashable {
    case queued
    case working
    case waitingForYou = "waiting_for_you"
    case waitingReset = "waiting_reset"
    case noProgress = "no_progress"
    case done
    case unknown

    public init(wireValue: String) {
        self = BotWorkStateKind(rawValue: wireValue.lowercased()) ?? .unknown
    }

    public func localizedLabel(locale: Locale = .current) -> String {
        switch self {
        case .queued: return GoatL10n.sourceText("Queued", locale: locale)
        case .working: return GoatL10n.sourceText("Working", locale: locale)
        case .waitingForYou: return GoatL10n.sourceText("Waiting for you", locale: locale)
        case .waitingReset: return GoatL10n.sourceText("Waiting for reset", locale: locale)
        case .noProgress: return GoatL10n.sourceText("Looks stuck", locale: locale)
        case .done: return GoatL10n.sourceText("Done", locale: locale)
        case .unknown: return GoatL10n.sourceTextInContext("work-status", "Active", locale: locale)
        }
    }
}

public struct BotWorkDeliverablesRecord: Sendable, Equatable {
    public let done: Int
    public let total: Int

    public init(done: Int, total: Int) {
        self.done = done
        self.total = total
    }
}

/// One row from `ClientFrame::ListBotWork` (`crates/goat2-contracts/src/bot.rs:671-694`).
public struct BotWorkRowRecord: Identifiable, Sendable, Equatable {
    public var id: String { "\(workKey)::\(threadID ?? "")" }
    public let workKey: String
    public let threadID: String?
    public let title: String
    public let state: BotWorkStateKind
    public let since: String
    public let machine: String?
    public let resumeAt: String?
    public let deliverables: BotWorkDeliverablesRecord?

    public init(
        workKey: String,
        threadID: String?,
        title: String,
        state: BotWorkStateKind,
        since: String,
        machine: String? = nil,
        resumeAt: String? = nil,
        deliverables: BotWorkDeliverablesRecord? = nil
    ) {
        self.workKey = workKey
        self.threadID = threadID
        self.title = title
        self.state = state
        self.since = since
        self.machine = machine
        self.resumeAt = resumeAt
        self.deliverables = deliverables
    }
}

/// Watchdog stall descriptor (`crates/goat2-contracts/src/log/run_events.rs:494-499`).
public struct BotWorkStallNotice: Identifiable, Sendable, Equatable {
    public var id: String { "\(threadID)::\(runID)::\(lastActivityAt)" }
    public let threadID: String
    public let runID: String
    public let lastActivityAt: String
    public let title: String

    public init(threadID: String, runID: String, lastActivityAt: String, title: String) {
        self.threadID = threadID
        self.runID = runID
        self.lastActivityAt = lastActivityAt
        self.title = title
    }
}

public enum BotStallActionOutcome: Sendable, Equatable {
    case applied
    /// Host answered `not_found` because the worker moved on or ended (Web `BotStallDock.tsx:100`).
    case alreadyCleared
}

/// Wire binding for `ClientFrame::SendChatApproval` (`crates/goat2-contracts/src/card.rs:299-305`).
public struct ChatApprovalTargetBindingRecord: Sendable, Equatable {
    public let requestID: String
    public let approvalContentHash: String
    public let cardRevision: UInt64
    public let expiresAtMs: Int64

    public init(
        requestID: String,
        approvalContentHash: String,
        cardRevision: UInt64,
        expiresAtMs: Int64
    ) {
        self.requestID = requestID
        self.approvalContentHash = approvalContentHash
        self.cardRevision = cardRevision
        self.expiresAtMs = expiresAtMs
    }
}

// MARK: - Protocol & Live Client RPCs (`list_bot_work`, `work_stall_wait`, `work_stall_stop`, `send_chat_approval`)

public protocol GoatBotWorkClientProtocol: Sendable {
    func listBotWork(environmentID: String?, botID: String) async throws -> [BotWorkRowRecord]
    /// What the workspace knows about these workers now. A worker it has no card for is left out.
    func botWorkers(environmentID: String?, threadIDs: Set<String>) async -> [String: BotWorkerState]
    /// This bot's work rows and the host's stall controls, now and on every change.
    func botWorkUpdates(environmentID: String?, botID: String) -> AsyncStream<BotWorkLiveState>
    /// The chat's stall notices and raw open requests, read from its newest log page.
    func loadBotChatSignals(botID: String, chatID: String) async throws -> GoatBotChatSignals
    func waitOnStalledBotWork(
        environmentID: String?,
        workerThreadID: String,
        runID: String,
        lastActivityAt: String
    ) async throws -> BotStallActionOutcome
    func stopStalledBotWork(
        environmentID: String?,
        workerThreadID: String,
        runID: String,
        lastActivityAt: String
    ) async throws -> BotStallActionOutcome
    func sendChatApproval(
        environmentID: String?,
        threadID: String,
        text: String,
        binding: ChatApprovalTargetBindingRecord
    ) async throws
}

extension LiveGoatCoreClient: GoatBotWorkClientProtocol {
    public func botWorkers(environmentID: String?, threadIDs: Set<String>) async -> [String: BotWorkerState] {
        let explicit = environmentID?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmptyBotWork
        guard let envID = explicit ?? (try? resolveEnvironmentID(explicit: nil)) else { return [:] }
        return frames.lock.withLock {
            threadIDs.reduce(into: [:]) { states, id in
                let key = HostScopedThreadID.format(environmentID: envID, threadID: HostScopedThreadID.rawThreadID(from: id))
                guard let card = frames.cardsByEnv[envID]?[key] else { return }
                states[id] = BotWorkerState(isArchived: card.summary.isArchived, activeRunID: card.activeRunID)
            }
        }
    }

    public func listBotWork(environmentID: String?, botID: String) async throws -> [BotWorkRowRecord] {
        let cleanBotID = botID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !cleanBotID.isEmpty else {
            throw GoatCoreError.rpcFailure(message: "Bot identifier is required to list bot work.")
        }
        let envID = try resolveEnvironmentID(explicit: environmentID?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmptyBotWork)
        let raw = try await performCanonicalRPCWithStructuredError(
            environmentID: envID,
            method: "list_bot_work",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(["botId": cleanBotID]),
            clientRequestID: UUID().uuidString
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        let payload = (root["value"] as? [String: Any]) ?? root
        let rows = (payload["botWork"] as? [[String: Any]]) ?? []
        return rows.compactMap(BotWorkRowRecord.init(wire:))
    }

    public func botWorkUpdates(environmentID: String?, botID: String) -> AsyncStream<BotWorkLiveState> {
        let explicit = environmentID?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmptyBotWork
        guard let envID = explicit ?? (try? resolveEnvironmentID(explicit: nil)) else { return AsyncStream { $0.finish() } }
        return frames.botSettings.botWork.subscribe(environmentID: envID, botID: botID)
    }

    public func loadBotChatSignals(botID: String, chatID: String) async throws -> GoatBotChatSignals {
        let target = try confirmedBotTarget(botID, thread: chatID)
        var params: [String: Any] = [
            "threadId": chatID,
            "before": UInt64(LiveGoatCoreClientProjections.maxSafeWireInteger),
            "limit": ThreadHistoryPageMerger.defaultPageLimit,
        ]
        if let machine = target.remoteMachine?.wireObject { params["machine"] = machine }
        let pageJSON = try await performCanonicalRPC(
            environmentID: target.transportEnvironmentID,
            method: "read_page",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(params)
        )
        var signals = GoatBotChatSignals.parse(pageJSON: pageJSON)
        let host = frames.botSettings.snapshot(for: target.transportEnvironmentID)
        signals.environmentID = target.transportEnvironmentID
        signals.canAnswerFromChat = target.remoteMachine == nil && host.isOwner && host.canOperate(connected: true)
        // An archived worker, or one already on another run, is no longer this stall (`BotStallDock.tsx:57-60`).
        signals.stallNotices.removeAll { notice in
            let key = HostScopedThreadID.format(environmentID: target.botEnvironmentID, threadID: notice.threadID)
            guard let card = frames.lock.withLock({ frames.cardsByEnv[target.botEnvironmentID]?[key] }) else { return false }
            return card.summary.isArchived || (card.activeRunID.map { $0 != notice.runID } ?? false)
        }
        return signals
    }

    public func waitOnStalledBotWork(
        environmentID: String?,
        workerThreadID: String,
        runID: String,
        lastActivityAt: String
    ) async throws -> BotStallActionOutcome {
        try await sendBotWorkStallAction(
            method: "work_stall_wait",
            environmentID: environmentID,
            workerThreadID: workerThreadID,
            runID: runID,
            lastActivityAt: lastActivityAt
        )
    }

    public func stopStalledBotWork(
        environmentID: String?,
        workerThreadID: String,
        runID: String,
        lastActivityAt: String
    ) async throws -> BotStallActionOutcome {
        try await sendBotWorkStallAction(
            method: "work_stall_stop",
            environmentID: environmentID,
            workerThreadID: workerThreadID,
            runID: runID,
            lastActivityAt: lastActivityAt
        )
    }

    private func sendBotWorkStallAction(
        method: String,
        environmentID: String?,
        workerThreadID: String,
        runID: String,
        lastActivityAt: String
    ) async throws -> BotStallActionOutcome {
        let scoped = HostScopedThreadID.parse(workerThreadID)
        let rawThreadID = scoped?.threadID ?? workerThreadID.trimmingCharacters(in: .whitespacesAndNewlines)
        let cleanRunID = runID.trimmingCharacters(in: .whitespacesAndNewlines)
        let cleanLastActivity = lastActivityAt.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !rawThreadID.isEmpty, !cleanRunID.isEmpty, !cleanLastActivity.isEmpty else {
            throw GoatCoreError.rpcFailure(message: "Worker thread, run ID, and last activity timestamp are required.")
        }
        let envHint = environmentID?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmptyBotWork ?? scoped?.environmentID
        let envID = try resolveEnvironmentID(explicit: envHint)
        let params: [String: Any] = [
            "threadId": rawThreadID,
            "runId": cleanRunID,
            "lastActivityAt": cleanLastActivity,
        ]
        do {
            _ = try await performCanonicalRPCWithStructuredError(
                environmentID: envID,
                method: method,
                paramsJSON: LiveGoatCoreClientProjections.encodeJSON(params),
                clientRequestID: UUID().uuidString
            )
            return .applied
        } catch let structured as LiveStructuredRPCError where Self.isBotStallNotFoundError(structured) {
            return .alreadyCleared
        } catch let coreError as GoatCoreError where Self.isBotStallNotFoundCoreError(coreError) {
            return .alreadyCleared
        }
    }

    /// Host `work_stall_wait` / `work_stall_stop` answer `{"code":"not_found","reason":"thread_not_found"}`
    /// when a stall is already cleared; `UniFFINativeClientBridge+Mapping.swift:21` maps `reason` ahead of `code`.
    static func isBotStallNotFoundError(_ error: LiveStructuredRPCError) -> Bool {
        let reason = error.reason.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        if reason == "not_found" || reason == "thread_not_found" {
            return true
        }
        let msg = error.message.lowercased()
        return msg.contains("thread_not_found") || msg.contains("not_found")
    }

    static func isBotStallNotFoundCoreError(_ error: GoatCoreError) -> Bool {
        if case .rpcFailure(let message) = error {
            let lower = message.lowercased()
            return lower.contains("thread_not_found") || lower.contains("not_found")
        }
        return false
    }

    public func sendChatApproval(
        environmentID: String?,
        threadID: String,
        text: String,
        binding: ChatApprovalTargetBindingRecord
    ) async throws {
        let cleanText = text.trimmingCharacters(in: .whitespacesAndNewlines)
        let cleanRequestID = binding.requestID.trimmingCharacters(in: .whitespacesAndNewlines)
        let cleanHash = binding.approvalContentHash.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !cleanText.isEmpty, cleanText.count <= 64 else {
            throw GoatCoreError.rpcFailure(message: "Chat approval reply must be between 1 and 64 characters.")
        }
        guard !cleanRequestID.isEmpty, !cleanHash.isEmpty else {
            throw GoatCoreError.rpcFailure(message: "Chat approval binding requires requestId and approvalContentHash.")
        }
        let scoped = HostScopedThreadID.parse(threadID)
        let rawThreadID = scoped?.threadID ?? threadID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !rawThreadID.isEmpty else {
            throw GoatCoreError.rpcFailure(message: "Thread identifier is required for chat approval.")
        }
        let envHint = environmentID?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmptyBotWork ?? scoped?.environmentID
        let envID = try resolveEnvironmentID(explicit: envHint)
        let params: [String: Any] = [
            "threadId": rawThreadID,
            "text": cleanText,
            "chatApprovalBinding": [
                "requestId": cleanRequestID,
                "approvalContentHash": cleanHash,
                "cardRevision": binding.cardRevision,
                "expiresAtMs": binding.expiresAtMs,
            ],
        ]
        _ = try await performCanonicalRPCWithStructuredError(
            environmentID: envID,
            method: "send_chat_approval",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(params),
            clientRequestID: UUID().uuidString
        )
        notifyThreadChanged(environmentID: envID, rawThreadID: rawThreadID)
    }
}

// MARK: - Forwarding Through CutoverGatedGoatCoreClient & DeferredLiveGoatCoreClient

protocol MobileBotWorkForwarding: GoatCoreClientProtocol, GoatBotWorkClientProtocol {}
extension CutoverGatedGoatCoreClient: MobileBotWorkForwarding {}
extension DeferredLiveGoatCoreClient: MobileBotWorkForwarding {}

extension MobileBotWorkForwarding {
    public func botWorkers(environmentID: String?, threadIDs: Set<String>) async -> [String: BotWorkerState] {
        guard let live = try? await mobileLiveClient(self) else { return [:] }
        return await live.botWorkers(environmentID: environmentID, threadIDs: threadIDs)
    }

    public func listBotWork(environmentID: String?, botID: String) async throws -> [BotWorkRowRecord] {
        try await mobileLiveClient(self).listBotWork(environmentID: environmentID, botID: botID)
    }

    public func botWorkUpdates(environmentID: String?, botID: String) -> AsyncStream<BotWorkLiveState> {
        AsyncStream(bufferingPolicy: .bufferingNewest(1)) { continuation in
            let task = Task {
                if let live = try? await mobileLiveClient(self) {
                    for await state in live.botWorkUpdates(environmentID: environmentID, botID: botID) { continuation.yield(state) }
                }
                continuation.finish()
            }
            continuation.onTermination = { _ in task.cancel() }
        }
    }

    public func loadBotChatSignals(botID: String, chatID: String) async throws -> GoatBotChatSignals {
        try await mobileLiveClient(self).loadBotChatSignals(botID: botID, chatID: chatID)
    }

    public func waitOnStalledBotWork(
        environmentID: String?,
        workerThreadID: String,
        runID: String,
        lastActivityAt: String
    ) async throws -> BotStallActionOutcome {
        try await mobileLiveClient(self).waitOnStalledBotWork(
            environmentID: environmentID, workerThreadID: workerThreadID,
            runID: runID, lastActivityAt: lastActivityAt
        )
    }

    public func stopStalledBotWork(
        environmentID: String?,
        workerThreadID: String,
        runID: String,
        lastActivityAt: String
    ) async throws -> BotStallActionOutcome {
        try await mobileLiveClient(self).stopStalledBotWork(
            environmentID: environmentID, workerThreadID: workerThreadID,
            runID: runID, lastActivityAt: lastActivityAt
        )
    }

    public func sendChatApproval(
        environmentID: String?,
        threadID: String,
        text: String,
        binding: ChatApprovalTargetBindingRecord
    ) async throws {
        try await mobileLiveClient(self).sendChatApproval(
            environmentID: environmentID, threadID: threadID, text: text, binding: binding
        )
    }
}

// MARK: - Stall Filtering (`apps/web/src/bot-home/BotStallDock.tsx`)

/// A worker's card, as far as a stall depends on it.
public struct BotWorkerState: Sendable, Equatable {
    public let isArchived: Bool
    public let activeRunID: String?

    public init(isArchived: Bool, activeRunID: String?) {
        self.isArchived = isArchived
        self.activeRunID = activeRunID
    }
}

public extension GoatBotWorkClientProtocol {
    func botWorkers(environmentID: String?, threadIDs: Set<String>) async -> [String: BotWorkerState] { [:] }
}

public enum BotWorkStallFilter {
    public static func sameInstant(_ lhs: String, _ rhs: String) -> Bool {
        guard let d1 = RFC3339FastParser.parseDate(lhs),
              let d2 = RFC3339FastParser.parseDate(rhs) else {
            return !lhs.isEmpty && lhs == rhs
        }
        return Int64(saturating: (d1.timeIntervalSince1970 * 1000).rounded()) == Int64(saturating: (d2.timeIntervalSince1970 * 1000).rounded())
    }

    /// Mirrors `currentStalls` (`BotStallDock.tsx:45-64`): keeps only stalls whose ledger row
    /// is still `no_progress` since `stall.lastActivityAt` and whose worker thread is not archived.
    public static func activeStalls(
        notices: [BotWorkStallNotice],
        workRows: [BotWorkRowRecord],
        archivedThreadIDs: Set<String> = [],
        activeRunIDByThreadID: [String: String] = [:]
    ) -> [BotWorkStallNotice] {
        var latestByThread: [String: BotWorkStallNotice] = [:]
        var order: [String] = []
        for notice in notices {
            if latestByThread[notice.threadID] == nil {
                order.append(notice.threadID)
            }
            latestByThread[notice.threadID] = notice
        }
        return order.compactMap { tid in
            guard let notice = latestByThread[tid] else { return nil }
            guard !archivedThreadIDs.contains(tid) else { return nil }
            guard let row = workRows.first(where: { $0.threadID == tid }),
                  row.state == .noProgress,
                  sameInstant(row.since, notice.lastActivityAt) else {
                return nil
            }
            if let activeRun = activeRunIDByThreadID[tid], !activeRun.isEmpty, activeRun != notice.runID {
                return nil
            }
            return BotWorkStallNotice(
                threadID: notice.threadID,
                runID: notice.runID,
                lastActivityAt: notice.lastActivityAt,
                title: row.title
            )
        }
    }
}

private extension String {
    var nonEmptyBotWork: String? { isEmpty ? nil : self }
}
