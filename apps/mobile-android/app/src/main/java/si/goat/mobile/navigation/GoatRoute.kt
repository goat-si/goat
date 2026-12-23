package si.goat.mobile.navigation

// Hook for Wave 11F (N5-203/N5-205): ThreadBrowserPreview surface type.
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserSurface

/**
 * One case per React Navigation root route (`GoatRouteName`), with the params RN routes carry. Params RN
 * reads from the link path are typed; params RN only passes in memory ride in `GoatRouteParams` until the
 * owning lane types them. Case names and params follow the iOS `GoatRoute`.
 */
sealed class GoatRoute(val name: GoatRouteName) {
    /** A route that belongs to a thread (a thread tool, sheet or file). */
    interface ThreadTool {
        val ref: GoatThreadRef
    }

    data class ArtifactViewer(val params: GoatRouteParams = GoatRouteParams.None) : GoatRoute(GoatRouteName.ArtifactViewer)
    data class MediaStudio(val environmentId: String) : GoatRoute(GoatRouteName.MediaStudio)
    data object Notes : GoatRoute(GoatRouteName.Notes)
    data class Note(val environmentId: String, val path: String) : GoatRoute(GoatRouteName.Note)
    data class NoteConflict(val params: GoatRouteParams = GoatRouteParams.None) : GoatRoute(GoatRouteName.NoteConflict)
    data class NoteStartWork(val params: GoatRouteParams = GoatRouteParams.None) : GoatRoute(GoatRouteName.NoteStartWork)
    data object Decisions : GoatRoute(GoatRouteName.Decisions)
    data object PullRequests : GoatRoute(GoatRouteName.PullRequests)
    data class PullRequest(
        val environmentId: String,
        val projectId: String,
        val repository: String,
        val number: Int,
        /** The forge the address named, and the address itself with its anchor. Null when the route came from a list. */
        val host: String? = null,
        val navigationUrl: String? = null,
    ) : GoatRoute(GoatRouteName.PullRequest)
    data class PullRequestGuideStop(val params: GoatRouteParams = GoatRouteParams.None) : GoatRoute(GoatRouteName.PullRequestGuideStop)
    data class PullRequestFile(val params: GoatRouteParams = GoatRouteParams.None) : GoatRoute(GoatRouteName.PullRequestFile)
    data class PullRequestFiles(val params: GoatRouteParams = GoatRouteParams.None) : GoatRoute(GoatRouteName.PullRequestFiles)
    data class PullRequestReviewers(val params: GoatRouteParams = GoatRouteParams.None) : GoatRoute(GoatRouteName.PullRequestReviewers)
    data class PullRequestLabels(val params: GoatRouteParams = GoatRouteParams.None) : GoatRoute(GoatRouteName.PullRequestLabels)
    data class PullRequestFilterSearch(val params: GoatRouteParams = GoatRouteParams.None) : GoatRoute(GoatRouteName.PullRequestFilterSearch)
    data class PullRequestDiscussion(val params: GoatRouteParams = GoatRouteParams.None) : GoatRoute(GoatRouteName.PullRequestDiscussion)
    data class PullRequestInlineComment(val params: GoatRouteParams = GoatRouteParams.None) : GoatRoute(GoatRouteName.PullRequestInlineComment)
    data class PullRequestReview(val params: GoatRouteParams = GoatRouteParams.None) : GoatRoute(GoatRouteName.PullRequestReview)
    data class PullRequestEdit(val params: GoatRouteParams = GoatRouteParams.None) : GoatRoute(GoatRouteName.PullRequestEdit)
    /** Forge Issues of a project; without one the screen picks the machine's or the last used project. */
    data class Issues(val environmentId: String? = null, val projectId: String? = null) : GoatRoute(GoatRouteName.Issues)
    data class IssueDetail(
        val environmentId: String,
        val projectId: String,
        val host: String,
        val repository: String,
        val number: Int,
    ) : GoatRoute(GoatRouteName.IssueDetail)
    /** [host] and [repository] come from a listed issue; the project names them otherwise. */
    data class IssueCreate(
        val environmentId: String,
        val projectId: String,
        val host: String? = null,
        val repository: String? = null,
    ) : GoatRoute(GoatRouteName.IssueCreate)
    /** A member bot's `botId` and the roster's environment (`BotsTabScreen.tsx:500-509`); both null for GOAT. */
    data class GoatBot(val botId: String? = null, val rosterEnvironmentId: String? = null) : GoatRoute(GoatRouteName.GoatBot)
    /** [prompt] is the text of a thread link (`?prompt=`): it fills the composer and is never sent by itself. */
    data class Thread(val target: GoatThreadTarget, val prompt: String? = null) : GoatRoute(GoatRouteName.Thread)
    /** RN NewTaskRouteParams (NewTaskRouteScreen.tsx:56-70): prompt-link params, incomingShareId, draftId, machine. */
    data class NewTaskProject(
        val defaultMachine: Boolean = false,
        val params: GoatRouteParams = GoatRouteParams.None,
    ) : GoatRoute(GoatRouteName.NewTaskProject)
    data object NewTaskEnvironment : GoatRoute(GoatRouteName.NewTaskEnvironment)
    data object NewTaskBranch : GoatRoute(GoatRouteName.NewTaskBranch)
    /** RN AddProject params: the machine to add the project on (`environmentId`, NewTaskRouteScreen.tsx:331-335). */
    data class AddProject(val params: GoatRouteParams = GoatRouteParams.None) : GoatRoute(GoatRouteName.AddProject)
    data class AddProjectRepository(val params: GoatRouteParams = GoatRouteParams.None) : GoatRoute(GoatRouteName.AddProjectRepository)
    data class AddProjectDestination(val params: GoatRouteParams = GoatRouteParams.None) : GoatRoute(GoatRouteName.AddProjectDestination)
    data class AddProjectLocal(val params: GoatRouteParams = GoatRouteParams.None) : GoatRoute(GoatRouteName.AddProjectLocal)
    data class AddProjectNew(val params: GoatRouteParams = GoatRouteParams.None) : GoatRoute(GoatRouteName.AddProjectNew)
    data object NewTaskFiles : GoatRoute(GoatRouteName.NewTaskFiles)
    data class NewTaskFile(val path: String) : GoatRoute(GoatRouteName.NewTaskFile)
    /** [fileName], [mimeType] and [sizeBytes] are RN's optional route params (AttachmentFileScreen.tsx:41-50), shown before the file loads. */
    data class NewTaskAttachment(
        val attachmentId: String,
        val fileName: String? = null,
        val mimeType: String? = null,
        val sizeBytes: Long? = null,
    ) : GoatRoute(GoatRouteName.NewTaskAttachment)
    data object NewTaskThreadSettings : GoatRoute(GoatRouteName.NewTaskThreadSettings)
    data object NewTaskModelPicker : GoatRoute(GoatRouteName.NewTaskModelPicker)
    data class ThreadTerminal(
        override val ref: GoatThreadRef,
        val terminal: GoatTerminalTarget = GoatTerminalTarget.New,
    ) : GoatRoute(GoatRouteName.ThreadTerminal), ThreadTool
    data class ThreadInspectorFullscreen(override val ref: GoatThreadRef) : GoatRoute(GoatRouteName.ThreadInspectorFullscreen), ThreadTool
    // Hook for Wave 11F (N5-203/N5-205): optional deviceKey (RN DevicePreviewRouteScreen.tsx:61-83,107).
    data class ThreadDevicePreview(
        override val ref: GoatThreadRef,
        val deviceKey: String? = null,
    ) : GoatRoute(GoatRouteName.ThreadDevicePreview), ThreadTool
    // Hook for Wave 11F (N5-203/N5-205): optional tabId and surface (RN BrowserPreviewRouteScreen.tsx:71-108).
    data class ThreadBrowserPreview(
        override val ref: GoatThreadRef,
        val tabId: String? = null,
        val surface: RemoteBrowserSurface = RemoteBrowserSurface.BROWSER,
    ) : GoatRoute(GoatRouteName.ThreadBrowserPreview), ThreadTool
    /** [turnRunId] opens the review on the changes of one turn. */
    data class ThreadReview(override val ref: GoatThreadRef, val turnRunId: String? = null) : GoatRoute(GoatRouteName.ThreadReview), ThreadTool
    data class ThreadReviewComment(override val ref: GoatThreadRef) : GoatRoute(GoatRouteName.ThreadReviewComment), ThreadTool
    data class ProjectFiles(val environmentId: String, val projectId: String, val cwd: String? = null, val projectName: String? = null) : GoatRoute(GoatRouteName.ProjectFiles)
    /** RN `ThreadFiles` params (ThreadFilesRouteScreen.tsx:256-263); the same screen serves a project. */
    data class ThreadFiles(val scope: GoatFilesScope) : GoatRoute(GoatRouteName.ThreadFiles)
    /** RN `ThreadFile` params (ThreadFilesRouteScreen.tsx:265-274): path segments and an optional line target. */
    data class ThreadFile(
        val scope: GoatFilesScope,
        val path: List<String>,
        val line: Int? = null,
    ) : GoatRoute(GoatRouteName.ThreadFile)
    data class ThreadMcpApp(
        override val ref: GoatThreadRef,
        val itemId: String,
        val conversationThreadId: String? = null,
        val revision: String? = null,
    ) : GoatRoute(GoatRouteName.ThreadMcpApp), ThreadTool
    /** [fileName], [mimeType] and [sizeBytes] are RN's optional route params (MessageAttachments.tsx:131-138), shown before the file loads. */
    data class ThreadAttachment(
        override val ref: GoatThreadRef,
        val attachmentId: String,
        val fileName: String? = null,
        val mimeType: String? = null,
        val sizeBytes: Long? = null,
    ) : GoatRoute(GoatRouteName.ThreadAttachment), ThreadTool
    data class ThreadSettingsSheet(override val ref: GoatThreadRef) : GoatRoute(GoatRouteName.ThreadSettingsSheet), ThreadTool
    data class ThreadModelPicker(override val ref: GoatThreadRef) : GoatRoute(GoatRouteName.ThreadModelPicker), ThreadTool
    data class ThreadQueue(override val ref: GoatThreadRef) : GoatRoute(GoatRouteName.ThreadQueue), ThreadTool
    data class ThreadBackgroundWork(override val ref: GoatThreadRef) : GoatRoute(GoatRouteName.ThreadBackgroundWork), ThreadTool
    data class ThreadAgents(override val ref: GoatThreadRef) : GoatRoute(GoatRouteName.ThreadAgents), ThreadTool
    data class GitOverview(override val ref: GoatThreadRef) : GoatRoute(GoatRouteName.GitOverview), ThreadTool
    data class ThreadPullRequests(override val ref: GoatThreadRef) : GoatRoute(GoatRouteName.ThreadPullRequests), ThreadTool
    data class GitCommit(override val ref: GoatThreadRef) : GoatRoute(GoatRouteName.GitCommit), ThreadTool
    data class GitBranches(override val ref: GoatThreadRef) : GoatRoute(GoatRouteName.GitBranches), ThreadTool
    /** RN passes the action to confirm (ThreadGitControls.tsx:279-283, GitConfirmSheet.tsx:28-32). */
    data class GitConfirm(
        override val ref: GoatThreadRef,
        val confirmAction: String? = null,
    ) : GoatRoute(GoatRouteName.GitConfirm), ThreadTool
    data object Settings : GoatRoute(GoatRouteName.Settings)
    data class SettingsEnvironmentDetail(val environmentId: String) : GoatRoute(GoatRouteName.SettingsEnvironmentDetail)
    data class SettingsOpenSourceLicense(val entryKey: String) : GoatRoute(GoatRouteName.SettingsOpenSourceLicense)
    data object SettingsLegal : GoatRoute(GoatRouteName.SettingsLegal)
    data object Connections : GoatRoute(GoatRouteName.Connections)
    data class ConnectionsNew(val params: GoatRouteParams = GoatRouteParams.None) : GoatRoute(GoatRouteName.ConnectionsNew)
    data class Pair(val params: GoatRouteParams = GoatRouteParams.None) : GoatRoute(GoatRouteName.Pair)

    /**
     * Every other Settings page: they take no typed params (`Stack.tsx:288-516`). Build one with
     * [settingsPageRoute], which refuses names that need params or are not Settings pages.
     */
    data class SettingsPage internal constructor(
        val page: GoatRouteName,
        val params: GoatRouteParams = GoatRouteParams.None,
    ) : GoatRoute(page)

    /** The Android presentation RN declares for this route. */
    val presentation: GoatRoutePresentation get() = name.presentation

    /** The header title RN sets, or null when the screen titles itself. */
    val title: String? get() = name.title

    /** The thread this route belongs to, when it is a thread or one of its tools. */
    val threadRef: GoatThreadRef?
        get() = when (this) {
            is Thread -> (target as? GoatThreadTarget.Existing)?.ref
            is ThreadTool -> ref
            is ThreadFiles -> scope.threadRef
            is ThreadFile -> scope.threadRef
            else -> null
        }

    companion object {
        /** The Settings pages without typed params; null for any other name. */
        fun settingsPageRoute(name: GoatRouteName, params: GoatRouteParams = GoatRouteParams.None): GoatRoute? {
            if (!name.isSettingsPage) return null
            if (name == GoatRouteName.SettingsEnvironmentDetail || name == GoatRouteName.SettingsOpenSourceLicense) {
                return null
            }
            return SettingsPage(name, params)
        }
    }
}
