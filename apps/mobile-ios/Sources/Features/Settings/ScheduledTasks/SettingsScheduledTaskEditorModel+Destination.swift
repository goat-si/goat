import Foundation

/// Where the routine's runs go: a bot's chat, a new thread each run, one conversation, or one thread with a fresh session.
extension SettingsScheduledTaskEditorModel {
    /// A webhook routine is set up on the computer, and GOAT Bot's own routine always posts in its chat.
    public var showsDestination: Bool { !isWebhookReadOnly && !isGoatBotRoutine }

    /// The bot of the routine. On a saved routine it is the bot whose chat the routine posts into.
    public var bot: GoatScheduledTaskBot? {
        guard let thread = isEditing ? baselineTask?.threadID : draft.botThreadID else { return nil }
        return bots.first { $0.threadID == thread }
    }

    /// The host keeps binding and unbinding a saved routine on the computer (phone_policy.rs), so an edit here can only
    /// switch between keeping the session and starting a fresh one.
    public func canSelect(_ mode: GoatScheduledTaskThreadMode) -> Bool {
        guard showsDestination else { return false }
        let bound = isEditing ? baselineTask?.threadID != nil : draft.botThreadID != nil
        return switch mode {
        case .freshSession: true
        case .newThread: !bound
        case .sameConversation: bound || (!isEditing && !projectConversations.isEmpty)
        }
    }

    public func selectThreadMode(_ mode: GoatScheduledTaskThreadMode) {
        guard canSelect(mode), mode != draft.threadMode else { return }
        draft.threadMode = mode
        if mode != .sameConversation { draft.conversationID = nil }
        dropImportantUpdatesWithoutAThread()
    }

    /// Nil takes the routine from its bot. Only a new routine can choose one.
    public func selectBot(_ threadID: String?) {
        guard !isEditing, threadID != draft.botThreadID else { return }
        if let threadID {
            guard bots.contains(where: { $0.threadID == threadID }) else { return }
            draft.botThreadID = threadID
            draft.conversationID = nil
            if draft.threadMode == .newThread { draft.threadMode = .sameConversation }
        } else {
            draft.botThreadID = nil
            if draft.threadMode == .sameConversation { draft.threadMode = .newThread }
            dropImportantUpdatesWithoutAThread()
        }
    }

    public var projectConversations: [GoatScheduledTaskConversation] {
        conversations.filter { $0.projectID == draft.projectID }
    }

    /// The thread a new routine is bound to.
    var boundThreadID: String? {
        draft.botThreadID ?? (draft.threadMode == .sameConversation ? draft.conversationID : nil)
    }

    var needsConversation: Bool { !isEditing && draft.threadMode == .sameConversation && boundThreadID == nil }

    /// The host refuses important updates for a routine without a thread that stays (scheduled_tasks/edit.rs).
    private func dropImportantUpdatesWithoutAThread() {
        guard draft.threadMode == .newThread,
              draft.notificationPolicy == GoatScheduledTaskNotificationPolicy.importantUpdates.rawValue else { return }
        draft.notificationPolicy = GoatScheduledTaskNotificationPolicy.allRuns.rawValue
    }
}
