import Foundation

/// Canonical worktree setup stage IDs (`packages/contracts/src/worktreeSetup.ts:15-22`).
public enum WorktreeSetupStageID: String, CaseIterable, Sendable, Equatable, Hashable, Identifiable {
    case fetch
    case checkout
    case submodules
    case setupScript = "setup-script"
    case agent

    public var id: String { rawValue }

    /// Canonical display order matching `WORKTREE_SETUP_STAGE_ORDER`.
    public static let canonicalOrder: [WorktreeSetupStageID] = [
        .fetch,
        .checkout,
        .submodules,
        .setupScript,
        .agent,
    ]

    public var defaultLabel: String {
        switch self {
        case .fetch: return "Fetch base branch"
        case .checkout: return "Check out files"
        case .submodules: return "Init submodules"
        case .setupScript: return "Run setup script"
        case .agent: return "Start agent"
        }
    }

    func localizedLabel(locale: Locale) -> String {
        switch self {
        case .fetch: GoatL10n.sourceText("Fetch base branch", locale: locale)
        case .checkout: GoatL10n.sourceText("Check out files", locale: locale)
        case .submodules: GoatL10n.sourceText("Init submodules", locale: locale)
        case .setupScript: GoatL10n.sourceText("Run setup script", locale: locale)
        case .agent: GoatL10n.sourceText("Start agent", locale: locale)
        }
    }

    public static func fromWire(_ raw: String) -> WorktreeSetupStageID? {
        let normalized = raw.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        return Self.allCases.first { $0.rawValue == normalized }
    }
}

/// Canonical stage status (`packages/contracts/src/worktreeSetup.ts:24-32`).
public enum WorktreeSetupStageStatus: String, CaseIterable, Sendable, Equatable, Hashable {
    case pending
    case running
    case done
    case skipped
    case warning
    case failed

    public static func fromWire(_ raw: String) -> WorktreeSetupStageStatus {
        let normalized = raw.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        return Self.allCases.first { $0.rawValue == normalized } ?? .pending
    }
}

/// Canonical worktree setup lifecycle phase (`packages/contracts/src/worktreeSetup.ts:44`).
public enum WorktreeSetupPhase: String, CaseIterable, Sendable, Equatable, Hashable {
    case running
    case done
    case failed
    case cancelled

    public static func fromWire(_ raw: String) -> WorktreeSetupPhase {
        let normalized = raw.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        return Self.allCases.first { $0.rawValue == normalized } ?? .running
    }
}

public struct WorktreeSetupScriptInfo: Sendable, Equatable, Hashable {
    public let name: String
    public let command: String
    public let terminalID: String

    public init(name: String, command: String = "", terminalID: String = "") {
        self.name = name
        self.command = command
        self.terminalID = terminalID
    }
}

public struct WorktreeSetupStage: Identifiable, Sendable, Equatable, Hashable {
    public let id: WorktreeSetupStageID
    public let status: WorktreeSetupStageStatus
    public let startedAt: Date?
    public let endedAt: Date?
    public let percent: Int?
    public let detail: String?
    public let tail: [String]

    public init(
        id: WorktreeSetupStageID,
        status: WorktreeSetupStageStatus,
        startedAt: Date? = nil,
        endedAt: Date? = nil,
        percent: Int? = nil,
        detail: String? = nil,
        tail: [String] = []
    ) {
        self.id = id
        self.status = status
        self.startedAt = startedAt
        self.endedAt = endedAt
        self.percent = percent
        self.detail = detail
        self.tail = tail
    }
}

/// Canonical `WorktreeSetupSnapshot` (`packages/contracts/src/worktreeSetup.ts:47-64`).
public struct WorktreeSetupSnapshot: Sendable, Equatable, Hashable {
    public let threadID: String
    public let phase: WorktreeSetupPhase
    public let startedAt: Date?
    public let endedAt: Date?
    public let branch: String?
    public let baseRef: String?
    public let worktreePath: String?
    public let setupScript: WorktreeSetupScriptInfo?
    public let stages: [WorktreeSetupStage]
    public let error: String?
    public let sequence: Int

    public init(
        threadID: String,
        phase: WorktreeSetupPhase,
        startedAt: Date? = nil,
        endedAt: Date? = nil,
        branch: String? = nil,
        baseRef: String? = nil,
        worktreePath: String? = nil,
        setupScript: WorktreeSetupScriptInfo? = nil,
        stages: [WorktreeSetupStage] = [],
        error: String? = nil,
        sequence: Int = 0
    ) {
        self.threadID = threadID
        self.phase = phase
        self.startedAt = startedAt
        self.endedAt = endedAt
        self.branch = branch
        self.baseRef = baseRef
        self.worktreePath = worktreePath
        self.setupScript = setupScript
        self.stages = stages
        self.error = error
        self.sequence = sequence
    }

    public func markedCancelled(at endedAt: Date = Date()) -> WorktreeSetupSnapshot {
        let updatedStages = stages.map { stage -> WorktreeSetupStage in
            guard stage.status == .running else { return stage }
            return WorktreeSetupStage(
                id: stage.id,
                status: .skipped,
                startedAt: stage.startedAt,
                endedAt: endedAt,
                percent: stage.percent,
                detail: "cancelled",
                tail: stage.tail
            )
        }
        return WorktreeSetupSnapshot(
            threadID: threadID,
            phase: .cancelled,
            startedAt: startedAt,
            endedAt: endedAt,
            branch: branch,
            baseRef: baseRef,
            worktreePath: worktreePath,
            setupScript: setupScript,
            stages: updatedStages,
            error: nil,
            sequence: sequence + 1
        )
    }

    /// Parses a canonical JSON `WorktreeSetupSnapshot` dictionary.
    public static func parse(from object: [String: Any]) -> WorktreeSetupSnapshot? {
        guard let threadID = trimmedNonEmpty(object["threadId"] as? String) else { return nil }
        let phase = WorktreeSetupPhase.fromWire((object["phase"] as? String) ?? "running")
        let startedAt = parseISO8601(object["startedAt"])
        let endedAt = parseISO8601(object["endedAt"])
        let branch = trimmedNonEmpty(object["branch"] as? String)
        let baseRef = trimmedNonEmpty(object["baseRef"] as? String)
        let worktreePath = trimmedNonEmpty(object["worktreePath"] as? String)
        let error = trimmedNonEmpty(object["error"] as? String).map { String($0.prefix(1000)) }
        let sequence = (object["sequence"] as? NSNumber)?.intValue ?? 0

        let setupScript: WorktreeSetupScriptInfo? = (object["setupScript"] as? [String: Any]).flatMap { scriptObj in
            guard let name = trimmedNonEmpty(scriptObj["name"] as? String) else { return nil }
            return WorktreeSetupScriptInfo(
                name: name,
                command: (scriptObj["command"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines) ?? "",
                terminalID: (scriptObj["terminalId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
            )
        }

        let rawStages = (object["stages"] as? [[String: Any]]) ?? []
        let stages: [WorktreeSetupStage] = rawStages.compactMap { stageObj in
            guard let rawID = stageObj["id"] as? String,
                  let stageID = WorktreeSetupStageID.fromWire(rawID) else { return nil }
            let status = WorktreeSetupStageStatus.fromWire((stageObj["status"] as? String) ?? "pending")
            let percent = (stageObj["percent"] as? NSNumber).map { min(100, max(0, $0.intValue)) }
            let detail = trimmedNonEmpty(stageObj["detail"] as? String).map { String($0.prefix(200)) }
            let tail = ((stageObj["tail"] as? [Any]) ?? [])
                .compactMap { $0 as? String }
                .map { String($0.prefix(400)) }
            return WorktreeSetupStage(
                id: stageID,
                status: status,
                startedAt: parseISO8601(stageObj["startedAt"]),
                endedAt: parseISO8601(stageObj["endedAt"]),
                percent: percent,
                detail: detail,
                tail: tail
            )
        }

        return WorktreeSetupSnapshot(
            threadID: threadID,
            phase: phase,
            startedAt: startedAt,
            endedAt: endedAt,
            branch: branch,
            baseRef: baseRef,
            worktreePath: worktreePath,
            setupScript: setupScript,
            stages: stages,
            error: error,
            sequence: max(0, sequence)
        )
    }

    private static func trimmedNonEmpty(_ value: String?) -> String? {
        guard let trimmed = value?.trimmingCharacters(in: .whitespacesAndNewlines), !trimmed.isEmpty else {
            return nil
        }
        return trimmed
    }

    private static func parseISO8601(_ raw: Any?) -> Date? {
        if let millis = (raw as? NSNumber)?.doubleValue, millis.isFinite, millis > 0 {
            return Date(timeIntervalSince1970: millis > 10_000_000_000 ? millis / 1000.0 : millis)
        }
        guard let text = trimmedNonEmpty(raw as? String) else { return nil }
        let fractional = ISO8601DateFormatter()
        fractional.formatOptions = [.withInternetDateTime, .withFractionalSeconds]
        if let date = fractional.date(from: text) { return date }
        let standard = ISO8601DateFormatter()
        standard.formatOptions = [.withInternetDateTime]
        return standard.date(from: text)
    }
}

/// Pure worktree setup state & presentation helpers ported from RN `worktree-setup-state.ts`,
/// `worktree-setup-card.tsx`, and `@goat2/client-runtime/worktree-setup`.
public enum WorktreeSetupLogic {
    public static let preparingStages: [WorktreeSetupStage] = [
        WorktreeSetupStage(id: .fetch, status: .running),
        WorktreeSetupStage(id: .checkout, status: .pending),
        WorktreeSetupStage(id: .submodules, status: .pending),
        WorktreeSetupStage(id: .setupScript, status: .pending),
    ]

    /// Matches canonical raw wire thread IDs against host-scoped iOS thread IDs (`"env::thr"` vs `"thr"`),
    /// while strictly rejecting mismatched environments when both sides are host-scoped.
    public static func threadIDsMatch(_ lhs: String, _ rhs: String) -> Bool {
        let a = lhs.trimmingCharacters(in: .whitespacesAndNewlines)
        let b = rhs.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !a.isEmpty, !b.isEmpty else { return false }
        if a == b { return true }
        let parsedA = HostScopedThreadID.parse(a)
        let parsedB = HostScopedThreadID.parse(b)
        if let parsedA, let parsedB {
            return parsedA.environmentID == parsedB.environmentID && parsedA.threadID == parsedB.threadID
        }
        let rawA = unwrapRemoteOrRawThreadID(parsedA?.threadID ?? a)
        let rawB = unwrapRemoteOrRawThreadID(parsedB?.threadID ?? b)
        return !rawA.isEmpty && rawA == rawB
    }

    private static func unwrapRemoteOrRawThreadID(_ value: String) -> String {
        if value.hasPrefix("goat2-remote:") {
            let rest = value.dropFirst("goat2-remote:".count)
            if let colon = rest.firstIndex(of: ":") {
                let inner = String(rest[rest.index(after: colon)...]).trimmingCharacters(in: .whitespacesAndNewlines)
                if !inner.isEmpty { return inner }
            }
        }
        return value
    }

    /// Holds the newest snapshot by `sequence` for `threadID` across subscription replays or thread refreshes.
    public static func resolveSnapshot(
        threadID: String?,
        latest: WorktreeSetupSnapshot?,
        held: WorktreeSetupSnapshot?
    ) -> WorktreeSetupSnapshot? {
        guard let threadID, !threadID.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { return nil }
        let current = latest.flatMap { threadIDsMatch($0.threadID, threadID) ? $0 : nil }
        let previous = held.flatMap { threadIDsMatch($0.threadID, threadID) ? $0 : nil }
        if let current {
            if let previous, current.sequence < previous.sequence {
                return previous
            }
            return current
        }
        return previous
    }

    /// Port of `packages/client-runtime/src/worktreeSetup.ts:worktreeSetupAgentStarted`.
    public static func agentStarted(_ snapshot: WorktreeSetupSnapshot) -> Bool {
        snapshot.stages.contains { $0.id == .agent && $0.status == .done }
    }

    /// Port of `apps/mobile/src/features/threads/worktree-setup-card.tsx:worktreeSetupHandedOff`.
    public static func handedOff(_ snapshot: WorktreeSetupSnapshot, turnStarted: Bool) -> Bool {
        turnStarted && agentStarted(snapshot)
    }

    /// Port of `apps/mobile/src/features/threads/worktree-setup-card.tsx:setupWentWrong`.
    public static func wentWrong(_ snapshot: WorktreeSetupSnapshot) -> Bool {
        snapshot.phase == .failed
            || snapshot.phase == .cancelled
            || (snapshot.phase == .done && snapshot.stages.contains { $0.id == .setupScript && $0.status == .failed })
    }

    /// Port of `resolveVisibleWorktreeSetup` (`packages/client-runtime/src/worktreeSetup.ts:38-40`):
    /// shows running setup, shows failed/cancelled setup until a follow-up supersedes it, and stays silent
    /// (`PHIL-02`) once a healthy `.done` setup has reached a started/active turn (even without an explicit `.agent` stage).
    public static func resolveVisible(
        live: WorktreeSetupSnapshot?,
        latestRun: ThreadFeedRun?,
        followUpSent: Bool
    ) -> WorktreeSetupSnapshot? {
        guard let live else { return nil }
        if live.phase == .running {
            return live
        }
        if wentWrong(live) {
            if followUpSent, let latestRun, latestRun.status != .preparing && latestRun.status != .failed {
                return nil
            }
            return live
        }
        // Phase is `.done` and healthy.
        if followUpSent { return nil }
        if let latestRun,
           latestRun.status != .preparing,
           latestRun.status != .queued,
           (latestRun.startedAt != nil || agentStarted(live) || latestRun.status == .running || latestRun.status == .completed || latestRun.status == .waiting) {
            return nil
        }
        return live
    }

    /// The first setup starts with the message that opened the thread. A repeated one has no time in the log.
    private static func firstSetupStart(_ detail: ThreadDetailSnapshot) -> Date? {
        let failedBefore = (detail.feed?.entries ?? []).contains { entry in
            if case .activity(let activity) = entry { activity.extras?.preparation != nil } else { false }
        }
        return failedBefore ? nil : detail.messages.first { $0.role == .user }?.createdAt
    }

    /// Derives a `WorktreeSetupSnapshot` from a loaded `ThreadDetailSnapshot` when the run is `.preparing`
    /// or a `workspace_preparation` item has been projected into the feed.
    public static func deriveSnapshot(from detail: ThreadDetailSnapshot) -> WorktreeSetupSnapshot? {
        let threadID = detail.summary.id
        let latestRun = detail.feed?.latestRun
        let entries = detail.feed?.entries ?? []

        if latestRun?.status == .preparing {
            if let embedded = extractEmbeddedSnapshot(
                from: entries,
                matchingRunID: latestRun?.runID,
                requireRunningPhase: true
            ) {
                return embedded
            }
            return WorktreeSetupSnapshot(
                threadID: threadID,
                phase: .running,
                startedAt: latestRun?.startedAt ?? detail.feed?.activeWorkStartedAt ?? firstSetupStart(detail),
                endedAt: nil,
                branch: nil,
                baseRef: nil,
                worktreePath: detail.workspaceRoot,
                setupScript: nil,
                stages: preparingStages,
                error: nil,
                sequence: 0
            )
        }

        // Scan most recent entries for a workspace preparation payload or failure activity.
        for entry in entries.reversed() {
            guard case .activity(let activity) = entry else { continue }
            if let embedded = parseEmbeddedSnapshot(from: activity) {
                if let latestRun,
                   latestRun.status == .completed || latestRun.status == .running,
                   let actRunID = activity.runID,
                   actRunID != latestRun.runID {
                    continue
                }
                return embedded
            }
            guard isWorkspacePreparationActivity(activity) else { continue }
            // If a later non-preparing, non-failed run succeeded after this activity, stay silent.
            if let latestRun,
               latestRun.status == .completed || latestRun.status == .running,
               let actRunID = activity.runID,
               actRunID != latestRun.runID {
                return nil
            }
            let isRunning = activity.lifecycle == .inProgress
            let isFailed = activity.lifecycle == .failed || activity.indicatesFailure
            guard isRunning || isFailed else { return nil }
            let tailLines = (activity.detail ?? "")
                .split(whereSeparator: \.isNewline)
                .map(String.init)
                .suffix(4)
            let summaryText = activity.label.trimmingCharacters(in: .whitespacesAndNewlines)
            let errorMessage: String? = isFailed
                ? (summaryText.isEmpty ? (activity.detail ?? GoatL10n.sourceText("Workspace preparation failed")) : summaryText)
                : nil
            return WorktreeSetupSnapshot(
                threadID: threadID,
                phase: isRunning ? .running : .failed,
                startedAt: activity.createdAt,
                endedAt: isRunning ? nil : activity.createdAt,
                branch: nil,
                baseRef: nil,
                worktreePath: detail.workspaceRoot,
                setupScript: WorktreeSetupScriptInfo(name: summaryText.isEmpty ? GoatL10n.sourceText("Setup script") : summaryText),
                stages: [
                    WorktreeSetupStage(id: .fetch, status: .done),
                    WorktreeSetupStage(id: .checkout, status: .done),
                    WorktreeSetupStage(id: .submodules, status: .skipped),
                    WorktreeSetupStage(
                        id: .setupScript,
                        status: isRunning ? .running : .failed,
                        startedAt: activity.createdAt,
                        endedAt: isRunning ? nil : activity.createdAt,
                        detail: isFailed ? GoatL10n.sourceText("failed") : nil,
                        tail: Array(tailLines)
                    ),
                ],
                error: errorMessage,
                sequence: 1
            )
        }

        return nil
    }

    public static func formatElapsed(start: Date?, end: Date?, now: Date = Date()) -> String? {
        guard let start else { return nil }
        let seconds = max(0, Int((end ?? now).timeIntervalSince(start)))
        if seconds < 60 {
            return "\(seconds)s"
        }
        let minutes = seconds / 60
        let remainder = seconds % 60
        return "\(minutes)m \(remainder)s"
    }

    private static func extractEmbeddedSnapshot(
        from entries: [ThreadFeedSourceEntry],
        matchingRunID: String?,
        requireRunningPhase: Bool
    ) -> WorktreeSetupSnapshot? {
        for entry in entries.reversed() {
            guard case .activity(let activity) = entry else { continue }
            if let matchingRunID, let actRunID = activity.runID, actRunID != matchingRunID {
                continue
            }
            guard let parsed = parseEmbeddedSnapshot(from: activity) else { continue }
            if requireRunningPhase && parsed.phase != .running {
                continue
            }
            return parsed
        }
        return nil
    }

    private static func parseEmbeddedSnapshot(from activity: ThreadFeedActivity) -> WorktreeSetupSnapshot? {
        for candidate in [activity.detail, activity.callText] {
            guard let text = candidate?.trimmingCharacters(in: .whitespacesAndNewlines),
                  text.hasPrefix("{"),
                  let data = text.data(using: .utf8),
                  let obj = (try? JSONSerialization.jsonObject(with: data)) as? [String: Any],
                  obj["stages"] != nil,
                  let parsed = WorktreeSetupSnapshot.parse(from: obj) else {
                continue
            }
            return parsed
        }
        return nil
    }

    private static func isWorkspacePreparationActivity(_ activity: ThreadFeedActivity) -> Bool {
        if activity.extras?.preparation != nil { return true }
        let idLower = activity.id.lowercased()
        if idLower.contains("workspace_preparation") || idLower.contains("worktree_setup") || idLower.contains("worktree-setup") {
            return true
        }
        guard activity.kind == .systemNotice else { return false }
        let labelLower = activity.label.lowercased()
        if labelLower.contains("workspace preparation")
            || labelLower.contains("worktree setup")
            || labelLower.contains("worktree preparation") {
            return true
        }
        if activity.indicatesFailure,
           let detailLower = activity.detail?.lowercased(),
           detailLower.contains("workspace preparation") || detailLower.contains("worktree setup") {
            return true
        }
        return false
    }
}
