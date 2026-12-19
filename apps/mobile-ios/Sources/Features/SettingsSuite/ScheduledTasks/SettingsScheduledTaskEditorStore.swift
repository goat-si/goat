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

    public init(
        environmentID: String,
        environmentLabel: String,
        task: GoatScheduledTask? = nil,
        projects: [GoatScheduledTaskProject] = [],
        timeZone: String? = nil,
        mobileRoutineCrud: Bool? = true,
        canWrite: Bool = true,
        availableEnvironments: [SettingsScheduledTaskEditorEnvironment] = []
    ) {
        self.environmentID = environmentID
        self.environmentLabel = environmentLabel
        self.task = task
        self.projects = projects
        self.timeZone = timeZone
        self.mobileRoutineCrud = mobileRoutineCrud
        self.canWrite = canWrite
        self.availableEnvironments = availableEnvironments
    }
}

public struct SettingsScheduledTaskEditorEnvironment: Identifiable, Equatable, Sendable {
    public var id: String
    public var label: String
    public var projects: [GoatScheduledTaskProject]
    public var timeZone: String?

    public init(id: String, label: String, projects: [GoatScheduledTaskProject] = [], timeZone: String? = nil) {
        self.id = id
        self.label = label
        self.projects = projects
        self.timeZone = timeZone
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

    public func clear() {
        session = nil
    }
}
