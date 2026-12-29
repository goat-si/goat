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
        localizedTitle(locale: GoatL10n.activeLocale)
    }

    public func localizedTitle(locale: Locale) -> String? {
        let isKo = GoatL10n.isKoreanLocale(locale)
        switch self {
        case .artifactViewer: return GoatL10n.sourceText("Artifact", locale: locale)
        case .mediaStudio: return isKo ? GoatL10n.string(.mediaStudioTitle, locale: locale) : GoatL10n.sourceText("Media", locale: locale)
        case .notes: return GoatL10n.string(.notesTitle, locale: locale)
        case .note: return GoatL10n.sourceTextInContext("document", "Note", locale: locale)
        case .noteConflict: return GoatL10n.sourceText("Compare versions", locale: locale)
        case .noteStartWork: return GoatL10n.sourceText("Start work", locale: locale)
        case .decisions: return GoatL10n.string(.settingsDecisions, locale: locale)
        case .pullRequests: return GoatL10n.string(.prTitle, locale: locale)
        case .goatBot: return "GOAT Bot"
        case .newTaskProject: return GoatL10n.sourceText("Choose project", locale: locale)
        case .newTaskEnvironment: return GoatL10n.sourceText("Environment", locale: locale)
        case .newTaskBranch: return GoatL10n.string(.gitwriteBranch, locale: locale)
        case .addProject: return GoatL10n.string(.paletteAddProject, locale: locale)
        case .newTaskModelPicker, .threadModelPicker: return isKo ? GoatL10n.string(.modelPickerModel, locale: locale) : GoatL10n.sourceText("Models", locale: locale)
        case .projectFiles, .threadFiles: return GoatL10n.string(.filesTitle, locale: locale)
        case .settings: return GoatL10n.string(.settingsTitle, locale: locale)
        case .settingsEnvironments: return isKo ? GoatL10n.string(.machinesTitle, locale: locale) : GoatL10n.sourceText("Environments", locale: locale)
        case .settingsEnvironmentDetail: return GoatL10n.sourceText("Environment", locale: locale)
        case .settingsEnvironmentNewThreads: return GoatL10n.sourceText("New threads", locale: locale)
        case .settingsEnvironmentSourceControl: return GoatL10n.sourceText("Source control", locale: locale)
        case .settingsEnvironmentAgentBehavior: return GoatL10n.sourceText("Agent behavior", locale: locale)
        case .settingsProviderAccounts: return GoatL10n.sourceText("Provider accounts", locale: locale)
        case .settingsSecretProviders: return SecretVaultL10n.pick("1Password 계정", "1Password accounts", locale)
        case .settingsEnvironmentMaintenance: return GoatL10n.sourceText("Maintenance", locale: locale)
        case .settingsNotifications: return GoatL10n.string(.notificationsTitle, locale: locale)
        case .settingsThreads: return GoatL10n.sourceText("Thread behavior", locale: locale)
        case .settingsAbout: return GoatL10n.sourceText("About GOAT2", locale: locale)
        case .settingsEnvironmentNew: return isKo ? GoatL10n.string(.pairingAddHost, locale: locale) : GoatL10n.sourceText("Add Environment", locale: locale)
        case .settingsArchive: return GoatL10n.string(.threadsArchivedTitle, locale: locale)
        case .settingsNavigation: return GoatL10n.sourceText("Navigation tabs", locale: locale)
        case .settingsAppearance: return GoatL10n.string(.settingsAppearance, locale: locale)
        case .settingsProjectGrouping, .settingsOrganization: return GoatL10n.sourceText("Project grouping", locale: locale)
        case .settingsLanguage: return GoatL10n.string(.settingsLanguage, locale: locale)
        case .settingsProjectOverview: return GoatL10n.sourceText("Project overview", locale: locale)
        case .settingsKeyboard: return GoatL10n.sourceText("Keyboard", locale: locale)
        case .settingsMicrophone: return GoatL10n.sourceText("Microphone", locale: locale)
        case .settingsFollowUp: return GoatL10n.sourceText("Follow-ups", locale: locale)
        case .settingsScheduledTasks: return isKo ? GoatL10n.string(.fleetScheduledTasks, locale: locale) : GoatL10n.sourceText("Scheduled Tasks", locale: locale)
        case .settingsScheduledTaskNew: return GoatL10n.sourceText("New scheduled task", locale: locale)
        case .settingsScheduledTaskEdit: return GoatL10n.sourceText("Edit scheduled task", locale: locale)
        case .settingsScheduledTaskBranch: return GoatL10n.sourceText("Base branch", locale: locale)
        case .settingsClientStorage: return GoatL10n.sourceText("Storage on this device", locale: locale)
        case .settingsDiagnostics: return GoatL10n.string(.diagnosticsTitle, locale: locale)
        case .settingsUsageAccount: return GoatL10n.string(.settingsAccount, locale: locale)
        case .settingsOpenSourceLicenses: return GoatL10n.sourceText("Open source licenses", locale: locale)
        case .settingsOpenSourceLicense: return GoatL10n.sourceText("License notice", locale: locale)
        case .settingsUsage: return GoatL10n.string(.usageTitle, locale: locale)
        case .settingsAccount: return GoatL10n.string(.settingsAccount, locale: locale)
        case .settingsAccountDelete: return GoatL10n.sourceText("Delete account", locale: locale)
        case .settingsMemory: return GoatL10n.string(.memoryTitle, locale: locale)
        case .settingsGoatBot: return "GOAT Bot"
        case .settingsChannels: return GoatL10n.sourceText("Channels", locale: locale)
        case .settingsConnectors: return GoatL10n.sourceText("Connectors", locale: locale)
        case .settingsAgentApprovals: return GoatL10n.sourceText("Agent approvals", ko: "에이전트 승인", locale: locale)
        case .settingsHubNodes: return GoatL10n.sourceText("Hub devices", locale: locale)
        case .settingsDecisionInbox: return GoatL10n.sourceText("Decision inbox", locale: locale)
        case .settingsLegal: return GoatL10n.sourceText("Legal", locale: locale)
        case .connections: return isKo ? GoatL10n.string(.machinesConnectionsTitle, locale: locale) : GoatL10n.sourceText("Environments", locale: locale)
        case .connectionsNew, .pair: return GoatL10n.sourceText("Pair a computer", locale: locale)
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
        case .settingsSecretProviders: return "settings/secret-providers"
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
        case .settingsAgentApprovals: return "settings/agent-approvals"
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
