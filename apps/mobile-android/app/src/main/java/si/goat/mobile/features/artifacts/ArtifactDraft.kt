package si.goat.mobile.features.artifacts

import androidx.compose.runtime.mutableStateMapOf
import kotlinx.coroutines.flow.update
import si.goat.mobile.core.media.HostCallResult

/** The host refuses a larger text (goat2-contracts ARTIFACT_MAX_TEXT_BYTES). */
internal const val ARTIFACT_MAX_TEXT_BYTES = 1024 * 1024

enum class ArtifactDraftProblem { CONFLICT, LATEST_FAILED, SAVE_FAILED, TOO_LARGE }

data class ArtifactLatestText(val version: Int, val text: String)

/**
 * Text being edited (web ArtifactViewer.tsx draft). [baseVersion] is the version the edit began from. It stays the same
 * when another writer saves meanwhile, so the host can refuse to overwrite that writer.
 */
data class ArtifactDraft(
    val artifactId: String,
    val baseVersion: Int,
    val original: String,
    val text: String,
    val saving: Boolean = false,
    val problem: ArtifactDraftProblem? = null,
    /** The host's own words for the problem. */
    val message: String? = null,
    /** What was saved meanwhile. The person chooses between it and the draft. */
    val latest: ArtifactLatestText? = null,
    val confirmDiscard: Boolean = false,
) {
    val changed: Boolean get() = text != original
    val canSave: Boolean get() = changed && !saving && latest == null
}

/**
 * Changed texts, kept while the app runs. The screen that edits one goes away whenever another screen opens on top of it or
 * replaces it, and the person has not agreed to lose anything then. Kept in memory only.
 */
internal object ArtifactDrafts {
    private data class Kept(val draft: ArtifactDraft, val gone: Boolean)

    private val kept = mutableStateMapOf<Pair<String, String>, Kept>()

    fun keep(environmentId: String, draft: ArtifactDraft) {
        val key = environmentId to draft.artifactId
        if (draft.changed) kept[key] = Kept(draft, gone = false) else kept.remove(key)
    }

    fun forget(environmentId: String, artifactId: String) { kept.remove(environmentId to artifactId) }

    /** The draft to continue with. Whether an interrupted save arrived is found out by saving again. */
    fun resume(environmentId: String, artifactId: String): ArtifactDraft? =
        kept[environmentId to artifactId]?.takeIf { !it.gone }?.draft?.copy(saving = false, confirmDiscard = false)

    /** The artifact was deleted or may not be read any more. Its text can still be copied. */
    fun markGone(environmentId: String, artifactId: String) {
        val key = environmentId to artifactId
        kept[key]?.let { kept[key] = it.copy(gone = true) }
    }

    fun goneText(environmentId: String, artifactId: String): String? = kept[environmentId to artifactId]?.takeIf { it.gone }?.draft?.text

    internal fun clearForTests() = kept.clear()
}

/** Continues an edit that was left without an answer. */
internal fun ArtifactsController.resumeDraft(artifactId: String) {
    val draft = ArtifactDrafts.resume(environmentId, artifactId) ?: return
    mutableState.update { it.copy(draft = draft, sheet = null) }
}

/** Only the newest version's text can be edited. An older one is restored first. */
internal fun ArtifactsController.canEditText(state: ArtifactsUiState): Boolean {
    val viewer = state.viewer ?: return false
    return host is ArtifactParityHost && viewer.text is ArtifactTextState.Ready && viewer.version == viewer.artifact.latestVersion
}

internal fun ArtifactsController.startEdit() = mutableState.update { state ->
    val viewer = state.viewer
    val text = (viewer?.text as? ArtifactTextState.Ready)?.text
    if (viewer == null || text == null || !canEditText(state)) return@update state
    state.copy(
        draft = ArtifactDraft(viewer.artifact.artifactId, viewer.artifact.latestVersion, text, text),
        sheet = null,
        actionError = null,
    )
}

private inline fun ArtifactsController.updateDraft(artifactId: String? = null, crossinline change: (ArtifactDraft) -> ArtifactDraft?) {
    val id = mutableState.value.draft?.artifactId?.takeIf { artifactId == null || it == artifactId } ?: return
    mutableState.update { state ->
        val draft = state.draft?.takeIf { it.artifactId == id } ?: return@update state
        state.copy(draft = change(draft))
    }
    val draft = mutableState.value.draft
    if (draft == null) ArtifactDrafts.forget(environmentId, id) else ArtifactDrafts.keep(environmentId, draft)
}

internal fun ArtifactsController.setDraftText(text: String) = updateDraft { it.copy(text = text, problem = it.problem.takeIf { _ -> it.latest != null }) }

/** Leaves the editor. Changed text is only dropped after the person agrees. */
internal fun ArtifactsController.leaveEdit() = updateDraft { if (it.saving) it else if (it.changed) it.copy(confirmDiscard = true) else null }

internal fun ArtifactsController.discardDraft() = updateDraft { null }

internal fun ArtifactsController.keepEditing() = updateDraft { it.copy(confirmDiscard = false) }

internal fun ArtifactsController.useLatestText() = updateDraft { draft ->
    val latest = draft.latest ?: return@updateDraft draft
    draft.copy(baseVersion = latest.version, original = latest.text, text = latest.text, latest = null, problem = null, message = null)
}

/** The draft stays as written and now replaces the version the person has just seen. */
internal fun ArtifactsController.keepDraftText() = updateDraft { draft ->
    val latest = draft.latest ?: return@updateDraft draft
    draft.copy(baseVersion = latest.version, original = latest.text, latest = null, problem = null, message = null)
}

internal fun ArtifactsController.saveDraft(connected: Boolean) {
    val draft = mutableState.value.draft?.takeIf { it.canSave } ?: return
    val parity = host as? ArtifactParityHost ?: return
    if (draft.text.toByteArray(Charsets.UTF_8).size > ARTIFACT_MAX_TEXT_BYTES) {
        updateDraft { it.copy(problem = ArtifactDraftProblem.TOO_LARGE, message = null) }
        return
    }
    updateDraft { it.copy(saving = true, problem = null, message = null) }
    launch {
        val id = draft.artifactId
        val result = safeArtifactCall { parity.updateArtifact(environmentId, id, draft.baseVersion, draft.text) }
        if (stopOnWriteDenial(result)) return@launch
        if (result is HostCallResult.Failure && result.error.isNotFound) {
            ArtifactDrafts.markGone(environmentId, id)
            mutableState.update { it.copy(draft = null) }
            return@launch
        }
        when (result) {
            is HostCallResult.Success -> {
                updateDraft(id) { null }
                showWritten(result.value.artifact, result.value.version.version, currentOpenSeq(), connected)
            }
            is HostCallResult.Failure ->
                if (result.error.isVersionConflict) showLatest(draft, connected)
                else updateDraft(id) { it.copy(saving = false, problem = ArtifactDraftProblem.SAVE_FAILED, message = result.error.displayMessage) }
        }
    }
}

private suspend fun ArtifactsController.showLatest(draft: ArtifactDraft, connected: Boolean) {
    val id = draft.artifactId
    val detail = safeArtifactCall { host.getArtifact(environmentId, id) }
    if (stopOnDenial(detail)) return
    val record = (detail as? HostCallResult.Success)?.value?.artifact
    val text = record?.let { safeArtifactCall { host.readArtifactText(environmentId, id, it.latestVersion) } }
    if (text != null && stopOnDenial(text)) return
    if (record == null || text !is HostCallResult.Success) {
        updateDraft(id) { it.copy(saving = false, problem = ArtifactDraftProblem.LATEST_FAILED) }
        return
    }
    // The newest version already says the same: an earlier save arrived and only its answer was lost.
    if (text.value.text == draft.text) {
        updateDraft(id) { null }
        showWritten(record, record.latestVersion, currentOpenSeq(), connected)
        return
    }
    updateDraft(id) {
        it.copy(saving = false, problem = ArtifactDraftProblem.CONFLICT, latest = ArtifactLatestText(record.latestVersion, text.value.text))
    }
}
