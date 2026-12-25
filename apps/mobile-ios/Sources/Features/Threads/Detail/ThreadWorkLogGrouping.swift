import Foundation

/// Adjacent turn items grouped the way RN groups them (`apps/mobile/src/lib/threadActivityGroups.ts:57-161`).
struct ThreadFeedActivityGroup: Equatable {
    let id: String
    let createdAt: Date
    let runID: String?
    var activities: [ThreadFeedActivity]

    var isCompaction: Bool { activities.first?.kind == .compaction }
    var isHandoff: Bool { activities.first?.kind == .handoff || activities.first?.kind == .humanHandoff }
    var isSubagentGroup: Bool { activities.first?.kind == .subagent }
    var asksAnsweredQuestion: Bool { activities.contains { $0.questionAnswer != nil } }
}

enum ThreadFeedGroupedEntry: Equatable {
    case message(ThreadFeedMessage)
    case group(ThreadFeedActivityGroup)
    case item(ThreadFeedRetainedItem)

    var id: String {
        switch self {
        case .message(let message): return message.id
        case .group(let group): return group.id
        case .item(let item): return item.id
        }
    }

    var createdAt: Date {
        switch self {
        case .message(let message): return message.createdAt
        case .group(let group): return group.createdAt
        case .item(let item): return item.createdAt
        }
    }

    /// The time the entry last changed (RN uses a message's `updatedAt`).
    var endedAt: Date {
        switch self {
        case .message(let message): return message.updatedAt
        case .group(let group): return group.activities.map(\.createdAt).max() ?? group.createdAt
        case .item(let item): return item.createdAt
        }
    }

    var runID: String? {
        switch self {
        case .message(let message): return message.runID
        case .group(let group): return group.runID
        case .item(let item): return item.runID
        }
    }

    var userMessage: ThreadFeedMessage? {
        if case .message(let message) = self, message.item.role == .user { return message }
        return nil
    }

    var assistantMessage: ThreadFeedMessage? {
        if case .message(let message) = self, message.item.role != .user { return message }
        return nil
    }

    var group: ThreadFeedActivityGroup? {
        if case .group(let group) = self { return group }
        return nil
    }
}

enum ThreadFeedGrouping {
    /// RN `groupAdjacentActivities` (`lib/threadActivityGroups.ts:57-161`).
    static func groupAdjacentActivities(_ entries: [ThreadFeedSourceEntry]) -> [ThreadFeedGroupedEntry] {
        var childrenByRun: [String: Set<String>] = [:]
        for case .activity(let activity) in entries {
            guard let runID = activity.runID, let subagent = activity.subagent else { continue }
            childrenByRun[runID, default: []].insert(subagent.id)
            if let child = subagent.childThreadID { childrenByRun[runID, default: []].insert(child) }
        }

        var grouped: [ThreadFeedGroupedEntry] = []
        var open: ThreadFeedActivityGroup?
        func flush() {
            if let group = open { grouped.append(.group(group)) }
            open = nil
        }

        for entry in entries {
            switch entry {
            case .message(let message):
                // A message with no text and no attachments is skipped (`:45-51`, `:123-125`).
                if message.item.body.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty, message.attachmentCount == 0, message.item.attachments.isEmpty,
                   !message.item.isStreaming {
                    continue
                }
                flush()
                grouped.append(.message(message))
            case .item(let item):
                // Every entry that is not work closes the open group (`:127-131`).
                flush()
                grouped.append(.item(item))
            case .activity(let activity):
                // A running or completed delegate spawn that did not fail, whose child shows as a subagent, is dropped
                // (`:92-121`); a declined or stopped spawn stays.
                if let child = activity.delegatedChildID, let runID = activity.runID,
                   !activity.indicatesFailure, activity.lifecycle == .inProgress || activity.lifecycle == .completed,
                   childrenByRun[runID]?.contains(child) == true {
                    continue
                }
                let standalone = activity.questionAnswer != nil || activity.kind == .compaction
                    || activity.kind == .handoff || activity.kind == .notification
                if let current = open, let first = current.activities.first {
                    let isSubagent = activity.kind == .subagent
                    let breaks = standalone || activity.isProminent
                        || isSubagent != (first.kind == .subagent)
                        || current.runID != activity.runID
                        || (isSubagent && first.subagent?.providerTurnID != activity.subagent?.providerTurnID)
                        || (!isSubagent && first.attemptID != activity.attemptID)
                    if breaks { flush() }
                }
                if open == nil {
                    open = ThreadFeedActivityGroup(
                        id: activity.id,
                        createdAt: activity.createdAt,
                        runID: activity.runID,
                        activities: []
                    )
                }
                open?.activities.append(activity)
                if standalone || activity.isProminent { flush() }
            }
        }
        flush()
        return grouped
    }
}

/// A turn fold anchored at its first hidden entry (RN `ThreadFeedRunFold`, `lib/threadActivity.ts:664-670`).
struct ThreadFeedRunFold: Equatable {
    let runID: String
    let createdAt: Date
    let hiddenEntryIDs: Set<String>
    let label: String
    let deferredWork: Bool
}

enum ThreadFeedRunFolds {
    static func steerFoldRunID(_ runID: String, steerID: String) -> String {
        "\(runID):steer:\(steerID)"
    }

    /// RN `failedFeedRunIds` (`lib/threadActivity.ts:672-692`).
    static func failedRunIDs(_ feed: [ThreadFeedGroupedEntry], latestRun: ThreadFeedRun?) -> Set<String> {
        var failed = Set<String>()
        if let latestRun, latestRun.status == .failed { failed.insert(latestRun.runID) }
        for entry in feed {
            guard let group = entry.group else { continue }
            for activity in group.activities where activity.isSevereProviderError {
                if let runID = activity.runID { failed.insert(runID) }
            }
        }
        return failed
    }

    /// The fold key of an entry: its run, or the runless key of the prompt before it (`:740-750`).
    static func foldRunID(_ entry: ThreadFeedGroupedEntry, runlessKey: String?) -> String? {
        switch entry {
        case .message(let message):
            return message.item.role == .user ? nil : (message.runID ?? runlessKey)
        case .group(let group):
            return group.runID ?? runlessKey
        case .item(let item):
            return item.runID ?? runlessKey
        }
    }

    /// The last assistant message of each run, keyed by fold run (RN `terminalAssistantMessageIdByRun`).
    static func terminalAssistantMessageIDs(_ feed: [ThreadFeedGroupedEntry]) -> Set<String> {
        var byRun: [String: String] = [:]
        var runlessKey: String?
        for entry in feed {
            if let user = entry.userMessage {
                runlessKey = user.runID == nil ? "runless:\(user.id)" : nil
                continue
            }
            guard let message = entry.assistantMessage, let runID = foldRunID(entry, runlessKey: runlessKey) else {
                continue
            }
            byRun[runID] = message.id
        }
        return Set(byRun.values)
    }

    /// RN `deriveThreadFeedRunFolds` (`lib/threadActivity.ts:793-1023`).
    /// RN `TurnArtifactCards` (`turnArtifactCards.logic.ts:34-69`, `thread-feed/useThreadFeedRowLookups.ts:36-41`): the
    /// artifacts each run saved, from its completed tools and its messages, keyed by the run's last reply.
    static func turnArtifactsByTerminalMessage(_ feed: [ThreadFeedGroupedEntry]) -> [String: [ThreadFeedArtifactRef]] {
        var byRun: [String: [ThreadFeedArtifactRef]] = [:]
        var terminalByRun: [String: String] = [:]
        var runlessKey: String?
        func add(_ ref: ThreadFeedArtifactRef, to runID: String) {
            // RN collectFeedTurnArtifacts (turnArtifactCards.logic.ts:57-69): one chip per artifact, the highest version wins
            // and keeps the earlier title when it has none.
            var list = byRun[runID] ?? []
            if let artifactID = ref.artifactID, let index = list.firstIndex(where: { $0.artifactID == artifactID }) {
                let old = list[index]
                if (ref.version ?? 0) >= (old.version ?? 0) {
                    list[index] = ThreadFeedArtifactRef(
                        id: ref.id, artifactID: ref.artifactID, title: ref.title.isEmpty ? old.title : ref.title,
                        version: ref.version, pendingSourceItemID: ref.pendingSourceItemID
                    )
                }
            } else if !list.contains(where: { $0.artifactID == nil && $0.id == ref.id }) {
                list.append(ref)
            }
            byRun[runID] = list
        }
        for entry in feed {
            if let user = entry.userMessage {
                runlessKey = user.runID == nil ? "runless:\(user.id)" : nil
                continue
            }
            guard let runID = foldRunID(entry, runlessKey: runlessKey) else { continue }
            switch entry {
            case .message(let message):
                terminalByRun[runID] = message.id
                message.artifacts.forEach { add($0, to: runID) }
            case .group(let group):
                for activity in group.activities where activity.lifecycle == .completed {
                    if let ref = activity.savedArtifact { add(ref, to: runID) }
                }
            case .item:
                // HTML renders, sent messages and MCP apps save no artifact (RN reads only completed tools).
                continue
            }
        }
        var result: [String: [ThreadFeedArtifactRef]] = [:]
        for (runID, refs) in byRun {
            if let messageID = terminalByRun[runID] { result[messageID] = refs }
        }
        return result
    }

    static func derive(
        _ feed: [ThreadFeedGroupedEntry],
        latestRun: ThreadFeedRun?,
        runlessWorkActive: Bool,
        failedRunIDs feedFailedRunIDs: Set<String>,
        timingKnown: Bool
    ) -> [String: ThreadFeedRunFold] {
        struct RunGroup {
            var entries: [ThreadFeedGroupedEntry] = []
            var startBoundary: Date?
            var steerSegments: [(startIndex: Int, steer: ThreadFeedMessage)] = []
        }
        var terminalAssistantByRun: [String: String] = [:]
        var interruptedRunIDs = Set<String>()
        var failedRunIDs = feedFailedRunIDs
        var promptIndexByRun: [String: Int] = [:]
        for (index, entry) in feed.enumerated() {
            guard let user = entry.userMessage, user.intent != .steer, let runID = user.runID else { continue }
            if promptIndexByRun[runID] == nil { promptIndexByRun[runID] = index }
        }

        var order: [String] = []
        var groups: [String: RunGroup] = [:]
        var runlessKey: String?
        var responseKey: String?
        var pendingUserBoundary: Date?
        for (index, entry) in feed.enumerated() {
            if let user = entry.userMessage {
                if user.intent == .steer, let runID = user.runID, var steerGroup = groups[runID],
                   !steerGroup.entries.isEmpty {
                    // Back-to-back steers split once, after the last of them (`:834-840`).
                    if steerGroup.steerSegments.last?.startIndex == steerGroup.entries.count {
                        steerGroup.steerSegments.removeLast()
                    }
                    steerGroup.steerSegments.append((steerGroup.entries.count, user))
                    groups[runID] = steerGroup
                }
                pendingUserBoundary = user.createdAt
                runlessKey = user.runID == nil ? "runless:\(user.id)" : nil
                responseKey = user.runID ?? runlessKey
                continue
            }
            guard let ownRunID = foldRunID(entry, runlessKey: runlessKey) else { continue }
            // Resumed subagents keep their original turn position (`:848-852`).
            let runID: String
            if let responseKey, (promptIndexByRun[ownRunID] ?? -1) > index {
                runID = responseKey
            } else {
                runID = ownRunID
            }
            if groups[runID] == nil {
                groups[runID] = RunGroup(startBoundary: pendingUserBoundary)
                pendingUserBoundary = nil
                order.append(runID)
            }
            groups[runID]?.entries.append(entry)
            if entry.assistantMessage != nil { terminalAssistantByRun[runID] = entry.id }
            guard let group = entry.group else { continue }
            for activity in group.activities {
                if activity.kind == .runInterruptResult { interruptedRunIDs.insert(runID) }
                if runID == runlessKey, activity.isSevereProviderError { failedRunIDs.insert(runID) }
            }
        }

        let activeRunID = (latestRun?.isUnsettled == true) ? latestRun?.runID : nil
        var folds: [String: ThreadFeedRunFold] = [:]
        for runID in order {
            guard let group = groups[runID] else { continue }
            let streaming = group.entries.contains { $0.assistantMessage?.item.isStreaming == true }
            if runID == activeRunID || (runlessWorkActive && runID == runlessKey) || interruptedRunIDs.contains(runID)
                || failedRunIDs.contains(runID) || streaming {
                continue
            }
            let terminalID = terminalAssistantByRun[runID]
            let retainedIDs = retainedAnswerIDs(group.entries)
            let questionContext = answeredQuestionContextIDs(group.entries, steerStarts: group.steerSegments.map(\.startIndex))
            let visibleCompactionID = group.entries.last { $0.group?.isCompaction == true }?.id
            var hidden = Set<String>()
            for entry in group.entries {
                if entry.id == terminalID || retainedIDs.contains(entry.id) || questionContext.contains(entry.id)
                    || entry.id == visibleCompactionID {
                    continue
                }
                // HTML renders, sent messages and MCP apps stay visible (`lib/threadActivity.ts:900-905`).
                if case .item = entry { continue }
                if let activityGroup = entry.group, activityGroup.activities.contains(where: { activity in
                    activity.isProminent || activity.questionAnswer != nil || activity.kind == .notification
                        || activity.kind == .handoff || activity.subagent?.status.isActive == true
                }) {
                    continue
                }
                hidden.insert(entry.id)
            }
            func hidesWork(_ entries: [ThreadFeedGroupedEntry]) -> Bool {
                entries.contains { hidden.contains($0.id) && $0.group?.isCompaction != true }
            }
            guard hidesWork(group.entries), let first = group.entries.first, let last = group.entries.last else {
                continue
            }
            var duration: String?
            if timingKnown {
                if let latestRun, latestRun.runID == runID, let started = latestRun.startedAt,
                   let completed = latestRun.completedAt {
                    duration = ThreadWorkLogText.formatDuration(from: started, to: completed)
                } else {
                    let terminalEnd = group.entries.first { $0.id == terminalID }?.endedAt
                    let end = [terminalEnd, last.endedAt].compactMap { $0 }.max() ?? last.endedAt
                    duration = ThreadWorkLogText.formatDuration(from: group.startBoundary ?? first.createdAt, to: end)
                }
            }
            let interrupted = latestRun?.runID == runID
                && (latestRun?.status == .interrupted || latestRun?.status == .cancelled)
            let label: String
            if interrupted {
                label = ThreadWorkLogL10n.stopped(after: duration)
            } else {
                label = ThreadWorkLogL10n.worked(for: duration)
            }
            var segments: [(runID: String, entries: ArraySlice<ThreadFeedGroupedEntry>, label: String)] = []
            let firstSteer = group.steerSegments.first?.startIndex ?? group.entries.count
            segments.append((runID, group.entries[0..<firstSteer], label))
            for (offset, segment) in group.steerSegments.enumerated() {
                let end = offset + 1 < group.steerSegments.count
                    ? group.steerSegments[offset + 1].startIndex
                    : group.entries.count
                let entries = group.entries[segment.startIndex..<end]
                var segmentLabel = ThreadWorkLogL10n.continued(for: nil)
                if timingKnown {
                    let lastEnd = entries.map(\.endedAt).max() ?? segment.steer.createdAt
                    segmentLabel = ThreadWorkLogL10n.continued(
                        for: ThreadWorkLogText.formatDuration(from: segment.steer.createdAt, to: lastEnd)
                    )
                }
                segments.append((steerFoldRunID(runID, steerID: segment.steer.id), entries, segmentLabel))
            }
            for segment in segments {
                guard let firstHidden = segment.entries.first(where: { hidden.contains($0.id) }),
                      hidesWork(Array(segment.entries)) else { continue }
                let deferred = segment.entries.contains { entry in
                    entry.group?.activities.contains(where: \.deferredWork) == true
                }
                folds[firstHidden.id] = ThreadFeedRunFold(
                    runID: segment.runID,
                    createdAt: firstHidden.createdAt,
                    hiddenEntryIDs: Set(segment.entries.map(\.id).filter { hidden.contains($0) }),
                    label: segment.label,
                    deferredWork: deferred
                )
            }
        }
        // Deferred history outside any fold gets an "Earlier work" fold of its own (`:1005-1021`).
        let covered = Set(folds.values.flatMap(\.hiddenEntryIDs))
        for entry in feed {
            guard let group = entry.group, !covered.contains(group.id),
                  group.activities.contains(where: \.deferredWork) else { continue }
            folds[group.id] = ThreadFeedRunFold(
                runID: "deferred-work:\(group.id)",
                createdAt: group.createdAt,
                hiddenEntryIDs: [group.id],
                label: ThreadWorkLogL10n.earlierWork(),
                deferredWork: true
            )
        }
        return folds
    }

    /// RN `answeredQuestionContextIds` (`lib/threadActivity.ts:763-791`).
    /// RN `retainedAnswerIds` (`lib/threadActivity.toolCallVisibility.ts:76-94`): replies marked final, and finished
    /// substantive replies with no phase, stay shown when their turn folds.
    static func retainedAnswerIDs(_ entries: [ThreadFeedGroupedEntry]) -> Set<String> {
        var ids = Set<String>()
        for entry in entries {
            guard let message = entry.assistantMessage else { continue }
            if message.phase == .finalAnswer
                || (message.phase == nil && !message.item.isStreaming && isSubstantiveReply(message.item.body)) {
                ids.insert(message.id)
            }
        }
        return ids
    }

    /// RN `isSubstantiveAssistantReplyText` (`packages/shared/src/assistantReplyText.ts`): at least 260 characters once
    /// trimmed, or a line that starts a heading, fenced code, a table row, a list item or a numbered item.
    static func isSubstantiveReply(_ text: String) -> Bool {
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines.union(CharacterSet(charactersIn: "\u{FEFF}\u{85}")))
        if trimmed.unicodeScalars.count >= 260 { return true }
        for rawLine in trimmed.components(separatedBy: CharacterSet(charactersIn: "\r\n")) {
            let line = rawLine.drop { $0.isWhitespace || $0 == "\u{FEFF}" }
            if line.hasPrefix("#") || line.hasPrefix("\u{60}\u{60}\u{60}") || line.hasPrefix("|")
                || line.hasPrefix("- ") || line.hasPrefix("* ") || line.hasPrefix("+ ") {
                return true
            }
            let digits = line.prefix { $0.isASCII && $0.isNumber }
            if !digits.isEmpty, line.dropFirst(digits.count).hasPrefix(". ") { return true }
        }
        return false
    }

    static func answeredQuestionContextIDs(_ entries: [ThreadFeedGroupedEntry], steerStarts: [Int]) -> Set<String> {
        var kept = Set<String>()
        for (index, entry) in entries.enumerated() where entry.group?.asksAnsweredQuestion == true {
            let segmentStart = steerStarts.last { $0 <= index } ?? 0
            var previous = index - 1
            while previous >= segmentStart {
                let candidate = entries[previous]
                if candidate.group?.activities.contains(where: { $0.kind == .userInputRequest }) == true { break }
                if let message = candidate.assistantMessage, !message.item.isStreaming {
                    kept.insert(candidate.id)
                    break
                }
                previous -= 1
            }
        }
        return kept
    }
}

