import Foundation
import Observation

/// Holds the active editor handoff between Settings > Scheduled tasks and `SettingsScheduledTaskNew` /
/// `SettingsScheduledTaskEdit` (RN `scheduled-task-editor-state.ts` `scheduledTaskEditorSessionAtom`).
public struct SettingsScheduledTaskEditorSession: Equatable {
    public var environmentID: String
    public var environmentLabel: String
    public var task: GoatScheduledTask?
    public var projects: [GoatScheduledTaskProject]
    public var timeZone: String?
    public var mobileRoutineCrud: Bool?
    public var canWrite: Bool
    public var availableEnvironments: [SettingsScheduledTaskEditorEnvironment]
    public var bots: [GoatScheduledTaskBot]
    public var conversations: [GoatScheduledTaskConversation]

    public init(
        environmentID: String,
        environmentLabel: String,
        task: GoatScheduledTask? = nil,
        projects: [GoatScheduledTaskProject] = [],
        timeZone: String? = nil,
        mobileRoutineCrud: Bool? = true,
        canWrite: Bool = true,
        availableEnvironments: [SettingsScheduledTaskEditorEnvironment] = [],
        bots: [GoatScheduledTaskBot] = [],
        conversations: [GoatScheduledTaskConversation] = []
    ) {
        self.environmentID = environmentID
        self.environmentLabel = environmentLabel
        self.task = task
        self.projects = projects
        self.timeZone = timeZone
        self.mobileRoutineCrud = mobileRoutineCrud
        self.canWrite = canWrite
        self.availableEnvironments = availableEnvironments
        self.bots = bots
        self.conversations = conversations
    }
}

public struct SettingsScheduledTaskEditorEnvironment: Identifiable, Equatable, Sendable {
    public var id: String
    public var label: String
    public var projects: [GoatScheduledTaskProject]
    public var timeZone: String?
    public var bots: [GoatScheduledTaskBot]
    public var conversations: [GoatScheduledTaskConversation]

    public init(
        id: String, label: String, projects: [GoatScheduledTaskProject] = [], timeZone: String? = nil,
        bots: [GoatScheduledTaskBot] = [], conversations: [GoatScheduledTaskConversation] = []
    ) {
        self.id = id
        self.label = label
        self.projects = projects
        self.timeZone = timeZone
        self.bots = bots
        self.conversations = conversations
    }
}

@MainActor @Observable
public final class SettingsScheduledTaskEditorStore {
    public var session: SettingsScheduledTaskEditorSession?
    @ObservationIgnored public var onDidMutate: (@MainActor (String) async -> Void)?

    public init() {}

    public func start(_ session: SettingsScheduledTaskEditorSession, onDidMutate: (@MainActor (String) async -> Void)? = nil) {
        self.session = session
        self.onDidMutate = onDidMutate
    }

    /// Consumes a pending handoff session matching the requested editor mode and clears the store so a later
    /// deep-linked route can never reuse stale capability, projects, or mutation callbacks.
    public func consume(matchingEdit isEdit: Bool) -> (
        session: SettingsScheduledTaskEditorSession,
        onDidMutate: (@MainActor (String) async -> Void)?
    )? {
        guard let pending = session else { return nil }
        guard (pending.task != nil) == isEdit else {
            if !isEdit { clear() }
            return nil
        }
        let callback = onDidMutate
        clear()
        return (pending, callback)
    }

    public func clear() {
        session = nil
        onDidMutate = nil
    }
}
