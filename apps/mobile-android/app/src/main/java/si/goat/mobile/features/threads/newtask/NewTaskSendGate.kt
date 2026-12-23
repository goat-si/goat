package si.goat.mobile.features.threads.newtask

import si.goat.mobile.features.threads.ComposerModelOption
import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.core.models.NewTaskCatalog
import si.goat.mobile.core.models.NewTaskConnectionPhase
import si.goat.mobile.core.models.NewTaskProject
import si.goat.mobile.core.models.NewTaskProjectRef

/**
 * What the draft composer's Send may do (RN ThreadComposer canSend, ThreadComposer.tsx:433-444, with the draft's
 * sendBlockedReason, NewTaskDraftScreen.tsx:995-1004, 1262). [reason] is shown and labels the disabled button;
 * [allowed] false without a reason is RN's silent disable (a machine this device may not operate, no model yet).
 * [blockedModel] is the chosen model when its provider cannot run, and [missingModel] when the computer does not list it now;
 * the screen says what to do about it.
 */
data class NewTaskSendGate(
    val allowed: Boolean,
    val reason: String?,
    val blockedModel: ComposerModelOption? = null,
    val missingModel: ComposerSelection? = null,
)

/**
 * RN resolveSelectableModelSelection (new-task-flow-provider.tsx:366-393): resolves the active model only against
 * loaded models for [projectRef] (when provided), so switching projects never sends a stale model while loading
 * and failed/empty model loads resolve to null. So does a kept model the computer does not list now ([missingSelection]).
 */
internal fun NewTaskDraftState.resolveEffectiveSelection(projectRef: NewTaskProjectRef? = null): ComposerSelection? {
    if (models !is NewTaskLoad.Loaded) return null
    if (projectRef != null && modelsFor != null && modelsFor != projectRef) return null
    val loaded = models.value
    selection?.takeIf { it.optionIn(loaded) != null }?.let { return it }
    return defaultSelection?.takeIf { !keepsSelection && it.optionIn(loaded) != null }
}

/** The kept model when the computer lists others and not this one. The settings still show it, so another can be chosen. */
internal fun NewTaskDraftState.missingSelection(projectRef: NewTaskProjectRef? = null): ComposerSelection? =
    selection?.takeIf {
        keepsSelection && availableModels.isNotEmpty() && (projectRef == null || modelsFor == null || modelsFor == projectRef) &&
            it.optionIn(availableModels) == null
    }

/**
 * PR `#6872` (`#6591`, RN `composerSendPresentation.ts:isComposerDeliveryDeferred`):
 * fleet-machine New Task drafts start immediately on that machine and are NEVER deferred to the
 * local offline outbox.
 */
fun isNewTaskDeliveryDeferred(isFleetTarget: Boolean, connected: Boolean): Boolean =
    !isFleetTarget && !connected

/**
 * The model a send uses. An offline machine may have no model list yet; the draft's own model is then kept for the
 * queued message and checked against the machine's list before it starts.
 */
internal fun NewTaskDraftState.resolveSendSelection(projectRef: NewTaskProjectRef, deferred: Boolean): ComposerSelection? =
    resolveEffectiveSelection(projectRef)
        ?: selection?.takeIf { deferred && it.modelId.isNotBlank() && models !is NewTaskLoad.Loading && availableModels.isEmpty() }

fun newTaskSendGate(state: NewTaskDraftState, project: NewTaskProject, catalog: NewTaskCatalog): NewTaskSendGate {
    val setupReason = newTaskSetupBlockReason(state.submitting, state.workspaceMode, state.effectiveBranch.takeIf { project.isGitRepo }, project.isGitRepo)
    val environment = catalog.environment(project.environmentId)
    val isFleet = environment?.fleet != null
    // A fleet machine's draft talks to the paired host that relays it: that host's connection and scopes apply.
    val connection = catalog.connectionOf(environment)
    val connected = connection?.phase == NewTaskConnectionPhase.CONNECTED
    val fleetOfflineReason = if (isFleet && (!connected || environment?.fleet?.status?.selectable == false)) {
        "Reconnect to start a thread on ${environment?.label ?: "this machine"}."
    } else {
        null
    }
    val reason = setupReason ?: fleetOfflineReason
    // RN: (canOperateThread || not connected); an offline local draft still queues, whereas a fleet draft never defers.
    val mayOperate = if (isFleet) connected && connection?.canOperate != false else !connected || connection?.canOperate != false
    // RN start needs a model resolved against the current project's loaded models.
    val selection = state.resolveSendSelection(project.ref, deferred = connection != null && isNewTaskDeliveryDeferred(isFleet, connected))
    // RN modelUnavailable: a connected machine that cannot run or turned off the selected model.
    val modelUnavailable = connected && selection != null &&
        (selection.modelId in state.unavailableModelIds || selection.modelId in state.turnedOffModelIds)
    // A signed-out or missing provider. An offline machine's list is old, so its queued message is checked again when it returns.
    val blockedModel = selection?.optionIn(state.availableModels)?.takeIf { connected && it.isUnavailable }
    val alreadyStarted = state.startResult is NewTaskStartOutcome.Started
    return NewTaskSendGate(
        allowed = reason == null && !alreadyStarted && mayOperate && selection != null && !modelUnavailable &&
            blockedModel == null && state.readingImages == 0,
        reason = reason,
        blockedModel = blockedModel,
        missingModel = state.missingSelection(project.ref),
    )
}
