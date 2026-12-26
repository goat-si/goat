import Foundation
import Observation
import SwiftUI

// MARK: - Models (`U-P1-3` & `U-P0-4` Fork)

/// Decoded acknowledgement for `ClientFrame::SetThreadParent` (`set_thread_parent`).
public struct ThreadParentUpdateResult: Sendable, Equatable, Hashable {
    public let threadID: String
    public let parentThreadID: String?
    public let accepted: Bool
    public let deduped: Bool

    public init(threadID: String, parentThreadID: String?, accepted: Bool = true, deduped: Bool = false) {
        self.threadID = threadID
        self.parentThreadID = parentThreadID
        self.accepted = accepted
        self.deduped = deduped
    }
}

/// Decoded result of one bounded `ClientFrame::HistoryBackfill` (`history_backfill`) slice.
public struct ThreadHistoryBackfillSlice: Sendable, Equatable, Hashable {
    public let threadID: String
    public let fromSeq: UInt64
    public let beforeSeq: UInt64
    public let loadedLineCount: Int
    public let hasMore: Bool
    public let nextBeforeSeq: UInt64?

    public init(
        threadID: String, fromSeq: UInt64, beforeSeq: UInt64,
        loadedLineCount: Int, hasMore: Bool, nextBeforeSeq: UInt64?
    ) {
        self.threadID = threadID
        self.fromSeq = fromSeq
        self.beforeSeq = beforeSeq
        self.loadedLineCount = loadedLineCount
        self.hasMore = hasMore
        self.nextBeforeSeq = nextBeforeSeq
    }
}

/// 9-section structured checkpoint summary returned by `pre_compact_fork` (`pre_compaction.rs`).
public struct ThreadStructuredCheckpointSummary: Sendable, Equatable, Hashable {
    public let primaryRequestAndIntent: String
    public let keyTechnicalConcepts: [String]
    public let filesAndCodeSections: [String]
    public let errorsAndFixes: [String]
    public let problemSolving: [String]
    public let allUserMessages: [String]
    public let pendingTasks: [String]
    public let currentWork: String
    public let optionalNextStep: String?

    public init(
        primaryRequestAndIntent: String = "", keyTechnicalConcepts: [String] = [],
        filesAndCodeSections: [String] = [], errorsAndFixes: [String] = [],
        problemSolving: [String] = [], allUserMessages: [String] = [],
        pendingTasks: [String] = [], currentWork: String = "", optionalNextStep: String? = nil
    ) {
        self.primaryRequestAndIntent = primaryRequestAndIntent
        self.keyTechnicalConcepts = keyTechnicalConcepts
        self.filesAndCodeSections = filesAndCodeSections
        self.errorsAndFixes = errorsAndFixes
        self.problemSolving = problemSolving
        self.allUserMessages = allUserMessages
        self.pendingTasks = pendingTasks
        self.currentWork = currentWork
        self.optionalNextStep = optionalNextStep
    }
}

/// Decoded result of `ClientFrame::PreCompactFork` (`pre_compact_fork`).
public struct ThreadPreCompactForkResult: Sendable, Equatable, Hashable {
    public let threadID: String
    public let sourceThreadID: String
    public let usedTokens: UInt64
    public let maxTokens: UInt64
    public let usageRatio: Double
    public let thresholdRatio: Double
    public let checkpointSummary: ThreadStructuredCheckpointSummary
    public let renderedMarkdown: String

    public init(
        threadID: String, sourceThreadID: String, usedTokens: UInt64, maxTokens: UInt64,
        usageRatio: Double, thresholdRatio: Double,
        checkpointSummary: ThreadStructuredCheckpointSummary, renderedMarkdown: String
    ) {
        self.threadID = threadID
        self.sourceThreadID = sourceThreadID
        self.usedTokens = usedTokens
        self.maxTokens = maxTokens
        self.usageRatio = usageRatio
        self.thresholdRatio = thresholdRatio
        self.checkpointSummary = checkpointSummary
        self.renderedMarkdown = renderedMarkdown
    }
}

// MARK: - Protocol Seam

/// Phone-allowed queue hold/list, thread reparenting, bounded history backfill, and pre-compact fork RPC seam.
public protocol GoatThreadQueueBackfillClientProtocol: Sendable {
    func setThreadParent(threadID: String, parentThreadID: String?) async throws -> ThreadParentUpdateResult
    func holdThreadQueue(threadID: String, held: Bool, expectedQueueRevision: UInt64?) async throws -> ThreadQueueStateSnapshot
    func listThreadQueuedInputs(threadID: String) async throws -> ThreadQueueStateSnapshot
    func fetchThreadHistoryBackfill(
        threadID: String, machineID: String?, fromSeq: UInt64, beforeSeq: UInt64, limit: UInt32, maxBytes: UInt32?
    ) async throws -> ThreadHistoryBackfillSlice
    func preCompactForkThread(threadID: String, title: String?, force: Bool?) async throws -> ThreadPreCompactForkResult
}

public extension GoatThreadQueueBackfillClientProtocol {
    func holdThreadQueue(threadID: String, held: Bool) async throws -> ThreadQueueStateSnapshot {
        try await holdThreadQueue(threadID: threadID, held: held, expectedQueueRevision: nil)
    }

    func fetchThreadHistoryBackfill(
        threadID: String, machineID: String? = nil, fromSeq: UInt64, beforeSeq: UInt64, limit: UInt32 = 100, maxBytes: UInt32? = nil
    ) async throws -> ThreadHistoryBackfillSlice {
        try await fetchThreadHistoryBackfill(
            threadID: threadID, machineID: machineID, fromSeq: fromSeq, beforeSeq: beforeSeq, limit: limit, maxBytes: maxBytes
        )
    }

    func preCompactForkThread(threadID: String, title: String? = nil, force: Bool? = nil) async throws -> ThreadPreCompactForkResult {
        try await preCompactForkThread(threadID: threadID, title: title, force: force)
    }
}

// MARK: - LiveGoatCoreClient Implementation

extension LiveGoatCoreClient: GoatThreadQueueBackfillClientProtocol {
    public func setThreadParent(threadID: String, parentThreadID: String?) async throws -> ThreadParentUpdateResult {
        let target = try resolveReadPageTarget(threadID: threadID, machineID: nil)
        guard !target.wireThreadID.isEmpty else {
            throw GoatCoreError.rpcFailure(message: "Thread ID cannot be empty for set_thread_parent.")
        }
        let resolvedParent: String?
        if let parentThreadID {
            let trimmedRaw = parentThreadID.trimmingCharacters(in: .whitespacesAndNewlines)
            if let scopedParentEnv = HostScopedThreadID.environmentID(from: trimmedRaw),
               scopedParentEnv != target.logicalEnvironmentID && scopedParentEnv != target.transportEnvironmentID {
                throw GoatCoreError.rpcFailure(message: GoatL10n.sourceText("Parent thread must belong to the same host as the child thread."))
            }
            if let remoteParent = Self.parseRemoteThreadPrefix(HostScopedThreadID.rawThreadID(from: trimmedRaw)),
               remoteParent.nodeID != (target.remoteMachineNodeID ?? target.logicalEnvironmentID) {
                throw GoatCoreError.rpcFailure(message: GoatL10n.sourceText("Parent thread must belong to the same machine as the child thread."))
            }
            let trimmed = Self.unwrapWireThreadID(trimmedRaw)
            guard !trimmed.isEmpty else {
                throw GoatCoreError.rpcFailure(message: "Parent thread ID cannot be empty for set_thread_parent.")
            }
            resolvedParent = trimmed
        } else {
            resolvedParent = nil
        }
        var payload: [String: Any] = [
            "threadId": target.wireThreadID,
            // Contract requires explicit `parentThreadId: null` when detaching (`thread_display_parent.rs`).
            "parentThreadId": resolvedParent ?? NSNull(),
        ]
        if let machine = target.remoteMachineWire { payload["machine"] = machine }
        let raw = try await performCanonicalRPC(
            environmentID: target.transportEnvironmentID,
            method: "set_thread_parent",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(payload),
            clientRequestID: UUID().uuidString
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        return ThreadParentUpdateResult(
            threadID: (root["threadId"] as? String) ?? target.wireThreadID,
            parentThreadID: resolvedParent,
            accepted: (root["accepted"] as? Bool) ?? true,
            deduped: (root["deduped"] as? Bool) ?? false
        )
    }

    public func holdThreadQueue(
        threadID: String, held: Bool, expectedQueueRevision: UInt64? = nil
    ) async throws -> ThreadQueueStateSnapshot {
        let target = try resolveReadPageTarget(threadID: threadID, machineID: nil)
        guard !target.wireThreadID.isEmpty else {
            throw GoatCoreError.rpcFailure(message: "Thread ID cannot be empty for hold_queue.")
        }
        var payload: [String: Any] = ["threadId": target.wireThreadID, "held": held]
        if let expectedQueueRevision { payload["expectedQueueRevision"] = expectedQueueRevision }
        if let machine = target.remoteMachineWire { payload["machine"] = machine }
        let raw = try await performCanonicalRPC(
            environmentID: target.transportEnvironmentID,
            method: "hold_queue",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(payload),
            clientRequestID: UUID().uuidString
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        return Self.parseQueueBackfillSnapshot(
            from: (root["queueState"] as? [String: Any]) ?? root,
            fallbackThreadID: target.wireThreadID,
            fallbackHeld: held
        )
    }

    public func listThreadQueuedInputs(threadID: String) async throws -> ThreadQueueStateSnapshot {
        let target = try resolveReadPageTarget(threadID: threadID, machineID: nil)
        guard !target.wireThreadID.isEmpty else {
            throw GoatCoreError.rpcFailure(message: "Thread ID cannot be empty for list_queued.")
        }
        var payload: [String: Any] = ["threadId": target.wireThreadID]
        if let machine = target.remoteMachineWire { payload["machine"] = machine }
        let raw = try await performCanonicalRPC(
            environmentID: target.transportEnvironmentID,
            method: "list_queued",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(payload),
            clientRequestID: UUID().uuidString
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        return Self.parseQueueBackfillSnapshot(
            from: (root["queueState"] as? [String: Any]) ?? root,
            fallbackThreadID: target.wireThreadID,
            fallbackHeld: false
        )
    }

    public func fetchThreadHistoryBackfill(
        threadID: String, machineID: String? = nil, fromSeq: UInt64, beforeSeq: UInt64,
        limit: UInt32 = 100, maxBytes: UInt32? = nil
    ) async throws -> ThreadHistoryBackfillSlice {
        guard fromSeq >= 1, beforeSeq > fromSeq else {
            throw GoatCoreError.rpcFailure(message: "history_backfill requires fromSeq >= 1 and beforeSeq > fromSeq.")
        }
        let target = try resolveReadPageTarget(threadID: threadID, machineID: machineID)
        guard !target.wireThreadID.isEmpty else {
            throw GoatCoreError.rpcFailure(message: "Thread ID cannot be empty for history_backfill.")
        }
        var payload: [String: Any] = [
            "threadId": target.wireThreadID,
            "fromSeq": fromSeq,
            "beforeSeq": beforeSeq,
            "limit": max(1, min(limit, 500)),
        ]
        if let maxBytes, maxBytes > 0 { payload["maxBytes"] = maxBytes }
        if let machine = target.remoteMachineWire { payload["machine"] = machine }
        // `ClientFrame::HistoryBackfill` takes `reqId` only (no `clientRequestId`).
        guard let raw = try await performCanonicalRPC(
            environmentID: target.transportEnvironmentID,
            method: "history_backfill",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(payload),
            clientRequestID: nil
        ), let root = LiveGoatCoreClientProjections.parseJSONObject(raw) else {
            throw GoatCoreError.rpcFailure(message: "Malformed history_backfill response.")
        }
        let responseThreadID = (root["threadId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines)
        if let responseThreadID, !responseThreadID.isEmpty, responseThreadID != target.wireThreadID {
            throw GoatCoreError.rpcFailure(message: "Mismatched threadId in history_backfill response.")
        }
        let lines = (root["lines"] as? [[String: Any]]) ?? []
        let hasMore = (root["hasMore"] as? Bool) ?? false
        let nextBeforeSeq = LiveGoatCoreClientProjections.uint64Value(root["nextBeforeSeq"])
        if !lines.isEmpty {
            let pageJSON = LiveGoatCoreClientProjections.encodeJSON([
                // hasMore speaks of the asked range only. Lines before that range are still there.
                "type": "page", "threadId": target.wireThreadID, "lines": lines, "hasMore": hasMore || fromSeq > 1,
            ])
            _ = historyPages.prependOlderPageParsed(
                scopedThreadID: target.cacheScopedID, requestedBeforeSeq: beforeSeq,
                olderPageJSON: pageJSON, includedInherited: false
            )
        }
        let seqs = lines.compactMap { LiveGoatCoreClientProjections.uint64Value($0["seq"]) }
        if (try? backfillCoordinator.replayGapState(environmentID: target.logicalEnvironmentID, threadID: target.wireThreadID)?.replayGap) != nil {
            _ = try? backfillCoordinator.reconcilePageReadWithReplayGap(
                environmentID: target.logicalEnvironmentID, threadID: target.wireThreadID,
                requestedBeforeSeq: beforeSeq, lineSeqs: seqs, hasMore: hasMore, isInternal: false
            )
        }
        return ThreadHistoryBackfillSlice(
            threadID: target.wireThreadID, fromSeq: fromSeq, beforeSeq: beforeSeq,
            loadedLineCount: lines.count, hasMore: hasMore, nextBeforeSeq: nextBeforeSeq
        )
    }

    public func preCompactForkThread(
        threadID: String, title: String? = nil, force: Bool? = nil
    ) async throws -> ThreadPreCompactForkResult {
        let target = try resolveReadPageTarget(threadID: threadID, machineID: nil)
        guard !target.wireThreadID.isEmpty else {
            throw GoatCoreError.rpcFailure(message: "Thread ID cannot be empty for pre_compact_fork.")
        }
        var payload: [String: Any] = ["threadId": target.wireThreadID]
        if let title = title?.trimmingCharacters(in: .whitespacesAndNewlines), !title.isEmpty { payload["title"] = title }
        if let force { payload["force"] = force }
        if let machine = target.remoteMachineWire { payload["machine"] = machine }
        let raw = try await performCanonicalRPC(
            environmentID: target.transportEnvironmentID,
            method: "pre_compact_fork",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(payload),
            clientRequestID: UUID().uuidString
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        let forkObj = (root["preCompactFork"] as? [String: Any]) ?? root
        let forkedThreadID = (forkObj["threadId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        guard !forkedThreadID.isEmpty else {
            throw GoatCoreError.rpcFailure(message: "Host returned an unexpected pre_compact_fork response.")
        }
        let summaryObj = (forkObj["checkpointSummary"] as? [String: Any]) ?? [:]
        let summary = ThreadStructuredCheckpointSummary(
            primaryRequestAndIntent: (summaryObj["primaryRequestAndIntent"] as? String) ?? "",
            keyTechnicalConcepts: (summaryObj["keyTechnicalConcepts"] as? [String]) ?? [],
            filesAndCodeSections: (summaryObj["filesAndCodeSections"] as? [String]) ?? [],
            errorsAndFixes: (summaryObj["errorsAndFixes"] as? [String]) ?? [],
            problemSolving: (summaryObj["problemSolving"] as? [String]) ?? [],
            allUserMessages: (summaryObj["allUserMessages"] as? [String]) ?? [],
            pendingTasks: (summaryObj["pendingTasks"] as? [String]) ?? [],
            currentWork: (summaryObj["currentWork"] as? String) ?? "",
            optionalNextStep: summaryObj["optionalNextStep"] as? String
        )
        return ThreadPreCompactForkResult(
            threadID: forkedThreadID,
            sourceThreadID: (forkObj["sourceThreadId"] as? String) ?? target.wireThreadID,
            usedTokens: LiveGoatCoreClientProjections.uint64Value(forkObj["usedTokens"]) ?? 0,
            maxTokens: LiveGoatCoreClientProjections.uint64Value(forkObj["maxTokens"]) ?? 0,
            usageRatio: (forkObj["usageRatio"] as? Double) ?? 0,
            thresholdRatio: (forkObj["thresholdRatio"] as? Double) ?? 0.65,
            checkpointSummary: summary,
            renderedMarkdown: (forkObj["renderedMarkdown"] as? String) ?? ""
        )
    }

    private static func parseQueueBackfillSnapshot(
        from obj: [String: Any], fallbackThreadID: String, fallbackHeld: Bool
    ) -> ThreadQueueStateSnapshot {
        let inputs: [ThreadQueuedInputSummary] = ((obj["queuedInputs"] as? [[String: Any]]) ?? []).compactMap { item in
            guard let id = item["inputId"] as? String, !id.isEmpty else { return nil }
            return ThreadQueuedInputSummary(
                inputID: id, text: (item["text"] as? String) ?? "", mode: (item["mode"] as? String) ?? "followup",
                quote: GoatQuotedMessage(wire: item["quotedMessage"])
            )
        }
        return ThreadQueueStateSnapshot(
            threadID: (obj["threadId"] as? String) ?? fallbackThreadID,
            queueRevision: LiveGoatCoreClientProjections.uint64Value(obj["queueRevision"]) ?? 0,
            held: (obj["held"] as? Bool) ?? fallbackHeld,
            queuedInputs: inputs
        )
    }
}

// MARK: - Cutover & Deferred Forwarding

extension CutoverGatedGoatCoreClient: GoatThreadQueueBackfillClientProtocol {
    private func forwardQB<T: Sendable>(
        _ label: String, _ op: String,
        _ call: @Sendable (any GoatThreadQueueBackfillClientProtocol) async throws -> T
    ) async throws -> T {
        try await gated(label) { underlying in
            guard let qb = underlying as? any GoatThreadQueueBackfillClientProtocol else {
                throw GoatCoreError.coreBindingNotAttached(operation: op)
            }
            return try await call(qb)
        }
    }

    public func setThreadParent(threadID: String, parentThreadID: String?) async throws -> ThreadParentUpdateResult {
        try await forwardQB("updating thread parent", "setThreadParent") { try await $0.setThreadParent(threadID: threadID, parentThreadID: parentThreadID) }
    }

    public func holdThreadQueue(threadID: String, held: Bool, expectedQueueRevision: UInt64?) async throws -> ThreadQueueStateSnapshot {
        try await forwardQB("updating thread queue hold", "holdThreadQueue") { try await $0.holdThreadQueue(threadID: threadID, held: held, expectedQueueRevision: expectedQueueRevision) }
    }

    public func listThreadQueuedInputs(threadID: String) async throws -> ThreadQueueStateSnapshot {
        try await forwardQB("listing queued inputs", "listThreadQueuedInputs") { try await $0.listThreadQueuedInputs(threadID: threadID) }
    }

    public func fetchThreadHistoryBackfill(
        threadID: String, machineID: String?, fromSeq: UInt64, beforeSeq: UInt64, limit: UInt32, maxBytes: UInt32?
    ) async throws -> ThreadHistoryBackfillSlice {
        try await forwardQB("backfilling thread history", "fetchThreadHistoryBackfill") {
            try await $0.fetchThreadHistoryBackfill(threadID: threadID, machineID: machineID, fromSeq: fromSeq, beforeSeq: beforeSeq, limit: limit, maxBytes: maxBytes)
        }
    }

    public func preCompactForkThread(threadID: String, title: String?, force: Bool?) async throws -> ThreadPreCompactForkResult {
        try await forwardQB("forking checkpoint thread", "preCompactForkThread") { try await $0.preCompactForkThread(threadID: threadID, title: title, force: force) }
    }
}

extension DeferredLiveGoatCoreClient: GoatThreadQueueBackfillClientProtocol {
    private func qbClient(_ op: String) throws -> any GoatThreadQueueBackfillClientProtocol {
        guard let qb = resolveForPenPairing() as? any GoatThreadQueueBackfillClientProtocol else {
            throw GoatCoreError.coreBindingNotAttached(operation: op)
        }
        return qb
    }

    public func setThreadParent(threadID: String, parentThreadID: String?) async throws -> ThreadParentUpdateResult {
        try await qbClient("setThreadParent").setThreadParent(threadID: threadID, parentThreadID: parentThreadID)
    }

    public func holdThreadQueue(threadID: String, held: Bool, expectedQueueRevision: UInt64?) async throws -> ThreadQueueStateSnapshot {
        try await qbClient("holdThreadQueue").holdThreadQueue(threadID: threadID, held: held, expectedQueueRevision: expectedQueueRevision)
    }

    public func listThreadQueuedInputs(threadID: String) async throws -> ThreadQueueStateSnapshot {
        try await qbClient("listThreadQueuedInputs").listThreadQueuedInputs(threadID: threadID)
    }

    public func fetchThreadHistoryBackfill(
        threadID: String, machineID: String?, fromSeq: UInt64, beforeSeq: UInt64, limit: UInt32, maxBytes: UInt32?
    ) async throws -> ThreadHistoryBackfillSlice {
        try await qbClient("fetchThreadHistoryBackfill").fetchThreadHistoryBackfill(
            threadID: threadID, machineID: machineID, fromSeq: fromSeq, beforeSeq: beforeSeq, limit: limit, maxBytes: maxBytes
        )
    }

    public func preCompactForkThread(threadID: String, title: String?, force: Bool?) async throws -> ThreadPreCompactForkResult {
        try await qbClient("preCompactForkThread").preCompactForkThread(threadID: threadID, title: title, force: force)
    }
}

// MARK: - Localization, ViewModel & SwiftUI Sheet

public enum ThreadQueueBackfillL10n {
    private static func pick(_ en: GoatL10nSourceText, ko: String, locale: Locale) -> String {
        GoatL10n.sourceText(en, ko: ko, locale: locale)
    }

    public static func sheetTitle(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Queue & Thread Controls", ko: "대기열 및 스레드 제어", locale: locale)
    }

    public static func holdQueueButton(held: Bool, locale: Locale = GoatL10n.activeLocale) -> String {
        held ? pick("Resume queue", ko: "대기열 재개", locale: locale) : pick("Hold queue", ko: "대기열 일시 중지", locale: locale)
    }

    public static func queueStatus(held: Bool, count: Int, locale: Locale = GoatL10n.activeLocale) -> String {
        held
            ? pick("Held · \(count) queued", ko: "일시 중지됨 · 대기 \(count)건", locale: locale)
            : pick("Active · \(count) queued", ko: "활성 · 대기 \(count)건", locale: locale)
    }

    public static func emptyQueue(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("No queued messages.", ko: "대기 중인 메시지가 없어요.", locale: locale)
    }

    public static func reparentSection(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Thread parent", ko: "상위 스레드", locale: locale)
    }

    public static func parentThreadPlaceholder(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Parent thread ID", ko: "상위 스레드 ID", locale: locale)
    }

    public static func detachParent(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Move to top level", ko: "최상위로 이동", locale: locale)
    }

    public static func setParentAction(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Set parent", ko: "상위 스레드 지정", locale: locale)
    }

    public static func backfillAction(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Load older history slice", ko: "이전 기록 불러오기", locale: locale)
    }

    public static func forkCheckpointAction(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Fork checkpoint", ko: "체크포인트 포크", locale: locale)
    }

    public static func close(locale: Locale = GoatL10n.activeLocale) -> String {
        GoatL10n.string(.actionClose, locale: locale)
    }
}

@Observable
@MainActor
public final class ThreadQueueBackfillViewModel {
    public let threadID: String
    public let machineID: String?
    public private(set) var queueState: ThreadQueueStateSnapshot?
    public private(set) var lastBackfillSlice: ThreadHistoryBackfillSlice?
    public private(set) var lastParentResult: ThreadParentUpdateResult?
    public private(set) var lastForkResult: ThreadPreCompactForkResult?
    public private(set) var isBusy = false
    public private(set) var errorMessage: String?
    public var parentThreadDraft: String = ""
    public var forkTitleDraft: String = ""

    @ObservationIgnored private let client: any GoatThreadQueueBackfillClientProtocol

    public init(client: any GoatThreadQueueBackfillClientProtocol, threadID: String, machineID: String? = nil) {
        self.client = client
        self.threadID = threadID
        self.machineID = machineID
    }

    public func refreshQueue() async {
        await runAction { self.queueState = try await self.client.listThreadQueuedInputs(threadID: self.threadID) }
    }

    public func toggleHoldQueue() async {
        let nextHeld = !(queueState?.held ?? false)
        let rev = queueState?.queueRevision
        await runAction {
            self.queueState = try await self.client.holdThreadQueue(threadID: self.threadID, held: nextHeld, expectedQueueRevision: rev)
        }
    }

    public func applyParentThread(_ parentID: String?) async {
        await runAction {
            self.lastParentResult = try await self.client.setThreadParent(threadID: self.threadID, parentThreadID: parentID)
        }
    }

    public func backfillHistory(fromSeq: UInt64, beforeSeq: UInt64, limit: UInt32 = 100) async {
        await runAction {
            self.lastBackfillSlice = try await self.client.fetchThreadHistoryBackfill(
                threadID: self.threadID, machineID: self.machineID, fromSeq: fromSeq, beforeSeq: beforeSeq, limit: limit, maxBytes: nil
            )
        }
    }

    public func forkCheckpoint(force: Bool = false) async {
        let trimmed = forkTitleDraft.trimmingCharacters(in: .whitespacesAndNewlines)
        await runAction {
            self.lastForkResult = try await self.client.preCompactForkThread(
                threadID: self.threadID, title: trimmed.isEmpty ? nil : trimmed, force: force
            )
        }
    }

    private func runAction(_ work: () async throws -> Void) async {
        guard !isBusy else { return }
        isBusy = true
        errorMessage = nil
        defer { isBusy = false }
        do { try await work() } catch { errorMessage = error.localizedDescription }
    }
}

/// Recessed Precision SwiftUI sheet surfacing Queue Hold/List, Thread Reparenting, and Pre-Compact Fork (`U-P1-3`, `U-P0-4`).
public struct ThreadQueueBackfillSheetView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.dismiss) private var dismiss
    @Bindable private var viewModel: ThreadQueueBackfillViewModel

    public init(viewModel: ThreadQueueBackfillViewModel) { self.viewModel = viewModel }

    public var body: some View {
        NavigationStack {
            ScrollView {
                VStack(alignment: .leading, spacing: 14) {
                    if let error = viewModel.errorMessage {
                        Text(error).font(.footnote).foregroundStyle(palette.danger.color).frame(maxWidth: .infinity, alignment: .leading)
                    }
                    queueCard
                    reparentCard
                    forkCard
                }
                .padding(16)
            }
            .background(palette.sheet.color.ignoresSafeArea())
            .navigationTitle(ThreadQueueBackfillL10n.sheetTitle())
            #if os(iOS)
            .navigationBarTitleDisplayMode(.inline)
            #endif
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { Button(ThreadQueueBackfillL10n.close()) { dismiss() } }
            }
            .task { if viewModel.queueState == nil { await viewModel.refreshQueue() } }
        }
    }

    private var queueCard: some View {
        let held = viewModel.queueState?.held ?? false
        let items = viewModel.queueState?.queuedInputs ?? []
        return VStack(alignment: .leading, spacing: 10) {
            HStack {
                Text(ThreadQueueBackfillL10n.queueStatus(held: held, count: items.count))
                    .font(.subheadline.weight(.semibold)).foregroundStyle(palette.foreground.color)
                Spacer(minLength: 8)
                GoatSecondaryButton(ThreadQueueBackfillL10n.holdQueueButton(held: held), isDisabled: viewModel.isBusy) {
                    Task { await viewModel.toggleHoldQueue() }
                }
            }
            if items.isEmpty {
                Text(ThreadQueueBackfillL10n.emptyQueue()).font(.footnote).foregroundStyle(palette.foregroundMuted.color)
            } else {
                ForEach(items, id: \.inputID) { item in
                    VStack(alignment: .leading, spacing: 2) {
                        Text(item.text).font(.subheadline).foregroundStyle(palette.foreground.color).lineLimit(2)
                        Text(item.mode).font(.caption).foregroundStyle(palette.foregroundMuted.color)
                    }
                    .frame(maxWidth: .infinity, alignment: .leading).padding(.vertical, 4)
                }
            }
        }
        .padding(14).goatCardStyle(palette, radius: 12)
    }

    private var reparentCard: some View {
        VStack(alignment: .leading, spacing: 10) {
            Text(ThreadQueueBackfillL10n.reparentSection()).font(.subheadline.weight(.semibold)).foregroundStyle(palette.foreground.color)
            TextField(ThreadQueueBackfillL10n.parentThreadPlaceholder(), text: $viewModel.parentThreadDraft)
                .textFieldStyle(.plain).padding(.horizontal, 12).frame(minHeight: 40)
                .background(palette.recessedTray.color, in: RoundedRectangle(cornerRadius: 10, style: .continuous))
            HStack(spacing: 8) {
                GoatSecondaryButton(
                    ThreadQueueBackfillL10n.setParentAction(),
                    isDisabled: viewModel.isBusy || viewModel.parentThreadDraft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
                ) { Task { await viewModel.applyParentThread(viewModel.parentThreadDraft) } }
                GoatSecondaryButton(ThreadQueueBackfillL10n.detachParent(), isDisabled: viewModel.isBusy) {
                    Task { await viewModel.applyParentThread(nil) }
                }
            }
        }
        .padding(14).goatCardStyle(palette, radius: 12)
    }

    private var forkCard: some View {
        VStack(alignment: .leading, spacing: 10) {
            Text(ThreadQueueBackfillL10n.forkCheckpointAction()).font(.subheadline.weight(.semibold)).foregroundStyle(palette.foreground.color)
            TextField(ThreadQueueBackfillL10n.forkCheckpointAction(), text: $viewModel.forkTitleDraft)
                .textFieldStyle(.plain).padding(.horizontal, 12).frame(minHeight: 40)
                .background(palette.recessedTray.color, in: RoundedRectangle(cornerRadius: 10, style: .continuous))
            GoatPrimaryButton(ThreadQueueBackfillL10n.forkCheckpointAction(), isDisabled: viewModel.isBusy) {
                Task { await viewModel.forkCheckpoint(force: false) }
            }
        }
        .padding(14).goatCardStyle(palette, radius: 12)
    }
}
