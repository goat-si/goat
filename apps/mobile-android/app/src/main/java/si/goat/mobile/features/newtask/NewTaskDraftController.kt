package si.goat.mobile.features.newtask

import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.launch
import si.goat.mobile.core.AttachmentKind
import si.goat.mobile.core.ComposerAttachment
import si.goat.mobile.core.ComposerSelection
import si.goat.mobile.core.CoreValueResult
import si.goat.mobile.core.GoatCoreClient
import si.goat.mobile.core.NewTaskBranch
import si.goat.mobile.core.NewTaskProject
import si.goat.mobile.core.NewTaskProjectRef
import si.goat.mobile.core.NewTaskStartRequest
import si.goat.mobile.core.NewTaskWorkspaceMode
import si.goat.mobile.navigation.GoatThreadRef

/** How a send ended: the new thread, a refusal to show, or nothing to do (blocked or empty). */
sealed interface NewTaskStartOutcome {
    data class Started(val thread: GoatThreadRef) : NewTaskStartOutcome
    data class Refused(val title: String, val message: String) : NewTaskStartOutcome
    data object Ignored : NewTaskStartOutcome
}

/** The draft's host work (RN new-task-flow-provider.tsx): models, branches, checkout and the start. */
class NewTaskDraftController(
    private val coreClient: GoatCoreClient,
    private val store: NewTaskFlowStore,
    private val scope: CoroutineScope,
) {
    /** Loads the models and branches of [project] once per project (RN loadBranches on project change). */
    fun ensureLoaded(requestId: String, project: NewTaskProject) {
        val state = store.get(requestId)
        if (state.modelsFor != project.ref) loadModels(requestId, project.ref)
        if (project.isGitRepo && state.branchesFor != project.ref) loadBranches(requestId, project.ref)
    }

    fun loadModels(requestId: String, ref: NewTaskProjectRef) {
        store.update(requestId) { it.copy(models = NewTaskLoad.Loading, modelsFor = ref) }
        scope.launch {
            val result = coreClient.loadNewTaskModels(ref.environmentId, ref.projectId)
            store.update(requestId) { state ->
                if (state.modelsFor != ref) return@update state
                when (result) {
                    is CoreValueResult.Failure -> {
                        val notice = state.pendingNotice
                        state.copy(
                            models = NewTaskLoad.Failed(result.message),
                            pendingNotice = notice?.copy(provider = null, model = null, modelUnavailable = notice.provider != null),
                        )
                    }
                    is CoreValueResult.Success -> {
                        val models = result.value.models
                        val kept = state.selection?.takeIf { selection -> models.any { it.id == selection.modelId } }
                        val fallback = kept ?: result.value.defaultSelection ?: models.firstOrNull()?.defaultSelection()
                        val notice = state.pendingNotice
                        val linked = notice?.provider?.let { resolveLinkedModel(models, it, notice.model) }
                        state.copy(
                            models = NewTaskLoad.Loaded(models),
                            selection = linked?.selection ?: fallback,
                            pendingNotice = if (linked == null) {
                                notice
                            } else {
                                notice?.copy(provider = null, model = null, modelUnavailable = !linked.exact)
                            },
                        )
                    }
                }
            }
        }
    }

    fun loadBranches(requestId: String, ref: NewTaskProjectRef) {
        store.update(requestId) { it.copy(branches = NewTaskLoad.Loading, branchesFor = ref) }
        scope.launch {
            val result = coreClient.loadNewTaskBranches(ref.environmentId, ref.projectId, query = "")
            store.update(requestId) { state ->
                if (state.branchesFor != ref) return@update state
                when (result) {
                    is CoreValueResult.Failure -> state.copy(branches = NewTaskLoad.Failed(result.message))
                    is CoreValueResult.Success -> state.copy(branches = NewTaskLoad.Loaded(result.value))
                }
            }
        }
    }

    /** RN setWorkspaceMode (new-task-flow-provider.tsx): Local follows the current checkout; a worktree keeps the branch. */
    fun setWorkspaceMode(requestId: String, mode: NewTaskWorkspaceMode) {
        store.update(requestId) {
            if (mode == NewTaskWorkspaceMode.LOCAL) {
                it.copy(workspaceMode = mode, selectedBranch = null, worktreePath = null)
            } else {
                it.copy(workspaceMode = mode)
            }
        }
    }

    fun setStartFromOrigin(requestId: String, value: Boolean) {
        store.update(requestId) { it.copy(startFromOrigin = value) }
    }

    fun setText(requestId: String, text: String) {
        store.update(requestId) { it.copy(text = text) }
    }

    fun setSelection(requestId: String, selection: ComposerSelection) {
        store.update(requestId) { it.copy(selection = selection) }
    }

    fun addAttachment(requestId: String, name: String, kind: AttachmentKind, sizeLabel: String) {
        store.update(requestId) {
            it.copy(
                attachments = it.attachments + ComposerAttachment("draft-attachment-${it.nextAttachmentSeq}", name, kind, sizeLabel),
                nextAttachmentSeq = it.nextAttachmentSeq + 1,
            )
        }
    }

    fun removeAttachment(requestId: String, attachmentId: String) {
        store.update(requestId) { state -> state.copy(attachments = state.attachments.filterNot { it.id == attachmentId }) }
    }

    fun consumeNotice(requestId: String) {
        store.update(requestId) { it.copy(pendingNotice = null) }
    }

    /**
     * RN NewTaskBranchPickerRouteScreen.selectBranch: a local draft checks the branch out first; a failure
     * keeps the old branch and returns the message for "Could not switch branch".
     */
    suspend fun selectBranch(requestId: String, project: NewTaskProject, branch: NewTaskBranch): String? {
        val mode = store.get(requestId).workspaceMode
        val chosen = if (shouldCheckoutNewTaskBranch(branch, mode)) {
            when (val result = coreClient.checkoutNewTaskBranch(project.environmentId, project.id, branch.name)) {
                is CoreValueResult.Failure -> return result.message.ifBlank { "The branch could not be checked out." }
                is CoreValueResult.Success -> result.value
            }
        } else {
            branch
        }
        store.update(requestId) {
            it.copy(
                selectedBranch = chosen.name,
                worktreePath = newTaskBranchWorktreePath(mode, project.workspaceRoot, chosen.worktreePath),
            )
        }
        return null
    }

    /** RN handleStart (NewTaskDraftScreen.tsx:798-960): sends the first message and creates the thread. */
    suspend fun start(requestId: String, project: NewTaskProject): NewTaskStartOutcome {
        val state = store.get(requestId)
        val selection = state.selection ?: return NewTaskStartOutcome.Ignored
        val text = state.text.trim()
        val branch = state.effectiveBranch
        if (state.submitting || (text.isEmpty() && state.attachments.isEmpty())) return NewTaskStartOutcome.Ignored
        if (newTaskSetupBlockReason(false, state.workspaceMode, branch, project.isGitRepo) != null) {
            return NewTaskStartOutcome.Ignored
        }
        store.update(requestId) { it.copy(submitting = true) }
        val result = coreClient.startNewTask(
            NewTaskStartRequest(
                requestId = requestId,
                environmentId = project.environmentId,
                projectId = project.id,
                workspaceRoot = project.workspaceRoot,
                workspaceMode = state.workspaceMode,
                branch = branch,
                worktreePath = state.worktreePath,
                startFromOrigin = state.startFromOrigin,
                selection = selection,
                text = text,
                attachments = state.attachments,
            ),
        )
        return when (result) {
            is CoreValueResult.Failure -> {
                store.update(requestId) { it.copy(submitting = false) }
                NewTaskStartOutcome.Refused(
                    "Could not queue task",
                    result.message.ifBlank { "The task could not be saved to the outbox." },
                )
            }
            is CoreValueResult.Success -> {
                store.remove(requestId)
                NewTaskStartOutcome.Started(GoatThreadRef(result.value.environmentId, result.value.threadId))
            }
        }
    }
}
