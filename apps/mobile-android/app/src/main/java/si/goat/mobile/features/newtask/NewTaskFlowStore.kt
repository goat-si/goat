package si.goat.mobile.features.newtask

import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import si.goat.mobile.core.ComposerAttachment
import si.goat.mobile.core.ComposerModelOption
import si.goat.mobile.core.ComposerSelection
import si.goat.mobile.core.NewTaskBranch
import si.goat.mobile.core.NewTaskProjectRef
import si.goat.mobile.core.NewTaskWorkspaceMode

/** A host list the draft loads for its project: models or branches. */
sealed interface NewTaskLoad<out T> {
    data object Idle : NewTaskLoad<Nothing>
    data object Loading : NewTaskLoad<Nothing>
    data class Loaded<T>(val value: T) : NewTaskLoad<T>
    data class Failed(val message: String) : NewTaskLoad<Nothing>
}

/** What a linked prompt still has to tell the person once the draft's models are known. */
data class PendingPromptNotice(
    val hiddenCharacters: Int,
    val provider: String? = null,
    val model: String? = null,
    val pullRequestUnavailable: Int? = null,
    val modelUnavailable: Boolean = false,
) {
    /** The notice can show once no linked model is still waiting for the draft's models. */
    val isReady: Boolean get() = provider == null

    val text: String get() = promptLinkNotice(hiddenCharacters, modelUnavailable, pullRequestUnavailable)
}

/**
 * One new-thread draft (RN NewTaskFlowProvider state plus its composer draft). The project lives in the draft
 * route's params, so it survives activity recreation with the route.
 */
data class NewTaskDraftState(
    val requestId: String,
    val workspaceMode: NewTaskWorkspaceMode = NewTaskWorkspaceMode.LOCAL,
    val selectedBranch: String? = null,
    val worktreePath: String? = null,
    val startFromOrigin: Boolean = false,
    val selection: ComposerSelection? = null,
    val text: String = "",
    val attachments: List<ComposerAttachment> = emptyList(),
    val nextAttachmentSeq: Int = 1,
    val submitting: Boolean = false,
    val models: NewTaskLoad<List<ComposerModelOption>> = NewTaskLoad.Idle,
    val modelsFor: NewTaskProjectRef? = null,
    val branches: NewTaskLoad<List<NewTaskBranch>> = NewTaskLoad.Idle,
    val branchesFor: NewTaskProjectRef? = null,
    val pendingNotice: PendingPromptNotice? = null,
) {
    val availableModels: List<ComposerModelOption>
        get() = (models as? NewTaskLoad.Loaded)?.value.orEmpty()

    val availableBranches: List<NewTaskBranch>
        get() = (branches as? NewTaskLoad.Loaded)?.value.orEmpty()

    /** The branch shown and sent: the chosen one or the mode's default (RN fillNewTaskWorkspaceBranch). */
    val effectiveBranch: String? get() = effectiveNewTaskBranch(selectedBranch, workspaceMode, availableBranches)
}

/**
 * The drafts of the running app, keyed by the draft route's `requestId`. The draft screen and the pickers
 * it pushes (project, environment, branch) read and write the same entry, as RN's flow provider does;
 * [activeRequestId] is the draft the pickers serve.
 */
class NewTaskFlowStore {
    private val drafts = MutableStateFlow<Map<String, NewTaskDraftState>>(emptyMap())
    val all: StateFlow<Map<String, NewTaskDraftState>> = drafts.asStateFlow()

    var activeRequestId: String? = null

    fun get(requestId: String): NewTaskDraftState = drafts.value[requestId] ?: NewTaskDraftState(requestId)

    fun update(requestId: String, transform: (NewTaskDraftState) -> NewTaskDraftState): NewTaskDraftState {
        var next = get(requestId)
        drafts.update { current ->
            next = transform(current[requestId] ?: NewTaskDraftState(requestId))
            current + (requestId to next)
        }
        return next
    }

    /** A sent draft leaves the store, like RN clearComposerDraftContent after the send. */
    fun remove(requestId: String) {
        drafts.update { it - requestId }
        if (activeRequestId == requestId) activeRequestId = null
    }

    /** A prompt link opens a new draft with its text (RN createNewTaskDraft + setComposerDraftText). */
    fun prefill(requestId: String, text: String, notice: PendingPromptNotice?) {
        update(requestId) { it.copy(text = text, pendingNotice = notice) }
    }

    /** RN setProject: the draft moves to another project and its branch and workspace start over. */
    fun resetWorkspace(requestId: String) {
        update(requestId) {
            it.copy(workspaceMode = NewTaskWorkspaceMode.LOCAL, selectedBranch = null, worktreePath = null)
        }
    }
}

/** The composer selection a model option starts with: its first effort and mode. */
fun ComposerModelOption.defaultSelection(): ComposerSelection {
    val fallback = ComposerSelection()
    return ComposerSelection(
        modelId = id,
        modelLabel = label,
        effort = efforts.firstOrNull() ?: fallback.effort,
        mode = modes.firstOrNull() ?: fallback.mode,
    )
}

/**
 * RN resolvePromptLinkModelSelection: the linked provider's model (the named one, else its first). [exact]
 * is false when the provider or the named model is missing; the notice then says the default is used.
 */
data class LinkedModelResolution(val selection: ComposerSelection?, val exact: Boolean)

fun resolveLinkedModel(models: List<ComposerModelOption>, provider: String, model: String?): LinkedModelResolution {
    val candidates = models.filter { it.provider.equals(provider, ignoreCase = true) }
    if (candidates.isEmpty()) return LinkedModelResolution(null, exact = false)
    val named = model?.let { wanted ->
        candidates.firstOrNull { it.id.equals(wanted, ignoreCase = true) || it.label.equals(wanted, ignoreCase = true) }
    }
    return when {
        named != null -> LinkedModelResolution(named.defaultSelection(), exact = true)
        model == null -> LinkedModelResolution(candidates.first().defaultSelection(), exact = true)
        else -> LinkedModelResolution(candidates.first().defaultSelection(), exact = false)
    }
}
