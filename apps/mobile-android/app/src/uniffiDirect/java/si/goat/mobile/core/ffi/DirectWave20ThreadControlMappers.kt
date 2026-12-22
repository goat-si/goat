package si.goat.mobile.core.ffi

import expo.modules.goatpenrs.core.FfiMappedModelOption
import expo.modules.goatpenrs.core.FfiModelSwitchKind
import expo.modules.goatpenrs.core.FfiModelSwitchPlan
import expo.modules.goatpenrs.core.FfiModelSwitchReconcileAction
import expo.modules.goatpenrs.core.FfiModelSwitchReconcileResult
import expo.modules.goatpenrs.core.FfiPendingModelSwitch
import expo.modules.goatpenrs.core.FfiPendingSwitchPhase
import expo.modules.goatpenrs.core.FfiProjectedOpenRequest
import expo.modules.goatpenrs.core.FfiProjectedQueuedInput
import expo.modules.goatpenrs.core.FfiProjectedResendItem
import expo.modules.goatpenrs.core.FfiProjectedStartHold
import expo.modules.goatpenrs.core.FfiSanitizedModelOption
import expo.modules.goatpenrs.core.FfiStartHoldReasonKind
import expo.modules.goatpenrs.core.FfiSwitchBlockerKind
import expo.modules.goatpenrs.core.FfiSwitchBlockerState
import expo.modules.goatpenrs.core.FfiSwitchConfirmOutcome
import expo.modules.goatpenrs.core.FfiSwitchConfirmResult
import expo.modules.goatpenrs.core.FfiSwitchFailOutcome
import expo.modules.goatpenrs.core.FfiSwitchFailResult
import expo.modules.goatpenrs.core.FfiThreadControlException
import expo.modules.goatpenrs.core.FfiThreadControlFoldSnapshot

/** UniFFI record/enum mappers for `thread_control_ffi` (R-20A, R-20B). */
internal object DirectWave20ThreadControlMappers {
    fun mapError(v: FfiThreadControlException): RustThreadControlError = when (v) {
        is FfiThreadControlException.Poisoned -> RustThreadControlError.Poisoned
        is FfiThreadControlException.PayloadTooLarge -> RustThreadControlError.PayloadTooLarge(v.maxBytes.toWave20Long())
        is FfiThreadControlException.InvalidJson -> RustThreadControlError.InvalidJson(v.field, v.reason)
        is FfiThreadControlException.InvalidInput -> RustThreadControlError.InvalidInput(v.field, v.reason)
        is FfiThreadControlException.MissingProviderInstanceId -> RustThreadControlError.MissingProviderInstanceId
        is FfiThreadControlException.LimitExceeded -> RustThreadControlError.LimitExceeded(v.field, v.maxItems.toWave20Long())
        is FfiThreadControlException.InternalException -> RustThreadControlError.InternalError
    }

    fun mapModelSwitchKind(v: FfiModelSwitchKind): RustModelSwitchKind = when (v) {
        FfiModelSwitchKind.INITIAL -> RustModelSwitchKind.INITIAL
        FfiModelSwitchKind.SAME_PROVIDER -> RustModelSwitchKind.SAME_PROVIDER
        FfiModelSwitchKind.CROSS_PROVIDER -> RustModelSwitchKind.CROSS_PROVIDER
    }

    fun mapSanitizedModelOption(v: FfiSanitizedModelOption): RustSanitizedModelOption = RustSanitizedModelOption(
        id = v.id,
        valueString = v.valueString,
        valueBool = v.valueBool,
        isBool = v.isBool,
    )

    fun mapMappedModelOption(v: FfiMappedModelOption): RustMappedModelOption = RustMappedModelOption(
        fromId = v.fromId,
        toId = v.toId,
        fromValueJson = v.fromValueJson,
        toValueJson = v.toValueJson,
    )

    fun mapModelSwitchPlan(v: FfiModelSwitchPlan): RustModelSwitchPlan = RustModelSwitchPlan(
        targetModelId = v.targetModelId,
        resolvedProviderInstanceId = v.resolvedProviderInstanceId,
        priorProviderInstanceId = v.priorProviderInstanceId,
        preservedPriorProviderInstanceId = v.preservedPriorProviderInstanceId,
        switchKind = mapModelSwitchKind(v.switchKind),
        commandType = v.commandType,
        requiresHandoff = v.requiresHandoff,
        modelSelectionJson = v.modelSelectionJson,
        sanitizedOptions = v.sanitizedOptions.map(::mapSanitizedModelOption),
        mappedOptions = v.mappedOptions.map(::mapMappedModelOption),
        strippedOptionIds = v.strippedOptionIds,
    )

    fun mapPendingSwitchPhase(v: FfiPendingSwitchPhase): RustPendingSwitchPhase = when (v) {
        FfiPendingSwitchPhase.IN_FLIGHT -> RustPendingSwitchPhase.IN_FLIGHT
        FfiPendingSwitchPhase.AWAITING_ECHO -> RustPendingSwitchPhase.AWAITING_ECHO
    }

    fun mapPendingModelSwitch(v: FfiPendingModelSwitch): RustPendingModelSwitch = RustPendingModelSwitch(
        threadKey = v.threadKey,
        generation = v.generation.toWave20Long(),
        requestId = v.requestId,
        phase = mapPendingSwitchPhase(v.phase),
        switchKind = mapModelSwitchKind(v.switchKind),
        targetSelectionJson = v.targetSelectionJson,
        baselineSelectionJson = v.baselineSelectionJson,
        startedAtMs = v.startedAtMs,
        confirmedAtMs = v.confirmedAtMs,
        minConfirmSeq = v.minConfirmSeq?.toWave20Long(),
    )

    fun mapSwitchConfirmOutcome(v: FfiSwitchConfirmOutcome): RustSwitchConfirmOutcome = when (v) {
        FfiSwitchConfirmOutcome.AWAITING_HOST_ECHO -> RustSwitchConfirmOutcome.AWAITING_HOST_ECHO
        FfiSwitchConfirmOutcome.ALREADY_ECHOED -> RustSwitchConfirmOutcome.ALREADY_ECHOED
        FfiSwitchConfirmOutcome.STALE_REQUEST_IGNORED -> RustSwitchConfirmOutcome.STALE_REQUEST_IGNORED
    }

    fun mapSwitchConfirmResult(v: FfiSwitchConfirmResult): RustSwitchConfirmResult = RustSwitchConfirmResult(
        outcome = mapSwitchConfirmOutcome(v.outcome),
        effectiveSelectionJson = v.effectiveSelectionJson,
        pending = v.pending?.let(::mapPendingModelSwitch),
    )

    fun mapSwitchFailOutcome(v: FfiSwitchFailOutcome): RustSwitchFailOutcome = when (v) {
        FfiSwitchFailOutcome.ROLLED_BACK -> RustSwitchFailOutcome.ROLLED_BACK
        FfiSwitchFailOutcome.STALE_REQUEST_IGNORED -> RustSwitchFailOutcome.STALE_REQUEST_IGNORED
    }

    fun mapSwitchFailResult(v: FfiSwitchFailResult): RustSwitchFailResult = RustSwitchFailResult(
        outcome = mapSwitchFailOutcome(v.outcome),
        effectiveSelectionJson = v.effectiveSelectionJson,
        errorMessage = v.errorMessage,
        pending = v.pending?.let(::mapPendingModelSwitch),
    )

    fun mapModelSwitchReconcileAction(v: FfiModelSwitchReconcileAction): RustModelSwitchReconcileAction = when (v) {
        FfiModelSwitchReconcileAction.ADOPT_SNAPSHOT -> RustModelSwitchReconcileAction.ADOPT_SNAPSHOT
        FfiModelSwitchReconcileAction.CONFIRMED_BY_SNAPSHOT -> RustModelSwitchReconcileAction.CONFIRMED_BY_SNAPSHOT
        FfiModelSwitchReconcileAction.HOLD_PENDING_STALE_BASELINE -> RustModelSwitchReconcileAction.HOLD_PENDING_STALE_BASELINE
        FfiModelSwitchReconcileAction.HOLD_PENDING_STALE_SEQ -> RustModelSwitchReconcileAction.HOLD_PENDING_STALE_SEQ
        FfiModelSwitchReconcileAction.HOLD_PENDING_IN_FLIGHT -> RustModelSwitchReconcileAction.HOLD_PENDING_IN_FLIGHT
        FfiModelSwitchReconcileAction.HOLD_PENDING_SUPERSEDED_TARGET -> RustModelSwitchReconcileAction.HOLD_PENDING_SUPERSEDED_TARGET
        FfiModelSwitchReconcileAction.SUPERSEDED_BY_EXTERNAL_SNAPSHOT -> RustModelSwitchReconcileAction.SUPERSEDED_BY_EXTERNAL_SNAPSHOT
        FfiModelSwitchReconcileAction.EXPIRED_ADOPT_SNAPSHOT -> RustModelSwitchReconcileAction.EXPIRED_ADOPT_SNAPSHOT
    }

    fun mapModelSwitchReconcileResult(v: FfiModelSwitchReconcileResult): RustModelSwitchReconcileResult = RustModelSwitchReconcileResult(
        action = mapModelSwitchReconcileAction(v.action),
        effectiveSelectionJson = v.effectiveSelectionJson,
        snappedBackPrevented = v.snappedBackPrevented,
        pending = v.pending?.let(::mapPendingModelSwitch),
    )

    fun mapProjectedQueuedInput(v: FfiProjectedQueuedInput): RustProjectedQueuedInput = RustProjectedQueuedInput(
        inputId = v.inputId,
        text = v.text,
        mode = v.mode,
        sourceKind = v.sourceKind,
        isChildWake = v.isChildWake,
        attachmentsCount = v.attachmentsCount.toWave20Int(),
        contextRecordsCount = v.contextRecordsCount.toWave20Int(),
        hasModelOverride = v.hasModelOverride,
    )

    fun mapProjectedResendItem(v: FfiProjectedResendItem): RustProjectedResendItem = RustProjectedResendItem(
        requestId = v.requestId,
        runId = v.runId,
        summary = v.summary,
        openedAt = v.openedAt,
        heldInputs = v.heldInputs.map(::mapProjectedQueuedInput),
        heldInputTexts = v.heldInputTexts,
    )

    fun mapProjectedOpenRequest(v: FfiProjectedOpenRequest): RustProjectedOpenRequest = RustProjectedOpenRequest(
        requestId = v.requestId,
        runId = v.runId,
        itemId = v.itemId,
        kind = v.kind,
        summary = v.summary,
        context = v.context,
        origin = v.origin,
        responseMode = v.responseMode,
        resumedAfterRestart = v.resumedAfterRestart,
        openedAt = v.openedAt,
        expiresAt = v.expiresAt,
        isRunless = v.isRunless,
        isEngineSessionRequest = v.isEngineSessionRequest,
        blocksProviderSwitch = v.blocksProviderSwitch,
        blocksComposerInput = v.blocksComposerInput,
    )

    fun mapStartHoldReasonKind(v: FfiStartHoldReasonKind): RustStartHoldReasonKind = when (v) {
        FfiStartHoldReasonKind.UnownedTurn -> RustStartHoldReasonKind.UnownedTurn
        FfiStartHoldReasonKind.RestartSurvivor -> RustStartHoldReasonKind.RestartSurvivor
        is FfiStartHoldReasonKind.Other -> RustStartHoldReasonKind.Other(v.raw)
    }

    fun mapProjectedStartHold(v: FfiProjectedStartHold): RustProjectedStartHold = RustProjectedStartHold(
        runId = v.runId,
        reason = mapStartHoldReasonKind(v.reason),
        nativeTurnId = v.nativeTurnId,
        isActive = v.isActive,
        stoppableNativeTurnId = v.stoppableNativeTurnId,
        title = v.title,
        description = v.description,
    )

    fun mapSwitchBlockerKind(v: FfiSwitchBlockerKind): RustSwitchBlockerKind = when (v) {
        FfiSwitchBlockerKind.NONE -> RustSwitchBlockerKind.NONE
        FfiSwitchBlockerKind.FENCED -> RustSwitchBlockerKind.FENCED
        FfiSwitchBlockerKind.ACTIVE_RUN -> RustSwitchBlockerKind.ACTIVE_RUN
        FfiSwitchBlockerKind.PENDING_STEER -> RustSwitchBlockerKind.PENDING_STEER
        FfiSwitchBlockerKind.STARTING_INPUT -> RustSwitchBlockerKind.STARTING_INPUT
        FfiSwitchBlockerKind.UNCONFIRMED_RESEND -> RustSwitchBlockerKind.UNCONFIRMED_RESEND
        FfiSwitchBlockerKind.OPEN_RUNLESS_REQUEST -> RustSwitchBlockerKind.OPEN_RUNLESS_REQUEST
        FfiSwitchBlockerKind.START_HOLD -> RustSwitchBlockerKind.START_HOLD
    }

    fun mapSwitchBlockerState(v: FfiSwitchBlockerState): RustSwitchBlockerState = RustSwitchBlockerState(
        canSwitchCrossProvider = v.canSwitchCrossProvider,
        blockedBeforeSessionStop = v.blockedBeforeSessionStop,
        blockedAfterSessionStop = v.blockedAfterSessionStop,
        blockedByFence = v.blockedByFence,
        blockedByActiveRun = v.blockedByActiveRun,
        blockedByPendingSteer = v.blockedByPendingSteer,
        blockedByStartingInput = v.blockedByStartingInput,
        blockedByResend = v.blockedByResend,
        blockedByOpenRunlessRequest = v.blockedByOpenRunlessRequest,
        blockedByNonEngineRunlessRequest = v.blockedByNonEngineRunlessRequest,
        blockedByStartHold = v.blockedByStartHold,
        primaryKind = mapSwitchBlockerKind(v.primaryKind),
        message = v.message,
    )

    fun mapThreadControlFoldSnapshot(v: FfiThreadControlFoldSnapshot): RustThreadControlFoldSnapshot = RustThreadControlFoldSnapshot(
        activeRunId = v.activeRunId,
        activeRunStartedAt = v.activeRunStartedAt,
        activeRunReachedEngine = v.activeRunReachedEngine,
        lastRunOutcome = v.lastRunOutcome,
        queueRevision = v.queueRevision?.toWave20Long(),
        fenced = v.fenced,
        hasPendingHandoff = v.hasPendingHandoff,
        visibleQueuedInputs = v.visibleQueuedInputs.map(::mapProjectedQueuedInput),
        startingInputs = v.startingInputs.map(::mapProjectedQueuedInput),
        pendingSteers = v.pendingSteers.map(::mapProjectedQueuedInput),
        steeredInputs = v.steeredInputs.map(::mapProjectedQueuedInput),
        openResendItems = v.openResendItems.map(::mapProjectedResendItem),
        openRunlessRequests = v.openRunlessRequests.map(::mapProjectedOpenRequest),
        allOpenRequests = v.allOpenRequests.map(::mapProjectedOpenRequest),
        startHold = v.startHold?.let(::mapProjectedStartHold),
        switchBlocker = mapSwitchBlockerState(v.switchBlocker),
    )
}

// Rust u64/u32 are exposed as Long/Int: values above the signed range saturate, negative inputs become 0.
internal fun ULong.toWave20Long(): Long = coerceAtMost(Long.MAX_VALUE.toULong()).toLong()
internal fun UInt.toWave20Int(): Int = coerceAtMost(Int.MAX_VALUE.toUInt()).toInt()
internal fun Long.toWave20ULong(): ULong = coerceAtLeast(0L).toULong()
internal fun Int.toWave20UInt(): UInt = coerceAtLeast(0).toUInt()
