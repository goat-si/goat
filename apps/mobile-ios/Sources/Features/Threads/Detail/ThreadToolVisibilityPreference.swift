import Foundation

/// Applies Settings > Threads > Tool calls to the feed (RN `lib/threadActivity.toolCallVisibility.ts`).
enum ThreadToolVisibilityPreference {
    /// The saved choice. A view that reads it redraws when Settings changes it.
    static var current: SettingsToolCallVisibility { GoatReadingPreferences.shared.toolCallVisibility }

    /// The feed's rows with the hidden work left out. A turn's artifact and thread cards still count hidden tools, as RN
    /// builds them from the whole feed (`thread-feed/useThreadFeedRowLookups.ts:43-47`).
    static func rows(
        for resolved: ThreadFeedSourceResolver.Resolved,
        disclosure: ThreadFeedDisclosure,
        visibility: SettingsToolCallVisibility,
        revealedMessageID: String? = nil
    ) -> [ThreadFeedRow] {
        var disclosure = disclosure
        disclosure.foldsRuns = visibility != .zen
        func present(_ source: ThreadFeedSource) -> [ThreadFeedRow] {
            ThreadFeedPresenter.rows(for: source, disclosure: disclosure, timingKnown: resolved.timingKnown)
        }
        let shown = filter(resolved.source, visibility: visibility, revealedMessageID: revealedMessageID)
        guard shown.entries.count != resolved.source.entries.count else { return present(resolved.source) }
        let preview = visibility == .zen ? liveAnswerPreview(resolved.source) : nil
        var wholeFeed: [String: ThreadFeedMessageRow] = [:]
        for case .message(let row) in present(resolved.source) { wholeFeed[row.id] = row }
        return present(shown).map { row in
            if case .thinking(let id, "Thinking") = row, let preview { return .thinking(id: id, label: preview) }
            guard case .message(var message) = row, message.showsAssistantMeta, let whole = wholeFeed[message.id] else {
                return row
            }
            message.artifacts = whole.artifacts
            message.turnThreadCards = whole.turnThreadCards
            return .message(message)
        }
    }

    /// RN `liveAnswerPreview`: in Zen the live row reads the latest line the agent wrote or thought in the open response.
    static func liveAnswerPreview(_ source: ThreadFeedSource) -> String? {
        for entry in turnEntries(source).reversed() {
            let text: String?
            switch entry {
            case .message(let message) where message.item.role == .user && message.intent != .steer: return nil
            case .activity(let activity) where activity.kind == .notification: return nil
            case .message(let message): text = message.item.role == .assistant ? message.item.body : nil
            case .activity(let activity): text = activity.kind == .reasoning ? activity.detail : nil
            case .item: text = nil
            }
            let line = ThreadWorkLogText.compact(ThreadWorkLogText.liveThoughtLine(text ?? ""))
            if !line.isEmpty { return line }
        }
        return nil
    }

    private static let liveLabelScanLimit = 2_000

    /// The live row's text. In Zen it follows the reply being streamed, which the feed's rows do not hold yet; the text is
    /// read only then, so other settings do not redraw the row for every token.
    static func liveLabel(_ label: String, streaming text: @autoclosure () -> String) -> String {
        guard current == .zen, !label.hasPrefix("Waiting on ") else { return label }
        // The line is the first sentence, so a long reply is not scanned again for every token.
        let line = ThreadWorkLogText.compact(ThreadWorkLogText.liveThoughtLine(String(text().prefix(liveLabelScanLimit))))
        return line.isEmpty ? label : line
    }

    /// `revealedMessageID` is a reply the reader opened from a search, which Zen then shows.
    static func filter(
        _ source: ThreadFeedSource, visibility: SettingsToolCallVisibility, revealedMessageID: String? = nil
    ) -> ThreadFeedSource {
        guard visibility != .showAll else { return source }
        var answers = visibility == .zen ? zenAnswerIDs(source) : []
        if let revealedMessageID { answers.insert(revealedMessageID) }
        return ThreadFeedSource(
            entries: source.entries.filter { entry in
                switch entry {
                case .activity(let activity): !hides(activity, visibility: visibility)
                case .message(let message):
                    visibility != .zen || message.item.role != .assistant || answers.contains(message.id)
                case .item: true
                }
            },
            latestRun: source.latestRun,
            activeWorkStartedAt: source.activeWorkStartedAt,
            runlessWorkActive: source.runlessWorkActive
        )
    }

    /// RN `workEntryHiddenByToolCallVisibility` (`packages/client-runtime/src/work-log/presentation.ts:447-462`) and
    /// `zenKeepsActivity`.
    static func hides(_ activity: ThreadFeedActivity, visibility: SettingsToolCallVisibility) -> Bool {
        // The marker for omitted history is no tool call: opening its fold loads that history.
        if activity.deferredWork { return false }
        if visibility == .zen {
            let kept = activity.isProminent || activity.questionAnswer != nil || activity.kind == .compaction
                || activity.kind == .handoff || activity.kind == .notification
                || (activity.kind == .error && activity.lifecycle != .completed)
            return !kept
        }
        switch activity.kind {
        case .commandExecution, .fileChange, .fileSearch, .webSearch, .dynamicTool:
            return visibility == .hideAll
                || (visibility == .hideSuccessful && activity.lifecycle == .completed && !activity.indicatesFailure)
        default:
            return false
        }
    }

    /// The entries without messages still waiting to be sent, which belong to no turn (`ThreadQueuedMessages.swift`).
    private static func turnEntries(_ source: ThreadFeedSource) -> [ThreadFeedSourceEntry] {
        source.entries.filter { entry in
            if case .message(let message) = entry, case .queued = message.item.localTime { false } else { true }
        }
    }

    /// RN `zenAnswerMessageIds`: each response's last reply once the response ends, replies marked final, finished
    /// substantive replies, and the answer to a steer.
    static func zenAnswerIDs(_ source: ThreadFeedSource) -> Set<String> {
        let run = source.latestRun
        let answering = source.activeWorkStartedAt != nil && run?.status != .preparing && run?.turnEnded != true
        let answeringRunID = answering && run?.isUnsettled == true ? run?.runID : nil
        let entries = turnEntries(source)
        var kept = ThreadFeedRunFolds.retainedAnswerIDs(entries.compactMap { entry in
            if case .message(let message) = entry { .message(message) } else { nil }
        })
        var replies: [(message: ThreadFeedMessage, index: Int)] = []
        var lastReplyByResponse: [String: String] = [:]
        var userMessages = 0
        var awaitingReply = false
        var candidate: String?
        var answeringFrom = answering ? 0 : entries.count
        for (index, entry) in entries.enumerated() {
            var reply: ThreadFeedMessage?
            var startsResponse = false
            switch entry {
            case .activity(let activity):
                if activity.kind == .reasoning { continue }
                startsResponse = activity.kind == .notification
            case .message(let message):
                if message.item.role == .assistant { reply = message }
                if message.item.role == .user {
                    startsResponse = message.intent != .steer
                    userMessages += 1
                    awaitingReply = message.intent == .steer
                }
            case .item:
                break
            }
            // A steer's answer counts once another reply follows it directly.
            if let candidate, reply != nil { kept.insert(candidate) }
            candidate = nil
            if answering, startsResponse { answeringFrom = index + 1 }
            guard let reply else { continue }
            replies.append((reply, index))
            lastReplyByResponse[reply.runID ?? "runless:\(userMessages)"] = reply.id
            if awaitingReply {
                candidate = reply.id
                awaitingReply = false
            }
        }
        let last = Set(lastReplyByResponse.values)
        return Set(replies.filter { message, index in
            kept.contains(message.id) || (last.contains(message.id) && index < answeringFrom
                && (answeringRunID == nil || message.runID != answeringRunID))
        }.map(\.message.id))
    }
}
