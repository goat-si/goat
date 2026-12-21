import Foundation

/// Lifecycle state of one real bot activity step (RN `GoatBotActivityStep["state"]`, `activitySteps.ts:78`).
public enum GoatBotActivityStepState: String, Sendable, Equatable, Hashable {
    case running
    case done
    case failed
}

/// One tool/command/subagent step recorded by the bot's run (RN `GoatBotActivityStep`, `activitySteps.ts:71-80`).
public struct GoatBotActivityStep: Identifiable, Sendable, Equatable, Hashable {
    public let id: String
    public let runID: String?
    public let at: Date
    public let label: String
    public let state: GoatBotActivityStepState
    public let category: Category

    public enum Category: String, Sendable, Equatable, Hashable {
        case command
        case fileRead
        case fileEdit
        case search
        case webSearch
        case subagent
        case tool
    }

    public init(
        id: String,
        runID: String? = nil,
        at: Date,
        label: String,
        state: GoatBotActivityStepState = .done,
        category: Category = .tool
    ) {
        self.id = id
        self.runID = runID
        self.at = at
        self.label = label
        self.state = state
        self.category = category
    }
}

/// A collapsible stretch of steps between two bot messages (RN `GoatBotActivityLine`, `activitySteps.ts:95-103`).
public struct GoatBotActivityLine: Sendable, Equatable, Hashable {
    /// Stable key that stays constant while its stretch grows (`activity:<firstStepID>` or `activity:earlier:<openingID>`).
    public let key: String
    public let summary: String
    public let failedCount: Int
    public let live: Bool
    public let steps: [GoatBotActivityStep]
    /// Whether collapsed earlier work, not listed, belongs to this stretch.
    public let earlier: Bool

    public init(
        key: String,
        summary: String,
        failedCount: Int,
        live: Bool,
        steps: [GoatBotActivityStep],
        earlier: Bool
    ) {
        self.key = key
        self.summary = summary
        self.failedCount = failedCount
        self.live = live
        self.steps = steps
        self.earlier = earlier
    }
}

/// Either a local stretch of steps or a non-tappable note that work ran on another host
/// (RN `GoatBotActivityMark`, `activitySteps.ts:105-107`).
public enum GoatBotActivityMark: Sendable, Equatable, Hashable {
    case steps(GoatBotActivityLine)
    case elsewhere(host: String?)
}

/// Placement of activity marks relative to chat rows (RN `GoatBotActivityPlacement`, `activitySteps.ts:109-114`).
public struct GoatBotActivityPlacement: Sendable, Equatable {
    public static let empty = GoatBotActivityPlacement(beforeRow: [:], trailing: nil)

    /// By row ID: the mark shown directly above that bot reply.
    public let beforeRow: [String: GoatBotActivityMark]
    /// The mark after the newest row, above the live status footer.
    public let trailing: GoatBotActivityMark?

    public init(
        beforeRow: [String: GoatBotActivityMark] = [:],
        trailing: GoatBotActivityMark? = nil
    ) {
        self.beforeRow = beforeRow
        self.trailing = trailing
    }

    public var isEmpty: Bool { beforeRow.isEmpty && trailing == nil }
}

/// Bounded open-state store matching RN `useGoatBotActivityMarks.ts`:
/// keeps at most `maxOpenKeysPerConversation` (50) expanded step marks per conversation across
/// at most `maxConversations` (5) conversations, with every mark collapsed by default.
public struct GoatBotActivityMarksStore: Sendable, Equatable {
    public static let maxOpenKeysPerConversation = 50
    public static let maxConversations = 5

    private var conversationOrder: [String] = []
    private var openKeysByConversation: [String: [String]] = [:]

    public init() {}

    public func isOpen(key: String, in conversation: String) -> Bool {
        openKeysByConversation[conversation]?.contains(key) == true
    }

    public func openCount(in conversation: String) -> Int {
        openKeysByConversation[conversation]?.count ?? 0
    }

    public var trackedConversationCount: Int { conversationOrder.count }

    public mutating func toggle(key: String, in conversation: String) {
        guard !key.isEmpty, !conversation.isEmpty else { return }
        touchConversation(conversation)
        var keys = openKeysByConversation[conversation] ?? []
        if let idx = keys.firstIndex(of: key) {
            keys.remove(at: idx)
        } else {
            keys.append(key)
            if keys.count > Self.maxOpenKeysPerConversation {
                keys.removeFirst(keys.count - Self.maxOpenKeysPerConversation)
            }
        }
        openKeysByConversation[conversation] = keys
    }

    private mutating func touchConversation(_ conversation: String) {
        conversationOrder.removeAll { $0 == conversation }
        conversationOrder.append(conversation)
        while conversationOrder.count > Self.maxConversations {
            let evicted = conversationOrder.removeFirst()
            openKeysByConversation.removeValue(forKey: evicted)
        }
    }
}

/// Pure RN-parity summary label builder (`activitySteps.ts:346-358`, `GoatBotStepsMark.tsx`).
public enum GoatBotActivityStepSummary {
    public static func makeLine(
        steps: [GoatBotActivityStep],
        earlier: Bool,
        openingID: String,
        live: Bool
    ) -> GoatBotActivityLine {
        let sorted = steps.sorted { lhs, rhs in
            let lTime = lhs.at.timeIntervalSinceReferenceDate
            let rTime = rhs.at.timeIntervalSinceReferenceDate
            if lTime != rTime { return lTime < rTime }
            return lhs.id < rhs.id
        }
        let baseSummary = summarize(steps: sorted)
        let summary: String
        if !earlier {
            summary = baseSummary
        } else if baseSummary.isEmpty {
            summary = "Earlier work"
        } else {
            summary = "\(baseSummary), plus earlier work"
        }
        let failedCount = sorted.filter { $0.state == .failed }.count
        let isLive = live || sorted.contains(where: { $0.state == .running })
        let key = "activity:" + (sorted.first?.id ?? "earlier:\(openingID)")
        return GoatBotActivityLine(
            key: key,
            summary: summary,
            failedCount: failedCount,
            live: isLive,
            steps: sorted,
            earlier: earlier
        )
    }

    public static func summarize(steps: [GoatBotActivityStep]) -> String {
        guard !steps.isEmpty else { return "" }
        if steps.count == 1 {
            return steps[0].label
        }
        let commands = steps.filter { $0.category == .command }.count
        let reads = steps.filter { $0.category == .fileRead }.count
        let edits = steps.filter { $0.category == .fileEdit }.count
        let searches = steps.filter { $0.category == .search }.count
        let web = steps.filter { $0.category == .webSearch }.count
        let subagents = steps.filter { $0.category == .subagent }.count
        var parts: [String] = []
        if reads > 0 { parts.append("Read \(reads) \(reads == 1 ? "file" : "files")") }
        if edits > 0 { parts.append("Edited \(edits) \(edits == 1 ? "file" : "files")") }
        if commands > 0 { parts.append("Ran \(commands) \(commands == 1 ? "command" : "commands")") }
        if searches > 0 { parts.append("Searched \(searches) \(searches == 1 ? "time" : "times")") }
        if web > 0 { parts.append("Searched the web\(web > 1 ? " \(web) times" : "")") }
        if subagents > 0 { parts.append("Delegated \(subagents) \(subagents == 1 ? "task" : "tasks")") }
        let accounted = commands + reads + edits + searches + web + subagents
        let remaining = steps.count - accounted
        if remaining > 0 {
            parts.append("\(remaining) \(remaining == 1 ? "step" : "steps")")
        }
        if parts.isEmpty {
            return "\(steps.count) steps"
        }
        return parts.prefix(2).joined(separator: ", ")
    }

    public static func elsewhereCaption(host: String?, locale: Locale) -> String {
        let ko = GoatBotHomeL10n.isKorean(locale)
        let trimmed = host?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        if !trimmed.isEmpty {
            return ko ? "\(trimmed)에서 실행된 단계" : "Steps ran on \(trimmed)"
        }
        return ko ? "다른 서버에서 실행된 단계" : "Steps ran on another server"
    }

    public static func earlierWorkFootnote(locale: Locale) -> String {
        GoatBotHomeL10n.isKorean(locale) ? "이전 작업은 표시되지 않음" : "Earlier work, not listed"
    }
}

/// Real tool-step projection helpers for `GoatBotPageProjection` (NEVER fakes or mocks steps).
enum GoatBotPageStepsProjection {
    static let stepItemTypes: Set<String> = [
        "command_execution", "file_change", "file_search", "web_search",
        "dynamic_tool", "tool_call", "mcp_tool_call", "subagent", "thread_created",
    ]
    static let reportTools: Set<String> = [
        "goat_thread_report_result", "channel_task_report", "thread.report_result",
    ]

    static func parseStep(
        nested: [String: Any],
        entry: [String: Any],
        itemID: String,
        at: Date,
        runID: String?,
        isStartedOnly: Bool
    ) -> GoatBotActivityStep? {
        let itemType = ((nested["type"] as? String) ?? "").lowercased()
        guard stepItemTypes.contains(itemType) else { return nil }
        let toolName = nonEmpty(nested["toolName"]) ?? nonEmpty(nested["name"]) ?? ""
        if reportTools.contains(toolName.lowercased()) { return nil }

        let statusRaw = ((nested["status"] as? String) ?? "").lowercased()
        let exitCode = (nested["exitCode"] as? Int) ?? (nested["exitCode"] as? NSNumber)?.intValue
        let hasError = nonEmpty(nested["error"]) != nil || (nested["isError"] as? Bool) == true
        let state: GoatBotActivityStepState
        if isStartedOnly || statusRaw == "in_progress" || statusRaw == "inprogress" || statusRaw == "running" {
            state = .running
        } else if hasError || statusRaw == "failed" || statusRaw == "error" || (exitCode != nil && exitCode != 0) {
            state = .failed
        } else {
            state = .done
        }

        let (label, category) = resolveLabelAndCategory(itemType: itemType, nested: nested, toolName: toolName)
        guard !label.isEmpty else { return nil }
        return GoatBotActivityStep(id: itemID, runID: runID, at: at, label: label, state: state, category: category)
    }

    static func hasDeferredEarlierWork(_ nested: [String: Any]) -> Bool {
        nested["deferredWork"] != nil && !(nested["deferredWork"] is NSNull)
    }

    static func parseElsewhereHost(_ nested: [String: Any], botMachineID: String?) -> String? {
        let worker = (nested["worker"] as? [String: Any])
            ?? ((nested["ledgerTask"] as? [String: Any])?["worker"] as? [String: Any])
        guard let worker else { return nil }
        if let host = nonEmpty(worker["host"]) { return host }
        if let envID = nonEmpty(worker["environmentId"]),
           let botMachineID, !botMachineID.isEmpty, envID != botMachineID {
            return envID
        }
        return nil
    }

    private static func resolveLabelAndCategory(
        itemType: String,
        nested: [String: Any],
        toolName: String
    ) -> (String, GoatBotActivityStep.Category) {
        switch itemType {
        case "command_execution":
            if let actions = nested["commandActions"] as? [[String: Any]], let first = actions.first {
                let kind = ((first["type"] as? String) ?? "").lowercased()
                let path = nonEmpty(first["path"]).map { ($0 as NSString).lastPathComponent }
                if kind == "read" {
                    return (path.map { "Read \($0)" } ?? "Read file", .fileRead)
                }
                if kind == "search" {
                    return (nonEmpty(first["query"]).map { "Searched \"\($0)\"" } ?? "Searched files", .search)
                }
            }
            let cmd = nonEmpty(nested["command"]) ?? nonEmpty(nested["input"]) ?? nonEmpty(nested["title"]) ?? "command"
            let compact = compactLine(cmd)
            return ("Ran \(compact)", .command)
        case "file_change":
            let path = (nonEmpty(nested["path"]) ?? nonEmpty(nested["filePath"])).map { ($0 as NSString).lastPathComponent }
            return (path.map { "Edited \($0)" } ?? "Edited file", .fileEdit)
        case "file_search":
            let query = nonEmpty(nested["query"]) ?? nonEmpty(nested["pattern"])
            return (query.map { "Searched \($0)" } ?? "Searched files", .search)
        case "web_search":
            let query = nonEmpty(nested["query"]) ?? nonEmpty(nested["title"])
            return (query.map { "Searched web: \(compactLine($0))" } ?? "Searched the web", .webSearch)
        case "subagent", "thread_created":
            let title = nonEmpty(nested["title"]) ?? nonEmpty(nested["name"]) ?? "subagent"
            return ("Delegated \(compactLine(title))", .subagent)
        default:
            let display = nonEmpty(nested["title"]) ?? (toolName.isEmpty ? "Ran tool" : toolName)
            return (compactLine(display), .tool)
        }
    }

    private static func compactLine(_ raw: String) -> String {
        let firstLine = raw.split(whereSeparator: \.isNewline).first.map(String.init) ?? raw
        let trimmed = firstLine.trimmingCharacters(in: .whitespacesAndNewlines)
        guard trimmed.count > 72 else { return trimmed }
        return String(trimmed.prefix(71)) + "…"
    }

    private static func nonEmpty(_ raw: Any?) -> String? {
        guard let str = raw as? String else { return nil }
        let trimmed = str.trimmingCharacters(in: .whitespacesAndNewlines)
        return trimmed.isEmpty ? nil : trimmed
    }
}

/// Accumulates real steps, earlier-work markers, and remote-host (`elsewhere`) markers in log order,
/// attaching each pending stretch directly above the next bot reply (`beforeRow[rowID]`) or to `trailing`.
struct GoatBotActivityStretchBuilder {
    private var pendingStepsByID: [String: GoatBotActivityStep] = [:]
    private var pendingStepOrder: [String] = []
    private var pendingEarlier = false
    private var pendingElsewhereHost: String??
    private var beforeRow: [String: GoatBotActivityMark] = [:]

    mutating func recordStep(_ step: GoatBotActivityStep) {
        if pendingStepsByID[step.id] == nil {
            pendingStepOrder.append(step.id)
        }
        pendingStepsByID[step.id] = step
    }

    mutating func recordEarlierWork() {
        pendingEarlier = true
    }

    mutating func recordElsewhere(host: String?) {
        if pendingElsewhereHost == nil {
            pendingElsewhereHost = .some(host)
        }
    }

    mutating func flushBeforeBotRow(id rowID: String) {
        guard let mark = takePendingMark(openingID: rowID, live: false) else { return }
        if beforeRow[rowID] == nil {
            beforeRow[rowID] = mark
        }
    }

    mutating func finish(turnRunning: Bool) -> GoatBotActivityPlacement {
        let trailing: GoatBotActivityMark?
        let hasLiveStep = pendingStepsByID.values.contains { $0.state == .running }
        if turnRunning || hasLiveStep || pendingEarlier || pendingElsewhereHost != nil || !pendingStepOrder.isEmpty {
            trailing = takePendingMark(openingID: "end", live: turnRunning || hasLiveStep)
        } else {
            trailing = nil
        }
        return beforeRow.isEmpty && trailing == nil
            ? .empty
            : GoatBotActivityPlacement(beforeRow: beforeRow, trailing: trailing)
    }

    private mutating func takePendingMark(openingID: String, live: Bool) -> GoatBotActivityMark? {
        let steps = pendingStepOrder.compactMap { pendingStepsByID[$0] }
        let earlier = pendingEarlier
        let elsewhere = pendingElsewhereHost
        pendingStepsByID.removeAll()
        pendingStepOrder.removeAll()
        pendingEarlier = false
        pendingElsewhereHost = nil

        if !steps.isEmpty || earlier {
            return .steps(GoatBotActivityStepSummary.makeLine(
                steps: steps,
                earlier: earlier,
                openingID: openingID,
                live: live
            ))
        }
        if let elsewhere {
            return .elsewhere(host: elsewhere)
        }
        return nil
    }
}
