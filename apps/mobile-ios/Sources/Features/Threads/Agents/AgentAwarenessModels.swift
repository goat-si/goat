import Foundation

public enum AgentStatus: String, Sendable, CaseIterable, Equatable {
    case pending, running, waiting, idle, completed, failed, cancelled, interrupted
    public var isActive: Bool { self == .pending || self == .running || self == .waiting }
    public var isTerminal: Bool { self == .completed || self == .failed || self == .cancelled || self == .interrupted }
}

public enum AgentRunStatus: String, Sendable, Equatable {
    case preparing, starting, running, waiting, completed, failed, cancelled, interrupted
    case rolledBack = "rolled_back"
    public var isActive: Bool { self == .preparing || self == .starting || self == .running || self == .waiting }
}

public struct AgentRun: Sendable, Equatable { public var id: String; public var status: AgentRunStatus; public var ordinal: Int; public var startedAt: Date? }
public enum AgentOrigin: String, Sendable, Equatable { case appOwned = "app_owned"; case providerNative = "provider_native" }

public struct AgentSnapshot: Identifiable, Sendable, Equatable {
    public var id: String; public var threadID: String; public var runID: String?; public var title: String?; public var prompt: String
    public var status: AgentStatus; public var progress: String?; public var result: String?; public var childThreadID: String?
    public var remoteHost: String?; public var remoteThreadID: String?; public var workflowName: String?; public var isWorkflow: Bool
    public var origin: AgentOrigin; public var driver: String?; public var nativeTaskID: String?; public var nativeRefStrong: Bool
    public var startedAt: Date?; public var completedAt: Date?; public var updatedAt: Date
    public var childKind: ThreadChildKind

    /// True when this agent is provider-native and has no backing GOAT thread (read-only transcript).
    public var isReadOnlyNative: Bool {
        origin == .providerNative && childThreadID == nil && remoteThreadID == nil
    }

    public init(
        id: String, threadID: String, runID: String?, title: String?, prompt: String,
        status: AgentStatus, progress: String?, result: String?, childThreadID: String?,
        remoteHost: String?, remoteThreadID: String?, workflowName: String?, isWorkflow: Bool,
        origin: AgentOrigin, driver: String?, nativeTaskID: String?, nativeRefStrong: Bool,
        startedAt: Date?, completedAt: Date?, updatedAt: Date,
        childKind: ThreadChildKind = .subagent
    ) {
        self.id = id; self.threadID = threadID; self.runID = runID; self.title = title; self.prompt = prompt
        self.status = status; self.progress = progress; self.result = result; self.childThreadID = childThreadID
        self.remoteHost = remoteHost; self.remoteThreadID = remoteThreadID; self.workflowName = workflowName; self.isWorkflow = isWorkflow
        self.origin = origin; self.driver = driver; self.nativeTaskID = nativeTaskID; self.nativeRefStrong = nativeRefStrong
        self.startedAt = startedAt; self.completedAt = completedAt; self.updatedAt = updatedAt
        self.childKind = childKind
    }
}
public struct AgentTurnRoster: Sendable, Equatable { public var runID: String?; public var turnActive: Bool; public var latestTurn: Bool; public var agents: [AgentSnapshot]; public var liveCount: Int; public var settledCount: Int }
public struct AgentPillSegment: Sendable, Equatable {
    public var label: String
    public var accessibilityLabel: String

    public init(label: String, accessibilityLabel: String) {
        self.label = label
        self.accessibilityLabel = accessibilityLabel
    }

    /// Formats settled pill text (`"N done"`) for the active UI locale (`"N개 완료"` in Korean) while
    /// preserving live ratios (`"1/3"`) verbatim.
    public func localizedLabel(locale: Locale = GoatL10n.activeLocale) -> String {
        guard GoatL10n.isKoreanLocale(locale),
              label.hasSuffix(" done"),
              let count = Int(label.dropLast(" done".count)) else {
            return label
        }
        return "\(count)개 완료"
    }

    /// Formats VoiceOver accessibility text for the active UI locale so Korean VoiceOver matches
    /// the localized pill label and hint rather than falling back to English.
    public func localizedAccessibilityLabel(locale: Locale = GoatL10n.activeLocale) -> String {
        guard GoatL10n.isKoreanLocale(locale) else { return accessibilityLabel }
        if label.hasSuffix(" done"), let count = Int(label.dropLast(" done".count)) {
            return "에이전트 \(count)개 완료"
        }
        if label.hasSuffix("개 완료"), let count = Int(label.dropLast("개 완료".count)) {
            return "에이전트 \(count)개 완료"
        }
        let parts = label.split(separator: "/", maxSplits: 1, omittingEmptySubsequences: false)
        if parts.count == 2, let live = Int(parts[0]), let total = Int(parts[1]) {
            return "에이전트 \(total)개 중 \(live)개 실행 중"
        }
        return accessibilityLabel
    }
}
public enum AgentRowTone: String, Sendable, Equatable { case working, completed, failed, stopped }
public struct AgentRowModel: Sendable, Equatable {
    public var title: String
    public var detail: String?
    public var statusLabel: String
    public var tone: AgentRowTone
    public var live: Bool
    public var childKind: ThreadChildKind
    public var isReadOnlyNative: Bool

    public init(
        title: String,
        detail: String?,
        statusLabel: String,
        tone: AgentRowTone,
        live: Bool,
        childKind: ThreadChildKind = .subagent,
        isReadOnlyNative: Bool = false
    ) {
        self.title = title
        self.detail = detail
        self.statusLabel = statusLabel
        self.tone = tone
        self.live = live
        self.childKind = childKind
        self.isReadOnlyNative = isReadOnlyNative
    }
}
public enum AgentStopTarget: Sendable, Equatable { case workflow(threadID: String, subagentID: String); case agent(threadID: String, subagentID: String) }
public struct AgentStopConfirmation: Sendable, Equatable {
    public var title: String; public var message: String; public var confirmLabel: String; public var failureTitle: String
    /// The workflow name or row title the copy names (SubagentStopButton.tsx:32-33).
    public var subject: String; public var isWorkflow: Bool
    public func accessibilityLabel(stopping: Bool) -> String {
        (stopping ? "Stopping" : "Stop") + " " + (isWorkflow ? "workflow" : "agent") + " " + subject
    }
}
public struct AgentOpenTarget: Sendable, Equatable { public var environmentID: String; public var threadID: String }
public struct AgentSheetRow: Sendable, Equatable { public var model: AgentRowModel; public var openTarget: AgentOpenTarget?; public var openHint: String; public var metadata: String?; public var elapsedLabel: String?; public var stop: AgentStopTarget?; public var stopConfirmation: AgentStopConfirmation? = nil }

private func epochMs(_ date: Date) -> Int64 { Int64((date.timeIntervalSince1970 * 1000).rounded()) }

private func capitalizeWords(_ name: String) -> String {
    var result = ""; var shouldCap = true
    for scalar in name.unicodeScalars {
        if CharacterSet.whitespaces.contains(scalar) { result.unicodeScalars.append(scalar); shouldCap = true }
        else if shouldCap { result += String(scalar).uppercased(with: posix); shouldCap = false }
        else { result.unicodeScalars.append(scalar) }
    }
    return result
}

public func deriveAgentTurnRoster(runs: [AgentRun], agents: [AgentSnapshot]) -> AgentTurnRoster? {
    let rolled = Set(runs.filter { $0.status == .rolledBack }.map(\.id))
    // RN `threadSubagents.ts:32-88`: only subagents (`task.create` / `delegate_task` / `provider_native` / workflows)
    // belong in the turn roster — never launched subthreads (`thread.launch`).
    let eligible = agents.filter {
        guard $0.childKind != .subthread else { return false }
        guard let runID = $0.runID else { return true }
        return !rolled.contains(runID)
    }
    guard let first = eligible.first else { return nil }
    let activeRun = runs.last { $0.status.isActive }
    let latestUpdated = eligible.dropFirst().reduce(first) { epochMs($1.updatedAt) > epochMs($0.updatedAt) ? $1 : $0 }
    let latestStarted = runs.reduce(nil as AgentRun?) { latest, run in
        guard run.startedAt != nil, !rolled.contains(run.id) else { return latest }
        guard let latest else { return run }
        return run.ordinal > latest.ordinal ? run : latest
    }
    let latestStartedHasAgents = latestStarted.map { started in eligible.contains { $0.runID == started.id } } ?? false
    let runID = activeRun?.id ?? (latestStartedHasAgents ? latestStarted?.id : latestUpdated.runID)
    let sorted = eligible.filter { $0.runID == runID || $0.status.isActive || $0.isWorkflow }.sorted { lhs, rhs in
        let delta = epochMs(lhs.startedAt ?? lhs.updatedAt) - epochMs(rhs.startedAt ?? rhs.updatedAt)
        return delta != 0 ? delta < 0 : lhs.id < rhs.id
    }
    guard !sorted.isEmpty else { return nil }
    return AgentTurnRoster(runID: runID, turnActive: activeRun != nil, latestTurn: runID == nil || latestStarted == nil || runID == latestStarted?.id, agents: sorted, liveCount: sorted.filter(\.status.isActive).count, settledCount: sorted.filter(\.status.isTerminal).count)
}

public func resolveAgentPillSegment(_ roster: AgentTurnRoster?, locale: Locale = Locale(identifier: "en")) -> AgentPillSegment? {
    guard let roster else { return nil }
    if !roster.turnActive, !roster.latestTurn, roster.liveCount == 0, !roster.agents.contains(where: \.isWorkflow) { return nil }
    let total = roster.agents.count
    let isKo = GoatL10n.isKoreanLocale(locale)
    if roster.liveCount > 0 {
        return AgentPillSegment(
            label: "\(roster.liveCount)/\(total)",
            accessibilityLabel: isKo
                ? "에이전트 \(total)개 중 \(roster.liveCount)개 실행 중"
                : "\(roster.liveCount) of \(total) \(total == 1 ? "agent" : "agents") working"
        )
    }
    return AgentPillSegment(
        label: isKo ? "\(roster.settledCount)개 완료" : "\(roster.settledCount) done",
        accessibilityLabel: isKo
            ? "에이전트 \(roster.settledCount)개 완료"
            : "\(roster.settledCount) \(roster.settledCount == 1 ? "agent" : "agents") done"
    )
}

public func formatSubagentDisplayTitle(_ title: String) -> String {
    let stripped = regexReplace(#"^Subagent:\s*"#, title, "", [.caseInsensitive])
    guard let name = regexFirst(#"^/root/(?:[^/]+/)*([^/]+)/?$"#, stripped) else { return stripped }
    let spaced = regexReplace(#"[\s_]+"#, name, " ").trimmingCharacters(in: .whitespacesAndNewlines)
    let capitalized = capitalizeWords(spaced)
    return capitalized.isEmpty ? stripped : capitalized
}

public func agentPromptTitle(_ prompt: String) -> String {
    let units = utf16Units(prompt)
    if units.count <= 80 { return prompt }
    var end = 77
    if units[end - 1] >= 0xD800, units[end - 1] <= 0xDBFF, units[end] >= 0xDC00, units[end] <= 0xDFFF { end -= 1 }
    return utf16Slice(units, 0, end) + "..."
}

private func previewPrefix(_ text: String, _ limit: Int = 512) -> String {
    let units = utf16Units(text)
    if units.count <= limit { return text }
    let cut = (units[limit - 1] >= 0xD800 && units[limit - 1] <= 0xDBFF) ? limit - 1 : limit
    return utf16Slice(units, 0, cut)
}

private func goatBotPreviewText(_ markdown: String) -> String {
    let text = previewPrefix(InlineMarkScanner.strip(markdown))
    if text.isEmpty { return "" }
    var options = AttributedString.MarkdownParsingOptions()
    options.interpretedSyntax = .inlineOnlyPreservingWhitespace
    guard let attributed = try? AttributedString(markdown: text, options: options) else { return text }
    let rendered = String(attributed.characters)
    return rendered.isEmpty ? text : rendered
}

public func subagentDetailPreview(status: AgentStatus, progress: String?, result: String?) -> String? {
    let preferred = (status.isTerminal ? result : progress) ?? ""
    let fallback = (status.isTerminal ? progress : result) ?? ""
    let preferredText = previewPrefix(preferred).trimmingCharacters(in: .whitespacesAndNewlines)
    let source = preferredText.isEmpty ? previewPrefix(fallback).trimmingCharacters(in: .whitespacesAndNewlines) : preferredText
    if source.isEmpty { return nil }
    let fence = String(repeating: String(UnicodeScalar(96)), count: 3)
    let blockPattern = "(?:^|[\\r\\n])[ \\t]*(?:" + fence + "|~~~|>|#{1,6}\\s|[-*+]\\s|\\d+[.)]\\s)"
    let detail = regexTest(blockPattern, source) ? source : regexReplace(#"\s+"#, source, " ")
    return utf16Units(detail).count > 280 ? trimEnd(previewPrefix(detail, 280)) + "…" : detail
}

public func subagentCardDetail(_ detail: String?) -> String? {
    guard let detail, !detail.isEmpty, !regexTest(#"^Child task ended with status\b"#, detail, [.caseInsensitive]) else { return nil }
    let preview = goatBotPreviewText(detail).trimmingCharacters(in: .whitespacesAndNewlines)
    return preview.isEmpty ? nil : preview
}

private func rowTitle(_ agent: AgentSnapshot) -> String {
    if let title = agent.title?.trimmingCharacters(in: .whitespacesAndNewlines), !title.isEmpty { return formatSubagentDisplayTitle(title) }
    let prompt = agent.prompt.trimmingCharacters(in: .whitespacesAndNewlines)
    if !prompt.isEmpty { return agentPromptTitle(prompt) }
    return "Subagent"
}
private func rowTone(_ status: AgentStatus) -> AgentRowTone { status.isActive ? .working : status == .completed ? .completed : status == .failed ? .failed : .stopped }
private func rowStatusLabel(_ status: AgentStatus) -> String {
    switch status { case .pending, .running: "Working"; case .waiting: "Waiting"; case .idle: "Idle"; case .completed: "Completed"; case .failed: "Failed"; case .cancelled: "Cancelled"; case .interrupted: "Interrupted" }
}

public func resolveAgentRow(_ agent: AgentSnapshot) -> AgentRowModel {
    AgentRowModel(
        title: rowTitle(agent),
        detail: subagentCardDetail(subagentDetailPreview(status: agent.status, progress: agent.progress, result: agent.result)),
        statusLabel: rowStatusLabel(agent.status),
        tone: rowTone(agent.status),
        live: agent.status.isActive,
        childKind: agent.childKind,
        isReadOnlyNative: agent.isReadOnlyNative
    )
}

public func formatAgentDuration(milliseconds: Double) -> String {
    guard milliseconds.isFinite, milliseconds >= 0 else { return "0ms" }
    if milliseconds < 1_000 { return "\(max(1, Int(milliseconds.rounded())))ms" }
    if milliseconds < 10_000 {
        let scaled = Int((milliseconds / 100).rounded())
        if scaled >= 100 { return "10s" }
        return "\(scaled / 10).\(scaled % 10)s"
    }
    let totalSeconds = Int((milliseconds / 1_000).rounded())
    if totalSeconds < 60 { return "\(totalSeconds)s" }
    let hours = totalSeconds / 3_600, minutes = (totalSeconds % 3_600) / 60, seconds = totalSeconds % 60
    var parts: [String] = []
    if hours > 0 { parts.append("\(hours)h") }
    if minutes > 0 { parts.append("\(minutes)m") }
    if seconds > 0 || minutes > 0 { parts.append("\(seconds)s") }
    return parts.joined(separator: " ")
}

public func deriveAgentElapsedMs(status: AgentStatus, startedAt: Date?, completedAt: Date?, nowMs: Double) -> Double? {
    guard let startedAt else { return nil }
    let end = status.isActive ? nowMs : completedAt.map { $0.timeIntervalSince1970 * 1000 }
    guard let end, end.isFinite else { return nil }
    let start = startedAt.timeIntervalSince1970 * 1000
    guard start.isFinite else { return nil }
    return max(0, end - start)
}

public func resolveAgentStopTarget(_ agent: AgentSnapshot) -> AgentStopTarget? {
    guard agent.status.isActive, agent.childKind == .subagent else { return nil }
    if agent.isWorkflow {
        guard agent.status == .running, agent.origin == .providerNative, agent.driver == "claudeAgent", let task = agent.nativeTaskID, !task.isEmpty else { return nil }
        return .workflow(threadID: agent.threadID, subagentID: agent.id)
    }
    if agent.origin == .appOwned, agent.childThreadID != nil { return .agent(threadID: agent.threadID, subagentID: agent.id) }
    if agent.origin == .providerNative, agent.driver == "claudeAgent", agent.runID != nil, agent.nativeRefStrong, agent.nativeTaskID != nil {
        return .agent(threadID: agent.threadID, subagentID: agent.id)
    }
    return nil
}

public func agentStopConfirmation(for agent: AgentSnapshot, target: AgentStopTarget) -> AgentStopConfirmation {
    let workflow = if case .workflow = target { true } else { false }
    let label = agent.workflowName ?? rowTitle(agent)
    return AgentStopConfirmation(title: workflow ? "Stop workflow?" : "Stop agent?", message: workflow ? "Every running agent in \(label) stops." : "Stop \(label)?", confirmLabel: "Stop", failureTitle: workflow ? "Could not stop workflow" : "Could not stop agent", subject: label, isWorkflow: workflow)
}

public func resolveAgentOpenTarget(_ agent: AgentSnapshot, environmentID: String, resolveHost: (String) -> String?) -> AgentOpenTarget? {
    if let host = agent.remoteHost {
        guard let threadID = agent.remoteThreadID, let environment = resolveHost(host) else { return nil }
        return AgentOpenTarget(environmentID: environment, threadID: threadID)
    }
    guard let child = agent.childThreadID else { return nil }
    return AgentOpenTarget(environmentID: environmentID, threadID: child)
}

public func resolveAgentSheetRow(_ agent: AgentSnapshot, environmentID: String, resolveHost: (String) -> String?, nowMs: Double, metadata: String?) -> AgentSheetRow {
    let open = resolveAgentOpenTarget(agent, environmentID: environmentID, resolveHost: resolveHost)
    let hint = open != nil
        ? "Opens this agent's thread"
        : agent.remoteHost.map {
            "Runs on \($0). Connect to it to open this agent's thread."
        } ?? "Provider-managed agent. Its work appears in the transcript."
    let elapsed = deriveAgentElapsedMs(status: agent.status, startedAt: agent.startedAt, completedAt: agent.completedAt, nowMs: nowMs)
    let stop = resolveAgentStopTarget(agent)
    return AgentSheetRow(model: resolveAgentRow(agent), openTarget: open, openHint: hint, metadata: metadata, elapsedLabel: elapsed == nil || elapsed == 0 ? nil : formatAgentDuration(milliseconds: elapsed ?? 0), stop: stop, stopConfirmation: stop.map { agentStopConfirmation(for: agent, target: $0) })
}
