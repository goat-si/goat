package si.goat.mobile.features.newtask

import si.goat.mobile.core.ComposerSelection
import si.goat.mobile.core.NewTaskCatalog
import si.goat.mobile.core.NewTaskConnectionPhase
import si.goat.mobile.core.NewTaskProject

/**
 * What the draft composer's Send may do (RN ThreadComposer canSend, ThreadComposer.tsx:433-444, with the draft's
 * sendBlockedReason, NewTaskDraftScreen.tsx:995-1004, 1262). [reason] is shown and labels the disabled button;
 * [allowed] false without a reason is RN's silent disable (a machine this device may not operate, no model yet).
 */
data class NewTaskSendGate(val allowed: Boolean, val reason: String?)

/** RN resolveSelectableModelSelection: a model the host no longer offers gives way to the default. */
internal fun NewTaskDraftState.resolveEffectiveSelection(): ComposerSelection? {
    val offered = selection?.takeIf { current ->
        models !is NewTaskLoad.Loaded || availableModels.any { it.id == current.modelId }
    }
    return offered ?: defaultSelection
}

fun newTaskSendGate(state: NewTaskDraftState, project: NewTaskProject, catalog: NewTaskCatalog): NewTaskSendGate {
    val reason = newTaskSetupBlockReason(state.submitting, state.workspaceMode, state.effectiveBranch.takeIf { project.isGitRepo }, project.isGitRepo)
    // A fleet machine's draft talks to the paired host that relays it: that host's connection and scopes apply.
    val connection = catalog.connectionOf(catalog.environment(project.environmentId))
    val connected = connection?.phase == NewTaskConnectionPhase.CONNECTED
    // RN: (canOperateThread || not connected); an offline draft still queues.
    val mayOperate = !connected || connection?.canOperate != false
    // RN start needs a model: the offered selection, else the draft's default (resolveSelectableModelSelection).
    val selection = state.resolveEffectiveSelection()
    // RN modelUnavailable: a connected machine that cannot run or turned off the selected model.
    val modelUnavailable = connected && selection != null &&
        (selection.modelId in state.unavailableModelIds || selection.modelId in state.turnedOffModelIds)
    val alreadyStarted = state.startResult is NewTaskStartOutcome.Started
    return NewTaskSendGate(
        allowed = reason == null && !alreadyStarted && mayOperate && selection != null && !modelUnavailable,
        reason = reason,
    )
}
