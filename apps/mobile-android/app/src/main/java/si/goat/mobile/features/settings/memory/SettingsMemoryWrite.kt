package si.goat.mobile.features.settings.memory

import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import org.json.JSONObject
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.settings.AttachedLiveSettings
import si.goat.mobile.features.settings.LiveSettingsSuiteService
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.settings.M4CServiceError
import si.goat.mobile.features.settings.SettingsSuiteLoadState
import si.goat.mobile.features.settings.SettingsSuiteService
import si.goat.mobile.features.settings.SettingsSuiteSnapshot
import si.goat.mobile.features.settings.SettingsSuiteUiState
import si.goat.mobile.features.settings.buildSnapshotImpl

/** The version somebody else saved while a draft was open. An empty [revision] means they removed the file. */
data class MemoryConflict(val content: String, val revision: String) {
    val removed: Boolean get() = revision.isEmpty()
}

/** The other version instead of this text. */
internal fun SettingsMemoryV2FileDraft.withTheirVersion(): SettingsMemoryV2FileDraft {
    val theirs = conflict ?: return this
    return copy(content = theirs.content, originalContent = theirs.content, baseRevision = theirs.revision, conflict = null, error = null)
}

/** This text, to be saved over the other version. */
internal fun SettingsMemoryV2FileDraft.basedOnTheirs(): SettingsMemoryV2FileDraft {
    val theirs = conflict ?: return this
    return copy(originalContent = theirs.content, baseRevision = theirs.revision, conflict = null, error = null)
}

/** What became of one memory save. */
internal sealed interface MemoryWriteOutcome {
    data class Saved(val snapshot: SettingsSuiteSnapshot, val draft: SettingsMemoryV2FileDraft) : MemoryWriteOutcome
    data class Conflict(val theirs: MemoryConflict, val message: String) : MemoryWriteOutcome
    data class ShrinkRefused(val message: String) : MemoryWriteOutcome
    data class Failed(val error: M4CServiceError) : MemoryWriteOutcome
}

/** Saves a memory file and says why the computer refused, which [SettingsSuiteService.writeMemoryFile] cannot. */
internal interface SettingsMemoryWriter {
    suspend fun saveMemoryFile(
        environmentId: String,
        path: String,
        content: String,
        baseRevision: String?,
        allowShrink: Boolean,
    ): MemoryWriteOutcome
}

/** The live service itself, or the one behind the attached client's wrapper. Preview and test services save plainly. */
internal fun settingsMemoryWriter(service: SettingsSuiteService): SettingsMemoryWriter =
    service as? SettingsMemoryWriter ?: AttachedLiveSettings.behind(service) ?: PlainMemoryWriter(service)

private class PlainMemoryWriter(private val service: SettingsSuiteService) : SettingsMemoryWriter {
    override suspend fun saveMemoryFile(
        environmentId: String,
        path: String,
        content: String,
        baseRevision: String?,
        allowShrink: Boolean,
    ): MemoryWriteOutcome = when (val saved = service.writeMemoryFile(environmentId, path, content, baseRevision)) {
        is M4CResult.Success -> MemoryWriteOutcome.Saved(saved.value.first, saved.value.second)
        is M4CResult.Failure -> MemoryWriteOutcome.Failed(saved.error)
    }
}

/** The computer's own rule (crates/goat2-memory/src/store_files.rs): a file over 4 KiB may not lose more than half. */
internal object MemoryShrinkRule {
    private const val MIN_BYTES = 4 * 1024
    private const val MAX_DROP_PERCENT = 50

    fun needsConfirmation(before: String, after: String): Boolean {
        val old = before.toByteArray(Charsets.UTF_8).size
        val new = after.toByteArray(Charsets.UTF_8).size
        return old > MIN_BYTES && new < old && (old - new) * 100L / old > MAX_DROP_PERCENT
    }
}

private val CONFLICT_CODES = setOf("conflict", "memory_conflict")
private val MISSING_CODES = setOf("not_found", "memory_not_found")

/** The wire carries the general code; only the sentence tells this refusal from the other failed preconditions. */
private val CoreValueResult.Failure.isShrinkRefusal: Boolean
    get() = errorCode == "memory_shrink_refused" ||
        (message.startsWith("Memory write refused on ") && message.contains(": shrinking from "))

internal suspend fun LiveSettingsSuiteService.saveMemoryFileV2Impl(
    environmentId: String,
    path: String,
    content: String,
    baseRevision: String?,
    allowShrink: Boolean,
): MemoryWriteOutcome {
    val cleanPath = path.trim()
    if (cleanPath.isEmpty()) return MemoryWriteOutcome.Failed(M4CServiceError.ValidationFailed("Memory file path is required."))
    val envId = environmentId.trim()
    if (envId.isEmpty() || runtime.resolveRouteTarget(envId)?.remoteMachine != null || runtime.resolveAttachedSocket(envId) == null) {
        return MemoryWriteOutcome.Failed(M4CServiceError.Offline("Memory management requires a direct connection to this computer."))
    }
    val params = JSONObject().put("path", cleanPath).put("content", content).apply {
        // An empty revision is a real value: the file must not exist yet.
        baseRevision?.let { put("baseRevision", it.trim()) }
        if (allowShrink) put("allowShrink", true)
    }
    return when (val answer = runtime.performCanonicalRpc(envId, "memory_write_file", params, freshCid())) {
        is CoreValueResult.Success -> {
            val snapshot = (loadMemoryFilesV2Impl(envId) as? M4CResult.Success)?.value ?: buildSnapshotImpl()
            MemoryWriteOutcome.Saved(snapshot, SettingsMemoryV2FileDraft(envId, cleanPath, content, baseRevision = savedRevision(answer.value) ?: baseRevision))
        }
        is CoreValueResult.Failure -> when {
            answer.errorCode in CONFLICT_CODES -> memoryConflict(envId, cleanPath, answer)
            answer.isShrinkRefusal -> MemoryWriteOutcome.ShrinkRefused(answer.message)
            else -> MemoryWriteOutcome.Failed(answer.toM4c().error)
        }
    }
}

private fun savedRevision(raw: String): String? {
    val root = runCatching { JSONObject(raw) }.getOrNull() ?: return null
    return listOf(root.optJSONObject("memoryEdit"), root.optJSONObject("value")?.optJSONObject("memoryEdit"), root)
        .firstNotNullOfOrNull { it?.optString("revision")?.ifBlank { null } }
}

/** The refusal's details do not reach this app, so the other version is read. */
private suspend fun LiveSettingsSuiteService.memoryConflict(environmentId: String, path: String, refusal: CoreValueResult.Failure): MemoryWriteOutcome {
    val read = runtime.performCanonicalRpc(environmentId, "memory_read_file", JSONObject().put("path", path), freshCid())
    val theirs = when (read) {
        is CoreValueResult.Success -> SettingsMemoryV2Parsers.parseReadFile(environmentId, path, read.value)
            .let { file -> file.baseRevision?.let { MemoryConflict(file.content, it) } }
        is CoreValueResult.Failure -> MemoryConflict("", "").takeIf { read.errorCode in MISSING_CODES }
    }
    return theirs?.let { MemoryWriteOutcome.Conflict(it, refusal.message) } ?: MemoryWriteOutcome.Failed(refusal.toM4c().error)
}

/**
 * Saves the open memory file while keeping what the person types during the save (S1-P1-15): the saved text and its
 * revision move on, newer text stays. A conflict or a large cut asks the person instead of failing.
 */
internal fun launchSaveMemoryV2DraftOp(
    scope: CoroutineScope,
    writeMutex: Mutex,
    state: MutableStateFlow<SettingsSuiteUiState>,
    service: SettingsSuiteService,
    draft: SettingsMemoryV2FileDraft,
    allowShrink: Boolean,
    gen: Int,
    currentEditorGen: () -> Int,
    bumpLoadGeneration: () -> Unit,
    reconcile: (SettingsSuiteUiState) -> SettingsSuiteUiState,
) {
    state.update {
        it.copy(
            memoryV2Editor = draft.copy(saving = true, error = null, confirmsShrink = false),
            activeMutations = it.activeMutations + 1,
        )
    }
    scope.launch {
        try {
            writeMutex.withLock {
                val outcome = settingsMemoryWriter(service)
                    .saveMemoryFile(draft.environmentId, draft.path, draft.content, draft.baseRevision, allowShrink)
                if (outcome is MemoryWriteOutcome.Saved) bumpLoadGeneration()
                state.update { current ->
                    val open = current.memoryV2Editor
                        ?.takeIf { gen == currentEditorGen() && it.environmentId == draft.environmentId && it.path == draft.path }
                    fun answered(message: String, change: SettingsMemoryV2FileDraft.() -> SettingsMemoryV2FileDraft) =
                        if (open == null) current.copy(actionErrorMessage = message)
                        else current.copy(memoryV2Editor = open.copy(saving = false).change())
                    when (outcome) {
                        is MemoryWriteOutcome.Saved -> reconcile(
                            current.copy(
                                loadState = SettingsSuiteLoadState.Loaded(outcome.snapshot),
                                memoryV2Editor = when {
                                    open == null -> current.memoryV2Editor
                                    open.content == draft.content -> outcome.draft.copy(history = draft.history)
                                    else -> open.copy(
                                        originalContent = outcome.draft.originalContent,
                                        baseRevision = outcome.draft.baseRevision,
                                        saving = false,
                                        error = null,
                                    )
                                },
                                statusBannerMessage = "Saved ${draft.path.substringAfterLast('/')}",
                                actionErrorMessage = null,
                            ),
                        )
                        is MemoryWriteOutcome.Conflict -> answered(outcome.message) { copy(conflict = outcome.theirs) }
                        is MemoryWriteOutcome.ShrinkRefused -> answered(outcome.message) { copy(confirmsShrink = true) }
                        is MemoryWriteOutcome.Failed -> answered(outcome.error.message) { copy(error = outcome.error.message) }
                    }
                }
            }
        } finally {
            state.update { it.copy(activeMutations = (it.activeMutations - 1).coerceAtLeast(0)) }
        }
    }
}

/** Creates [page] and opens it. A page that already exists is opened as it is and never overwritten. */
internal fun launchCreateMemoryPageOp(
    scope: CoroutineScope,
    writeMutex: Mutex,
    state: MutableStateFlow<SettingsSuiteUiState>,
    service: SettingsSuiteService,
    environmentId: String,
    page: NewMemoryPage,
    gen: Int,
    currentEditorGen: () -> Int,
    bumpLoadGeneration: () -> Unit,
    reconcile: (SettingsSuiteUiState) -> SettingsSuiteUiState,
) {
    state.update { it.copy(activeMutations = it.activeMutations + 1, actionErrorMessage = null) }
    scope.launch {
        try {
            writeMutex.withLock {
                val outcome = settingsMemoryWriter(service)
                    .saveMemoryFile(environmentId, page.path, page.content, baseRevision = "", allowShrink = false)
                if (outcome is MemoryWriteOutcome.Saved) bumpLoadGeneration()
                state.update { current ->
                    // Text typed into another file in the meantime stays on screen; the page is in the list.
                    val mayOpen = gen == currentEditorGen() && current.memoryV2Editor?.dirty != true
                    fun opening(file: SettingsMemoryV2FileDraft) = if (mayOpen) file else current.memoryV2Editor
                    when (outcome) {
                        is MemoryWriteOutcome.Saved -> reconcile(
                            current.copy(loadState = SettingsSuiteLoadState.Loaded(outcome.snapshot), memoryV2Editor = opening(outcome.draft)),
                        )
                        is MemoryWriteOutcome.Conflict -> current.copy(
                            memoryV2Editor = opening(
                                SettingsMemoryV2FileDraft(environmentId, page.path, outcome.theirs.content, baseRevision = outcome.theirs.revision),
                            ),
                            actionErrorMessage = if (mayOpen) MEMORY_PAGE_EXISTS else outcome.message,
                        )
                        is MemoryWriteOutcome.ShrinkRefused -> current.copy(actionErrorMessage = outcome.message)
                        is MemoryWriteOutcome.Failed -> current.copy(actionErrorMessage = outcome.error.message)
                    }
                }
            }
        } finally {
            state.update { it.copy(activeMutations = (it.activeMutations - 1).coerceAtLeast(0)) }
        }
    }
}

internal const val MEMORY_PAGE_EXISTS = "A page with this name already exists. It is open below and was not changed."
