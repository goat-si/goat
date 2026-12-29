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

    /// The settled pill text ("N done") in `locale`. A live ratio ("1/3") stays as it is.
    public func localizedLabel(locale: Locale = GoatL10n.activeLocale) -> String {
        settledCount.map { Self.doneLabel($0, locale: locale) } ?? label
    }

    /// The VoiceOver text in `locale`, so it says the same as the pill.
    public func localizedAccessibilityLabel(locale: Locale = GoatL10n.activeLocale) -> String {
        if let settledCount { return Self.doneAccessibilityLabel(settledCount, locale: locale) }
        let parts = label.split(separator: "/", maxSplits: 1, omittingEmptySubsequences: false)
        if parts.count == 2, let live = Int(parts[0]), let total = Int(parts[1]) {
            return Self.workingAccessibilityLabel(live: live, total: total, locale: locale)
        }
        return accessibilityLabel
    }

    /// The number in an English "N done".
    private var settledCount: Int? {
        label.hasSuffix(" done") ? Int(label.dropLast(" done".count)) : nil
    }

    fileprivate static func doneLabel(_ count: Int, locale: Locale) -> String {
        GoatL10n.sourceText("\(count) done", locale: locale)
    }

    fileprivate static func doneAccessibilityLabel(_ count: Int, locale: Locale) -> String {
        count == 1 ? GoatL10n.sourceText("\(count) agent done", locale: locale) : GoatL10n.sourceText("\(count) agents done", locale: locale)
    }

    fileprivate static func workingAccessibilityLabel(live: Int, total: Int, locale: Locale) -> String {
        total == 1
            ? GoatL10n.sourceText("\(live) of \(total) agent working", locale: locale)
            : GoatL10n.sourceText("\(live) of \(total) agents working", locale: locale)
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
        if isWorkflow {
            return stopping ? GoatL10n.sourceText("Stopping workflow \(subject)") : GoatL10n.sourceText("Stop workflow \(subject)")
        }
        return stopping ? GoatL10n.sourceText("Stopping agent \(subject)") : GoatL10n.sourceText("Stop agent \(subject)")
    }
}
public struct AgentOpenTarget: Sendable, Equatable { public var environmentID: String; public var threadID: String }
public struct AgentSheetRow: Sendable, Equatable { public var model: AgentRowModel; public var openTarget: AgentOpenTarget?; public var openHint: String; public var metadata: String?; public var elapsedLabel: String?; public var stop: AgentStopTarget?; public var stopConfirmation: AgentStopConfirmation? = nil }

private func epochMs(_ date: Date) -> Int64 { Int64(saturating: (date.timeIntervalSince1970 * 1000).rounded()) }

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
    if roster.liveCount > 0 {
        return AgentPillSegment(
            label: "\(roster.liveCount)/\(total)",
            accessibilityLabel: AgentPillSegment.workingAccessibilityLabel(live: roster.liveCount, total: total, locale: locale)
        )
    }
    return AgentPillSegment(
        label: AgentPillSegment.doneLabel(roster.settledCount, locale: locale),
        accessibilityLabel: AgentPillSegment.doneAccessibilityLabel(roster.settledCount, locale: locale)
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
    return GoatL10n.sourceText("Subagent")
}
private func rowTone(_ status: AgentStatus) -> AgentRowTone { status.isActive ? .working : status == .completed ? .completed : status == .failed ? .failed : .stopped }
private func rowStatusLabel(_ status: AgentStatus) -> String {
    switch status {
    case .pending, .running: GoatL10n.sourceText("Working")
    case .waiting: GoatL10n.sourceText("Waiting")
    case .idle: GoatL10n.sourceText("Idle")
    case .completed: GoatL10n.sourceText("Completed")
    case .failed: GoatL10n.sourceText("Failed")
    case .cancelled: GoatL10n.sourceText("Cancelled")
    case .interrupted: GoatL10n.sourceText("Interrupted")
    }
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
    ThreadWorkLogText.formatDuration(milliseconds: milliseconds)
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

func agentStopFailureTitle(isWorkflow: Bool) -> String {
    isWorkflow ? GoatL10n.sourceText("Could not stop workflow") : GoatL10n.sourceText("Could not stop agent")
}

public func agentStopConfirmation(for agent: AgentSnapshot, target: AgentStopTarget) -> AgentStopConfirmation {
    let workflow = if case .workflow = target { true } else { false }
    let label = agent.workflowName ?? rowTitle(agent)
    return AgentStopConfirmation(
        title: workflow ? GoatL10n.sourceText("Stop workflow?") : GoatL10n.sourceText("Stop agent?"),
        message: workflow ? GoatL10n.sourceText("Every running agent in \(label) stops.") : GoatL10n.sourceText("Stop \(label)?"),
        confirmLabel: GoatL10n.sourceText("Stop"), failureTitle: agentStopFailureTitle(isWorkflow: workflow),
        subject: label, isWorkflow: workflow
    )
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
        ? GoatL10n.sourceText("Opens this agent's thread")
        : agent.remoteHost.map {
            GoatL10n.sourceText("Runs on \($0). Connect to it to open this agent's thread.")
        } ?? GoatL10n.sourceText("Provider-managed agent. Its work appears in the transcript.")
    let elapsed = deriveAgentElapsedMs(status: agent.status, startedAt: agent.startedAt, completedAt: agent.completedAt, nowMs: nowMs)
    let stop = resolveAgentStopTarget(agent)
    return AgentSheetRow(model: resolveAgentRow(agent), openTarget: open, openHint: hint, metadata: metadata, elapsedLabel: elapsed == nil || elapsed == 0 ? nil : formatAgentDuration(milliseconds: elapsed ?? 0), stop: stop, stopConfirmation: stop.map { agentStopConfirmation(for: agent, target: $0) })
}
