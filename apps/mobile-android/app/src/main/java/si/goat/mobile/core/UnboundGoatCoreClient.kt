package si.goat.mobile.core

import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update

/**
 * Honest default binding used before `M1-INT` UniFFI `.so` + Kotlin bindings and `M2-A`
 * `native/android/libs` modules are linked. Never fabricates fake host data or fake remote success.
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
            librarySections = DEFAULT_LIBRARY_SECTIONS,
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

    private val _pairingState = MutableStateFlow<PairingState>(
        PairingState.Unbound(unboundReason),
    )
    override val pairingState: StateFlow<PairingState> = _pairingState.asStateFlow()

    private val preferencesLock = Any()
    private val _preferences = MutableStateFlow(preferencesStore?.load() ?: AppPreferences())
    override val preferences: StateFlow<AppPreferences> = _preferences.asStateFlow()

    private val emptyThread = MutableStateFlow<ThreadDetailSnapshot?>(null).asStateFlow()
    private val emptyDelta = MutableStateFlow("").asStateFlow()

    override fun observeThread(threadId: String): StateFlow<ThreadDetailSnapshot?> = emptyThread

    override fun observeStreamingDelta(threadId: String): StateFlow<String> = emptyDelta

    override suspend fun refreshWorkspace(): CoreActionResult =
        CoreActionResult.Unavailable(unboundReason)

    override suspend fun submitPairingLink(rawLink: String): CoreActionResult {
        if (rawLink.isBlank()) {
            return CoreActionResult.Rejected("Enter a GOAT 2 pairing link or code.")
        }
        return CoreActionResult.Unavailable(unboundReason)
    }

    override suspend fun switchActiveHost(hostId: String): CoreActionResult =
        CoreActionResult.Unavailable(unboundReason)

    override suspend fun reconnectActiveHost(): CoreActionResult =
        CoreActionResult.Unavailable(unboundReason)

    override suspend fun disconnectHost(hostId: String): CoreActionResult =
        CoreActionResult.Unavailable(unboundReason)

    override suspend fun removeHost(hostId: String): CoreActionResult =
        CoreActionResult.Unavailable(unboundReason)

    override suspend fun launchBotQuickPrompt(
        botId: String,
        prompt: String,
    ): Pair<CoreActionResult, String?> {
        if (prompt.isBlank()) {
            return CoreActionResult.Rejected("Enter a prompt to launch this bot.") to null
        }
        return CoreActionResult.Unavailable(unboundReason) to null
    }

    override suspend fun createThread(
        title: String?,
        botId: String?,
    ): Pair<CoreActionResult, String?> = CoreActionResult.Unavailable(unboundReason) to null

    override suspend fun toggleThreadPin(threadId: String): CoreActionResult =
        CoreActionResult.Unavailable(unboundReason)

    override suspend fun setThreadArchived(threadId: String, archived: Boolean): CoreActionResult =
        CoreActionResult.Unavailable(unboundReason)

    override suspend fun loadMoreThreads(): CoreActionResult =
        CoreActionResult.Unavailable(unboundReason)

    override suspend fun respondToInboxItem(itemId: String, approve: Boolean): CoreActionResult =
        CoreActionResult.Unavailable(unboundReason)

    override suspend fun answerInboxQuestion(itemId: String, answer: String): CoreActionResult {
        if (answer.isBlank()) {
            return CoreActionResult.Rejected("Enter an answer before submitting.")
        }
        return CoreActionResult.Unavailable(unboundReason)
    }

    override suspend fun snoozeInboxItem(itemId: String, durationLabel: String): CoreActionResult =
        CoreActionResult.Unavailable(unboundReason)

    override suspend fun unsnoozeInboxItem(itemId: String): CoreActionResult =
        CoreActionResult.Unavailable(unboundReason)

    override suspend fun markInboxItemRead(itemId: String): CoreActionResult =
        CoreActionResult.Unavailable(unboundReason)

    override suspend fun markAllInboxRead(): CoreActionResult =
        CoreActionResult.Unavailable(unboundReason)

    override suspend fun sendMessage(threadId: String, text: String): CoreActionResult {
        if (text.isBlank()) {
            return CoreActionResult.Rejected("Message text cannot be empty.")
        }
        return CoreActionResult.Unavailable(unboundReason)
    }

    override suspend fun sendMessageWithOptions(
        threadId: String,
        text: String,
        selection: ComposerSelection,
        attachments: List<ComposerAttachment>,
    ): CoreActionResult {
        if (text.isBlank() && attachments.isEmpty()) {
            return CoreActionResult.Rejected("Message text cannot be empty.")
        }
        return CoreActionResult.Unavailable(unboundReason)
    }

    override suspend fun stopThreadRun(threadId: String): CoreActionResult =
        CoreActionResult.Unavailable(unboundReason)

    override suspend fun updateComposerSelection(
        threadId: String,
        selection: ComposerSelection,
    ): CoreActionResult = CoreActionResult.Unavailable(unboundReason)

    override suspend fun respondToApproval(threadId: String, requestId: String, decision: ProviderApprovalDecision): CoreActionResult = CoreActionResult.Unavailable(unboundReason)
    override suspend fun submitUserInput(threadId: String, requestId: String, answers: Map<String, List<String>>): CoreActionResult = CoreActionResult.Unavailable(unboundReason)
    override suspend fun dismissUserInput(threadId: String, requestId: String): CoreActionResult = CoreActionResult.Unavailable(unboundReason)
    override suspend fun forkThreadFromMessage(threadId: String, messageId: String): Pair<CoreActionResult, String?> = CoreActionResult.Unavailable(unboundReason) to null
    override suspend fun loadOlderThreadHistory(threadId: String): CoreActionResult = CoreActionResult.Unavailable(unboundReason)
    override suspend fun respondToInlineApproval(
        threadId: String,
        approvalId: String,
        approve: Boolean,
    ): CoreActionResult = CoreActionResult.Unavailable(unboundReason)

    override suspend fun answerInlineAsk(
        threadId: String,
        askId: String,
        answer: String,
        attachments: List<ComposerAttachment>,
    ): CoreActionResult {
        if (answer.isBlank() && attachments.isEmpty()) {
            return CoreActionResult.Rejected("Select or type an answer first.")
        }
        return CoreActionResult.Unavailable(unboundReason)
    }

    override suspend fun retryOutboxItem(threadId: String, outboxId: String): CoreActionResult =
        CoreActionResult.Unavailable(unboundReason)

    override suspend fun cancelOutboxItem(threadId: String, outboxId: String): CoreActionResult =
        CoreActionResult.Unavailable(unboundReason)

    override suspend fun clearThreadUnreadBelow(threadId: String): CoreActionResult =
        CoreActionResult.Accepted

    override suspend fun updateAppTheme(mode: AppThemeMode): CoreActionResult {
        updatePreferences { it.copy(themeMode = mode) }
        return CoreActionResult.Accepted
    }

    @Deprecated(
        message = "Routes only to the active appearance; use setThemeIdForAppearance(darkTheme, themeId) so Light and Dark themes are updated independently.",
        replaceWith = ReplaceWith("setThemeIdForAppearance(darkTheme, themeId)"),
    )
    @Suppress("DEPRECATION")
    override suspend fun setThemeId(themeId: String): CoreActionResult {
        val systemDark = preferencesStore?.isSystemDarkTheme() == true
        updatePreferences { it.withThemeId(themeId, systemDarkTheme = systemDark) }
        return CoreActionResult.Accepted
    }

    override suspend fun setThemeIdForAppearance(darkTheme: Boolean, themeId: String): CoreActionResult {
        updatePreferences { it.withThemeIdForAppearance(darkTheme, themeId) }
        return CoreActionResult.Accepted
    }

    override suspend fun setDynamicColorEnabled(enabled: Boolean): CoreActionResult {
        updatePreferences { it.withDynamicColorEnabled(enabled) }
        return CoreActionResult.Accepted
    }

    override suspend fun setNotificationPrivacy(mode: NotificationPrivacyMode): CoreActionResult {
        updatePreferences { it.copy(notificationPrivacy = mode) }
        return CoreActionResult.Accepted
    }

    private fun updatePreferences(transform: (AppPreferences) -> AppPreferences) {
        synchronized(preferencesLock) {
            val next = transform(_preferences.value)
            _preferences.value = next
            preferencesStore?.save(next)
        }
    }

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

    override suspend fun loadDiffSnapshot(threadId: String?, scope: DiffScope): CoreValueResult<DiffSnapshot> =
        CoreValueResult.Failure(unboundReason, isUnavailable = true)

    override suspend fun loadDiffFile(
        threadId: String?,
        scope: DiffScope,
        path: String,
    ): CoreValueResult<DiffFileDetail> = CoreValueResult.Failure(unboundReason, isUnavailable = true)

    override suspend fun toggleDiffFileReviewed(
        threadId: String?,
        scope: DiffScope,
        path: String,
    ): CoreValueResult<Boolean> = CoreValueResult.Failure(unboundReason, isUnavailable = true)

    override suspend fun loadDiffReviewComments(
        threadId: String?,
        path: String,
    ): CoreValueResult<List<PrReviewCommentItem>> = CoreValueResult.Failure(unboundReason, isUnavailable = true)

    override suspend fun loadFilesSnapshot(threadId: String?, dirPath: String): CoreValueResult<FilesSnapshot> =
        CoreValueResult.Failure(unboundReason, isUnavailable = true)

    override suspend fun setDirectoryExpanded(
        threadId: String?,
        dirPath: String,
        expanded: Boolean,
    ): CoreValueResult<FilesSnapshot> = CoreValueResult.Failure(unboundReason, isUnavailable = true)

    override suspend fun loadFilePreview(
        threadId: String?,
        path: String,
        startLine: Int,
        endLine: Int,
    ): CoreValueResult<FilePreviewResult> = CoreValueResult.Failure(unboundReason, isUnavailable = true)

    override suspend fun searchFiles(
        threadId: String?,
        query: String,
        limit: Int,
    ): CoreValueResult<List<FileSearchMatchItem>> = CoreValueResult.Failure(unboundReason, isUnavailable = true)

    override suspend fun invalidateFilePath(threadId: String?, path: String): CoreValueResult<FilesSnapshot> =
        CoreValueResult.Failure(unboundReason, isUnavailable = true)

    override suspend fun loadTerminalSnapshot(threadId: String?): CoreValueResult<TerminalSnapshot> =
        CoreValueResult.Failure(unboundReason, isUnavailable = true)

    override suspend fun selectTerminalSession(sessionId: String): CoreValueResult<TerminalSnapshot> =
        CoreValueResult.Failure(unboundReason, isUnavailable = true)

    override suspend fun createTerminalSession(
        threadId: String?,
        cwd: String?,
        title: String?,
    ): CoreValueResult<TerminalSessionItem> = CoreValueResult.Failure(unboundReason, isUnavailable = true)

    override suspend fun sendTerminalInput(
        sessionId: String,
        input: String,
    ): CoreValueResult<TerminalSessionItem> = CoreValueResult.Failure(unboundReason, isUnavailable = true)

    override suspend fun clearTerminalScrollback(sessionId: String): CoreValueResult<TerminalSessionItem> =
        CoreValueResult.Failure(unboundReason, isUnavailable = true)

    override suspend fun reconnectTerminalSession(sessionId: String): CoreValueResult<TerminalSessionItem> =
        CoreValueResult.Failure(unboundReason, isUnavailable = true)

    override suspend fun closeTerminalSession(sessionId: String): CoreValueResult<TerminalSnapshot> =
        CoreValueResult.Failure(unboundReason, isUnavailable = true)

    override suspend fun loadPullRequests(filter: PrFilter): CoreValueResult<PrSnapshot> =
        CoreValueResult.Failure(unboundReason, isUnavailable = true)

    override suspend fun loadPullRequestDetail(prId: String): CoreValueResult<PrDetailItem> =
        CoreValueResult.Failure(unboundReason, isUnavailable = true)

    override suspend fun setPullRequestWatched(prId: String, watched: Boolean): CoreValueResult<PrSummaryItem> =
        CoreValueResult.Failure(unboundReason, isUnavailable = true)

    override suspend fun performPullRequestAction(
        prId: String,
        action: PrActionKind,
    ): CoreValueResult<PrDetailItem> = CoreValueResult.Failure(unboundReason, isUnavailable = true)

    companion object {
        const val DEFAULT_UNBOUND_REASON =
            "Rust client core (M1-INT) is not linked into this scaffold build yet."

        val DEFAULT_LIBRARY_SECTIONS: List<LibrarySectionSummary> = listOf(
            LibrarySectionSummary(
                id = LibrarySectionId.NOTES,
                title = "Notes",
                subtitle = "Shared project notes and drafts",
                itemCount = null,
            ),
            LibrarySectionSummary(
                id = LibrarySectionId.ARTIFACTS,
                title = "Artifacts",
                subtitle = "Saved reports, diagrams, and previews",
                itemCount = null,
            ),
            LibrarySectionSummary(
                id = LibrarySectionId.PULL_REQUESTS,
                title = "Pull Requests",
                subtitle = "Open reviews and merge checks",
                itemCount = null,
            ),
            LibrarySectionSummary(
                id = LibrarySectionId.MEDIA_STUDIO,
                title = "Media Studio",
                subtitle = "Generated images and captures",
                itemCount = null,
            ),
            LibrarySectionSummary(
                id = LibrarySectionId.USAGE,
                title = "Usage",
                subtitle = "Provider quotas and token ledger",
                itemCount = null,
            ),
            LibrarySectionSummary(
                id = LibrarySectionId.ARCHIVE,
                title = "Archive",
                subtitle = "Archived threads across environments",
                itemCount = null,
            ),
        )
    }
}
