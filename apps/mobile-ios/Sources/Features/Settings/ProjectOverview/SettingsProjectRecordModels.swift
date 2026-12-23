import Foundation

/// The model a project's new threads start with (`ModelSelection`, crates/goat2-contracts/src/project.rs).
public struct SettingsProjectModelSelection: Equatable, Sendable {
    public var instanceID: String
    public var model: String
    /// The options array as the host wrote it. Picking another model drops it.
    public var optionsJSON: String?

    public init(instanceID: String, model: String, optionsJSON: String? = nil) {
        self.instanceID = instanceID
        self.model = model
        self.optionsJSON = optionsJSON
    }
}

/// One project action with every field of the host's `ProjectScript`. `preservedJSON` is the row as the host wrote it, so
/// saving the list never drops a field this app does not show.
public struct SettingsProjectScriptRecord: Identifiable, Equatable, Sendable {
    public var id: String
    public var name: String
    public var command: String
    public var icon = "play"
    public var runOnWorktreeCreate = false
    public var runOnSettle = false
    public var stopOnSettle = false
    public var runAsCheck = false
    public var checkInSharedCheckout = false
    /// `async`: false makes the agent wait for the setup action.
    public var runAsync: Bool?
    public var previewURL: String?
    public var autoOpenPreview = false
    var preservedJSON: String?

    public init(id: String, name: String, command: String) {
        self.id = id
        self.name = name
        self.command = command
    }

    /// The row the read-only list draws.
    public var action: SettingsProjectActionScript {
        SettingsProjectActionScript(
            id: id, name: name, command: command, icon: icon,
            runOnWorktreeCreate: runOnWorktreeCreate, runOnSettle: runOnSettle, runAsCheck: runAsCheck
        )
    }
}

/// One folder of a task folder project (`TaskFolderMember`, crates/goat2-contracts/src/project_task_folder.rs).
public struct SettingsProjectMemberRoot: Identifiable, Equatable, Sendable {
    public var id: String
    public var path: String
    public var label: String
    public var isGit: Bool
    public var isPrimary: Bool
    var preservedJSON: String?

    public init(id: String, path: String, label: String, isGit: Bool = false, isPrimary: Bool = false) {
        self.id = id
        self.path = path
        self.label = label
        self.isGit = isGit
        self.isPrimary = isPrimary
    }
}

/// A project's chosen icon (`KnownProjectIcon`). `other` is one a newer computer wrote; it is shown as the plain folder.
public enum SettingsProjectIcon: Equatable, Sendable {
    case monogram(text: String, color: String)
    case emoji(String)
    case symbol(name: String, color: String)
    case other
}

/// The editable fields of one project as its computer stores them.
public struct SettingsProjectRecord: Equatable, Sendable {
    public var projectID: String
    public var title: String
    public var workspaceRoot: String
    public var defaultModel: SettingsProjectModelSelection?
    public var threadEnvMode: ProjectThreadEnvMode
    public var autoPull: Bool
    public var repositoryActionsEnabled: Bool?
    public var icon: SettingsProjectIcon?
    public var scripts: [SettingsProjectScriptRecord]
    public var memberRoots: [SettingsProjectMemberRoot]

    public init(
        projectID: String, title: String, workspaceRoot: String, defaultModel: SettingsProjectModelSelection? = nil,
        threadEnvMode: ProjectThreadEnvMode = .inherit, autoPull: Bool = false, repositoryActionsEnabled: Bool? = nil,
        icon: SettingsProjectIcon? = nil, scripts: [SettingsProjectScriptRecord] = [], memberRoots: [SettingsProjectMemberRoot] = []
    ) {
        self.projectID = projectID
        self.title = title
        self.workspaceRoot = workspaceRoot
        self.defaultModel = defaultModel
        self.threadEnvMode = threadEnvMode
        self.autoPull = autoPull
        self.repositoryActionsEnabled = repositoryActionsEnabled
        self.icon = icon
        self.scripts = scripts
        self.memberRoots = memberRoots
    }
}

/// One `update_project` edit. Every field left out stays as the computer has it.
public enum SettingsProjectPatch: Equatable, Sendable {
    case defaultModel(SettingsProjectModelSelection?)
    case threadEnvMode(ProjectThreadEnvMode)
    case autoPull(Bool)
    case icon(SettingsProjectIcon?)
    case scripts([SettingsProjectScriptRecord])
    case memberRoots([SettingsProjectMemberRoot])
    /// Moving a task folder's own folder needs its folders in the same edit.
    case workspaceRoot(String, memberRoots: [SettingsProjectMemberRoot])

    /// Script and folder edits choose what this computer runs, so the host asks for settings:write as well
    /// (crates/goat2-host-ws/src/ws/phone_policy.rs, PROJECT_SCRIPT_EDIT_SCOPES).
    var needsSettingsWrite: Bool {
        switch self {
        case .scripts, .memberRoots: true
        case .workspaceRoot(_, let roots): !roots.isEmpty
        case .defaultModel, .threadEnvMode, .autoPull, .icon: false
        }
    }
}
