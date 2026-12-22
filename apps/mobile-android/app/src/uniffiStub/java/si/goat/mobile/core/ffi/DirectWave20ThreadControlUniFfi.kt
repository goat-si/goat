package si.goat.mobile.core.ffi

/**
 * Compile-time stub seam used only when the generated UniFFI bindings are absent (headless CI).
 * Release builds compile `src/uniffiDirect/java` instead.
 */
internal object DirectWave20ThreadControlUniFfi : Wave20ThreadControlFfi {
    const val IS_DIRECT_COMPILED: Boolean = false

    override fun modelSwitchPlan(
        targetModelId: String,
        targetProviderInstanceId: String?,
        priorProviderInstanceId: String?,
        requestedOptionsJson: String?,
        optionDescriptorsJson: String?,
    ): RustFfiOutcome<RustModelSwitchPlan, RustThreadControlError> = RustFfiOutcome.Unavailable

    override fun sanitizeModelOptions(
        targetModelId: String,
        targetProviderInstanceId: String?,
        priorProviderInstanceId: String?,
        requestedOptionsJson: String?,
        optionDescriptorsJson: String?,
    ): RustFfiOutcome<String, RustThreadControlError> = RustFfiOutcome.Unavailable

    override fun createModelSwitchGuard(): RustModelSwitchGuardBinding? = null
    override fun createModelSwitchGuardWithTimeouts(inFlightTimeoutMs: Long, echoTimeoutMs: Long): RustModelSwitchGuardBinding? = null
    override fun projectThreadControlFold(
        checkpointFoldJson: String?,
        cardJson: String?,
        eventsJson: String?,
    ): RustFfiOutcome<RustThreadControlFoldSnapshot, RustThreadControlError> = RustFfiOutcome.Unavailable

    override fun createThreadControlFoldProjector(): RustThreadControlFoldProjectorBinding? = null
}
