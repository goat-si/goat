package si.goat.mobile.core.ffi

import expo.modules.goatpenrs.core.ConversationFindHandle
import expo.modules.goatpenrs.core.FfiConversationFindException

/** Direct UniFFI adapter (no reflection) for the agent-awareness rollup. */
internal object DirectWave20AwarenessUniFfi : Wave20AwarenessFfi {
    const val IS_DIRECT_COMPILED: Boolean = true

    override fun projectAgentAwarenessJson(
        requestEnvelopeJson: String,
    ): RustFfiOutcome<String, RustAgentAwarenessError> =
        try {
            val handle = ConversationFindHandle()
            try {
                RustFfiOutcome.Ok(handle.projectAgentAwarenessJson(requestEnvelopeJson))
            } finally {
                handle.close()
            }
        } catch (_: LinkageError) {
            RustFfiOutcome.Unavailable
        } catch (e: FfiConversationFindException) {
            RustFfiOutcome.Rejected(mapError(e))
        }

    private fun mapError(e: FfiConversationFindException): RustAgentAwarenessError = when (e) {
        is FfiConversationFindException.UnsupportedSchemaVersion ->
            RustAgentAwarenessError.UnsupportedSchemaVersion(e.version)
        is FfiConversationFindException.InvalidInput -> RustAgentAwarenessError.InvalidInput(e.field, e.reason)
        is FfiConversationFindException.InvalidJson -> RustAgentAwarenessError.InvalidJson(e.reason)
        is FfiConversationFindException.MissingResponsePayload ->
            RustAgentAwarenessError.MissingResponsePayload(e.reason)
        is FfiConversationFindException.HostRejected -> RustAgentAwarenessError.HostRejected(e.code, e.reason)
        is FfiConversationFindException.LockPoisoned -> RustAgentAwarenessError.LockPoisoned
    }
}
