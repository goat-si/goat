import Foundation

/// Route parameters RN passes in memory (snapshots, filters, callbacks' inputs) that have no URL form.
/// The lane that owns a route may replace its bag with a typed payload; the route name stays.
public struct GoatRouteParams: Sendable, Hashable {
    public var values: [String: String]

    public init(_ values: [String: String] = [:]) {
        self.values = values
    }

    public static let none = GoatRouteParams()

    public subscript(key: String) -> String? {
        values[key]
    }
}

/// A thread on a machine. RN calls the machine `environmentId` (`Stack.tsx:615`, `THREAD_LINKING_PREFIX`).
public struct GoatThreadRef: Sendable, Hashable {
    public let environmentId: String
    public let threadId: String

    public init(environmentId: String, threadId: String) {
        self.environmentId = environmentId
        self.threadId = threadId
    }
}

/// RN `ThreadFiles` / `ThreadFile` params (`ThreadFilesRouteScreen.tsx:248-266`): the machine, and optionally the
/// thread, project and folder whose files to show. RN reads `machineId` when `environmentId` is absent (`:285`);
/// `fromRouteParams` applies that once, so the screen and its scope carry a single machine id.
public struct GoatFilesContext: Sendable, Hashable {
    public let environmentId: String
    public let threadId: String?
    public let projectId: String?
    public let cwd: String?
    public let projectName: String?

    public init(
        environmentId: String,
        threadId: String? = nil,
        projectId: String? = nil,
        cwd: String? = nil,
        projectName: String? = nil
    ) {
        self.environmentId = environmentId
        self.threadId = threadId
        self.projectId = projectId
        self.cwd = cwd
        self.projectName = projectName
    }

    /// A thread's files.
    public init(_ ref: GoatThreadRef) {
        self.init(environmentId: ref.environmentId, threadId: ref.threadId)
    }

    /// RN's route params: `environmentId ?? machineId` is the machine, and a blank param counts as absent
    /// (`firstRouteParam`, `ThreadFilesRouteScreen.tsx:87-90,285-289`). Nil when no machine is named.
    public static func fromRouteParams(
        environmentId: String?,
        machineId: String? = nil,
        threadId: String? = nil,
        projectId: String? = nil,
        cwd: String? = nil,
        projectName: String? = nil
    ) -> GoatFilesContext? {
        func present(_ value: String?) -> String? {
            guard let value, !value.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { return nil }
            return value
        }
        guard let machine = present(environmentId) ?? present(machineId) else { return nil }
        return GoatFilesContext(
            environmentId: machine,
            threadId: present(threadId),
            projectId: present(projectId),
            cwd: present(cwd),
            projectName: present(projectName)
        )
    }

    public var thread: GoatThreadRef? {
        threadId.map { GoatThreadRef(environmentId: environmentId, threadId: $0) }
    }

    /// RN line param: a positive integer, anything else is no target (`normalizeRouteLine`, `:100-106`).
    public static func normalizedLine(_ value: String?) -> Int? {
        guard let value, let line = Int(value), line > 0 else { return nil }
        return line
    }
}

/// RN `GitConfirm`'s `confirmAction` (`GitConfirmSheet.tsx:31,66`, sent by `ThreadGitControls.tsx:279-283`).
public enum GoatGitConfirmAction: String, Sendable, Hashable, CaseIterable {
    case push
    case createPR = "create_pr"
    case commitPush = "commit_push"
    case commitPushPR = "commit_push_pr"
}

/// What a pushed ThreadTerminal opens.
public enum GoatTerminalTarget: Sendable, Hashable {
    case new
    case existing(terminalId: String)
    case projectScript(scriptId: String)
}

/// RN `Thread` params: an existing thread, or a new-thread draft (`{ draft: {...} }`,
/// `AdaptiveWorkspaceLayout.tsx:547-566`).
public enum GoatThreadTarget: Sendable, Hashable {
    case existing(GoatThreadRef)
    case draft(GoatThreadDraft)
}

/// RN draft params (`newTaskDestination` / `noProjectStartLocation`). Unset fields let the draft screen
/// choose its defaults.
public struct GoatThreadDraft: Sendable, Hashable {
    public var requestId: String
    public var environmentId: String?
    public var projectId: String?
    public var defaultMachine: Bool
    /// Other draft params a link carries (`draftId`, ...), kept as RN keeps the whole draft object.
    public var extras: [String: String]

    public init(
        requestId: String = UUID().uuidString,
        environmentId: String? = nil,
        projectId: String? = nil,
        defaultMachine: Bool = true,
        extras: [String: String] = [:]
    ) {
        self.requestId = requestId
        self.environmentId = environmentId
        self.projectId = projectId
        self.defaultMachine = defaultMachine
        self.extras = extras
    }
}

/// One case per React Navigation root route (`GoatRouteName`), with the params RN routes carry.
/// Params that RN reads from the link path are typed; params RN only passes in memory ride in
/// `GoatRouteParams` until the owning lane types them.
public enum GoatRoute: Sendable, Hashable {
    case artifactViewer(GoatRouteParams)
    case mediaStudio(environmentId: String)
    case notes
    case note(environmentId: String, path: String)
    case noteConflict(GoatRouteParams)
    case noteStartWork(GoatRouteParams)
    case decisions
    case pullRequests
    case pullRequest(
        environmentId: String,
        projectId: String,
        repository: String,
        number: Int,
        host: String? = nil,
        threadId: String? = nil,
        navigationUrl: String? = nil
    )
    case pullRequestGuideStop(GoatPullRequestGuideStopParams)
    case pullRequestFile(GoatPullRequestFileParams)
    case pullRequestFiles(GoatPullRequestDiffParams)
    case pullRequestReviewers(GoatPullRequestTarget)
    case pullRequestLabels(GoatPullRequestTarget)
    case pullRequestFilterSearch(GoatPullRequestFilterSearchParams)
    case pullRequestDiscussion(GoatPullRequestDiscussionParams)
    case pullRequestInlineComment(GoatPullRequestInlineCommentParams)
    case pullRequestReview(GoatPullRequestReviewParams)
    case pullRequestEdit(GoatPullRequestEditParams)
    /// One issue on a forge, read through a project on that machine. `navigationURL` is the web page the link named.
    case issueDetail(
        environmentID: String, projectID: String, host: String, repository: String, number: Int, navigationURL: String? = nil,
        threadID: String? = nil
    )
    /// RN `GoatBot` params: a member bot's `botId` and the roster's environment (`BotsTabScreen.tsx:500-509`);
    /// both empty for GOAT itself.
    case goatBot(botId: String? = nil, rosterEnvironmentId: String? = nil)
    case thread(GoatThreadTarget)
    case newTaskProject(defaultMachine: Bool)
    case newTaskEnvironment
    case newTaskBranch
    case addProject
    case addProjectRepository(GoatRouteParams)
    case addProjectDestination(GoatRouteParams)
    case addProjectLocal(GoatRouteParams)
    case addProjectNew(GoatRouteParams)
    case newTaskFiles
    case newTaskFile(path: String)
    case newTaskAttachment(attachmentId: String)
    case newTaskThreadSettings
    case newTaskModelPicker
    /// RN pushes ThreadTerminal for an existing terminal, a new one, or a project script
    /// (`Stack.tsx:893-896`); `terminal` names which one.
    case threadTerminal(GoatThreadRef, terminal: GoatTerminalTarget = .new)
    case threadInspectorFullscreen(GoatThreadRef)
    case threadDevicePreview(GoatThreadRef)
    case threadBrowserPreview(GoatThreadRef)
    case threadReview(GoatThreadRef)
    case threadReviewComment(GoatThreadRef)
    /// RN ProjectFiles: the Files tree of a project's folder (`Stack.tsx:942-949`, pushed by `LibraryTabScreen.tsx:560-565`).
    case projectFiles(environmentId: String, projectId: String, cwd: String? = nil, projectName: String? = nil)
    case threadFiles(GoatFilesContext)
    case threadFile(GoatFilesContext, path: String, line: Int? = nil)
    case threadMcpApp(GoatThreadRef, itemId: String)
    case threadAttachment(GoatThreadRef, attachmentId: String)
    case threadSettingsSheet(GoatThreadRef)
    case threadModelPicker(GoatThreadRef)
    case threadQueue(GoatThreadRef)
    case threadBackgroundWork(GoatThreadRef)
    case threadAgents(GoatThreadRef)
    case gitOverview(GoatThreadRef)
    case threadPullRequests(GoatThreadRef)
    case gitCommit(GoatThreadRef)
    case gitBranches(GoatThreadRef)
    case gitConfirm(GoatThreadRef, confirmAction: GoatGitConfirmAction? = nil)
    case settings
    case settingsEnvironmentDetail(environmentId: String)
    case settingsOpenSourceLicense(entryKey: String)
    /// Every other Settings page: they take no link params (`Stack.tsx:288-516`). Construct with
    /// `GoatRoute.settingsPageRoute(_:)`, which rejects names that need params or are not Settings pages.
    case settingsPage(GoatRouteName, GoatRouteParams)
    case settingsLegal
    case connections
    /// RN `ConnectionsNew` and `Pair` (`Stack.tsx:1084-1107`): the pairing form as a sheet, with its route params.
    case connectionsNew(GoatRouteParams)
    case pair(GoatRouteParams)

    /// The RN route name, which keys the presentation table and the destination registry.
    public var name: GoatRouteName {
        switch self {
        case .artifactViewer: return .artifactViewer
        case .mediaStudio: return .mediaStudio
        case .notes: return .notes
        case .note: return .note
        case .noteConflict: return .noteConflict
        case .noteStartWork: return .noteStartWork
        case .decisions: return .decisions
        case .pullRequests: return .pullRequests
        case .pullRequest: return .pullRequest
        case .pullRequestGuideStop: return .pullRequestGuideStop
        case .pullRequestFile: return .pullRequestFile
        case .pullRequestFiles: return .pullRequestFiles
        case .pullRequestReviewers: return .pullRequestReviewers
        case .pullRequestLabels: return .pullRequestLabels
        case .pullRequestFilterSearch: return .pullRequestFilterSearch
        case .pullRequestDiscussion: return .pullRequestDiscussion
        case .pullRequestInlineComment: return .pullRequestInlineComment
        case .pullRequestReview: return .pullRequestReview
        case .pullRequestEdit: return .pullRequestEdit
        case .issueDetail: return .issueDetail
        case .goatBot: return .goatBot
        case .thread: return .thread
        case .newTaskProject: return .newTaskProject
        case .newTaskEnvironment: return .newTaskEnvironment
        case .newTaskBranch: return .newTaskBranch
        case .addProject: return .addProject
        case .addProjectRepository: return .addProjectRepository
        case .addProjectDestination: return .addProjectDestination
        case .addProjectLocal: return .addProjectLocal
        case .addProjectNew: return .addProjectNew
        case .newTaskFiles: return .newTaskFiles
        case .newTaskFile: return .newTaskFile
        case .newTaskAttachment: return .newTaskAttachment
        case .newTaskThreadSettings: return .newTaskThreadSettings
        case .newTaskModelPicker: return .newTaskModelPicker
        case .threadTerminal: return .threadTerminal
        case .threadInspectorFullscreen: return .threadInspectorFullscreen
        case .threadDevicePreview: return .threadDevicePreview
        case .threadBrowserPreview: return .threadBrowserPreview
        case .threadReview: return .threadReview
        case .threadReviewComment: return .threadReviewComment
        case .projectFiles: return .projectFiles
        case .threadFiles: return .threadFiles
        case .threadFile: return .threadFile
        case .threadMcpApp: return .threadMcpApp
        case .threadAttachment: return .threadAttachment
        case .threadSettingsSheet: return .threadSettingsSheet
        case .threadModelPicker: return .threadModelPicker
        case .threadQueue: return .threadQueue
        case .threadBackgroundWork: return .threadBackgroundWork
        case .threadAgents: return .threadAgents
        case .gitOverview: return .gitOverview
        case .threadPullRequests: return .threadPullRequests
        case .gitCommit: return .gitCommit
        case .gitBranches: return .gitBranches
        case .gitConfirm: return .gitConfirm
        case .settings: return .settings
        case .settingsEnvironmentDetail: return .settingsEnvironmentDetail
        case .settingsOpenSourceLicense: return .settingsOpenSourceLicense
        case .settingsPage(let name, _): return name
        case .settingsLegal: return .settingsLegal
        case .connections: return .connections
        case .connectionsNew: return .connectionsNew
        case .pair: return .pair
        }
    }

    public var presentation: GoatRoutePresentation { name.presentation }

    public var title: String? { name.title }

    /// The Settings pages without typed params. Returns `nil` for any other name.
    public static func settingsPageRoute(_ name: GoatRouteName, _ params: GoatRouteParams = .none) -> GoatRoute? {
        guard name.isSettingsPage,
              name != .settingsEnvironmentDetail,
              name != .settingsOpenSourceLicense else { return nil }
        return .settingsPage(name, params)
    }

    /// The thread this route belongs to, when it is a thread or one of its tools.
    public var threadRef: GoatThreadRef? {
        switch self {
        case .thread(.existing(let ref)): return ref
        case .threadTerminal(let ref, _), .threadInspectorFullscreen(let ref), .threadDevicePreview(let ref),
             .threadBrowserPreview(let ref), .threadReview(let ref), .threadReviewComment(let ref),
             .threadMcpApp(let ref, _),
             .threadAttachment(let ref, _), .threadSettingsSheet(let ref), .threadModelPicker(let ref),
             .threadQueue(let ref), .threadBackgroundWork(let ref), .threadAgents(let ref),
             .gitOverview(let ref), .threadPullRequests(let ref), .gitCommit(let ref),
             .gitBranches(let ref), .gitConfirm(let ref, _):
            return ref
        case .threadFiles(let context), .threadFile(let context, _, _):
            return context.thread
        default:
            return nil
        }
    }
}
