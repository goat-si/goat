import Foundation
import Observation
import SwiftUI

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
        let isKo = GoatL10n.isKoreanLocale(locale)
        switch self {
        case .queued: return isKo ? "대기 중" : "Queued"
        case .working: return isKo ? "작업 중" : "Working"
        case .waitingForYou: return isKo ? "확인 필요" : "Waiting for you"
        case .waitingReset: return isKo ? "한도 초기화 대기" : "Waiting for reset"
        case .noProgress: return isKo ? "진행 없음" : "Looks stuck"
        case .done: return isKo ? "완료" : "Done"
        case .unknown: return isKo ? "진행 중" : "Active"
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
        return rows.compactMap { row in
            guard let workKey = (row["workKey"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmptyBotWork,
                  let title = (row["title"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmptyBotWork else {
                return nil
            }
            let deliverables: BotWorkDeliverablesRecord? = (row["deliverables"] as? [String: Any]).map { d in
                let done = (d["done"] as? Int) ?? (d["done"] as? NSNumber)?.intValue ?? 0
                let total = (d["total"] as? Int) ?? (d["total"] as? NSNumber)?.intValue ?? 0
                return BotWorkDeliverablesRecord(done: max(0, done), total: max(0, total))
            }
            return BotWorkRowRecord(
                workKey: workKey,
                threadID: (row["threadId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmptyBotWork,
                title: title,
                state: BotWorkStateKind(wireValue: (row["state"] as? String) ?? ""),
                since: (row["since"] as? String) ?? "",
                machine: (row["machine"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmptyBotWork,
                resumeAt: (row["resumeAt"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmptyBotWork,
                deliverables: deliverables
            )
        }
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
    public func listBotWork(environmentID: String?, botID: String) async throws -> [BotWorkRowRecord] {
        try await mobileLiveClient(self).listBotWork(environmentID: environmentID, botID: botID)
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

// MARK: - Stall Filtering & Observable Controller (`apps/web/src/bot-home/BotStallDock.tsx`)

public enum BotWorkStallFilter {
    public static func sameInstant(_ lhs: String, _ rhs: String) -> Bool {
        guard let d1 = RFC3339FastParser.parseDate(lhs),
              let d2 = RFC3339FastParser.parseDate(rhs) else {
            return !lhs.isEmpty && lhs == rhs
        }
        return Int64((d1.timeIntervalSince1970 * 1000).rounded()) == Int64((d2.timeIntervalSince1970 * 1000).rounded())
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

@Observable
@MainActor
public final class BotWorkController {
    public private(set) var rows: [BotWorkRowRecord] = []
    public private(set) var isLoading = false
    public private(set) var busyStallID: String?
    public private(set) var handledStallIDs: Set<String> = []
    public private(set) var errorMessage: String?

    private let client: any GoatCoreClientProtocol
    public let environmentID: String?
    public let botID: String

    public init(client: any GoatCoreClientProtocol, environmentID: String?, botID: String) {
        self.client = client
        self.environmentID = environmentID
        self.botID = botID
    }

    public func refresh() async {
        guard let workClient = client as? any GoatBotWorkClientProtocol else { return }
        isLoading = true
        defer { isLoading = false }
        do {
            rows = try await workClient.listBotWork(environmentID: environmentID, botID: botID)
            errorMessage = nil
        } catch {
            errorMessage = GoatCoreError.userFacingMessage(for: error, fallback: "Could not load bot work.")
        }
    }

    public func visibleStalls(
        from notices: [BotWorkStallNotice],
        archivedThreadIDs: Set<String> = [],
        activeRunIDByThreadID: [String: String] = [:]
    ) -> [BotWorkStallNotice] {
        BotWorkStallFilter.activeStalls(
            notices: notices,
            workRows: rows,
            archivedThreadIDs: archivedThreadIDs,
            activeRunIDByThreadID: activeRunIDByThreadID
        ).filter { !handledStallIDs.contains($0.id) }
    }

    public func keepWaiting(on stall: BotWorkStallNotice) async {
        await performStallAction(stall, stop: false)
    }

    public func stopStalled(_ stall: BotWorkStallNotice) async {
        await performStallAction(stall, stop: true)
    }

    private func performStallAction(_ stall: BotWorkStallNotice, stop: Bool) async {
        guard busyStallID == nil, let workClient = client as? any GoatBotWorkClientProtocol else { return }
        busyStallID = stall.id
        errorMessage = nil
        defer { busyStallID = nil }
        do {
            let outcome = stop
                ? try await workClient.stopStalledBotWork(
                    environmentID: environmentID, workerThreadID: stall.threadID,
                    runID: stall.runID, lastActivityAt: stall.lastActivityAt
                )
                : try await workClient.waitOnStalledBotWork(
                    environmentID: environmentID, workerThreadID: stall.threadID,
                    runID: stall.runID, lastActivityAt: stall.lastActivityAt
                )
            switch outcome {
            case .applied, .alreadyCleared:
                handledStallIDs.insert(stall.id)
            }
        } catch {
            errorMessage = GoatCoreError.userFacingMessage(for: error, fallback: "Could not update stalled work.")
        }
    }
}

// MARK: - Bot Stall Dock & Ledger UI (`DESIGN.md` monochrome tokens, EN/KO)

public struct BotStallDockView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let stalls: [BotWorkStallNotice]
    let busyStallID: String?
    let errorMessage: String?
    let onStop: (BotWorkStallNotice) -> Void
    let onKeepWaiting: (BotWorkStallNotice) -> Void
    let onOpenTask: (String) -> Void

    public init(
        stalls: [BotWorkStallNotice],
        busyStallID: String?,
        errorMessage: String? = nil,
        onStop: @escaping (BotWorkStallNotice) -> Void,
        onKeepWaiting: @escaping (BotWorkStallNotice) -> Void,
        onOpenTask: @escaping (String) -> Void
    ) {
        self.stalls = stalls
        self.busyStallID = busyStallID
        self.errorMessage = errorMessage
        self.onStop = onStop
        self.onKeepWaiting = onKeepWaiting
        self.onOpenTask = onOpenTask
    }

    public var body: some View {
        let effectiveLocale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        let isKo = GoatL10n.isKoreanLocale(effectiveLocale)
        if !stalls.isEmpty {
            VStack(spacing: 8) {
                ForEach(stalls) { stall in
                    VStack(alignment: .leading, spacing: 8) {
                        Button {
                            onOpenTask(stall.threadID)
                        } label: {
                            Text(isKo
                                ? "“\(stall.title)” 작업이 진행되지 않고 있습니다."
                                : "“\(stall.title)” hasn’t shown progress recently.")
                                .font(.subheadline)
                                .foregroundStyle(palette.foreground.color)
                                .frame(maxWidth: .infinity, alignment: .leading)
                        }
                        .buttonStyle(.plain)

                        if let errorMessage, !errorMessage.isEmpty {
                            Text(errorMessage)
                                .font(.caption)
                                .foregroundStyle(palette.danger.color)
                        }

                        HStack(spacing: 8) {
                            Button(isKo ? "중지" : "Stop") {
                                onStop(stall)
                            }
                            .font(.caption.weight(.medium))
                            .foregroundStyle(palette.danger.color)
                            .padding(.horizontal, 10)
                            .padding(.vertical, 6)
                            .background(palette.screen.color)
                            .clipShape(RoundedRectangle(cornerRadius: 8, style: .continuous))
                            .disabled(busyStallID != nil)

                            Button(isKo ? "계속 기다리기" : "Keep waiting") {
                                onKeepWaiting(stall)
                            }
                            .font(.caption.weight(.semibold))
                            .foregroundStyle(palette.foreground.color)
                            .padding(.horizontal, 10)
                            .padding(.vertical, 6)
                            .background(palette.screen.color)
                            .clipShape(RoundedRectangle(cornerRadius: 8, style: .continuous))
                            .disabled(busyStallID != nil)
                        }
                    }
                    .padding(12)
                    .background(palette.card.color)
                    .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
                }
            }
            .padding(.horizontal, 16)
        }
    }
}

/// Container mounting `BotStallDockView` inside `GoatBotChatView` when active bot work stalls.
struct GoatBotStallDockContainerView: View {
    @Environment(WorkspaceViewModel.self) private var workspace: WorkspaceViewModel?
    let viewModel: GoatBotFullViewModel
    @State private var controller: BotWorkController?
    @State private var stallNotices: [BotWorkStallNotice] = []

    var body: some View {
        let stalls = controller?.visibleStalls(from: stallNotices) ?? []
        BotStallDockView(
            stalls: stalls,
            busyStallID: controller?.busyStallID,
            errorMessage: controller?.errorMessage,
            onStop: { stall in Task { await controller?.stopStalled(stall) } },
            onKeepWaiting: { stall in Task { await controller?.keepWaiting(on: stall) } },
            onOpenTask: { threadID in viewModel.navigation.openThread(threadID) }
        )
        .task(id: "\(viewModel.bot?.machineID ?? "")::\(viewModel.bot?.id ?? "")") {
            guard let workspace, let bot = viewModel.bot, !bot.id.isEmpty else { controller = nil; return }
            let next = BotWorkController(client: workspace.client, environmentID: bot.machineID, botID: bot.id)
            controller = next
            await next.refresh()
        }
    }
}

private extension String {
    var nonEmptyBotWork: String? { isEmpty ? nil : self }
}
