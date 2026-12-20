import Foundation

/// A sheet detent as RN declares it in `sheetAllowedDetents`. RN's `formSheetDetents(x)` is `[x, 1]` on iOS
/// (`native/sheet-surface.ts:8-11`), so `1` maps to `.large`.
public enum GoatSheetDetent: Sendable, Hashable {
    case fraction(Double)
    case large
    /// RN `sheetAllowedDetents: "fitToContents"`.
    case fitToContents
}

/// How RN presents a root-stack route on iOS (`presentation` in `Stack.tsx`; `card` when unset).
public enum GoatRoutePresentation: Sendable, Hashable {
    /// Pushed on the current stack (RN `card`).
    case card
    /// RN `formSheet` with its detents and grabber.
    case formSheet(detents: [GoatSheetDetent], grabberVisible: Bool)
    /// RN `fullScreenModal`.
    case fullScreenModal

    public var isModal: Bool {
        self != .card
    }

    /// RN `formSheetDetents(initial)` on iOS: the initial detent plus full height.
    static func rnFormSheet(_ initial: Double) -> GoatRoutePresentation {
        .formSheet(detents: [.fraction(initial), .large], grabberVisible: true)
    }
}

extension GoatRouteName {
    /// The iOS presentation of each route, copied from `Stack.tsx` (iOS branch of every platform switch).
    public var presentation: GoatRoutePresentation {
        switch self {
        case .noteStartWork: return .rnFormSheet(0.92) // Stack.tsx:697-706
        case .pullRequestFiles: return .rnFormSheet(0.6) // Stack.tsx:733-742
        case .pullRequestReviewers, .pullRequestLabels, .pullRequestFilterSearch,
             .pullRequestInlineComment, .pullRequestReview, .pullRequestEdit:
            return .rnFormSheet(0.75) // Stack.tsx:743-813
        case .newTaskThreadSettings, .threadSettingsSheet:
            // THREAD_TRAITS_SHEET_OPTIONS, Stack.tsx:266-274
            return .formSheet(detents: [.fitToContents], grabberVisible: true)
        case .newTaskModelPicker, .threadModelPicker, .settingsScheduledTaskModel:
            // THREAD_SETTINGS_SHEET_OPTIONS (sheetAllowedDetents [1]), Stack.tsx:259-284, 456-467
            return .formSheet(detents: [.large], grabberVisible: true)
        case .threadReviewComment: return .rnFormSheet(0.55) // Stack.tsx:930-941
        case .threadQueue: return .formSheet(detents: [.fraction(0.65), .large], grabberVisible: true) // Stack.tsx:984-993
        case .threadBackgroundWork, .threadAgents:
            return .formSheet(detents: [.fraction(0.5), .large], grabberVisible: true) // Stack.tsx:994-1011
        case .gitOverview, .threadPullRequests, .gitBranches: return .rnFormSheet(0.55) // Stack.tsx:1012-1051
        case .gitCommit: return .rnFormSheet(0.8) // Stack.tsx:1032-1041
        case .gitConfirm, .connections:
            // Stack.tsx:1052-1060, 1070-1083
            return .formSheet(detents: [.fraction(0.55), .fraction(0.7)], grabberVisible: true)
        case .connectionsNew, .pair: return .rnFormSheet(0.72) // Stack.tsx:1085-1110
        case .threadInspectorFullscreen, .threadDevicePreview, .threadBrowserPreview, .threadMcpApp, .settingsLegal:
            // Stack.tsx:896-926, 962-972; LEGAL_DOCUMENT_HEADER_OPTIONS Stack.tsx:250-256
            return .fullScreenModal
        default:
            return .card
        }
    }

    /// The header title RN sets in the route's options, or `nil` when the screen titles itself.
    public var title: String? {
        switch self {
        case .artifactViewer: return "Artifact"
        case .mediaStudio: return "Media"
        case .notes: return "Notes"
        case .note: return "Note"
        case .noteConflict: return "Compare versions"
        case .noteStartWork: return "Start work"
        case .decisions: return "Decisions"
        case .pullRequests: return "Pull requests"
        case .goatBot: return "GOAT Bot"
        case .newTaskProject: return "Choose project"
        case .newTaskEnvironment: return "Environment"
        case .newTaskBranch: return "Branch"
        case .addProject: return "Add project"
        case .newTaskModelPicker, .threadModelPicker: return "Models"
        case .projectFiles, .threadFiles: return "Files"
        case .settings: return "Settings"
        case .settingsEnvironments: return "Environments"
        case .settingsEnvironmentDetail: return "Environment"
        case .settingsEnvironmentNewThreads: return "New threads"
        case .settingsEnvironmentSourceControl: return "Source control"
        case .settingsEnvironmentAgentBehavior: return "Agent behavior"
        case .settingsProviderAccounts: return "Provider accounts"
        case .settingsEnvironmentMaintenance: return "Maintenance"
        case .settingsNotifications: return "Notifications"
        case .settingsThreads: return "Thread behavior"
        case .settingsAbout: return "About GOAT 2"
        case .settingsEnvironmentNew: return "Add Environment"
        case .settingsArchive: return "Archived threads"
        case .settingsNavigation: return "Navigation tabs"
        case .settingsAppearance: return "Appearance"
        case .settingsProjectGrouping, .settingsOrganization: return "Project grouping"
        case .settingsLanguage: return "Language"
        case .settingsProjectOverview: return "Project overview"
        case .settingsKeyboard: return "Keyboard"
        case .settingsMicrophone: return "Microphone"
        case .settingsFollowUp: return "Follow-ups"
        case .settingsScheduledTasks: return "Scheduled Tasks"
        case .settingsScheduledTaskNew: return "New scheduled task"
        case .settingsScheduledTaskEdit: return "Edit scheduled task"
        case .settingsScheduledTaskBranch: return "Base branch"
        case .settingsClientStorage: return "Storage on this device"
        case .settingsDiagnostics: return "Diagnostics"
        case .settingsUsageAccount: return "Account"
        case .settingsOpenSourceLicenses: return "Open source licenses"
        case .settingsOpenSourceLicense: return "License notice"
        case .settingsUsage: return "Usage"
        case .settingsAccount: return "Account"
        case .settingsAccountDelete: return "Delete account"
        case .settingsMemory: return "Memory"
        case .settingsGoatBot: return "GOAT Bot"
        case .settingsChannels: return "Channels"
        case .settingsConnectors: return "Connectors"
        case .settingsHubNodes: return "Hub devices"
        case .settingsDecisionInbox: return "Decision inbox"
        case .settingsLegal: return "Legal"
        case .connections: return "Environments"
        case .connectionsNew, .pair: return "Pair a machine"
        default: return nil
        }
    }

    /// The RN `linking` path pattern (`:param`, `:param?` optional, `:param*` rest of the path), or `nil`
    /// for routes RN does not link. Aliases are in `linkingAliases`.
    public var linkingPath: String? {
        let thread = "threads/:environmentId/:threadId"
        switch self {
        case .mediaStudio: return "media/:environmentId"
        case .notes: return "notes"
        case .note: return "notes/:environmentId/:path"
        case .decisions: return "decisions"
        case .pullRequests: return "pull-requests"
        case .pullRequest: return "pull-requests/:environmentId/:projectId/:repository/:number"
        case .goatBot: return "bot"
        case .thread: return "threads/:environmentId?/:threadId?"
        case .newTaskProject: return "new"
        case .newTaskEnvironment: return "new/draft/environment"
        case .newTaskBranch: return "new/draft/branch"
        case .addProject: return "new/add-project"
        case .addProjectRepository: return "new/add-project/repository"
        case .addProjectDestination: return "new/add-project/destination"
        case .addProjectLocal: return "new/add-project/local"
        case .addProjectNew: return "new/add-project/new"
        case .newTaskFiles: return "new/draft/files"
        case .newTaskFile: return "new/draft/files/:path*"
        case .newTaskAttachment: return "new/draft/attachments/:attachmentId"
        case .newTaskThreadSettings: return "new/draft/settings"
        case .threadTerminal: return thread + "/terminal"
        case .threadDevicePreview: return thread + "/devices"
        case .threadBrowserPreview: return thread + "/browser"
        case .threadReview: return thread + "/review"
        case .threadReviewComment: return thread + "/review-comment"
        case .projectFiles: return "projects/:environmentId/:projectId/files"
        case .threadFiles: return thread + "/files"
        case .threadFile: return thread + "/files/:path*"
        case .threadMcpApp: return thread + "/apps/:itemId"
        case .threadAttachment: return thread + "/attachments/:attachmentId"
        case .gitOverview: return thread + "/git"
        case .threadPullRequests: return thread + "/pull-requests"
        case .gitCommit: return thread + "/git/commit"
        case .gitBranches: return thread + "/git/branches"
        case .gitConfirm: return thread + "/git-confirm"
        case .settings: return "settings"
        case .settingsEnvironments: return "settings/environments"
        case .settingsEnvironmentDetail: return "settings/environments/:environmentId"
        case .settingsEnvironmentNewThreads: return "settings/new-threads"
        case .settingsEnvironmentSourceControl: return "settings/source-control"
        case .settingsEnvironmentAgentBehavior: return "settings/agent-behavior"
        case .settingsProviderAccounts: return "settings/provider-accounts"
        case .settingsEnvironmentMaintenance: return "settings/maintenance"
        case .settingsNotifications: return "settings/notifications"
        case .settingsThreads: return "settings/thread-preferences"
        case .settingsAbout: return "settings/about"
        case .settingsEnvironmentNew: return "settings/environment-new"
        case .settingsArchive: return "settings/archive"
        case .settingsNavigation: return "settings/navigation-tabs"
        case .settingsAppearance: return "settings/appearance"
        case .settingsProjectGrouping: return "settings/project-grouping"
        case .settingsOrganization: return "settings/organization"
        case .settingsLanguage: return "settings/language"
        case .settingsProjectOverview: return "settings/project"
        case .settingsKeyboard: return "settings/keyboard"
        case .settingsMicrophone: return "settings/microphone"
        case .settingsFollowUp: return "settings/follow-ups"
        case .settingsScheduledTasks: return "settings/scheduled-tasks"
        case .settingsScheduledTaskNew: return "settings/scheduled-tasks/new"
        case .settingsClientStorage: return "settings/client-storage"
        case .settingsDiagnostics: return "settings/diagnostics"
        case .settingsOpenSourceLicenses: return "settings/open-source-licenses"
        case .settingsOpenSourceLicense: return "settings/open-source-licenses/:entryKey"
        case .settingsUsage: return "settings/usage"
        case .settingsAccount: return "settings/account"
        case .settingsAccountDelete: return "settings/account/delete"
        case .settingsMemory: return "settings/memory"
        case .settingsGoatBot: return "settings/goat-bot"
        case .settingsChannels: return "settings/channels"
        case .settingsConnectors: return "settings/connectors"
        case .settingsHubNodes: return "settings/hub-devices"
        case .settingsDecisionInbox: return "settings/decision-inbox"
        case .settingsLegal: return "settings/legal"
        case .connections: return "connections"
        case .connectionsNew: return "connections/new"
        case .pair: return "pair"
        default: return nil
        }
    }

    /// RN linking aliases (`Stack.tsx:822-828`): `new/draft` opens a Thread draft, `new/project` opens
    /// Choose project, and `bot/:environmentId/:botId` / `bots/:environmentId/:botId` target a specific bot.
    public var linkingAliases: [String] {
        switch self {
        case .goatBot: return ["bot/:environmentId/:botId", "bots/:environmentId/:botId"]
        case .thread: return ["new/draft"]
        case .newTaskProject: return ["new/project"]
        default: return []
        }
    }
}
