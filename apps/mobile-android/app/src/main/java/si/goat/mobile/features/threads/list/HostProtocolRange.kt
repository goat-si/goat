package si.goat.mobile.features.threads.list

import org.json.JSONObject
import si.goat.mobile.core.models.CoreConnectionState

/** Which side has to be updated before this app and a computer understand each other (goat2-client handshake.ts:77-86). */
internal enum class HostProtocolMismatch {
    UPDATE_APP, UPDATE_HOST;

    companion object {
        /** The phone wire this app speaks (goat2-client wire.ts:57-58). */
        private const val VERSION = 1
        private const val MINIMUM_VERSION = 1

        /** Null when the ranges overlap, or when the computer does not name its range. */
        fun of(phoneHello: JSONObject): HostProtocolMismatch? {
            val hello = phoneHello.optJSONObject("hello") ?: return null
            val newest = (hello.opt("protocolVersion") as? Number)?.toInt() ?: return null
            val oldest = (hello.opt("minProtocolVersion") as? Number)?.toInt() ?: return null
            return if (newest < MINIMUM_VERSION) UPDATE_HOST else if (oldest > VERSION) UPDATE_APP else null
        }
    }
}

/** The state with what the connected computer said about its version. An empty list then says which side to update. */
internal fun ThreadsUiState.withHostProtocol(access: ThreadHostAccessSnapshot): ThreadsUiState {
    val mismatch = (connectionState as? CoreConnectionState.Connected)?.let { access.byEnvironment[it.environmentId] }?.protocolMismatch
    val isHostOlder = mismatch == HostProtocolMismatch.UPDATE_HOST
    if (isClientUnsupported == (mismatch != null) && isHostOutdated == isHostOlder) return this
    return copy(isClientUnsupported = mismatch != null, isHostOutdated = isHostOlder)
}
