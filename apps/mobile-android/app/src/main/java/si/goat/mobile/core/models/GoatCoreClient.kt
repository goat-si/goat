package si.goat.mobile.core.models

import java.time.LocalDate
import java.time.temporal.ChronoUnit
import si.goat.mobile.features.usage.UsageResolution
import kotlin.coroutines.AbstractCoroutineContextElement
import kotlin.coroutines.CoroutineContext
import kotlinx.coroutines.withContext
import kotlinx.coroutines.flow.StateFlow
import si.goat.mobile.features.prs.data.PullRequestCoreCalls
import si.goat.mobile.features.bots.chat.GoatBotFullService
import si.goat.mobile.features.bots.chat.UnconfiguredGoatBotFullService
import si.goat.mobile.features.settings.SettingsSuiteService
import si.goat.mobile.features.settings.UnconfiguredSettingsSuiteService
import si.goat.mobile.core.auth.AppPreferences
import si.goat.mobile.core.auth.AppThemeMode
import si.goat.mobile.features.threads.ComposerAttachHostCalls
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.devtools.DiffFileDetail
import si.goat.mobile.features.devtools.DiffScope
import si.goat.mobile.features.devtools.DiffSnapshot
import si.goat.mobile.features.devtools.FilePreviewResult
import si.goat.mobile.features.devtools.FileSearchMatchItem
import si.goat.mobile.features.devtools.FilesSnapshot
import si.goat.mobile.features.git.GitHostCalls
import si.goat.mobile.core.media.GoatRichContentHost
import si.goat.mobile.core.rpc.HOST_CALL_NOT_ATTACHED
import si.goat.mobile.core.media.MediaHostCalls
import si.goat.mobile.features.notes.NotesHostCalls
import si.goat.mobile.core.auth.NotificationPrivacyMode
import si.goat.mobile.core.auth.PairingState
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.features.devtools.PrActionKind
import si.goat.mobile.features.devtools.PrDetailItem
import si.goat.mobile.features.devtools.PrFilter
import si.goat.mobile.features.devtools.PrReviewCommentItem
import si.goat.mobile.features.devtools.PrSnapshot
import si.goat.mobile.features.devtools.PrSummaryItem
import si.goat.mobile.features.usage.ScopedUsageLedgerData
import si.goat.mobile.features.devtools.TerminalSessionItem
import si.goat.mobile.features.devtools.TerminalSnapshot
import si.goat.mobile.features.threads.ThreadDetailSnapshot
import si.goat.mobile.features.threads.ThreadRequestCalls
import si.goat.mobile.core.rpc.UnboundGoatCoreClient
import si.goat.mobile.features.usage.UsageFleetOverview
import si.goat.mobile.features.usage.UsageResetCreditOutcome
import si.goat.mobile.features.usage.UsageScopedTarget
import si.goat.mobile.features.usage.UsageSnapshotData
import si.goat.mobile.features.usage.UsageWindowRequest
import si.goat.mobile.core.auth.Wave12GCloudCoreCalls

/**
 * Boundary between the thin Jetpack Compose UI shell and the Rust UniFFI runtime (`M1-INT`)
 * plus extracted Android core libraries (`M2-A`).
 *
 * All connection orchestration, outbox delivery, SQLite projections, and pairing crypto belong
 * behind this interface so Compose holds presentation state only and `M3-INT` plugs in live
 * UniFFI handles with zero screen rewrites.
 */
interface GoatCoreClient :
    ThreadRequestCalls,
    Wave12GCloudCoreCalls,
    GoatRichContentHost,
    PullRequestCoreCalls,
    GitHostCalls,
    NotesHostCalls,
    MediaHostCalls,
    ComposerAttachHostCalls {
    val penChannel: PenChannel

    /** Host calls of the RN pairing and connection pages; not attached until the live client provides them. */
    val pairingHost: si.goat.mobile.features.pairing.pairing.PairingHost get() = si.goat.mobile.features.pairing.pairing.PairingHost.NotAttached

    val workspace: StateFlow<WorkspaceSnapshot>

    /** Native live subscriptions use environment::thread. Preview keeps local ids. */
    fun threadKey(environmentId: String, threadId: String): String = threadId

    val pairingState: StateFlow<PairingState>

    val preferences: StateFlow<AppPreferences>

    fun observeThread(threadId: String): StateFlow<ThreadDetailSnapshot?>

    /** Live streaming token stream for a single thread, observed inside leaf composables only. */
    fun observeStreamingDelta(threadId: String): StateFlow<String>

    suspend fun refreshWorkspace(): CoreActionResult

    // Pairing & host connection management
    suspend fun submitPairingLink(rawLink: String): CoreActionResult

    suspend fun switchActiveHost(hostId: String): CoreActionResult

    suspend fun reconnectActiveHost(): CoreActionResult

    suspend fun disconnectHost(hostId: String): CoreActionResult

    suspend fun removeHost(hostId: String): CoreActionResult

    // Bots
    // Threads
    suspend fun createThread(title: String? = null, botId: String? = null): Pair<CoreActionResult, String?>

    suspend fun toggleThreadPin(threadId: String): CoreActionResult

    suspend fun setThreadArchived(threadId: String, archived: Boolean): CoreActionResult

    suspend fun loadMoreThreads(): CoreActionResult

    // Priority Inbox
    suspend fun respondToInboxItem(itemId: String, approve: Boolean): CoreActionResult

    suspend fun answerInboxQuestion(itemId: String, answer: String): CoreActionResult

    suspend fun snoozeInboxItem(itemId: String, durationLabel: String): CoreActionResult

    suspend fun unsnoozeInboxItem(itemId: String): CoreActionResult

    suspend fun markInboxItemRead(itemId: String): CoreActionResult

    suspend fun markAllInboxRead(): CoreActionResult

    // Thread detail, composer & outbox
    suspend fun sendMessage(threadId: String, text: String): CoreActionResult

    suspend fun sendMessageWithOptions(
        threadId: String,
        text: String,
        selection: ComposerSelection,
        attachments: List<ComposerAttachment>,
    ): CoreActionResult

    suspend fun stopThreadRun(threadId: String): CoreActionResult

    suspend fun updateComposerSelection(
        threadId: String,
        selection: ComposerSelection,
    ): CoreActionResult

    suspend fun forkThreadFromMessage(threadId: String, messageId: String): Pair<CoreActionResult, String?> =
        CoreActionResult.Unavailable(HOST_CALL_NOT_ATTACHED) to null
    suspend fun loadOlderThreadHistory(threadId: String): CoreActionResult =
        CoreActionResult.Unavailable(HOST_CALL_NOT_ATTACHED)

    suspend fun retryOutboxItem(threadId: String, outboxId: String): CoreActionResult

    suspend fun cancelOutboxItem(threadId: String, outboxId: String): CoreActionResult

    suspend fun clearThreadUnreadBelow(threadId: String): CoreActionResult

    // Library / Settings & Volatile Cache
    suspend fun updateAppTheme(mode: AppThemeMode): CoreActionResult

    @Deprecated(
        message = "Routes only to the active appearance; use setThemeIdForAppearance(darkTheme, themeId) so Light and Dark themes are updated independently.",
        replaceWith = ReplaceWith("setThemeIdForAppearance(darkTheme, themeId)"),
    )
    suspend fun setThemeId(themeId: String): CoreActionResult =
        CoreActionResult.Unavailable("Theme preferences are not attached to this runtime yet.")

    suspend fun setThemeIdForAppearance(darkTheme: Boolean, themeId: String): CoreActionResult =
        CoreActionResult.Unavailable("Theme preferences are not attached to this runtime yet.")

    suspend fun setDynamicColorEnabled(enabled: Boolean): CoreActionResult

    suspend fun setNotificationPrivacy(mode: NotificationPrivacyMode): CoreActionResult

    suspend fun clearVolatileCache(): CoreActionResult

    // M4-A Developer Surfaces (1:1 mirror of iOS GoatCoreClientProtocol & Rust M1-H1)
    suspend fun loadDiffSnapshot(threadId: String?, scope: DiffScope): CoreValueResult<DiffSnapshot>

    suspend fun loadDiffFile(threadId: String?, scope: DiffScope, path: String): CoreValueResult<DiffFileDetail>

    suspend fun toggleDiffFileReviewed(threadId: String?, scope: DiffScope, path: String): CoreValueResult<Boolean>

    suspend fun loadDiffReviewComments(threadId: String?, path: String): CoreValueResult<List<PrReviewCommentItem>>

    suspend fun loadFilesSnapshot(threadId: String?, dirPath: String): CoreValueResult<FilesSnapshot>

    suspend fun setDirectoryExpanded(
        threadId: String?,
        dirPath: String,
        expanded: Boolean,
    ): CoreValueResult<FilesSnapshot>

    suspend fun loadFilePreview(
        threadId: String?,
        path: String,
        startLine: Int,
        endLine: Int,
    ): CoreValueResult<FilePreviewResult>

    suspend fun searchFiles(
        threadId: String?,
        query: String,
        limit: Int,
    ): CoreValueResult<List<FileSearchMatchItem>>

    suspend fun invalidateFilePath(threadId: String?, path: String): CoreValueResult<FilesSnapshot>

    suspend fun loadTerminalSnapshot(threadId: String?): CoreValueResult<TerminalSnapshot>

    suspend fun selectTerminalSession(sessionId: String): CoreValueResult<TerminalSnapshot>

    suspend fun createTerminalSession(
        threadId: String?,
        cwd: String?,
        title: String?,
    ): CoreValueResult<TerminalSessionItem>

    suspend fun sendTerminalInput(sessionId: String, input: String): CoreValueResult<TerminalSessionItem>

    suspend fun clearTerminalScrollback(sessionId: String): CoreValueResult<TerminalSessionItem>

    suspend fun reconnectTerminalSession(sessionId: String): CoreValueResult<TerminalSessionItem>

    suspend fun closeTerminalSession(sessionId: String): CoreValueResult<TerminalSnapshot>

    suspend fun loadPullRequests(filter: PrFilter): CoreValueResult<PrSnapshot>

    suspend fun loadPullRequestDetail(prId: String): CoreValueResult<PrDetailItem>

    suspend fun setPullRequestWatched(prId: String, watched: Boolean): CoreValueResult<PrSummaryItem>

    suspend fun performPullRequestAction(prId: String, action: PrActionKind): CoreValueResult<PrDetailItem>

    // New task (lane A9). Defaults fail as not attached; the live client (M3-INT) overrides them.

    /**
     * Whether this client attaches [newTaskCatalog] and the twelve new-task host calls below (N18-201).
     * Plain capability property: reading it must not create a client or touch a store.
     * `LiveGoatCoreClient` stays `false` until the live lane overrides [newTaskCatalog] and the twelve
     * new-task members; entry points keep the legacy [createThread] path while `false`.
     */
    val supportsNewTaskCatalog: Boolean get() = false

    /** Projects, environments and new-thread preferences (RN useProjects, workspaceConnections, mobilePreferences). */
    val newTaskCatalog: StateFlow<NewTaskCatalog> get() = NewTaskCatalog.notAttachedFlow

    /** The models of a project's environment (RN serverConfig providers, new-task-flow-provider.tsx). */
    suspend fun loadNewTaskModels(environmentId: String, projectId: String): CoreValueResult<NewTaskModelCatalog> =
        newTaskNotAttached()

    /** RN usePaginatedBranches / vcsEnvironment.readRefs for the project's workspace root: [query] filters on the host. */
    suspend fun loadNewTaskBranches(
        environmentId: String,
        projectId: String,
        query: String,
        cursor: String? = null,
    ): CoreValueResult<NewTaskBranchPage> = newTaskNotAttached()

    /** RN checkoutNewTaskBranch: a local draft checks the chosen branch out in the project folder. */
    suspend fun checkoutNewTaskBranch(
        environmentId: String,
        projectId: String,
        branch: String,
    ): CoreValueResult<NewTaskBranch> = newTaskNotAttached()

    /** RN enqueueThreadOutboxMessage with creation metadata: creates the thread with its first message. */
    suspend fun startNewTask(request: NewTaskStartRequest): CoreValueResult<NewTaskStarted> = newTaskNotAttached()

    /** RN useRememberThreadProject: saves the project a new thread last started in. */
    suspend fun rememberNewTaskProject(ref: NewTaskProjectRef): CoreActionResult =
        CoreActionResult.Unavailable(UnboundGoatCoreClient.DEFAULT_UNBOUND_REASON)

    /** RN composerPullRequests.linkedThreadsUncached: the unarchived thread linked to the pull request, or null. */
    suspend fun findPullRequestThread(
        environmentId: String,
        projectId: String,
        repository: String,
        number: Int,
    ): CoreValueResult<String?> = newTaskNotAttached()

    /** RN composerPullRequests.detail: the pull request's head branch and URL. */
    suspend fun loadPullRequestHead(
        environmentId: String,
        projectId: String,
        repository: String,
        number: Int,
    ): CoreValueResult<NewTaskPullRequestHead> = newTaskNotAttached()

    /** RN prepareFleetStartAttachments (composer-attachment-uploads.ts:318-340): uploads to the relaying host. */
    suspend fun prepareFleetStartAttachments(
        transportEnvironmentId: String,
        requestId: String,
        attachments: List<ComposerAttachment>,
    ): CoreValueResult<List<NewTaskUploadedAttachment>> = newTaskNotAttached()

    /** RN threadEnvironment.startTurn through the relaying host (NewTaskDraftScreen.tsx:938-989). */
    suspend fun startFleetThread(request: NewTaskFleetStartRequest): NewTaskFleetStartResult =
        NewTaskFleetStartResult.Refused(UnboundGoatCoreClient.DEFAULT_UNBOUND_REASON)

    /** RN onReconnectEnvironment (useRemoteConnections): the Environment picker's Reconnect now for one paired machine. */
    suspend fun reconnectNewTaskEnvironment(environmentId: String): CoreActionResult =
        CoreActionResult.Unavailable(UnboundGoatCoreClient.DEFAULT_UNBOUND_REASON)

    /**
     * RN projectEnvironment.readMachineNewThreadOptions (use-new-task-fleet.ts:133-163): loads a fleet machine's
     * projects and models through its relaying host into [newTaskCatalog]; a refusal carries the host's words.
     */
    suspend fun openNewTaskFleetMachine(transportEnvironmentId: String, machineEnvironmentId: String): CoreValueResult<Unit> =
        newTaskNotAttached()

    /** RN rememberExecutionMachine (NewTaskDraftScreen.tsx:980): the next New thread on [hostEnvironmentId] runs on this machine. */
    suspend fun rememberNewTaskExecutionMachine(hostEnvironmentId: String, machineEnvironmentId: String): CoreActionResult =
        CoreActionResult.Unavailable(UnboundGoatCoreClient.DEFAULT_UNBOUND_REASON)
    /**
     * Settings list and pages (RN SettingsRouteScreen and the Settings* route screens). Default: every call fails
     * as not attached until the live client (M3-INT) implements the host calls listed in SettingsSuiteService.
     */
    val settingsSuite: SettingsSuiteService get() = UnconfiguredSettingsSuiteService()

    /**
     * The GoatBot chat of one bot (RN GoatBot route: GOAT when both ids are null, else a member bot of the roster on
     * [rosterEnvironmentId], BotsTabScreen.tsx:495-511). Every call of the returned service targets that bot.
     * Default: not attached.
     */
    fun goatBotFull(botId: String?, rosterEnvironmentId: String?): GoatBotFullService = UnconfiguredGoatBotFullService()

    // Command palette (lane A10). Defaults fail as not attached until the live client implements them.

    /** RN useProjects (features/keyboard/CommandPalette.tsx:214): every project of the paired machines. */
    suspend fun loadPaletteProjects(): CoreValueResult<List<PaletteProject>> = PALETTE_HOST_NOT_ATTACHED

    /**
     * RN useThreadSearch(environmentIds, query) (state/queries.ts, CommandPalette.tsx:310-314): message matches
     * of a palette query on the connected machines.
     */
    suspend fun searchThreadMessages(
        environmentIds: List<String>,
        query: String,
    ): CoreValueResult<List<ThreadMessageSearchMatch>> = PALETTE_HOST_NOT_ATTACHED

    /**
     * RN Goat2HostMemoryProbe and isGoat2HostMemoryAvailable (features/settings/memoryReachability.logic.ts): whether
     * the machine serves its memory (a GOAT 2 host advertising the host_memory phone capability), which shows the
     * palette's "Open memory".
     */
    suspend fun hostMemoryAvailable(environmentId: String): CoreValueResult<Boolean> = PALETTE_HOST_NOT_ATTACHED

    // Usage, Subscription Limits & Fleet Telemetry (lane A13; live client wired by M3-INT)
    suspend fun loadUsageSummary(
        window: UsageWindowRequest,
        environmentIds: Set<String>? = null,
        refresh: Boolean = false,
    ): CoreValueResult<UsageSnapshotData> =
        CoreValueResult.Failure(USAGE_NOT_ATTACHED_REASON, isUnavailable = true)

    suspend fun loadScopedUsageLedger(
        target: UsageScopedTarget,
        refresh: Boolean = false,
    ): CoreValueResult<ScopedUsageLedgerData> =
        CoreValueResult.Failure(USAGE_NOT_ATTACHED_REASON, isUnavailable = true)

    suspend fun refreshUsageLimits(
        environmentIds: Set<String>? = null,
    ): CoreValueResult<UsageSnapshotData> =
        CoreValueResult.Failure(USAGE_NOT_ATTACHED_REASON, isUnavailable = true)

    suspend fun consumeUsageResetCredit(
        environmentId: String,
        accountId: String,
        creditId: String? = null,
    ): CoreValueResult<UsageResetCreditOutcome> =
        CoreValueResult.Failure(USAGE_NOT_ATTACHED_REASON, isUnavailable = true)

    suspend fun enableCursorKeychainUsage(environmentId: String): CoreActionResult =
        CoreActionResult.Unavailable(USAGE_NOT_ATTACHED_REASON)

    suspend fun loadFleetUsageSnapshot(): CoreValueResult<UsageFleetOverview> =
        CoreValueResult.Failure(USAGE_NOT_ATTACHED_REASON, isUnavailable = true)

    companion object {
        const val USAGE_NOT_ATTACHED_REASON =
            "Usage telemetry is not attached to this runtime yet."
    }
}

/** The usage window a scoped ledger request is for; it travels with the request through every client wrapper. */
internal class ScopedUsageWindow(val window: UsageWindowRequest) : AbstractCoroutineContextElement(ScopedUsageWindow) {
    companion object Key : CoroutineContext.Key<ScopedUsageWindow>
}

/**
 * Loads the scoped usage ledger for [window]. An extension, so a client that delegates to another one still
 * answers with its own [GoatCoreClient.loadScopedUsageLedger].
 */
suspend fun GoatCoreClient.loadScopedUsageLedger(
    target: UsageScopedTarget,
    window: UsageWindowRequest,
    refresh: Boolean = false,
): CoreValueResult<ScopedUsageLedgerData> =
    withContext(ScopedUsageWindow(window)) { loadScopedUsageLedger(target, refresh) }

internal val ALL_TIME_USAGE_WINDOW = UsageWindowRequest("1970-01-01", "2099-12-31", "UTC")

/** The ledger window (Rust UsageLedgerWindowTotals) that holds a machine's totals for [window]. */
internal fun usageTotalsKey(window: UsageWindowRequest): String {
    if (window.resolution == UsageResolution.HOUR) return "today"
    val since = runCatching { LocalDate.parse(window.sinceDay.trim()) }.getOrNull() ?: return "all"
    val until = runCatching { LocalDate.parse(window.untilDay.trim()) }.getOrNull() ?: return "all"
    return when (ChronoUnit.DAYS.between(since, until) + 1) {
        in Long.MIN_VALUE..1L -> "today"
        in 2L..8L -> "week7d"
        in 9L..35L -> "month30d"
        in 36L..92L -> "quarter90d"
        else -> "all"
    }
}
