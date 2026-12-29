package si.goat.mobile.features.settings

import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharedFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.onSubscription
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.features.settings.account.PR_ROUTING_CONTROL_PREFIX
import si.goat.mobile.features.settings.memory.MemoryUndoController
import si.goat.mobile.features.settings.memory.MemoryUndoNoticeStore
import si.goat.mobile.features.settings.pages.SettingsControlIds
import si.goat.mobile.features.settings.pages.SettingsMutation

/** A part of Settings that has to be asked for. Each loads on its own, so a silent computer holds back only its own pages. */
enum class SettingsHostSection { HOST_SETTINGS, SCHEDULED_TASKS, MEMORY, CHANNELS, BOTS, ACCOUNT, CONNECTORS, STORAGE }

/** Settings while a load runs: [snapshot] is correct for this phone's own settings and for every section in [settled]. */
data class SettingsPartialSnapshot(val snapshot: SettingsSuiteSnapshot, val settled: Set<SettingsHostSection> = emptySet())

/** What the live service offers besides the finished snapshot. */
internal interface SettingsPartialSource {
    /** Settings from this phone's own preferences and what the computers already sent. Asks no computer. */
    fun localSnapshot(): SettingsSuiteSnapshot

    /** One value per section that settled during a load. */
    val partials: SharedFlow<SettingsPartialSnapshot>

    /** Underlying live workspace stream for host/pairing/connection changes even behind overlays. */
    val workspaceChanges: StateFlow<WorkspaceSnapshot>
}

/** The live service itself, or the one behind the attached client's wrapper. Preview and test services have none. */
internal fun settingsPartialSource(service: SettingsSuiteService): SettingsPartialSource? =
    service as? SettingsPartialSource ?: AttachedLiveSettings.behind(service)

/** The sections a page needs before it can be drawn. Null means it needs the finished snapshot. */
internal val SettingsRoute.neededSections: Set<SettingsHostSection>?
    get() = when (this) {
        SettingsRoute.ACCOUNT_DELETE -> null
        SettingsRoute.NOTIFICATIONS, SettingsRoute.KEYBOARD, SettingsRoute.THREAD_BEHAVIOR, SettingsRoute.NEW_THREADS,
        SettingsRoute.SOURCE_CONTROL, SettingsRoute.AGENT_BEHAVIOR, SettingsRoute.MAINTENANCE,
        -> setOf(SettingsHostSection.HOST_SETTINGS)
        SettingsRoute.GOAT_BOT -> setOf(SettingsHostSection.HOST_SETTINGS, SettingsHostSection.BOTS)
        SettingsRoute.CHANNELS -> setOf(SettingsHostSection.CHANNELS)
        SettingsRoute.CONNECTORS, SettingsRoute.AGENT_APPROVALS -> setOf(SettingsHostSection.CONNECTORS)
        SettingsRoute.MEMORY -> setOf(SettingsHostSection.HOST_SETTINGS, SettingsHostSection.MEMORY)
        SettingsRoute.CLIENT_STORAGE -> setOf(SettingsHostSection.STORAGE)
        // Account shows its own "checking" row, and the task list asks for its rows itself.
        else -> emptySet()
    }

/** What can be shown now: the finished snapshot, or the one of the running load. */
internal val SettingsSuiteUiState.visibleSnapshot: SettingsSuiteSnapshot?
    get() = (loadState as? SettingsSuiteLoadState.Loaded)?.snapshot ?: partial?.snapshot

/**
 * The snapshot [route] can be drawn from, or null while a section it needs is still loading. An action that finishes
 * during the first load stores a snapshot too, but that says nothing about the sections still on their way.
 */
internal fun SettingsSuiteUiState.snapshotFor(route: SettingsRoute): SettingsSuiteSnapshot? {
    val settled = partial?.settled ?: return visibleSnapshot
    val needed = route.neededSections ?: return null
    val snapshot = visibleSnapshot?.takeIf { settled.containsAll(needed) } ?: return null
    return if (SettingsHostSection.ACCOUNT in settled) snapshot else snapshot.copy(webSessionsLoading = true)
}

/** Applies [change] to the snapshot on screen, whether the first load has finished or not. */
internal fun SettingsSuiteUiState.withVisibleSnapshot(change: (SettingsSuiteSnapshot) -> SettingsSuiteSnapshot): SettingsSuiteUiState = copy(
    loadState = (loadState as? SettingsSuiteLoadState.Loaded)?.let { SettingsSuiteLoadState.Loaded(change(it.snapshot)) } ?: loadState,
    partial = partial?.let { it.copy(snapshot = change(it.snapshot)) },
)

private val PHONE_SETTINGS = setOf(
    SettingsControlIds.APPEARANCE_SCHEME, SettingsControlIds.APPEARANCE_PALETTE, SettingsControlIds.APPEARANCE_MATERIAL_YOU,
    SettingsControlIds.APPEARANCE_LIGHT_THEME, SettingsControlIds.APPEARANCE_DARK_THEME, SettingsControlIds.APPEARANCE_BOTH_THEMES,
    SettingsControlIds.APPEARANCE_SYNC_COMPUTER, SettingsControlIds.APPEARANCE_TEXT_SIZE, SettingsControlIds.APPEARANCE_RENDER_MATH,
    SettingsControlIds.APPEARANCE_TERMINAL_CUSTOM, SettingsControlIds.APPEARANCE_TERMINAL_SIZE, SettingsControlIds.APPEARANCE_TERMINAL_SIZE_HALF,
    SettingsControlIds.APPEARANCE_CODE_CUSTOM, SettingsControlIds.APPEARANCE_CODE_SIZE, SettingsControlIds.APPEARANCE_WORD_BREAK,
    SettingsControlIds.APPEARANCE_HIGH_CONTRAST, SettingsControlIds.APPEARANCE_DIFF_COLORS,
    SettingsControlIds.KEYBOARD_RETURN_KEY, SettingsControlIds.GROUPING_MODE, SettingsControlIds.FOLLOW_UP_BEHAVIOR,
    SettingsControlIds.THREAD_USE_LAST_PROJECT, SettingsControlIds.THREAD_SHOW_GOAT_BOT, SettingsControlIds.THREAD_WORKING_SECTION,
    SettingsControlIds.THREAD_TOOL_CALLS, SettingsControlIds.GOAT_BOT_SHOW_THREADS, SettingsControlIds.GOAT_BOT_ASK,
)

/** True for a setting that only this phone keeps, so saving it needs no computer. */
internal val SettingsMutation.isKeptOnThisPhone: Boolean
    get() = when (this) {
        is SettingsMutation.Toggle -> id in PHONE_SETTINGS
        is SettingsMutation.Choose -> id in PHONE_SETTINGS || id.startsWith(PR_ROUTING_CONTROL_PREFIX)
        is SettingsMutation.Step -> id in PHONE_SETTINGS
        else -> false
    }

/**
 * Loads Settings. The first load shows this phone's own settings at once and each computer section as it settles; a
 * reload keeps the finished snapshot on screen until the new one is there.
 */
internal fun launchSettingsLoadOp(
    scope: CoroutineScope,
    state: MutableStateFlow<SettingsSuiteUiState>,
    service: SettingsSuiteService,
    memoryUndoStore: MemoryUndoNoticeStore,
    preserveStatus: Boolean,
    isLatest: () -> Boolean,
    onLoaded: (SettingsSuiteSnapshot) -> Unit,
) {
    val source = settingsPartialSource(service)
    state.update { current ->
        current.copy(
            loadState = if (current.loadState is SettingsSuiteLoadState.Loaded) current.loadState else SettingsSuiteLoadState.Loading,
            actionErrorMessage = if (preserveStatus) current.actionErrorMessage else null,
            statusBannerMessage = if (preserveStatus) current.statusBannerMessage else null,
        )
    }
    scope.launch {
        val following = if (source == null || state.value.loadState is SettingsSuiteLoadState.Loaded) {
            null
        } else {
            launch(start = CoroutineStart.UNDISPATCHED) { followPartials(source, state) }
        }
        val result = service.loadSnapshot()
        following?.cancel()
        when (result) {
            is M4CResult.Success -> {
                // A setting changed during the first load is newer than the load's own answer, and an action that finished
                // meanwhile may have stored a snapshot without the sections of this load. Read everything known once more.
                val snapshot = when {
                    source != null && (state.value.partial != null || isLatest()) -> source.localSnapshot()
                    isLatest() -> result.value
                    else -> return@launch
                }
                val interrupted = MemoryUndoController.takeInterruptedNotice(memoryUndoStore, state.value.memoryUndo)
                state.update { current ->
                    current.copy(
                        loadState = SettingsSuiteLoadState.Loaded(snapshot),
                        partial = null,
                        actionErrorMessage = if (preserveStatus) current.actionErrorMessage else null,
                        interruptedMemoryUndo = interrupted ?: current.interruptedMemoryUndo,
                    ).withReconciledScope()
                }
                onLoaded(snapshot)
            }
            is M4CResult.Failure -> if (isLatest()) {
                state.update { current ->
                    if (current.loadState is SettingsSuiteLoadState.Loaded) {
                        current.copy(partial = null, actionErrorMessage = result.error.message)
                    } else {
                        current.copy(loadState = SettingsSuiteLoadState.Failed(result.error.message))
                    }
                }
            }
        }
    }
}

private suspend fun followPartials(source: SettingsPartialSource, state: MutableStateFlow<SettingsSuiteUiState>) {
    source.partials.onSubscription { emit(SettingsPartialSnapshot(source.localSnapshot())) }.collect { next ->
        state.update { current ->
            val partial = SettingsPartialSnapshot(next.snapshot, current.partial?.settled.orEmpty() + next.settled)
            // An action may finish first and store what was known then; the sections that settle later still belong to it.
            val loadState = if (current.loadState is SettingsSuiteLoadState.Loaded) SettingsSuiteLoadState.Loaded(next.snapshot) else current.loadState
            current.copy(loadState = loadState, partial = partial)
        }
    }
}

/**
 * Saves a setting this phone keeps and shows it at once. It neither waits for writes to a computer nor cancels a
 * running load. False when the service has no local snapshot, so the caller saves it the ordinary way.
 */
internal fun launchPhoneSettingOp(
    scope: CoroutineScope,
    state: MutableStateFlow<SettingsSuiteUiState>,
    service: SettingsSuiteService,
    mutation: SettingsMutation,
): Boolean {
    if (!mutation.isKeptOnThisPhone || settingsPartialSource(service) == null) return false
    state.update { it.copy(activeMutations = it.activeMutations + 1, actionErrorMessage = null) }
    scope.launch {
        try {
            when (val result = service.apply(mutation)) {
                is M4CResult.Success -> state.update { current ->
                    if (current.loadState is SettingsSuiteLoadState.Loaded) {
                        current.copy(loadState = SettingsSuiteLoadState.Loaded(result.value)).withReconciledScope()
                    } else {
                        current.copy(partial = (current.partial ?: SettingsPartialSnapshot(result.value)).copy(snapshot = result.value))
                    }
                }
                is M4CResult.Failure -> state.update { it.copy(actionErrorMessage = result.error.message) }
            }
        } finally {
            state.update { it.copy(activeMutations = (it.activeMutations - 1).coerceAtLeast(0)) }
        }
    }
    return true
}
