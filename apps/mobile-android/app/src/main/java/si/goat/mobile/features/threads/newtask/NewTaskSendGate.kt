package si.goat.mobile.features.threads.newtask

import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.core.models.NewTaskCatalog
import si.goat.mobile.core.models.NewTaskConnectionPhase
import si.goat.mobile.core.models.NewTaskProject
import si.goat.mobile.core.models.NewTaskProjectRef

/**
 * What the draft composer's Send may do (RN ThreadComposer canSend, ThreadComposer.tsx:433-444, with the draft's
 * sendBlockedReason, NewTaskDraftScreen.tsx:995-1004, 1262). [reason] is shown and labels the disabled button;
 * [allowed] false without a reason is RN's silent disable (a machine this device may not operate, no model yet).
 */
data class NewTaskSendGate(val allowed: Boolean, val reason: String?)

/**
 * RN resolveSelectableModelSelection (new-task-flow-provider.tsx:366-393): resolves the active model only against
 * loaded models for [projectRef] (when provided), so switching projects never sends a stale model while loading
 * and failed/empty model loads resolve to null.
 */
internal fun NewTaskDraftState.resolveEffectiveSelection(projectRef: NewTaskProjectRef? = null): ComposerSelection? {
    if (models !is NewTaskLoad.Loaded) return null
    if (projectRef != null && modelsFor != null && modelsFor != projectRef) return null
    val loaded = models.value
    val offered = selection?.takeIf { current -> loaded.any { it.id == current.modelId } }
    return offered ?: defaultSelection?.takeIf { current -> loaded.any { it.id == current.modelId } }
}

fun newTaskSendGate(state: NewTaskDraftState, project: NewTaskProject, catalog: NewTaskCatalog): NewTaskSendGate {
    val reason = newTaskSetupBlockReason(state.submitting, state.workspaceMode, state.effectiveBranch.takeIf { project.isGitRepo }, project.isGitRepo)
    // A fleet machine's draft talks to the paired host that relays it: that host's connection and scopes apply.
    val connection = catalog.connectionOf(catalog.environment(project.environmentId))
    val connected = connection?.phase == NewTaskConnectionPhase.CONNECTED
    // RN: (canOperateThread || not connected); an offline draft still queues.
    val mayOperate = !connected || connection?.canOperate != false
    // RN start needs a model resolved against the current project's loaded models.
    val selection = state.resolveEffectiveSelection(project.ref)
    // RN modelUnavailable: a connected machine that cannot run or turned off the selected model.
    val modelUnavailable = connected && selection != null &&
        (selection.modelId in state.unavailableModelIds || selection.modelId in state.turnedOffModelIds)
    val alreadyStarted = state.startResult is NewTaskStartOutcome.Started
    return NewTaskSendGate(
        allowed = reason == null && !alreadyStarted && mayOperate && selection != null && !modelUnavailable,
        reason = reason,
    )
}
