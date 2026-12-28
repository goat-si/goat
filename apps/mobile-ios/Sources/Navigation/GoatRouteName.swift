import Foundation

/// The root-stack route names of the React Native app, spelled exactly as React Navigation declares them
/// (`apps/mobile/src/Stack.tsx:640-1120`, Settings pages from `Stack.tsx:288-516` and
/// `features/settings/goat-settings-screens.ts:52-97`).
///
/// `Home` is not listed: it is the workspace itself (the four tabs plus the hidden Settings tab), which the
/// native shell draws at the root of every stack. `ComponentCatalog` (dev-only) and `NotFound` (the `*` link
/// fallback) are RN machinery and are not ported (charter section 3).
public enum GoatRouteName: String, CaseIterable, Sendable, Hashable, Identifiable {
    case artifactViewer = "ArtifactViewer"
    case mediaStudio = "MediaStudio"
    case notes = "Notes"
    case note = "Note"
    case noteConflict = "NoteConflict"
    case noteStartWork = "NoteStartWork"
    case decisions = "Decisions"
    case pullRequests = "PullRequests"
    case pullRequest = "PullRequest"
    case pullRequestGuideStop = "PullRequestGuideStop"
    case pullRequestFile = "PullRequestFile"
    case pullRequestFiles = "PullRequestFiles"
    case pullRequestReviewers = "PullRequestReviewers"
    case pullRequestLabels = "PullRequestLabels"
    case pullRequestFilterSearch = "PullRequestFilterSearch"
    case pullRequestDiscussion = "PullRequestDiscussion"
    case pullRequestInlineComment = "PullRequestInlineComment"
    case pullRequestReview = "PullRequestReview"
    case pullRequestEdit = "PullRequestEdit"
    /// Native only: one issue as its own page. RN shows an issue inside its Issues list.
    case issueDetail = "IssueDetail"
    case goatBot = "GoatBot"
    case thread = "Thread"
    case newTaskProject = "NewTaskProject"
    case newTaskEnvironment = "NewTaskEnvironment"
    case newTaskBranch = "NewTaskBranch"
    case addProject = "AddProject"
    case addProjectRepository = "AddProjectRepository"
    case addProjectDestination = "AddProjectDestination"
    case addProjectLocal = "AddProjectLocal"
    case addProjectNew = "AddProjectNew"
    case newTaskFiles = "NewTaskFiles"
    case newTaskFile = "NewTaskFile"
    case newTaskAttachment = "NewTaskAttachment"
    case newTaskThreadSettings = "NewTaskThreadSettings"
    case newTaskModelPicker = "NewTaskModelPicker"
    case threadTerminal = "ThreadTerminal"
    case threadInspectorFullscreen = "ThreadInspectorFullscreen"
    case threadDevicePreview = "ThreadDevicePreview"
    case threadBrowserPreview = "ThreadBrowserPreview"
    case threadReview = "ThreadReview"
    case threadReviewComment = "ThreadReviewComment"
    case projectFiles = "ProjectFiles"
    case threadFiles = "ThreadFiles"
    case threadFile = "ThreadFile"
    case threadMcpApp = "ThreadMcpApp"
    case threadAttachment = "ThreadAttachment"
    case threadSettingsSheet = "ThreadSettingsSheet"
    case threadModelPicker = "ThreadModelPicker"
    case threadQueue = "ThreadQueue"
    case threadBackgroundWork = "ThreadBackgroundWork"
    case threadAgents = "ThreadAgents"
    case gitOverview = "GitOverview"
    case threadPullRequests = "ThreadPullRequests"
    case gitCommit = "GitCommit"
    case gitBranches = "GitBranches"
    case gitConfirm = "GitConfirm"
    // Settings tab and its pages (`Stack.tsx:288-516`, `goat-settings-screens.ts:52-97`).
    case settings = "Settings"
    case settingsEnvironments = "SettingsEnvironments"
    case settingsEnvironmentDetail = "SettingsEnvironmentDetail"
    case settingsEnvironmentNewThreads = "SettingsEnvironmentNewThreads"
    case settingsEnvironmentSourceControl = "SettingsEnvironmentSourceControl"
    case settingsEnvironmentAgentBehavior = "SettingsEnvironmentAgentBehavior"
    case settingsProviderAccounts = "SettingsProviderAccounts"
    case settingsSecretProviders = "SettingsSecretProviders"
    case settingsEnvironmentMaintenance = "SettingsEnvironmentMaintenance"
    case settingsNotifications = "SettingsNotifications"
    case settingsThreads = "SettingsThreads"
    case settingsAbout = "SettingsAbout"
    case settingsEnvironmentNew = "SettingsEnvironmentNew"
    case settingsArchive = "SettingsArchive"
    case settingsNavigation = "SettingsNavigation"
    case settingsAppearance = "SettingsAppearance"
    case settingsProjectGrouping = "SettingsProjectGrouping"
    case settingsOrganization = "SettingsOrganization"
    case settingsLanguage = "SettingsLanguage"
    case settingsProjectOverview = "SettingsProjectOverview"
    case settingsKeyboard = "SettingsKeyboard"
    case settingsMicrophone = "SettingsMicrophone"
    case settingsFollowUp = "SettingsFollowUp"
    case settingsScheduledTasks = "SettingsScheduledTasks"
    case settingsScheduledTaskNew = "SettingsScheduledTaskNew"
    case settingsScheduledTaskEdit = "SettingsScheduledTaskEdit"
    case settingsScheduledTaskBranch = "SettingsScheduledTaskBranch"
    case settingsScheduledTaskModel = "SettingsScheduledTaskModel"
    case settingsClientStorage = "SettingsClientStorage"
    case settingsDiagnostics = "SettingsDiagnostics"
    case settingsUsageAccount = "SettingsUsageAccount"
    case settingsOpenSourceLicenses = "SettingsOpenSourceLicenses"
    case settingsOpenSourceLicense = "SettingsOpenSourceLicense"
    case settingsUsage = "SettingsUsage"
    case settingsAccount = "SettingsAccount"
    case settingsAccountDelete = "SettingsAccountDelete"
    case settingsMemory = "SettingsMemory"
    case settingsGoatBot = "SettingsGoatBot"
    case settingsChannels = "SettingsChannels"
    case settingsConnectors = "SettingsConnectors"
    case settingsAgentApprovals = "SettingsAgentApprovals"
    case settingsHubNodes = "SettingsHubNodes"
    case settingsDecisionInbox = "SettingsDecisionInbox"
    case settingsLegal = "SettingsLegal"
    case connections = "Connections"
    case connectionsNew = "ConnectionsNew"
    case pair = "Pair"

    public var id: String { rawValue }

    /// RN `isSettingsRoute` (`settings-navigation.ts:13-27`): every `Settings*` route except the
    /// `SettingsLegal` modal belongs to the Settings tab.
    public var isSettingsRoute: Bool {
        rawValue.hasPrefix("Settings") && self != .settingsLegal
    }

    /// A page in the Settings tab (`SettingsPageName`): a Settings route other than the list itself.
    public var isSettingsPage: Bool {
        isSettingsRoute && self != .settings
    }
}
