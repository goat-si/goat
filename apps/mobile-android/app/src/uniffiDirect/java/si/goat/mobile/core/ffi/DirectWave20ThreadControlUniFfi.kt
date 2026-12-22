package si.goat.mobile.core.ffi

import expo.modules.goatpenrs.core.FfiThreadControlException
import expo.modules.goatpenrs.core.ModelSwitchGuardHandle
import expo.modules.goatpenrs.core.ThreadControlFoldProjectorHandle
import expo.modules.goatpenrs.core.modelSwitchPlan as nativeModelSwitchPlan
import expo.modules.goatpenrs.core.projectThreadControlFold as nativeProjectThreadControlFold
import expo.modules.goatpenrs.core.sanitizeModelOptions as nativeSanitizeModelOptions

/**
 * Direct UniFFI adapter (no reflection) for `thread_control_ffi`: R-20A model switch and R-20B fold projection.
 * A missing native library surfaces as null or [RustFfiOutcome.Unavailable]; typed Rust errors as [RustFfiOutcome.Rejected].
 */
internal object DirectWave20ThreadControlUniFfi : Wave20ThreadControlFfi {
    const val IS_DIRECT_COMPILED: Boolean = true

    override fun modelSwitchPlan(
        targetModelId: String,
        targetProviderInstanceId: String?,
        priorProviderInstanceId: String?,
        requestedOptionsJson: String?,
        optionDescriptorsJson: String?,
    ): RustFfiOutcome<RustModelSwitchPlan, RustThreadControlError> = outcome {
        m.mapModelSwitchPlan(nativeModelSwitchPlan(
            targetModelId,
            targetProviderInstanceId,
            priorProviderInstanceId,
            requestedOptionsJson,
            optionDescriptorsJson,
        ))
    }

    override fun sanitizeModelOptions(
        targetModelId: String,
        targetProviderInstanceId: String?,
        priorProviderInstanceId: String?,
        requestedOptionsJson: String?,
        optionDescriptorsJson: String?,
    ): RustFfiOutcome<String, RustThreadControlError> = outcome {
        nativeSanitizeModelOptions(
            targetModelId,
            targetProviderInstanceId,
            priorProviderInstanceId,
            requestedOptionsJson,
            optionDescriptorsJson,
        )
    }

    override fun createModelSwitchGuard(): RustModelSwitchGuardBinding? =
        orNull { DirectModelSwitchGuardBinding(ModelSwitchGuardHandle()) }

    override fun createModelSwitchGuardWithTimeouts(inFlightTimeoutMs: Long, echoTimeoutMs: Long): RustModelSwitchGuardBinding? =
        orNull { DirectModelSwitchGuardBinding(ModelSwitchGuardHandle.withTimeouts(inFlightTimeoutMs, echoTimeoutMs)) }

    override fun projectThreadControlFold(
        checkpointFoldJson: String?,
        cardJson: String?,
        eventsJson: String?,
    ): RustFfiOutcome<RustThreadControlFoldSnapshot, RustThreadControlError> = outcome {
        m.mapThreadControlFoldSnapshot(nativeProjectThreadControlFold(checkpointFoldJson, cardJson, eventsJson))
    }

    override fun createThreadControlFoldProjector(): RustThreadControlFoldProjectorBinding? =
        orNull { DirectThreadControlFoldProjectorBinding(ThreadControlFoldProjectorHandle()) }
}

private class DirectModelSwitchGuardBinding(private val handle: ModelSwitchGuardHandle) : RustModelSwitchGuardBinding {
    override fun beginSwitch(
        threadKey: String,
        requestId: String,
        targetSelectionJson: String,
        baselineSelectionJson: String?,
        baselineSeq: Long?,
        nowMs: Long,
    ): RustFfiOutcome<RustPendingModelSwitch, RustThreadControlError> = outcome {
        m.mapPendingModelSwitch(handle.beginSwitch(
            threadKey,
            requestId,
            targetSelectionJson,
            baselineSelectionJson,
            baselineSeq?.toWave20ULong(),
            nowMs,
        ))
    }

    override fun confirmSwitch(
        threadKey: String,
        requestId: String,
        confirmedSeq: Long?,
        nowMs: Long,
    ): RustFfiOutcome<RustSwitchConfirmResult, RustThreadControlError> = outcome {
        m.mapSwitchConfirmResult(handle.confirmSwitch(threadKey, requestId, confirmedSeq?.toWave20ULong(), nowMs))
    }

    override fun failSwitch(
        threadKey: String,
        requestId: String,
        errorMessage: String?,
    ): RustFfiOutcome<RustSwitchFailResult, RustThreadControlError> =
        outcome { m.mapSwitchFailResult(handle.failSwitch(threadKey, requestId, errorMessage)) }

    override fun reconcileSnapshot(
        threadKey: String,
        snapshotSelectionJson: String,
        snapshotSeq: Long?,
        nowMs: Long,
    ): RustFfiOutcome<RustModelSwitchReconcileResult, RustThreadControlError> = outcome {
        m.mapModelSwitchReconcileResult(handle.reconcileSnapshot(
            threadKey,
            snapshotSelectionJson,
            snapshotSeq?.toWave20ULong(),
            nowMs,
        ))
    }

    override fun pendingSwitch(threadKey: String): RustFfiOutcome<RustPendingModelSwitch?, RustThreadControlError> =
        outcome { handle.pendingSwitch(threadKey)?.let(m::mapPendingModelSwitch) }

    override fun effectiveSelectionJson(threadKey: String): RustFfiOutcome<String?, RustThreadControlError> =
        outcome { handle.effectiveSelectionJson(threadKey) }

    override fun clearThread(threadKey: String): RustFfiOutcome<Boolean, RustThreadControlError> =
        outcome { handle.clearThread(threadKey) }

    override fun clearAll(): RustFfiOutcome<Unit, RustThreadControlError> = outcome { handle.clearAll() }

    override fun close() = handle.close()
}

private class DirectThreadControlFoldProjectorBinding(private val handle: ThreadControlFoldProjectorHandle) : RustThreadControlFoldProjectorBinding {
    override fun applyCheckpointFoldJson(foldJson: String, cardJson: String?): RustFfiOutcome<Unit, RustThreadControlError> =
        outcome { handle.applyCheckpointFoldJson(foldJson, cardJson) }

    override fun applyCardOverlayJson(cardJson: String): RustFfiOutcome<Unit, RustThreadControlError> =
        outcome { handle.applyCardOverlayJson(cardJson) }

    override fun applyEventJson(eventJson: String): RustFfiOutcome<Unit, RustThreadControlError> =
        outcome { handle.applyEventJson(eventJson) }

    override fun applyEventsJson(eventsJson: String): RustFfiOutcome<Long, RustThreadControlError> =
        outcome { handle.applyEventsJson(eventsJson).toWave20Long() }

    override fun snapshot(): RustFfiOutcome<RustThreadControlFoldSnapshot, RustThreadControlError> =
        outcome { m.mapThreadControlFoldSnapshot(handle.snapshot()) }

    override fun reset(): RustFfiOutcome<Unit, RustThreadControlError> = outcome { handle.reset() }

    override fun close() = handle.close()
}

private val m = DirectWave20ThreadControlMappers

private inline fun <T> outcome(block: () -> T): RustFfiOutcome<T, RustThreadControlError> =
    try {
        RustFfiOutcome.Ok(block())
    } catch (_: LinkageError) {
        RustFfiOutcome.Unavailable
    } catch (e: FfiThreadControlException) {
        RustFfiOutcome.Rejected(m.mapError(e))
    }

private inline fun <T : Any> orNull(block: () -> T): T? =
    try { block() } catch (_: LinkageError) { null }
