package si.goat.mobile.core.ffi

/**
 * Pure-Kotlin contract for the agent-awareness rollup (badge, sheet rows, background work). Rust exports it as
 * `ConversationFindHandle.project_agent_awareness_json`; it keeps no state between calls.
 */
sealed interface RustAgentAwarenessError {
    data class UnsupportedSchemaVersion(val version: Int) : RustAgentAwarenessError
    data class InvalidInput(val field: String, val reason: String) : RustAgentAwarenessError
    data class InvalidJson(val reason: String) : RustAgentAwarenessError
    data class HostRejected(val code: String, val reason: String) : RustAgentAwarenessError
    data class MissingResponsePayload(val reason: String) : RustAgentAwarenessError
    data object LockPoisoned : RustAgentAwarenessError
}

/** Implemented by `DirectWave20AwarenessUniFfi` in both `uniffiDirect` and `uniffiStub`. */
interface Wave20AwarenessFfi {
    /** Takes and returns a versioned envelope: `{"schemaVersion":1,"payload":{...}}`. */
    fun projectAgentAwarenessJson(requestEnvelopeJson: String): RustFfiOutcome<String, RustAgentAwarenessError>
}
