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
    public static func formatDuration(milliseconds: Double, locale: Locale? = nil) -> String {
        guard milliseconds.isFinite, milliseconds >= 0 else { return ThreadWorkLogL10n.milliseconds(0, locale) }
        if milliseconds < 1_000 { return ThreadWorkLogL10n.milliseconds(max(1, Int(milliseconds.rounded())), locale) }
        if milliseconds < 10_000 {
            let tenths = (milliseconds / 100).rounded() / 10
            return ThreadWorkLogL10n.seconds(tenths >= 10 ? "10" : String(format: "%.1f", tenths), locale)
        }
        let totalSeconds = Int(saturating: (milliseconds / 1_000).rounded())
        if totalSeconds < 60 { return ThreadWorkLogL10n.seconds("\(totalSeconds)", locale) }
        let hours = totalSeconds / 3_600
        let minutes = (totalSeconds % 3_600) / 60
        let seconds = totalSeconds % 60
        var parts: [String] = []
        if hours > 0 { parts.append(ThreadWorkLogL10n.hours(hours, locale)) }
        if minutes > 0 { parts.append(ThreadWorkLogL10n.minutes(minutes, locale)) }
        if seconds > 0 || minutes > 0 { parts.append(ThreadWorkLogL10n.seconds("\(seconds)", locale)) }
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
            return (ThreadWorkLogL10n.thoughts(activities.count), false)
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
            labels.append(ThreadWorkLogL10n.otherActions(remaining))
        }
        let summary = ThreadWorkLogL10n.joined(labels)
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
        ThreadWorkLogL10n.summary(action, count: count)
    }

    static func exploreLabel(_ groups: [(ThreadFeedToolAction, [ThreadFeedActivity])]) -> String {
        let rank: [ThreadFeedToolAction] = [.read, .codeSearch, .list]
        let parts = groups
            .sorted { (rank.firstIndex(of: $0.0) ?? 0) < (rank.firstIndex(of: $1.0) ?? 0) }
            .map { (action: $0.0, count: count($0.0, $0.1)) }
        return ThreadWorkLogL10n.explored(parts)
    }

    static func priority(_ action: ThreadFeedToolAction) -> Int {
        switch action {
        case .command, .edit, .threadCreate: return 0
        case .other, .update: return 2
        default: return 1
        }
    }
}

