package si.goat.mobile.navigation

/** A sheet detent as RN declares it in `sheetAllowedDetents` (fraction of the window height). */
sealed interface GoatSheetDetent {
    data class Fraction(val value: Float) : GoatSheetDetent
    /** RN `sheetAllowedDetents: "fitToContents"`. */
    data object FitToContents : GoatSheetDetent
}

/** How RN presents a root-stack route on Android (`presentation` in `Stack.tsx`; `card` when unset). */
sealed interface GoatRoutePresentation {
    /** Pushed on the stack (RN `card`). `animated = false` is RN `animation: "none"` (Settings, Stack.tsx:295). */
    data class Card(val animated: Boolean = true) : GoatRoutePresentation

    /**
     * RN `formSheet`: a bottom sheet with its detents and grabber. Its look (corner radius, fill, grabber) is the
     * native iOS app's sheet from lane A4's shared tokens (owner change 2026-12-19), not RN Android's 28dp radius
     * (`ANDROID_FORM_SHEET_OPTIONS`, Stack.tsx:78-81).
     */
    data class FormSheet(
        val detents: List<GoatSheetDetent>,
        val grabberVisible: Boolean,
    ) : GoatRoutePresentation

    /** RN `fullScreenModal`: fades up from the bottom (stackTransitionOptions.ts, Android branch). */
    data object FullScreenModal : GoatRoutePresentation

    val isModal: Boolean get() = this !is Card

    companion object {
        /** RN `formSheetDetents(initial, androidExpanded = 0.92)` on Android (native/sheet-surface.ts:8-11). */
        fun rnFormSheet(initial: Float, expanded: Float = 0.92f): FormSheet =
            FormSheet(listOf(GoatSheetDetent.Fraction(initial), GoatSheetDetent.Fraction(expanded)), grabberVisible = true)

        val DEFAULT_CARD = Card()
    }
}

/** The Android presentation of each route: the Android branch of every platform switch in `Stack.tsx`. */
val GoatRouteName.presentation: GoatRoutePresentation
    get() = when (this) {
        GoatRouteName.NoteStartWork -> GoatRoutePresentation.rnFormSheet(0.92f) // Stack.tsx:697-706
        GoatRouteName.PullRequestFiles -> GoatRoutePresentation.rnFormSheet(0.6f) // Stack.tsx:733-742
        GoatRouteName.PullRequestReviewers,
        GoatRouteName.PullRequestReview,
        GoatRouteName.PullRequestEdit,
        -> GoatRoutePresentation.rnFormSheet(0.75f) // Stack.tsx:743-753, 797-813
        GoatRouteName.PullRequestInlineComment,
        GoatRouteName.ThreadReviewComment,
        -> GoatRoutePresentation.FullScreenModal // Android branches, Stack.tsx:786-796, 930-941
        GoatRouteName.NewTaskThreadSettings,
        GoatRouteName.ThreadSettingsSheet,
        -> GoatRoutePresentation.FormSheet(listOf(GoatSheetDetent.FitToContents), grabberVisible = true) // Stack.tsx:267-274
        GoatRouteName.ThreadQueue -> GoatRoutePresentation.rnFormSheet(0.65f, 0.95f) // Stack.tsx:984-993
        GoatRouteName.ThreadBackgroundWork,
        GoatRouteName.ThreadAgents,
        -> GoatRoutePresentation.rnFormSheet(0.5f, 0.9f) // Stack.tsx:994-1011
        GoatRouteName.GitOverview,
        GoatRouteName.ThreadPullRequests,
        GoatRouteName.GitBranches,
        -> GoatRoutePresentation.rnFormSheet(0.55f) // Stack.tsx:1012-1031, 1042-1051
        GoatRouteName.GitCommit -> GoatRoutePresentation.rnFormSheet(0.8f) // Stack.tsx:1032-1041
        // RN Android GitConfirmSheet.tsx:138-145 overrides Stack.tsx:1057 with sheetAllowedDetents "fitToContents".
        GoatRouteName.GitConfirm -> GoatRoutePresentation.FormSheet(listOf(GoatSheetDetent.FitToContents), grabberVisible = true)
        GoatRouteName.Pair,
        -> GoatRoutePresentation.FormSheet(
            listOf(GoatSheetDetent.Fraction(0.55f), GoatSheetDetent.Fraction(0.7f)),
            grabberVisible = true,
        ) // Stack.tsx:1052-1060, 1097-1108
        GoatRouteName.ConnectionsNew -> GoatRoutePresentation.rnFormSheet(0.55f) // Stack.tsx:1084-1096
        GoatRouteName.ThreadInspectorFullscreen,
        GoatRouteName.ThreadDevicePreview,
        GoatRouteName.ThreadBrowserPreview,
        GoatRouteName.ThreadMcpApp,
        GoatRouteName.SettingsLegal,
        -> GoatRoutePresentation.FullScreenModal // Stack.tsx:898-925, 962-972, 248-256
        GoatRouteName.Settings -> GoatRoutePresentation.Card(animated = false) // Stack.tsx:292-300
        // Android pushes these as cards: PullRequestLabels and PullRequestFilterSearch (Stack.tsx:754-783),
        // the model pickers (THREAD_MODEL_PICKER_OPTIONS, Stack.tsx:277-284, 456-467) and Connections
        // (Stack.tsx:1070-1083).
        else -> GoatRoutePresentation.DEFAULT_CARD
    }

/** The header title RN sets in the route's options, or null when the screen titles itself. */
val GoatRouteName.title: String?
    get() = when (this) {
        GoatRouteName.ArtifactViewer -> "Artifact"
        GoatRouteName.MediaStudio -> "Media"
        GoatRouteName.Notes -> "Notes"
        GoatRouteName.Note -> "Note"
        GoatRouteName.NoteConflict -> "Compare versions"
        GoatRouteName.NoteStartWork -> "Start work"
        GoatRouteName.Decisions -> "Decisions"
        GoatRouteName.PullRequests -> "Pull requests"
        GoatRouteName.GoatBot -> "GOAT Bot"
        GoatRouteName.NewTaskProject -> "Choose project"
        GoatRouteName.NewTaskEnvironment -> "Environment"
        GoatRouteName.NewTaskBranch -> "Branch"
        GoatRouteName.AddProject -> "Add project"
        GoatRouteName.NewTaskModelPicker, GoatRouteName.ThreadModelPicker -> "Models"
        GoatRouteName.ProjectFiles, GoatRouteName.ThreadFiles -> "Files"
        GoatRouteName.Settings -> "Settings"
        GoatRouteName.SettingsEnvironments -> "Environments"
        GoatRouteName.SettingsEnvironmentDetail -> "Environment"
        GoatRouteName.SettingsEnvironmentNewThreads -> "New threads"
        GoatRouteName.SettingsEnvironmentSourceControl -> "Source control"
        GoatRouteName.SettingsEnvironmentAgentBehavior -> "Agent behavior"
        GoatRouteName.SettingsProviderAccounts -> "Provider accounts"
        GoatRouteName.SettingsSecretProviders -> "1Password accounts"
        GoatRouteName.SettingsEnvironmentMaintenance -> "Maintenance"
        GoatRouteName.SettingsNotifications -> "Notifications"
        GoatRouteName.SettingsThreads -> "Thread behavior"
        GoatRouteName.SettingsAbout -> "About GOAT2"
        GoatRouteName.SettingsEnvironmentNew -> "Add Environment"
        GoatRouteName.SettingsArchive -> "Archived threads"
        GoatRouteName.SettingsNavigation -> "Navigation tabs"
        GoatRouteName.SettingsAppearance -> "Appearance"
        GoatRouteName.SettingsProjectGrouping, GoatRouteName.SettingsOrganization -> "Project grouping"
        GoatRouteName.SettingsLanguage -> "Language"
        GoatRouteName.SettingsProjectOverview -> "Project overview"
        GoatRouteName.SettingsKeyboard -> "Keyboard"
        GoatRouteName.SettingsMicrophone -> "Microphone"
        GoatRouteName.SettingsFollowUp -> "Follow-ups"
        GoatRouteName.SettingsScheduledTasks -> "Scheduled Tasks"
        GoatRouteName.SettingsScheduledTaskNew -> "New scheduled task"
        GoatRouteName.SettingsScheduledTaskEdit -> "Edit scheduled task"
        GoatRouteName.SettingsScheduledTaskBranch -> "Base branch"
        GoatRouteName.SettingsClientStorage -> "Storage on this device"
        GoatRouteName.SettingsDiagnostics -> "Diagnostics"
        GoatRouteName.SettingsUsageAccount -> "Account"
        GoatRouteName.SettingsOpenSourceLicenses -> "Open source licenses"
        GoatRouteName.SettingsOpenSourceLicense -> "License notice"
        GoatRouteName.SettingsUsage -> "Usage"
        GoatRouteName.SettingsAccount -> "Account"
        GoatRouteName.SettingsAccountDelete -> "Delete account"
        GoatRouteName.SettingsMemory -> "Memory"
        GoatRouteName.SettingsGoatBot -> "GOAT Bot"
        GoatRouteName.SettingsChannels -> "Channels"
        GoatRouteName.SettingsConnectors -> "Connectors"
        GoatRouteName.SettingsAgentApprovals -> "Agent approvals"
        GoatRouteName.SettingsHubNodes -> "Linked computers"
        GoatRouteName.SettingsDecisionInbox -> "Decision inbox"
        GoatRouteName.SettingsLegal -> "Legal"
        GoatRouteName.Connections -> "Environments"
        GoatRouteName.ConnectionsNew, GoatRouteName.Pair -> "Pair a machine"
        else -> null
    }

private const val THREAD = "threads/:environmentId/:threadId"

/**
 * The RN `linking` path pattern (`:param`, `:param?` optional, `:param*` rest of the path), or null for
 * routes RN does not link. Aliases are in [linkingAliases].
 */
val GoatRouteName.linkingPath: String?
    get() = when (this) {
        GoatRouteName.ArtifactViewer -> "artifacts/:environmentId/:artifactId"
        GoatRouteName.MediaStudio -> "media/:environmentId"
        GoatRouteName.Notes -> "notes"
        GoatRouteName.Note -> "notes/:environmentId/:path"
        GoatRouteName.Decisions -> "decisions"
        GoatRouteName.PullRequests -> "pull-requests"
        GoatRouteName.PullRequest -> "pull-requests/:environmentId/:projectId/:repository/:number"
        GoatRouteName.GoatBot -> "bot"
        GoatRouteName.Thread -> "threads/:environmentId?/:threadId?"
        GoatRouteName.NewTaskProject -> "new"
        GoatRouteName.NewTaskEnvironment -> "new/draft/environment"
        GoatRouteName.NewTaskBranch -> "new/draft/branch"
        GoatRouteName.AddProject -> "new/add-project"
        GoatRouteName.AddProjectRepository -> "new/add-project/repository"
        GoatRouteName.AddProjectDestination -> "new/add-project/destination"
        GoatRouteName.AddProjectLocal -> "new/add-project/local"
        GoatRouteName.AddProjectNew -> "new/add-project/new"
        GoatRouteName.NewTaskFiles -> "new/draft/files"
        GoatRouteName.NewTaskFile -> "new/draft/files/:path*"
        GoatRouteName.NewTaskAttachment -> "new/draft/attachments/:attachmentId"
        GoatRouteName.NewTaskThreadSettings -> "new/draft/settings"
        GoatRouteName.ThreadTerminal -> THREAD + "/terminal"
        GoatRouteName.ThreadDevicePreview -> THREAD + "/devices"
        GoatRouteName.ThreadBrowserPreview -> THREAD + "/browser"
        GoatRouteName.ThreadReview -> THREAD + "/review"
        GoatRouteName.ThreadReviewComment -> THREAD + "/review-comment"
        GoatRouteName.ProjectFiles -> "projects/:environmentId/:projectId/files"
        GoatRouteName.ThreadFiles -> THREAD + "/files"
        GoatRouteName.ThreadFile -> THREAD + "/files/:path*"
        GoatRouteName.ThreadMcpApp -> THREAD + "/apps/:itemId"
        GoatRouteName.ThreadAttachment -> THREAD + "/attachments/:attachmentId"
        GoatRouteName.GitOverview -> THREAD + "/git"
        GoatRouteName.ThreadPullRequests -> THREAD + "/pull-requests"
        GoatRouteName.GitCommit -> THREAD + "/git/commit"
        GoatRouteName.GitBranches -> THREAD + "/git/branches"
        GoatRouteName.GitConfirm -> THREAD + "/git-confirm"
        GoatRouteName.Settings -> "settings"
        GoatRouteName.SettingsEnvironments -> "settings/environments"
        GoatRouteName.SettingsEnvironmentDetail -> "settings/environments/:environmentId"
        GoatRouteName.SettingsEnvironmentNewThreads -> "settings/new-threads"
        GoatRouteName.SettingsEnvironmentSourceControl -> "settings/source-control"
        GoatRouteName.SettingsEnvironmentAgentBehavior -> "settings/agent-behavior"
        GoatRouteName.SettingsProviderAccounts -> "settings/provider-accounts"
        GoatRouteName.SettingsSecretProviders -> "settings/secret-providers"
        GoatRouteName.SettingsEnvironmentMaintenance -> "settings/maintenance"
        GoatRouteName.SettingsNotifications -> "settings/notifications"
        GoatRouteName.SettingsThreads -> "settings/thread-preferences"
        GoatRouteName.SettingsAbout -> "settings/about"
        GoatRouteName.SettingsEnvironmentNew -> "settings/environment-new"
        GoatRouteName.SettingsArchive -> "settings/archive"
        GoatRouteName.SettingsNavigation -> "settings/navigation-tabs"
        GoatRouteName.SettingsAppearance -> "settings/appearance"
        GoatRouteName.SettingsProjectGrouping -> "settings/project-grouping"
        GoatRouteName.SettingsOrganization -> "settings/organization"
        GoatRouteName.SettingsLanguage -> "settings/language"
        GoatRouteName.SettingsProjectOverview -> "settings/project"
        GoatRouteName.SettingsKeyboard -> "settings/keyboard"
        GoatRouteName.SettingsMicrophone -> "settings/microphone"
        GoatRouteName.SettingsFollowUp -> "settings/follow-ups"
        GoatRouteName.SettingsScheduledTasks -> "settings/scheduled-tasks"
        GoatRouteName.SettingsScheduledTaskNew -> "settings/scheduled-tasks/new"
        GoatRouteName.SettingsClientStorage -> "settings/client-storage"
        GoatRouteName.SettingsDiagnostics -> "settings/diagnostics"
        GoatRouteName.SettingsOpenSourceLicenses -> "settings/open-source-licenses"
        GoatRouteName.SettingsOpenSourceLicense -> "settings/open-source-licenses/:entryKey"
        GoatRouteName.SettingsUsage -> "settings/usage"
        GoatRouteName.SettingsAccount -> "settings/account"
        GoatRouteName.SettingsAccountDelete -> "settings/account/delete"
        GoatRouteName.SettingsMemory -> "settings/memory"
        GoatRouteName.SettingsGoatBot -> "settings/goat-bot"
        GoatRouteName.SettingsChannels -> "settings/channels"
        GoatRouteName.SettingsConnectors -> "settings/connectors"
        GoatRouteName.SettingsAgentApprovals -> "settings/agent-approvals"
        GoatRouteName.SettingsHubNodes -> "settings/hub-devices"
        GoatRouteName.SettingsDecisionInbox -> "settings/decision-inbox"
        GoatRouteName.SettingsLegal -> "settings/legal"
        GoatRouteName.Connections -> "connections"
        GoatRouteName.ConnectionsNew -> "connections/new"
        GoatRouteName.Pair -> "pair"
        else -> null
    }

/** RN linking aliases (Stack.tsx:820-829): `new/draft` opens a Thread draft, `new/project` Choose project. */
val GoatRouteName.linkingAliases: List<String>
    get() = when (this) {
        GoatRouteName.ArtifactViewer -> listOf("artifact/:environmentId/:artifactId")
        GoatRouteName.Decisions -> listOf("handoffs", "handoff")
        GoatRouteName.GoatBot -> listOf("bot/:rosterEnvironmentId/:botId", "bots/:rosterEnvironmentId/:botId")
        GoatRouteName.Thread -> listOf("new/draft")
        GoatRouteName.NewTaskProject -> listOf("new/project")
        else -> emptyList()
    }
