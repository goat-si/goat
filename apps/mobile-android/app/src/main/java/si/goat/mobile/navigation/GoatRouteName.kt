package si.goat.mobile.navigation

/**
 * The root-stack route names of the React Native app, spelled exactly as React Navigation declares them
 * (`apps/mobile/src/Stack.tsx:640-1120`, Settings pages from `Stack.tsx:288-516` and
 * `features/settings/goat-settings-screens.ts:52-97`). The iOS app uses the same names (`GoatRouteName`).
 *
 * `Home` is not listed: it is the workspace itself, which the shell draws under every stack.
 * `ComponentCatalog` (dev only) and `NotFound` (the `*` link fallback) are RN machinery and are not ported.
 */
enum class GoatRouteName {
    ArtifactViewer,
    MediaStudio,
    Notes,
    Note,
    NoteConflict,
    NoteStartWork,
    Decisions,
    PullRequests,
    PullRequest,
    PullRequestGuideStop,
    PullRequestFile,
    PullRequestFiles,
    PullRequestReviewers,
    PullRequestLabels,
    PullRequestFilterSearch,
    PullRequestDiscussion,
    PullRequestInlineComment,
    PullRequestReview,
    PullRequestEdit,

    // Forge Issues (WEB forge/V1IssuesScreen.tsx); the RN app has no such routes.
    Issues,
    IssueDetail,
    IssueCreate,
    GoatBot,
    Thread,
    NewTaskProject,
    NewTaskEnvironment,
    NewTaskBranch,
    AddProject,
    AddProjectRepository,
    AddProjectDestination,
    AddProjectLocal,
    AddProjectNew,
    NewTaskFiles,
    NewTaskFile,
    NewTaskAttachment,
    NewTaskThreadSettings,
    NewTaskModelPicker,
    ThreadTerminal,
    ThreadInspectorFullscreen,
    ThreadDevicePreview,
    ThreadBrowserPreview,
    ThreadReview,
    ThreadReviewComment,
    ProjectFiles,
    ThreadFiles,
    ThreadFile,
    ThreadMcpApp,
    ThreadAttachment,
    ThreadSettingsSheet,
    ThreadModelPicker,
    ThreadQueue,
    ThreadBackgroundWork,
    ThreadAgents,
    GitOverview,
    ThreadPullRequests,
    GitCommit,
    GitBranches,
    GitConfirm,

    // Settings list and its pages (Stack.tsx:288-516, goat-settings-screens.ts:52-97).
    Settings,
    SettingsEnvironments,
    SettingsEnvironmentDetail,
    SettingsEnvironmentNewThreads,
    SettingsEnvironmentSourceControl,
    SettingsEnvironmentAgentBehavior,
    SettingsProviderAccounts,

    /** Native only: the 1Password accounts of one machine. */
    SettingsSecretProviders,
    SettingsEnvironmentMaintenance,
    SettingsNotifications,
    SettingsThreads,
    SettingsAbout,
    SettingsEnvironmentNew,
    SettingsArchive,
    SettingsNavigation,
    SettingsAppearance,
    SettingsProjectGrouping,
    SettingsOrganization,
    SettingsLanguage,
    SettingsProjectOverview,
    SettingsKeyboard,
    SettingsMicrophone,
    SettingsFollowUp,
    SettingsScheduledTasks,
    SettingsScheduledTaskNew,
    SettingsScheduledTaskEdit,
    SettingsScheduledTaskBranch,
    SettingsScheduledTaskModel,
    SettingsClientStorage,
    SettingsDiagnostics,
    SettingsUsageAccount,
    SettingsOpenSourceLicenses,
    SettingsOpenSourceLicense,
    SettingsUsage,
    SettingsAccount,
    SettingsAccountDelete,
    SettingsMemory,
    SettingsGoatBot,
    SettingsChannels,
    SettingsConnectors,
    SettingsAgentApprovals,
    SettingsHubNodes,
    SettingsDecisionInbox,
    SettingsLegal,
    Connections,
    ConnectionsNew,
    Pair,
    ;

    /** The name React Navigation uses. */
    val rnName: String get() = name

    /**
     * RN `isSettingsRoute` (settings-navigation.ts:24-26): every `Settings*` route except the
     * `SettingsLegal` modal belongs to the Settings tab.
     */
    val isSettingsRoute: Boolean get() = name.startsWith("Settings") && this != SettingsLegal

    /** A page of the Settings tab (`SettingsPageName`, settings-navigation.ts:22): not the list itself. */
    val isSettingsPage: Boolean get() = isSettingsRoute && this != Settings

    /**
     * RN `isWorkspaceOverlayRoute` (workspace-overlay-routes.ts:5-60): presented over the workspace. The
     * listed names (some are plain cards on Android but still sit above the workspace) plus every
     * route whose presentation is a sheet or a modal.
     */
    val isWorkspaceOverlay: Boolean get() = this in LISTED_OVERLAY_ROUTES || presentation !is GoatRoutePresentation.Card

    companion object {
        private val byRnName: Map<String, GoatRouteName> = entries.associateBy { it.rnName }

        fun fromRnName(rnName: String): GoatRouteName? = byRnName[rnName]

        /** `LISTED_OVERLAY_ROUTES`, workspace-overlay-routes.ts:5-37. */
        private val LISTED_OVERLAY_ROUTES: Set<GoatRouteName> = setOf(
            PullRequestReview, PullRequestInlineComment, Connections, ConnectionsNew,
            GitBranches, GitCommit, GitConfirm, GitOverview,
            NewTaskProject, NewTaskFiles, NewTaskFile, NewTaskAttachment, NewTaskThreadSettings, NewTaskModelPicker,
            AddProject, AddProjectRepository, AddProjectDestination, AddProjectLocal, AddProjectNew,
            NewTaskEnvironment, NewTaskBranch, SettingsLegal,
            ThreadAgents, ThreadBackgroundWork, ThreadPullRequests, ThreadQueue, ThreadReviewComment,
            ThreadDevicePreview, ThreadBrowserPreview, ThreadSettingsSheet, ThreadModelPicker,
        )
    }
}
