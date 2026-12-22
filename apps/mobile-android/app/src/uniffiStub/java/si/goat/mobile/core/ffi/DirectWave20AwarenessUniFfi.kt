package si.goat.mobile.core.ffi

/**
 * Compile-time stub seam used only when the generated UniFFI bindings are absent (headless CI).
 * Release builds compile `src/uniffiDirect/java` instead.
 */
internal object DirectWave20AwarenessUniFfi : Wave20AwarenessFfi {
    const val IS_DIRECT_COMPILED: Boolean = false

    override fun projectAgentAwarenessJson(
        requestEnvelopeJson: String,
    ): RustFfiOutcome<String, RustAgentAwarenessError> = RustFfiOutcome.Unavailable
}
