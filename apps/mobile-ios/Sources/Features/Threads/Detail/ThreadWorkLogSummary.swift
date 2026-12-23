import Foundation

/// Six work-log micro-glyphs plus the SF Symbols RN falls back to (`thread-work-log-icons.ts`, `WorkLogMicroGlyph.tsx`).
public enum ThreadWorkLogGlyph: Sendable, Equatable, Hashable {
    case command
    case thought
    case fanout
    case file
    case diff
    case search
    case symbol(String)
}

/// RN `ToolGroupSummaryKind` (`packages/goat2-client/src/work-log/presentation.ts:23-30`).
public enum ThreadWorkGroupSummaryKind: Sendable, Equatable, Hashable {
    case action(ThreadFeedToolAction)
    case dynamicTool
    case reasoning
    case agentTool
    case mixed

    /// RN `toolGroupSummarySymbolName` (`features/threads/thread-work-log.tsx:1832-1866`).
    public var glyph: ThreadWorkLogGlyph {
        switch self {
        case .action(let action):
            switch action {
            case .read, .list: return .file
            case .edit: return .diff
            case .threadCreate: return .symbol("bubble.left")
            case .command: return .command
            case .device: return .symbol("iphone")
            case .browser, .search, .codeSearch: return .search
            case .other, .update: return .fanout
            }
        case .reasoning: return .thought
        case .dynamicTool, .agentTool, .mixed: return .fanout
        }
    }
}

public enum ThreadWorkLogText {
    /// RN `WORK_LOG_LABEL_MAX_LENGTH` (`lib/workEntryRowLabel.ts:18`).
    public static let labelMaxLength = 200

    /// RN `formatDuration` (`packages/goat2-client/src/shared/orchestrationTiming.ts:51-69`).
    public static func formatDuration(milliseconds: Double) -> String {
        guard milliseconds.isFinite, milliseconds >= 0 else { return "0ms" }
        if milliseconds < 1_000 { return "\(max(1, Int(milliseconds.rounded())))ms" }
        if milliseconds < 10_000 {
            let tenths = (milliseconds / 100).rounded() / 10
            return tenths >= 10 ? "10s" : String(format: "%.1fs", tenths)
        }
        let totalSeconds = Int((milliseconds / 1_000).rounded())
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

    public static func formatDuration(from start: Date, to end: Date) -> String {
        formatDuration(milliseconds: max(0, end.timeIntervalSince(start) * 1_000))
    }

    /// RN `compactWorkEntryText` (`lib/workEntryRowLabel.ts:20-22`).
    public static func compact(_ value: String) -> String {
        let collapsed = value.split(whereSeparator: { $0.isWhitespace }).joined(separator: " ")
        guard collapsed.count > labelMaxLength else { return collapsed }
        return String(collapsed.prefix(labelMaxLength - 1)) + "…"
    }

    /// RN `liveThoughtLine` (`packages/goat2-client/src/work-log/presentation.ts:85-92`): a bold heading line,
    /// else the first sentence.
    public static func liveThoughtLine(_ markdown: String) -> String {
        let trimmed = markdown.trimmingCharacters(in: .whitespacesAndNewlines)
        if let firstLine = trimmed.split(separator: "\n", omittingEmptySubsequences: false).first {
            let line = firstLine.trimmingCharacters(in: .whitespaces)
            if line.hasPrefix("**"), line.hasSuffix("**"), line.count > 4 {
                let heading = line.dropFirst(2).dropLast(2)
                if !heading.contains("*") { return String(heading) }
            }
        }
        let text = trimmed.replacingOccurrences(of: "**", with: "")
        var index = text.startIndex
        while index < text.endIndex {
            let character = text[index]
            if character == "." || character == "?" || character == "!" {
                var end = text.index(after: index)
                if end < text.endIndex, "\"'”’)".contains(text[end]) { end = text.index(after: end) }
                if end < text.endIndex, text[end].isWhitespace { return String(text[..<end]) }
            }
            index = text.index(after: index)
        }
        return text
    }

    /// The one line a live group shows of what the agent thinks.
    static func liveThought(_ markdown: String) -> String { compact(liveThoughtLine(markdown)) }
}

/// RN `summarizeToolGroup` and `toolGroupSummaryKind` (`packages/client-runtime/src/work-log/presentation.ts:634-960`).
public enum ThreadWorkGroupSummarizer {
    private static let exploreActions: Set<ThreadFeedToolAction> = [.read, .list, .codeSearch]

    public static func summary(for activities: [ThreadFeedActivity]) -> (summary: String, hasFailure: Bool) {
        let tools = activities.filter { $0.kind != .reasoning }
        if !activities.isEmpty, tools.isEmpty {
            return (activities.count == 1 ? "Thought" : "Thought (×\(activities.count))", false)
        }
        var order: [ThreadFeedToolAction] = []
        var members: [ThreadFeedToolAction: [ThreadFeedActivity]] = [:]
        for activity in tools {
            if members[activity.action] == nil { order.append(activity.action) }
            members[activity.action, default: []].append(activity)
        }
        let exploreGroups = order.filter { exploreActions.contains($0) }
        let mergeExplore = exploreGroups.count > 1
        struct Phrase {
            let index: Int
            let priority: Int
            let label: String
            let entries: [ThreadFeedActivity]
            let failed: Int
        }
        var phrases: [Phrase] = []
        for (index, action) in order.enumerated() {
            let entries = members[action] ?? []
            if mergeExplore, exploreActions.contains(action) {
                guard action == exploreGroups.first else { continue }
                let exploreMembers = tools.filter { exploreActions.contains($0.action) }
                phrases.append(Phrase(
                    index: index,
                    priority: priority(action),
                    label: exploreLabel(exploreGroups.map { ($0, members[$0] ?? []) }),
                    entries: exploreMembers,
                    failed: exploreMembers.filter(\.indicatesFailure).count
                ))
                continue
            }
            phrases.append(Phrase(
                index: index,
                priority: priority(action),
                label: actionLabel(action, count: count(action, entries)),
                entries: entries,
                failed: entries.filter(\.indicatesFailure).count
            ))
        }
        let selected = phrases
            .sorted { $0.priority != $1.priority ? $0.priority < $1.priority : $0.index < $1.index }
            .prefix(3)
            .sorted { $0.index < $1.index }
        var labels = selected.map(\.label)
        let summarizedIDs = Set(selected.flatMap { $0.entries.map(\.id) })
        let remaining = tools.filter { !summarizedIDs.contains($0.id) }.count
        if remaining > 0 {
            labels.append("Performed \(remaining) other \(remaining == 1 ? "action" : "actions")")
        }
        let sentence = labels.enumerated().map { offset, label in
            offset == 0 ? label : label.prefix(1).lowercased() + label.dropFirst()
        }
        let summary: String
        if sentence.count < 3 {
            summary = sentence.joined(separator: " and ")
        } else {
            summary = sentence.dropLast().joined(separator: ", ") + ", and " + (sentence.last ?? "")
        }
        return (summary, phrases.contains { $0.failed > 0 })
    }

    public static func kind(for activities: [ThreadFeedActivity]) -> ThreadWorkGroupSummaryKind {
        let tools = activities.filter { $0.kind != .reasoning }
        if !activities.isEmpty, tools.isEmpty { return .reasoning }
        let actions = Set(tools.map(\.action))
        if actions.count > 1, actions.allSatisfy({ exploreActions.contains($0) }) { return .action(.codeSearch) }
        guard actions.count == 1, let action = actions.first else { return .mixed }
        if action != .other { return .action(action) }
        let fallback = Set(tools.map { activity -> ThreadWorkGroupSummaryKind in
            switch activity.kind {
            case .dynamicTool: return .dynamicTool
            case .subagent: return .agentTool
            default: return .action(.other)
            }
        })
        return fallback.count == 1 ? (fallback.first ?? .mixed) : .mixed
    }

    /// RN `fileChangeGroupLineCounts` (`packages/goat2-client/src/shared/lineCounts.ts:35-47`): edits that did not fail,
    /// only when every one reported counts and something changed.
    public static func lineCounts(for activities: [ThreadFeedActivity]) -> ThreadFeedLineCounts? {
        var additions = 0
        var deletions = 0
        for activity in activities where activity.kind == .fileChange && activity.lifecycle != .failed {
            guard let counts = activity.lineCounts else { return nil }
            additions += counts.additions
            deletions += counts.deletions
        }
        return additions + deletions > 0 ? ThreadFeedLineCounts(additions: additions, deletions: deletions) : nil
    }

    static func count(_ action: ThreadFeedToolAction, _ entries: [ThreadFeedActivity]) -> Int {
        guard action == .edit || action == .read else { return entries.count }
        var files = Set<String>()
        var withoutFiles = 0
        for entry in entries {
            if entry.changedFiles.isEmpty {
                withoutFiles += 1
            } else {
                files.formUnion(entry.changedFiles)
            }
        }
        return files.count + withoutFiles
    }

    static func actionLabel(_ action: ThreadFeedToolAction, count: Int) -> String {
        func plural(_ one: String, _ many: String) -> String { count == 1 ? one : many }
        switch action {
        case .read: return "Read \(count) \(plural("file", "files"))"
        case .list: return "Listed files \(count) \(plural("time", "times"))"
        case .edit: return "Changed \(count) \(plural("file", "files"))"
        case .command: return "Ran \(count) \(plural("command", "commands"))"
        case .threadCreate: return "Created \(count) \(plural("thread", "threads"))"
        case .device: return "Used device controls \(count) \(plural("time", "times"))"
        case .browser: return "Used browser \(count) \(plural("time", "times"))"
        case .search: return "Searched the web \(count) \(plural("time", "times"))"
        case .codeSearch: return "Searched code \(count) \(plural("time", "times"))"
        case .other: return "Used \(count) \(plural("tool", "tools"))"
        case .update: return "Received \(count) \(plural("update", "updates"))"
        }
    }

    static func exploreLabel(_ groups: [(ThreadFeedToolAction, [ThreadFeedActivity])]) -> String {
        let rank: [ThreadFeedToolAction] = [.read, .codeSearch, .list]
        let parts = groups
            .sorted { (rank.firstIndex(of: $0.0) ?? 0) < (rank.firstIndex(of: $1.0) ?? 0) }
            .map { action, entries -> String in
                let value = count(action, entries)
                switch action {
                case .read: return "\(value) \(value == 1 ? "file" : "files")"
                case .list: return "\(value) \(value == 1 ? "list" : "lists")"
                default: return "\(value) \(value == 1 ? "search" : "searches")"
                }
            }
        return "Explored " + parts.joined(separator: ", ")
    }

    static func priority(_ action: ThreadFeedToolAction) -> Int {
        switch action {
        case .command, .edit, .threadCreate: return 0
        case .other, .update: return 2
        default: return 1
        }
    }
}

