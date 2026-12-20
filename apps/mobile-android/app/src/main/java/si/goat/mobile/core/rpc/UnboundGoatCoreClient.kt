package si.goat.mobile.core.rpc

import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import si.goat.mobile.core.auth.AppPreferences
import si.goat.mobile.core.storage.AppPreferencesStore
import si.goat.mobile.core.auth.AppThemeMode
import si.goat.mobile.core.auth.ClientCacheSummary
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.devtools.DiffFileDetail
import si.goat.mobile.features.devtools.DiffScope
import si.goat.mobile.features.devtools.DiffSnapshot
import si.goat.mobile.features.devtools.FilePreviewResult
import si.goat.mobile.features.devtools.FileSearchMatchItem
import si.goat.mobile.features.devtools.FilesSnapshot
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.auth.NotificationPrivacyMode
import si.goat.mobile.core.auth.PairingState
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.features.devtools.PrActionKind
import si.goat.mobile.features.devtools.PrDetailItem
import si.goat.mobile.features.devtools.PrFilter
import si.goat.mobile.features.devtools.PrReviewCommentItem
import si.goat.mobile.features.devtools.PrSnapshot
import si.goat.mobile.features.devtools.PrSummaryItem
import si.goat.mobile.features.threads.ProviderApprovalDecision
import si.goat.mobile.features.devtools.TerminalSessionItem
import si.goat.mobile.features.devtools.TerminalSnapshot
import si.goat.mobile.features.threads.ThreadDetailSnapshot
import si.goat.mobile.core.models.WorkspaceSnapshot

/**
 * Honest default binding used before `M1-INT` UniFFI `.so` + Kotlin bindings and `M2-A`
 * `native/android/libs` modules are linked. Never fabricates fake host data or fake remote success,
 * and inherits [GoatCoreClient] superinterface not-attached defaults (`HOST_CALL_NOT_ATTACHED`,
 * `USAGE_NOT_ATTACHED_REASON`, `PALETTE_HOST_NOT_ATTACHED`).
 */
class UnboundGoatCoreClient(
    override val penChannel: PenChannel = PenChannel.fromBuildConfig(),
    private val unboundReason: String = DEFAULT_UNBOUND_REASON,
    private val preferencesStore: AppPreferencesStore? = null,
) : GoatCoreClient {

    private val _workspace = MutableStateFlow(
        WorkspaceSnapshot(
            connectionState = CoreConnectionState.Unbound(unboundReason),
            activeEnvironmentName = null,
            accountInitial = "G",
            needsYouCount = 0,
            bots = emptyList(),
            threads = emptyList(),
            inboxItems = emptyList(),
            librarySections = emptyList(),
            hosts = emptyList(),
            cacheSummary = ClientCacheSummary(
                volatileBytes = 0L,
                cachedThreadsCount = 0,
                cachedMessagesCount = 0,
                durableMetadataPreserved = true,
            ),
        ),
    )
    override val workspace: StateFlow<WorkspaceSnapshot> = _workspace.asStateFlow()
    override val supportsNewTaskCatalog: Boolean = false
    override val pairingState: StateFlow<PairingState> = MutableStateFlow<PairingState>(PairingState.Unbound(unboundReason)).asStateFlow()

    private val preferencesLock = Any()
    private val _preferences = MutableStateFlow(preferencesStore?.load() ?: AppPreferences())
    override val preferences: StateFlow<AppPreferences> = _preferences.asStateFlow()

    private val emptyThread = MutableStateFlow<ThreadDetailSnapshot?>(null).asStateFlow()
    private val emptyDelta = MutableStateFlow("").asStateFlow()

    override fun observeThread(threadId: String): StateFlow<ThreadDetailSnapshot?> = emptyThread
    override fun observeStreamingDelta(threadId: String): StateFlow<String> = emptyDelta

    private fun unavailable(): CoreActionResult = CoreActionResult.Unavailable(unboundReason)
    private fun <T> unavailableValue(): CoreValueResult<T> = CoreValueResult.Failure(unboundReason, isUnavailable = true)

    private fun updatePreferences(transform: (AppPreferences) -> AppPreferences): CoreActionResult {
        synchronized(preferencesLock) {
            val next = transform(_preferences.value)
            _preferences.value = next
            preferencesStore?.save(next)
        }
        return CoreActionResult.Accepted
    }

    override suspend fun refreshWorkspace() = unavailable()
    override suspend fun submitPairingLink(rawLink: String) =
        if (rawLink.isBlank()) CoreActionResult.Rejected("Enter a GOAT 2 pairing link or code.") else unavailable()
    override suspend fun switchActiveHost(hostId: String) = unavailable()
    override suspend fun reconnectActiveHost() = unavailable()
    override suspend fun disconnectHost(hostId: String) = unavailable()
    override suspend fun removeHost(hostId: String) = unavailable()
    override suspend fun createThread(title: String?, botId: String?) = unavailable() to null
    override suspend fun toggleThreadPin(threadId: String) = unavailable()
    override suspend fun setThreadArchived(threadId: String, archived: Boolean) = unavailable()
    override suspend fun loadMoreThreads() = unavailable()
    override suspend fun respondToInboxItem(itemId: String, approve: Boolean) = unavailable()
    override suspend fun answerInboxQuestion(itemId: String, answer: String) =
        if (answer.isBlank()) CoreActionResult.Rejected("Enter an answer before submitting.") else unavailable()
    override suspend fun snoozeInboxItem(itemId: String, durationLabel: String) = unavailable()
    override suspend fun unsnoozeInboxItem(itemId: String) = unavailable()
    override suspend fun markInboxItemRead(itemId: String) = unavailable()
    override suspend fun markAllInboxRead() = unavailable()
    override suspend fun sendMessage(threadId: String, text: String) =
        if (text.isBlank()) CoreActionResult.Rejected("Message text cannot be empty.") else unavailable()
    override suspend fun sendMessageWithOptions(threadId: String, text: String, selection: ComposerSelection, attachments: List<ComposerAttachment>) =
        if (text.isBlank() && attachments.isEmpty()) CoreActionResult.Rejected("Message text cannot be empty.") else unavailable()
    override suspend fun stopThreadRun(threadId: String) = unavailable()
    override suspend fun updateComposerSelection(threadId: String, selection: ComposerSelection) = unavailable()
    override suspend fun respondToApproval(threadId: String, requestId: String, decision: ProviderApprovalDecision) = unavailable()
    override suspend fun submitUserInput(threadId: String, requestId: String, answers: Map<String, List<String>>) = unavailable()
    override suspend fun dismissUserInput(threadId: String, requestId: String) = unavailable()
    override suspend fun forkThreadFromMessage(threadId: String, messageId: String) = unavailable() to null
    override suspend fun loadOlderThreadHistory(threadId: String) = unavailable()
    override suspend fun respondToInlineApproval(threadId: String, approvalId: String, approve: Boolean) = unavailable()
    override suspend fun answerInlineAsk(threadId: String, askId: String, answer: String, attachments: List<ComposerAttachment>) =
        if (answer.isBlank() && attachments.isEmpty()) CoreActionResult.Rejected("Select or type an answer first.") else unavailable()
    override suspend fun retryOutboxItem(threadId: String, outboxId: String) = unavailable()
    override suspend fun cancelOutboxItem(threadId: String, outboxId: String) = unavailable()
    override suspend fun clearThreadUnreadBelow(threadId: String) = CoreActionResult.Accepted

    override suspend fun updateAppTheme(mode: AppThemeMode) = updatePreferences { it.copy(themeMode = mode) }

    @Deprecated(
        message = "Routes only to the active appearance; use setThemeIdForAppearance(darkTheme, themeId) so Light and Dark themes are updated independently.",
        replaceWith = ReplaceWith("setThemeIdForAppearance(darkTheme, themeId)"),
    )
    @Suppress("DEPRECATION")
    override suspend fun setThemeId(themeId: String): CoreActionResult {
        val systemDark = preferencesStore?.isSystemDarkTheme() == true
        return updatePreferences { it.withThemeId(themeId, systemDarkTheme = systemDark) }
    }

    override suspend fun setThemeIdForAppearance(darkTheme: Boolean, themeId: String) =
        updatePreferences { it.withThemeIdForAppearance(darkTheme, themeId) }
    override suspend fun setDynamicColorEnabled(enabled: Boolean) = updatePreferences { it.withDynamicColorEnabled(enabled) }
    override suspend fun setNotificationPrivacy(mode: NotificationPrivacyMode) = updatePreferences { it.copy(notificationPrivacy = mode) }

    override suspend fun clearVolatileCache(): CoreActionResult {
        _workspace.update { current ->
            current.copy(
                cacheSummary = current.cacheSummary.copy(
                    volatileBytes = 0L,
                    cachedThreadsCount = 0,
                    cachedMessagesCount = 0,
                    durableMetadataPreserved = true,
                    lastClearedLabel = "Just now",
                ),
            )
        }
        return CoreActionResult.Accepted
    }

    override suspend fun loadDiffSnapshot(threadId: String?, scope: DiffScope) = unavailableValue<DiffSnapshot>()
    override suspend fun loadDiffFile(threadId: String?, scope: DiffScope, path: String) = unavailableValue<DiffFileDetail>()
    override suspend fun toggleDiffFileReviewed(threadId: String?, scope: DiffScope, path: String) = unavailableValue<Boolean>()
    override suspend fun loadDiffReviewComments(threadId: String?, path: String) = unavailableValue<List<PrReviewCommentItem>>()
    override suspend fun loadFilesSnapshot(threadId: String?, dirPath: String) = unavailableValue<FilesSnapshot>()
    override suspend fun setDirectoryExpanded(threadId: String?, dirPath: String, expanded: Boolean) = unavailableValue<FilesSnapshot>()
    override suspend fun loadFilePreview(threadId: String?, path: String, startLine: Int, endLine: Int) = unavailableValue<FilePreviewResult>()
    override suspend fun searchFiles(threadId: String?, query: String, limit: Int) = unavailableValue<List<FileSearchMatchItem>>()
    override suspend fun invalidateFilePath(threadId: String?, path: String) = unavailableValue<FilesSnapshot>()
    override suspend fun loadTerminalSnapshot(threadId: String?) = unavailableValue<TerminalSnapshot>()
    override suspend fun selectTerminalSession(sessionId: String) = unavailableValue<TerminalSnapshot>()
    override suspend fun createTerminalSession(threadId: String?, cwd: String?, title: String?) = unavailableValue<TerminalSessionItem>()
    override suspend fun sendTerminalInput(sessionId: String, input: String) = unavailableValue<TerminalSessionItem>()
    override suspend fun clearTerminalScrollback(sessionId: String) = unavailableValue<TerminalSessionItem>()
    override suspend fun reconnectTerminalSession(sessionId: String) = unavailableValue<TerminalSessionItem>()
    override suspend fun closeTerminalSession(sessionId: String) = unavailableValue<TerminalSnapshot>()
    override suspend fun loadPullRequests(filter: PrFilter) = unavailableValue<PrSnapshot>()
    override suspend fun loadPullRequestDetail(prId: String) = unavailableValue<PrDetailItem>()
    override suspend fun setPullRequestWatched(prId: String, watched: Boolean) = unavailableValue<PrSummaryItem>()
    override suspend fun performPullRequestAction(prId: String, action: PrActionKind) = unavailableValue<PrDetailItem>()

    companion object {
        const val DEFAULT_UNBOUND_REASON =
            "Rust client core (M1-INT) is not linked into this scaffold build yet."
    }
}
