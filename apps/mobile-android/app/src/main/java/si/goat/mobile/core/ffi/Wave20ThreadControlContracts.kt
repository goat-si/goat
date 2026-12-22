package si.goat.mobile.core.ffi

/**
 * Pure-Kotlin Wave 20-R contracts for `thread_control_ffi` (20 exports):
 * R-20A (model switch plan & snap-back guard) and R-20B (thread control fold projection).
 */

/**
 * Result of a Wave 20-R call. [Unavailable] means the native library or its bindings are absent, so
 * callers can tell it apart from a typed Rust error ([Rejected]) and from a real empty answer (`Ok(null)`).
 */
sealed interface RustFfiOutcome<out T, out E> {
    data class Ok<out T>(val value: T) : RustFfiOutcome<T, Nothing>
    data class Rejected<out E>(val error: E) : RustFfiOutcome<Nothing, E>
    data object Unavailable : RustFfiOutcome<Nothing, Nothing>
}

sealed interface RustThreadControlError {
    data object Poisoned : RustThreadControlError
    data class PayloadTooLarge(val maxBytes: Long) : RustThreadControlError
    data class InvalidJson(val field: String, val reason: String) : RustThreadControlError
    data class InvalidInput(val field: String, val reason: String) : RustThreadControlError
    data object MissingProviderInstanceId : RustThreadControlError
    data class LimitExceeded(val field: String, val maxItems: Long) : RustThreadControlError
    data object InternalError : RustThreadControlError
}

// ---- R-20A: model switch plan & snap-back guard ----

enum class RustModelSwitchKind { INITIAL, SAME_PROVIDER, CROSS_PROVIDER }

data class RustSanitizedModelOption(
    val id: String,
    val valueString: String?,
    val valueBool: Boolean?,
    val isBool: Boolean,
)

data class RustMappedModelOption(
    val fromId: String,
    val toId: String,
    val fromValueJson: String,
    val toValueJson: String,
)

data class RustModelSwitchPlan(
    val targetModelId: String,
    val resolvedProviderInstanceId: String,
    val priorProviderInstanceId: String?,
    val preservedPriorProviderInstanceId: Boolean,
    val switchKind: RustModelSwitchKind,
    val commandType: String,
    val requiresHandoff: Boolean,
    val modelSelectionJson: String,
    val sanitizedOptions: List<RustSanitizedModelOption>,
    val mappedOptions: List<RustMappedModelOption>,
    val strippedOptionIds: List<String>,
)

enum class RustPendingSwitchPhase { IN_FLIGHT, AWAITING_ECHO }

data class RustPendingModelSwitch(
    val threadKey: String,
    val generation: Long,
    val requestId: String,
    val phase: RustPendingSwitchPhase,
    val switchKind: RustModelSwitchKind,
    val targetSelectionJson: String,
    val baselineSelectionJson: String?,
    val startedAtMs: Long,
    val confirmedAtMs: Long?,
    val minConfirmSeq: Long?,
)

enum class RustSwitchConfirmOutcome { AWAITING_HOST_ECHO, ALREADY_ECHOED, STALE_REQUEST_IGNORED }

data class RustSwitchConfirmResult(
    val outcome: RustSwitchConfirmOutcome,
    val effectiveSelectionJson: String?,
    val pending: RustPendingModelSwitch?,
)

enum class RustSwitchFailOutcome { ROLLED_BACK, STALE_REQUEST_IGNORED }

data class RustSwitchFailResult(
    val outcome: RustSwitchFailOutcome,
    val effectiveSelectionJson: String?,
    val errorMessage: String?,
    val pending: RustPendingModelSwitch?,
)

enum class RustModelSwitchReconcileAction {
    ADOPT_SNAPSHOT,
    CONFIRMED_BY_SNAPSHOT,
    HOLD_PENDING_STALE_BASELINE,
    HOLD_PENDING_STALE_SEQ,
    HOLD_PENDING_IN_FLIGHT,
    /** The snapshot carries the target of a switch that the pending one replaced. */
    HOLD_PENDING_SUPERSEDED_TARGET,
    SUPERSEDED_BY_EXTERNAL_SNAPSHOT,
    EXPIRED_ADOPT_SNAPSHOT,
}

data class RustModelSwitchReconcileResult(
    val action: RustModelSwitchReconcileAction,
    val effectiveSelectionJson: String,
    val snappedBackPrevented: Boolean,
    val pending: RustPendingModelSwitch?,
)

// ---- R-20B: thread control fold projection ----

data class RustProjectedQueuedInput(
    val inputId: String,
    val text: String,
    val mode: String,
    val sourceKind: String,
    val isChildWake: Boolean,
    val attachmentsCount: Int,
    val contextRecordsCount: Int,
    val hasModelOverride: Boolean,
)

data class RustProjectedResendItem(
    val requestId: String,
    val runId: String?,
    val summary: String,
    val openedAt: String?,
    val heldInputs: List<RustProjectedQueuedInput>,
    val heldInputTexts: List<String>,
)

data class RustProjectedOpenRequest(
    val requestId: String,
    val runId: String?,
    val itemId: String?,
    val kind: String,
    val summary: String,
    val context: String?,
    val origin: String?,
    val responseMode: String?,
    val resumedAfterRestart: Boolean,
    val openedAt: String?,
    val expiresAt: String?,
    val isRunless: Boolean,
    val isEngineSessionRequest: Boolean,
    val blocksProviderSwitch: Boolean,
    val blocksComposerInput: Boolean,
)

sealed interface RustStartHoldReasonKind {
    data object UnownedTurn : RustStartHoldReasonKind
    data object RestartSurvivor : RustStartHoldReasonKind
    data class Other(val raw: String) : RustStartHoldReasonKind
}

data class RustProjectedStartHold(
    val runId: String,
    val reason: RustStartHoldReasonKind,
    val nativeTurnId: String?,
    val isActive: Boolean,
    val stoppableNativeTurnId: String?,
    val title: String,
    val description: String,
)

enum class RustSwitchBlockerKind {
    NONE,
    FENCED,
    ACTIVE_RUN,
    PENDING_STEER,
    STARTING_INPUT,
    UNCONFIRMED_RESEND,
    OPEN_RUNLESS_REQUEST,
    START_HOLD,
}

data class RustSwitchBlockerState(
    val canSwitchCrossProvider: Boolean,
    val blockedBeforeSessionStop: Boolean,
    val blockedAfterSessionStop: Boolean,
    val blockedByFence: Boolean,
    val blockedByActiveRun: Boolean,
    val blockedByPendingSteer: Boolean,
    val blockedByStartingInput: Boolean,
    val blockedByResend: Boolean,
    val blockedByOpenRunlessRequest: Boolean,
    val blockedByNonEngineRunlessRequest: Boolean,
    val blockedByStartHold: Boolean,
    val primaryKind: RustSwitchBlockerKind,
    val message: String?,
)

data class RustThreadControlFoldSnapshot(
    val activeRunId: String?,
    val activeRunStartedAt: String?,
    val activeRunReachedEngine: Boolean,
    val lastRunOutcome: String?,
    val queueRevision: Long?,
    val fenced: Boolean,
    val hasPendingHandoff: Boolean,
    val visibleQueuedInputs: List<RustProjectedQueuedInput>,
    val startingInputs: List<RustProjectedQueuedInput>,
    val pendingSteers: List<RustProjectedQueuedInput>,
    val steeredInputs: List<RustProjectedQueuedInput>,
    val openResendItems: List<RustProjectedResendItem>,
    val openRunlessRequests: List<RustProjectedOpenRequest>,
    val allOpenRequests: List<RustProjectedOpenRequest>,
    val startHold: RustProjectedStartHold?,
    val switchBlocker: RustSwitchBlockerState,
)

// ---- Handles & shim contract ----

/** Owns one Rust `ModelSwitchGuardHandle`. Do not use it after [close]. */
interface RustModelSwitchGuardBinding : AutoCloseable {
    fun beginSwitch(
        threadKey: String,
        requestId: String,
        targetSelectionJson: String,
        baselineSelectionJson: String?,
        baselineSeq: Long?,
        nowMs: Long,
    ): RustFfiOutcome<RustPendingModelSwitch, RustThreadControlError>

    fun confirmSwitch(
        threadKey: String,
        requestId: String,
        confirmedSeq: Long?,
        nowMs: Long,
    ): RustFfiOutcome<RustSwitchConfirmResult, RustThreadControlError>

    fun failSwitch(
        threadKey: String,
        requestId: String,
        errorMessage: String?,
    ): RustFfiOutcome<RustSwitchFailResult, RustThreadControlError>

    fun reconcileSnapshot(
        threadKey: String,
        snapshotSelectionJson: String,
        snapshotSeq: Long?,
        nowMs: Long,
    ): RustFfiOutcome<RustModelSwitchReconcileResult, RustThreadControlError>

    fun pendingSwitch(threadKey: String): RustFfiOutcome<RustPendingModelSwitch?, RustThreadControlError>
    fun effectiveSelectionJson(threadKey: String): RustFfiOutcome<String?, RustThreadControlError>
    fun clearThread(threadKey: String): RustFfiOutcome<Boolean, RustThreadControlError>
    fun clearAll(): RustFfiOutcome<Unit, RustThreadControlError>
}

/** Owns one Rust `ThreadControlFoldProjectorHandle`. Do not use it after [close]. */
interface RustThreadControlFoldProjectorBinding : AutoCloseable {
    fun applyCheckpointFoldJson(foldJson: String, cardJson: String?): RustFfiOutcome<Unit, RustThreadControlError>
    fun applyCardOverlayJson(cardJson: String): RustFfiOutcome<Unit, RustThreadControlError>
    fun applyEventJson(eventJson: String): RustFfiOutcome<Unit, RustThreadControlError>
    fun applyEventsJson(eventsJson: String): RustFfiOutcome<Long, RustThreadControlError>
    fun snapshot(): RustFfiOutcome<RustThreadControlFoldSnapshot, RustThreadControlError>
    fun reset(): RustFfiOutcome<Unit, RustThreadControlError>
}

/**
 * Implemented by `DirectWave20ThreadControlUniFfi` in both `uniffiDirect` and `uniffiStub`, so the
 * compiler keeps the two source sets in step. A null handle means the native library is unavailable.
 */
interface Wave20ThreadControlFfi {
    fun modelSwitchPlan(
        targetModelId: String,
        targetProviderInstanceId: String?,
        priorProviderInstanceId: String?,
        requestedOptionsJson: String?,
        optionDescriptorsJson: String?,
    ): RustFfiOutcome<RustModelSwitchPlan, RustThreadControlError>

    fun sanitizeModelOptions(
        targetModelId: String,
        targetProviderInstanceId: String?,
        priorProviderInstanceId: String?,
        requestedOptionsJson: String?,
        optionDescriptorsJson: String?,
    ): RustFfiOutcome<String, RustThreadControlError>

    fun createModelSwitchGuard(): RustModelSwitchGuardBinding?
    fun createModelSwitchGuardWithTimeouts(inFlightTimeoutMs: Long, echoTimeoutMs: Long): RustModelSwitchGuardBinding?

    fun projectThreadControlFold(
        checkpointFoldJson: String?,
        cardJson: String?,
        eventsJson: String?,
    ): RustFfiOutcome<RustThreadControlFoldSnapshot, RustThreadControlError>

    fun createThreadControlFoldProjector(): RustThreadControlFoldProjectorBinding?
}
