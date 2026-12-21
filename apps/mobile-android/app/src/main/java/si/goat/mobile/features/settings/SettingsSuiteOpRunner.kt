package si.goat.mobile.features.settings

import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import si.goat.mobile.features.settings.memory.SettingsMemoryV2Config
import si.goat.mobile.features.settings.memory.SettingsMemoryV2ConfigPatch
import si.goat.mobile.features.settings.memory.SettingsMemoryV2FileDraft

internal fun launchSettingsSnapshotOp(
    scope: CoroutineScope,
    writeMutex: Mutex,
    state: MutableStateFlow<SettingsSuiteUiState>,
    bumpLoadGeneration: () -> Unit,
    reconcile: (SettingsSuiteUiState) -> SettingsSuiteUiState,
    before: (SettingsSuiteUiState) -> SettingsSuiteUiState,
    after: (SettingsSuiteUiState) -> SettingsSuiteUiState,
    call: suspend () -> M4CResult<SettingsSuiteSnapshot>,
    onSuccess: (SettingsSuiteUiState, SettingsSuiteSnapshot) -> SettingsSuiteUiState,
    onFailure: (SettingsSuiteUiState, String) -> SettingsSuiteUiState,
    afterSuccess: (() -> Unit)? = null,
) {
    state.update { before(it).copy(activeMutations = it.activeMutations + 1) }
    scope.launch {
        var succeeded = false
        try {
            writeMutex.withLock {
                when (val result = call()) {
                    is M4CResult.Success -> {
                        bumpLoadGeneration()
                        state.update { reconcile(onSuccess(it, result.value)) }
                        succeeded = true
                    }
                    is M4CResult.Failure -> state.update { onFailure(it, result.error.message) }
                }
            }
        } finally {
            state.update { after(it).copy(activeMutations = (it.activeMutations - 1).coerceAtLeast(0)) }
        }
        if (succeeded) afterSuccess?.invoke()
    }
}

/**
 * Serializes memory undo / forget-with-undo writes and applies only the memory-undo transform via
 * atomic [MutableStateFlow.update] so concurrent state changes (`activeMutations`, `query`, `scope`,
 * etc.) are never clobbered (`S1-P1-15`).
 */
internal fun launchSettingsMemoryUndoOp(
    scope: CoroutineScope,
    writeMutex: Mutex,
    state: MutableStateFlow<SettingsSuiteUiState>,
    bumpLoadGeneration: () -> Unit,
    op: suspend (SettingsSuiteUiState) -> ((SettingsSuiteUiState) -> SettingsSuiteUiState),
) {
    state.update { it.copy(activeMutations = it.activeMutations + 1) }
    scope.launch {
        try {
            writeMutex.withLock {
                val transform = op(state.value)
                var loadStateChanged = false
                state.update { current ->
                    val next = transform(current)
                    if (next.loadState !== current.loadState) loadStateChanged = true
                    next
                }
                if (loadStateChanged) bumpLoadGeneration()
            }
        } finally {
            state.update { it.copy(activeMutations = (it.activeMutations - 1).coerceAtLeast(0)) }
        }
    }
}

/**
 * Saves the active Memory V2 file draft while preserving any typing the user enters while the write
 * RPC is in flight (`S1-P1-15`): advances `originalContent` and `baseRevision` without wiping newer
 * editor text, and tracks `activeMutations` honestly.
 */
internal fun launchSaveMemoryV2DraftOp(
    scope: CoroutineScope,
    writeMutex: Mutex,
    state: MutableStateFlow<SettingsSuiteUiState>,
    service: SettingsSuiteService,
    draft: SettingsMemoryV2FileDraft,
    gen: Int,
    currentEditorGen: () -> Int,
    bumpLoadGeneration: () -> Unit,
    reconcile: (SettingsSuiteUiState) -> SettingsSuiteUiState,
) {
    state.update {
        it.copy(
            memoryV2Editor = draft.copy(saving = true, error = null),
            activeMutations = it.activeMutations + 1,
        )
    }
    scope.launch {
        try {
            writeMutex.withLock {
                when (val res = service.writeMemoryFile(draft.environmentId, draft.path, draft.content, draft.baseRevision)) {
                    is M4CResult.Success -> {
                        bumpLoadGeneration()
                        state.update { current ->
                            val active = current.memoryV2Editor
                            val stillSameEditor = gen == currentEditorGen() &&
                                active?.environmentId == draft.environmentId &&
                                active.path == draft.path
                            val updatedEditor = if (!stillSameEditor) {
                                active
                            } else if (active.content != draft.content) {
                                // Preserve keystrokes entered while save was in flight; keep dirty=true with new revision.
                                active.copy(
                                    originalContent = res.value.second.originalContent,
                                    baseRevision = res.value.second.baseRevision,
                                    saving = false,
                                    error = null,
                                )
                            } else {
                                res.value.second
                            }
                            reconcile(
                                current.copy(
                                    loadState = SettingsSuiteLoadState.Loaded(res.value.first),
                                    memoryV2Editor = updatedEditor,
                                    statusBannerMessage = "Saved ${draft.path.substringAfterLast('/')}",
                                    actionErrorMessage = null,
                                ),
                            )
                        }
                    }
                    is M4CResult.Failure -> state.update { current ->
                        val active = current.memoryV2Editor
                        val stillSameEditor = gen == currentEditorGen() &&
                            active?.environmentId == draft.environmentId &&
                            active.path == draft.path
                        if (stillSameEditor) {
                            current.copy(memoryV2Editor = active.copy(saving = false, error = res.error.message))
                        } else {
                            current.copy(actionErrorMessage = res.error.message)
                        }
                    }
                }
            }
        } finally {
            state.update { it.copy(activeMutations = (it.activeMutations - 1).coerceAtLeast(0)) }
        }
    }
}

/**
 * Tracks in-flight optimistic Memory V2 config patches per environment (`S1-P1-15`) so concurrent
 * toggles fold deterministically: when write #1 finishes (success or failure), write #2's pending
 * patch never snaps back, and a failed patch is cleanly removed without dropping sibling writes.
 */
internal class PendingMemoryConfigQueue {
    private val lock = Any()
    private var nextOpId = 0L
    private val pendingByEnv = LinkedHashMap<String, MutableList<Pair<Long, SettingsMemoryV2ConfigPatch>>>()

    fun enqueue(environmentId: String, patch: SettingsMemoryV2ConfigPatch): Long = synchronized(lock) {
        val id = ++nextOpId
        pendingByEnv.getOrPut(environmentId) { mutableListOf() }.add(id to patch)
        id
    }

    fun finish(environmentId: String, opId: Long) = synchronized(lock) {
        val list = pendingByEnv[environmentId] ?: return@synchronized
        list.removeAll { it.first == opId }
        if (list.isEmpty()) pendingByEnv.remove(environmentId)
    }

    fun computeOverrides(
        environmentId: String,
        currentOverrides: Map<String, SettingsMemoryV2Config>,
        baseConfig: SettingsMemoryV2Config,
    ): Map<String, SettingsMemoryV2Config> = synchronized(lock) {
        val remaining = pendingByEnv[environmentId]
        if (remaining.isNullOrEmpty()) {
            currentOverrides - environmentId
        } else {
            val folded = remaining.fold(baseConfig) { acc, (_, p) -> acc.applyPatch(p) }
            currentOverrides + (environmentId to folded)
        }
    }
}

internal fun confirmedBotResetBannerFor(mutation: si.goat.mobile.features.settings.pages.SettingsMutation): String? = when {
    mutation is si.goat.mobile.features.settings.pages.SettingsMutation.Act &&
        mutation.id.startsWith(si.goat.mobile.features.settings.pages.SettingsControlIds.GOAT_BOT_RESET_SESSION_PREFIX) ->
        "Session reset. The next message starts a fresh context."
    (mutation as? si.goat.mobile.features.settings.pages.SettingsMutation.RunConfirmed)?.confirmation is SettingsConfirmation.ResetBotMemory ->
        "Bot memory reset. Active sessions will start fresh without prior memory."
    else -> null
}

internal fun launchRefreshArchivedThreadsOp(
    scope: CoroutineScope,
    state: MutableStateFlow<SettingsSuiteUiState>,
    service: SettingsSuiteService,
    nextRefreshGeneration: () -> Int,
    currentRefreshGeneration: () -> Int,
    nextLoadGeneration: () -> Int,
    currentLoadGeneration: () -> Int,
    reconcile: (SettingsSuiteUiState) -> SettingsSuiteUiState,
) {
    val refreshGen = nextRefreshGeneration()
    val loadGen = nextLoadGeneration()
    state.update { it.copy(isRefreshing = true) }
    scope.launch {
        try {
            when (val result = service.apply(si.goat.mobile.features.settings.pages.SettingsMutation.Act(si.goat.mobile.features.settings.pages.SettingsControlIds.ARCHIVED_REFRESH))) {
                is M4CResult.Success -> {
                    if (loadGen != currentLoadGeneration()) return@launch
                    state.update { reconcile(it.copy(loadState = SettingsSuiteLoadState.Loaded(result.value))) }
                }
                is M4CResult.Failure -> {
                    if (loadGen != currentLoadGeneration()) return@launch
                    state.update { it.copy(actionErrorMessage = result.error.message) }
                }
            }
        } finally {
            if (refreshGen == currentRefreshGeneration()) {
                state.update { it.copy(isRefreshing = false) }
            }
        }
    }
}

internal fun launchUpdateMemoryV2ConfigOp(
    scope: CoroutineScope,
    writeMutex: Mutex,
    state: MutableStateFlow<SettingsSuiteUiState>,
    service: SettingsSuiteService,
    pendingConfigs: PendingMemoryConfigQueue,
    environmentId: String,
    patch: SettingsMemoryV2ConfigPatch,
    bumpLoadGeneration: () -> Unit,
    reconcile: (SettingsSuiteUiState) -> SettingsSuiteUiState,
) {
    if (patch.isEmpty()) return
    val opId = pendingConfigs.enqueue(environmentId, patch)
    state.update { current ->
        val base = (current.loadState as? SettingsSuiteLoadState.Loaded)?.snapshot?.memoryConfigByEnvironment?.get(environmentId)
            ?: current.memoryV2Config
        current.copy(
            memoryV2ConfigOverrides = pendingConfigs.computeOverrides(environmentId, current.memoryV2ConfigOverrides, base),
            actionErrorMessage = null,
        )
    }
    launchSettingsSnapshotOp(
        scope = scope,
        writeMutex = writeMutex,
        state = state,
        bumpLoadGeneration = bumpLoadGeneration,
        reconcile = reconcile,
        before = { it },
        after = { it },
        call = { service.updateMemoryConfig(environmentId, patch) },
        onSuccess = { current, snapshot ->
            pendingConfigs.finish(environmentId, opId)
            val base = snapshot.memoryConfigByEnvironment[environmentId] ?: current.memoryV2Config
            current.copy(
                loadState = SettingsSuiteLoadState.Loaded(snapshot),
                memoryV2ConfigOverrides = pendingConfigs.computeOverrides(environmentId, current.memoryV2ConfigOverrides, base),
                actionErrorMessage = null,
            )
        },
        onFailure = { current, message ->
            pendingConfigs.finish(environmentId, opId)
            val base = (current.loadState as? SettingsSuiteLoadState.Loaded)?.snapshot?.memoryConfigByEnvironment?.get(environmentId)
                ?: current.memoryV2Config
            current.copy(
                memoryV2ConfigOverrides = pendingConfigs.computeOverrides(environmentId, current.memoryV2ConfigOverrides, base),
                actionErrorMessage = message,
            )
        },
    )
}
