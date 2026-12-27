import Foundation

// Wave 12C split for the 600-line charter cap. Behavior and names are unchanged.
// RN source of truth: origin/goat2 e9ddb6dbec.

// MARK: - Cloud runs

public enum CloudRunPhase: String, Sendable, Equatable, Codable {
    case running
    case succeeded
    case failed
    case cancelled
    case unknown
}

public enum CloudRunStageStatus: String, Sendable, Equatable, Codable {
    case pending
    case running
    case done
    case failed
    case skipped
}

public enum CloudRunStageID: String, Sendable, Equatable, Codable, Hashable {
    case prepare
    case submit
    case run
    case result
}

public enum CloudRunAppStatus: String, Sendable, Equatable, Codable {
    case queued
    case preparing
    case starting
    case running
    case waiting
    case completed
    case failed
    case cancelled
    case interrupted

    // RN: packages/client-runtime/src/state/cloudTask.ts:131-137
    public var isActive: Bool {
        switch self {
        case .queued, .preparing, .starting, .running, .waiting: true
        case .completed, .failed, .cancelled, .interrupted: false
        }
    }
}

public enum CloudProviderTaskStatus: String, Sendable, Equatable, Codable {
    case submitting
    case running
    case succeeded
    case failed
    case cancelled
    case unknown
}

public struct CloudProviderTask: Sendable, Equatable, Codable {
    public var taskId: String
    public var acceptedAppRunId: String?
    public var status: CloudProviderTaskStatus
    public var progress: String?
    public var error: String?
    public var summary: String?
    public var taskUrl: String?
    public var prUrl: String?

    public init(
        taskId: String,
        acceptedAppRunId: String? = nil,
        status: CloudProviderTaskStatus,
        progress: String? = nil,
        error: String? = nil,
        summary: String? = nil,
        taskUrl: String? = nil,
        prUrl: String? = nil
    ) {
        self.taskId = taskId
        self.acceptedAppRunId = acceptedAppRunId
        self.status = status
        self.progress = progress
        self.error = error
        self.summary = summary
        self.taskUrl = taskUrl
        self.prUrl = prUrl
    }
}

public struct CloudRunRecord: Identifiable, Sendable, Equatable, Codable {
    public var id: String
    public var ordinal: Int
    public var status: CloudRunAppStatus
    public var requestedAtMs: Int64
    public var startedAtMs: Int64?
    public var completedAtMs: Int64?
    public var userText: String?

    public init(
        id: String,
        ordinal: Int,
        status: CloudRunAppStatus,
        requestedAtMs: Int64,
        startedAtMs: Int64? = nil,
        completedAtMs: Int64? = nil,
        userText: String? = nil
    ) {
        self.id = id
        self.ordinal = ordinal
        self.status = status
        self.requestedAtMs = requestedAtMs
        self.startedAtMs = startedAtMs
        self.completedAtMs = completedAtMs
        self.userText = userText
    }
}

public struct CloudRunProjectionInput: Identifiable, Sendable, Equatable, Codable {
    public var id: String
    public var providerThreadID: String?
    public var driver: String
    public var runs: [CloudRunRecord]
    public var task: CloudProviderTask?
    public var rootErrorMessage: String?
    public var retryAllowedByProvider: Bool

    public init(
        id: String,
        providerThreadID: String?,
        driver: String,
        runs: [CloudRunRecord],
        task: CloudProviderTask? = nil,
        rootErrorMessage: String? = nil,
        retryAllowedByProvider: Bool
    ) {
        self.id = id
        self.providerThreadID = providerThreadID
        self.driver = driver
        self.runs = runs
        self.task = task
        self.rootErrorMessage = rootErrorMessage
        self.retryAllowedByProvider = retryAllowedByProvider
    }
}

public struct CloudRunStage: Identifiable, Sendable, Equatable, Codable {
    public var id: CloudRunStageID
    public var label: String
    public var status: CloudRunStageStatus
    public var detail: String?

    public init(id: CloudRunStageID, label: String, status: CloudRunStageStatus, detail: String? = nil) {
        self.id = id
        self.label = label
        self.status = status
        self.detail = detail
    }
}

public struct CloudRunCard: Identifiable, Sendable, Equatable, Codable {
    public var id: String
    public var runId: String?
    public var provider: String
    public var phase: CloudRunPhase
    public var title: String
    public var message: String?
    public var stages: [CloudRunStage]
    public var startedAtMs: Int64?
    public var endedAtMs: Int64?
    public var taskUrl: String?
    public var prUrl: String?
    public var canRetry: Bool

    public init(
        id: String,
        runId: String?,
        provider: String,
        phase: CloudRunPhase,
        title: String,
        message: String?,
        stages: [CloudRunStage],
        startedAtMs: Int64?,
        endedAtMs: Int64?,
        taskUrl: String?,
        prUrl: String?,
        canRetry: Bool
    ) {
        self.id = id
        self.runId = runId
        self.provider = provider
        self.phase = phase
        self.title = title
        self.message = message
        self.stages = stages
        self.startedAtMs = startedAtMs
        self.endedAtMs = endedAtMs
        self.taskUrl = taskUrl
        self.prUrl = prUrl
        self.canRetry = canRetry
    }
}

public struct CloudRunAction: Identifiable, Sendable, Equatable {
    public enum Kind: String, Sendable, Equatable, Hashable {
        case retry
        case pullRequest
        case task
    }

    public var kind: Kind
    public var label: String
    public var url: String?
    public var id: Kind { kind }

    public init(kind: Kind, label: String, url: String? = nil) {
        self.kind = kind
        self.label = label
        self.url = url
    }
}

public protocol CloudRunClient: Sendable {
    func loadRuns() async throws -> [CloudRunProjectionInput]
    func retry(threadId: String, runId: String) async throws -> CloudRunProjectionInput
    func open(url: URL) async -> Bool
}

public enum CloudRunCopy {
    public static var couldNotOpenLink: String { GoatL10n.sourceText("Could not open link") }
    public static var couldNotOpenLinkBody: String { GoatL10n.sourceText("Try opening the task from your browser.") }
    public static var stoppedBeforeSend: String { GoatL10n.sourceText("Stopped before it was sent.") }
    public static var couldNotStart: String { GoatL10n.sourceText("The cloud run could not start.") }
    public static var unknownOutcome: String { GoatL10n.sourceText("Cloud submission outcome is unknown. Open the task before continuing.") }
    public static var cloudAgent: String { GoatL10n.sourceText("Cloud agent") }
}

// RN: packages/client-runtime/src/state/cloudTask.ts:112-116
public func cloudRunProviderLabel(driver: String) -> String? {
    switch driver {
    case "cursorCloud": "Cursor Cloud"
    case "claudeCloud": "Claude Cloud"
    case "devinCloud": "Devin Cloud"
    default: nil
    }
}

// RN: packages/client-runtime/src/state/cloudTask.ts:89-96
public func safeCloudRunURL(_ raw: String?) -> String? {
    guard let raw, !raw.isEmpty, let components = URLComponents(string: raw) else { return nil }
    guard components.scheme?.lowercased() == "https" else { return nil }
    if let user = components.user, !user.isEmpty { return nil }
    if let password = components.password, !password.isEmpty { return nil }
    return components.url?.absoluteString ?? raw
}

// RN: packages/goat2-client/src/shared/orchestrationTiming.ts:51-69
public func formatCloudRunDuration(_ durationMs: Double) -> String {
    if !durationMs.isFinite || durationMs < 0 { return "0ms" }
    if durationMs < 1_000 {
        return "\(max(1, Int(durationMs.rounded())))ms"
    }
    if durationMs < 10_000 {
        let tenths = Int((durationMs / 100).rounded())
        if tenths >= 100 { return "10s" }
        return "\(tenths / 10).\(abs(tenths % 10))s"
    }
    let totalSeconds = Int((durationMs / 1_000).rounded())
    if totalSeconds < 60 { return "\(totalSeconds)s" }
    let hours = totalSeconds / 3_600
    let minutes = (totalSeconds % 3_600) / 60
    let seconds = totalSeconds % 60
    var parts: [String] = []
    if hours > 0 { parts.append("\(hours)h") }
    if minutes > 0 { parts.append("\(minutes)m") }
    if seconds > 0 || minutes > 0 { parts.append("\(seconds)s") }
    return parts.joined(separator: " ")
}

// RN: apps/mobile/src/features/threads/CloudTaskStatus.tsx:20-35
public func cloudRunTitleLine(_ card: CloudRunCard) -> String {
    guard let started = card.startedAtMs, let ended = card.endedAtMs else { return card.title }
    let delta = max(0, Double(ended - started))
    return card.title + " \u{00B7} " + formatCloudRunDuration(delta)
}

// RN: apps/mobile/src/features/threads/CloudTaskStatus.tsx:24-30
public func cloudRunActions(_ card: CloudRunCard) -> [CloudRunAction] {
    var actions: [CloudRunAction] = []
    if card.canRetry {
        actions.append(CloudRunAction(kind: .retry, label: GoatL10n.sourceText("Retry")))
    }
    if let prUrl = card.prUrl {
        actions.append(CloudRunAction(kind: .pullRequest, label: GoatL10n.sourceText("Open pull request"), url: prUrl))
    }
    if let taskUrl = card.taskUrl {
        actions.append(CloudRunAction(kind: .task, label: GoatL10n.sourceText("Open in \(card.provider)"), url: taskUrl))
    }
    return actions
}

// RN: packages/client-runtime/src/state/cloudTask.ts:195-434
public func presentCloudRunCard(_ input: CloudRunProjectionInput) -> CloudRunCard? {
    if input.runs.isEmpty {
        return presentRegisteredCloudTask(input)
    }
    guard input.providerThreadID != nil else { return nil }
    let knownLabel = cloudRunProviderLabel(driver: input.driver)
    if knownLabel == nil && input.task == nil { return nil }
    let provider = knownLabel ?? CloudRunCopy.cloudAgent
    let run = input.runs.max { lhs, rhs in
        if lhs.ordinal == rhs.ordinal { return false }
        return lhs.ordinal < rhs.ordinal
    }
    guard let run else { return nil }
    let started = run.startedAtMs != nil
    let task = started ? input.task : nil
    let runEnded = run.completedAtMs != nil || !run.status.isActive
    let phase = cloudRunPhase(task: task, run: run, runEnded: runEnded)
    let submitting = task?.status == .submitting
    let neverAccepted = task != nil && task?.acceptedAppRunId != run.id && task?.taskId == run.id
    let notSent = submitting || (neverAccepted && phase != .running)
    let endedAt = phase == .running ? nil : run.completedAtMs
    let stages = cloudRunStages(
        provider: provider,
        phase: phase,
        task: task,
        started: started,
        runEnded: runEnded,
        notSent: notSent
    )
    let message = cloudRunMessage(phase: phase, task: task, started: started, rootErrorMessage: input.rootErrorMessage)
    let retry = (phase == .failed || phase == .cancelled)
        && trimmedNonEmpty(run.userText) != nil
        && !input.runs.contains { $0.id != run.id && $0.status.isActive }
    let viewTask = task
    return CloudRunCard(
        id: input.id,
        runId: run.id,
        provider: provider,
        phase: phase,
        title: cloudRunHeadline(provider: provider, phase: phase),
        message: message,
        stages: stages,
        startedAtMs: run.requestedAtMs,
        endedAtMs: endedAt,
        taskUrl: safeCloudRunURL(viewTask?.taskUrl),
        prUrl: safeCloudRunURL(viewTask?.prUrl),
        canRetry: retry && input.retryAllowedByProvider
    )
}

private func presentRegisteredCloudTask(_ input: CloudRunProjectionInput) -> CloudRunCard? {
    guard input.providerThreadID != nil, let task = input.task else { return nil }
    let provider = cloudRunProviderLabel(driver: input.driver) ?? CloudRunCopy.cloudAgent
    let phase: CloudRunPhase = switch task.status {
    case .submitting, .running: .running
    case .succeeded: .succeeded
    case .failed: .failed
    case .cancelled: .cancelled
    case .unknown: .unknown
    }
    let stage = CloudRunStage(
        id: .run,
        label: GoatL10n.sourceText("Run in the cloud"),
        status: registeredStageStatus(phase),
        detail: phase == .running ? trimmedNonEmpty(task.progress) : nil
    )
    let message = cloudTaskMessage(task) ?? (phase == .succeeded ? trimmedNonEmpty(task.summary) : nil)
    return CloudRunCard(
        id: input.id,
        runId: nil,
        provider: provider,
        phase: phase,
        title: cloudRunHeadline(provider: provider, phase: phase),
        message: message,
        stages: [stage],
        startedAtMs: nil,
        endedAtMs: nil,
        taskUrl: safeCloudRunURL(task.taskUrl),
        prUrl: safeCloudRunURL(task.prUrl),
        canRetry: false
    )
}

private func cloudRunPhase(task: CloudProviderTask?, run: CloudRunRecord, runEnded: Bool) -> CloudRunPhase {
    if task?.status == .unknown { return .unknown }
    if task?.status == .succeeded { return .succeeded }
    if task?.status == .failed { return .failed }
    if task?.status == .cancelled { return .cancelled }
    if !runEnded { return .running }
    if run.status == .completed { return task == nil ? .succeeded : .running }
    if run.status == .failed { return .failed }
    return .cancelled
}

private func cloudRunHeadline(provider: String, phase: CloudRunPhase) -> String {
    switch phase {
    case .running: GoatL10n.sourceText("\(provider) is working")
    case .succeeded: GoatL10n.sourceText("\(provider) finished")
    case .failed: GoatL10n.sourceText("\(provider) stopped with an error")
    case .cancelled: GoatL10n.sourceText("\(provider) run cancelled")
    case .unknown: GoatL10n.sourceText("\(provider) status unknown")
    }
}

private func resultStageLabel(phase: CloudRunPhase, task: CloudProviderTask?) -> String {
    switch phase {
    case .succeeded: task?.prUrl != nil ? GoatL10n.sourceText("Pull request ready") : GoatL10n.sourceText("Finished")
    case .failed: GoatL10n.sourceText("Stopped with an error")
    case .cancelled: GoatL10n.sourceText("Cancelled")
    case .unknown: GoatL10n.sourceText("Outcome unknown")
    case .running: GoatL10n.sourceText("Return result")
    }
}

private func cloudTaskMessage(_ task: CloudProviderTask) -> String? {
    switch task.status {
    case .unknown:
        return task.error ?? CloudRunCopy.unknownOutcome
    case .failed, .cancelled:
        return task.error ?? trimmedNonEmpty(task.summary)
    case .submitting, .running, .succeeded:
        return task.error
    }
}

private func cloudRunMessage(
    phase: CloudRunPhase,
    task: CloudProviderTask?,
    started: Bool,
    rootErrorMessage: String?
) -> String? {
    if phase == .succeeded { return nil }
    if phase == .running { return task?.error }
    if let task, let message = cloudTaskMessage(task) { return message }
    if let root = trimmedNonEmpty(rootErrorMessage) { return root }
    if started { return nil }
    return phase == .cancelled ? CloudRunCopy.stoppedBeforeSend : CloudRunCopy.couldNotStart
}

private func cloudRunStages(
    provider: String,
    phase: CloudRunPhase,
    task: CloudProviderTask?,
    started: Bool,
    runEnded: Bool,
    notSent: Bool
) -> [CloudRunStage] {
    let prepareStatus: CloudRunStageStatus = if started {
        .done
    } else if runEnded {
        phase == .failed ? .failed : .skipped
    } else {
        .running
    }
    let submitStatus: CloudRunStageStatus = if !started {
        .pending
    } else if notSent {
        (runEnded || phase != .running) ? .failed : .running
    } else {
        .done
    }
    let runStatus: CloudRunStageStatus = if !started || notSent {
        (runEnded && started) ? .skipped : .pending
    } else {
        switch phase {
        case .running: .running
        case .succeeded: .done
        case .cancelled: .skipped
        case .failed, .unknown: .failed
        }
    }
    let resultStatus: CloudRunStageStatus = switch phase {
    case .running: .pending
    case .succeeded: .done
    case .cancelled: .skipped
    case .failed, .unknown: .failed
    }
    return [
        CloudRunStage(id: .prepare, label: GoatL10n.sourceText("Prepare launch"), status: prepareStatus),
        CloudRunStage(id: .submit, label: GoatL10n.sourceText("Submit to \(provider)"), status: submitStatus),
        CloudRunStage(
            id: .run,
            label: GoatL10n.sourceText("Run in the cloud"),
            status: runStatus,
            detail: phase == .running ? trimmedNonEmpty(task?.progress) : nil
        ),
        CloudRunStage(id: .result, label: resultStageLabel(phase: phase, task: task), status: resultStatus),
    ]
}

private func registeredStageStatus(_ phase: CloudRunPhase) -> CloudRunStageStatus {
    switch phase {
    case .running: .running
    case .succeeded: .done
    case .cancelled: .skipped
    case .failed, .unknown: .failed
    }
}

private func trimmedNonEmpty(_ value: String?) -> String? {
    guard let value else { return nil }
    let trimmed = value.trimmingCharacters(in: .whitespacesAndNewlines)
    return trimmed.isEmpty ? nil : trimmed
}

