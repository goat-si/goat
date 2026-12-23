import Foundation

/// What a row needs beyond the fields every work item shares.
public struct ThreadFeedActivityExtras: Sendable, Equatable, Hashable {
    /// A failed workspace preparation, which keeps the thread's queue waiting.
    public var preparation: ThreadPreparationFailure?
    /// The GOAT calls a Code Mode cell made.
    public var codeCalls: ThreadCodeModeCalls?
    /// The files of a run that ended without a reply.
    public var checkpoint: ThreadFeedCheckpoint?

    public init(preparation: ThreadPreparationFailure? = nil, codeCalls: ThreadCodeModeCalls? = nil) {
        self.preparation = preparation
        self.codeCalls = codeCalls
    }
}

/// A `workspace_preparation` item (`goat2-contracts/src/turn_item/body.rs`).
public struct ThreadPreparationFailure: Sendable, Equatable, Hashable {
    public let canRetry: Bool
    /// The host skips only a setup script that waits for approval; it refuses every other skip (`retry_preparation`).
    public let canSkipSetup: Bool
    /// The thread still waits on this failure: no later attempt or run replaced it.
    public let isCurrent: Bool

    public init(canRetry: Bool, canSkipSetup: Bool, isCurrent: Bool) {
        self.canRetry = canRetry
        self.canSkipSetup = canSkipSetup
        self.isCurrent = isCurrent
    }

    init(item: [String: Any], runID: String?, isCurrent: Bool) {
        self.init(
            canRetry: (item["canRetry"] as? Bool) ?? true,
            canSkipSetup: runID != nil && (item["reason"] as? String) == "setup_script" && item["setupScriptApproval"] is [String: Any],
            isCurrent: isCurrent
        )
    }
}

/// The retry a provider error carries (`providerErrorPresentation`, `goat2-client/src/work-log/providerError.ts`).
struct ThreadProviderRetry {
    let attempt: Int
    let maxAttempts: Int?
    let delayMs: Double?

    init?(_ raw: Any?) {
        guard let retry = raw as? [String: Any], let attempt = (retry["attempt"] as? NSNumber)?.intValue else { return nil }
        self.attempt = attempt
        maxAttempts = (retry["maxAttempts"] as? NSNumber)?.intValue
        delayMs = (retry["retryDelayMs"] as? NSNumber)?.doubleValue
    }

    func label(_ lifecycle: ThreadFeedLifecycle, isUsageLimit: Bool, locale: Locale) -> String {
        let progress = maxAttempts.map { "\(attempt)/\($0)" } ?? "\(attempt)"
        return switch lifecycle {
        case .inProgress: GoatL10n.sourceText("Retrying provider (\(progress))", ko: "제공자에 다시 시도 중 (\(progress))", locale: locale)
        case .completed: GoatL10n.sourceText("Provider recovered (\(progress) retries)", ko: "제공자 복구됨 (재시도 \(progress)회)", locale: locale)
        case .failed where isUsageLimit:
            GoatL10n.sourceText("Usage limit reached after \(progress) retries", ko: "재시도 \(progress)회 후 사용 한도 도달", locale: locale)
        case .failed: GoatL10n.sourceText("Provider error after \(progress) retries", ko: "재시도 \(progress)회 후 제공자 오류", locale: locale)
        default: GoatL10n.sourceText("Provider retry stopped (\(progress))", ko: "제공자 재시도 중단됨 (\(progress))", locale: locale)
        }
    }

    func detail(_ message: String, lifecycle: ThreadFeedLifecycle, locale: Locale) -> String {
        guard lifecycle == .inProgress, let delayMs, delayMs > 0 else { return message }
        let wait = delayMs < 1_000
            ? "\(Int(delayMs))ms" : "\((delayMs / 1_000).formatted(.number.precision(.fractionLength(0...1)).locale(Locale(identifier: "en_US"))))s"
        return "\(message) " + GoatL10n.sourceText("Retrying in \(wait).", ko: "\(wait) 후 다시 시도합니다.", locale: locale)
    }
}

/// `outputMeta.innerCalls` of a `goat_run` cell (`goat2-contracts/src/tool_output_meta.rs`).
public struct ThreadCodeModeCalls: Sendable, Equatable, Hashable {
    public let calls: [ThreadCodeModeCall]
    /// More than `calls` holds when the host cut the list.
    public let total: Int

    public init(calls: [ThreadCodeModeCall], total: Int? = nil) {
        self.calls = calls
        self.total = max(total ?? 0, calls.count)
    }

    init?(outputMeta: [String: Any]?) {
        let calls = ((outputMeta?["innerCalls"] as? [[String: Any]]) ?? []).enumerated().compactMap { ThreadCodeModeCall(index: $0, wire: $1) }
        guard !calls.isEmpty else { return nil }
        self.init(calls: calls, total: (outputMeta?["innerCallsTotal"] as? NSNumber)?.intValue)
    }

    /// "6 calls · 1 failed", beside the closed row.
    func summary(_ locale: Locale) -> String {
        func count(_ status: ThreadCodeModeCall.Status) -> Int { calls.filter { $0.status == status }.count }
        var parts = [total == 1 ? GoatL10n.sourceText("1 call", ko: "호출 1개", locale: locale) : GoatL10n.sourceText("\(total) calls", ko: "호출 \(total)개", locale: locale)]
        let failed = count(.failed), waiting = count(.needsHuman)
        if failed > 0 { parts.append(GoatL10n.sourceText("\(failed) failed", ko: "\(failed)개 실패", locale: locale)) }
        if waiting > 0 { parts.append(GoatL10n.sourceText("\(waiting) waiting for you", ko: "\(waiting)개 응답 대기", locale: locale)) }
        return parts.joined(separator: " · ")
    }
}

public struct ThreadCodeModeCall: Identifiable, Sendable, Equatable, Hashable {
    public enum Status: Sendable, Equatable, Hashable { case running, completed, failed, needsHuman, stopped }

    public let id: Int
    public let path: String
    public let status: Status
    public let arguments: String?
    public let summary: String?
    public let errorCode: String?
    public let durationMs: Double?

    init?(index: Int, wire: [String: Any]) {
        guard let path = (wire["path"] as? String)?.feedTrimmedNonEmpty else { return nil }
        id = index
        self.path = path
        status = Self.status(wire["status"] as? String)
        arguments = (wire["argsSummary"] as? String)?.feedTrimmedNonEmpty
        summary = (wire["summary"] as? String)?.feedTrimmedNonEmpty
        errorCode = (wire["errorCode"] as? String)?.feedTrimmedNonEmpty
        durationMs = (wire["durationMs"] as? NSNumber)?.doubleValue
    }

    var label: String { GoatToolLabels.label(path: path) }
    var hasDetail: Bool { arguments != nil || summary != nil || errorCode != nil }

    private static func status(_ raw: String?) -> Status {
        switch raw?.trimmingCharacters(in: .whitespaces).lowercased() {
        case "running", "in_progress", "inprogress", "pending": .running
        case "needs_human", "needshuman", "waiting": .needsHuman
        case "stopped", "aborted", "cancelled", "canceled": .stopped
        case "failed", "error", "denied": .failed
        default: .completed
        }
    }
}
