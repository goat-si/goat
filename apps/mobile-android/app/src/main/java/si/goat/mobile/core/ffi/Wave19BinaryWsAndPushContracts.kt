package si.goat.mobile.core.ffi

import si.goat.mobile.core.push.RustPushPlatform
import si.goat.mobile.features.liveview.RustLiveViewAccessMode
import si.goat.mobile.features.liveview.RustPrivacyCurtainState
import si.goat.mobile.features.voice.live.FfiLiveVoiceEnvelope
import si.goat.mobile.features.voice.live.RustLiveVoiceState

/**
 * Pure-Kotlin Wave 19-D & Wave 17-B/T1 contracts for `DeviceStreamSessionHandle`,
 * `LiveVoiceV2TransportHandle`, binary WS codecs (DeviceStream, LiveVoice v2, Terminal PTY T1),
 * and the canonical push payload router shared by `uniffiDirect` and `uniffiStub`.
 */

// ---- R-19D: DeviceStream Binary WS & Session Handle ----

enum class RustDeviceStreamImageFormat { JPEG, PNG, WEBP, H264 }

enum class RustDeviceStreamTouchPhase { BEGIN, MOVE, END, CANCEL }

enum class RustDeviceStreamButton {
    HOME, BACK, RECENTS, APP_SWITCHER, POWER, ROTATE, VOLUME_UP, VOLUME_DOWN,
}

enum class RustDeviceStreamSessionState { IDLE, CONNECTING, STREAMING, PAUSED, CLOSED, ERROR }

data class RustDeviceStreamBinaryFrame(
    val seq: Long,
    val width: Int,
    val height: Int,
    val timestampMs: Long,
    val format: RustDeviceStreamImageFormat,
    val keyframe: Boolean,
    val data: ByteArray,
) {
    override fun equals(other: Any?): Boolean {
        if (this === other) return true
        if (other !is RustDeviceStreamBinaryFrame) return false
        return seq == other.seq && width == other.width && height == other.height &&
            timestampMs == other.timestampMs && format == other.format &&
            keyframe == other.keyframe && data.contentEquals(other.data)
    }

    override fun hashCode(): Int {
        var result = seq.hashCode()
        result = 31 * result + width
        result = 31 * result + height
        result = 31 * result + data.contentHashCode()
        return result
    }
}

sealed interface RustDeviceStreamInput {
    data class Tap(val x: Double, val y: Double) : RustDeviceStreamInput
    data class Swipe(
        val startX: Double,
        val startY: Double,
        val endX: Double,
        val endY: Double,
        val durationMs: Int,
    ) : RustDeviceStreamInput
    data class Touch(val phase: RustDeviceStreamTouchPhase, val x: Double, val y: Double) : RustDeviceStreamInput
    /** Redacted `toString()` prevents keystroke leakage in logs. */
    class Key(val key: String, val down: Boolean) : RustDeviceStreamInput {
        override fun toString(): String = "Key(key=[REDACTED], down=$down)"
    }
    /** Redacted `toString()` prevents typed text leakage in logs. */
    class Text(val text: String) : RustDeviceStreamInput {
        override fun toString(): String = "Text(len=${text.length})"
    }
    data class Button(val button: RustDeviceStreamButton) : RustDeviceStreamInput
    data class SetOrientation(val orientation: String) : RustDeviceStreamInput
    data object ReleaseHid : RustDeviceStreamInput
}

data class RustDeviceStreamSessionConfig(
    val environmentId: String,
    val deviceId: String,
    val hostId: String,
    val platform: String,
    val accessMode: RustLiveViewAccessMode,
)

data class RustDeviceStreamSessionStats(
    val state: RustDeviceStreamSessionState,
    val framesReceived: Long,
    val bytesReceived: Long,
    val invalidFramesDropped: Long,
    val inputsSent: Long,
    val lastSeq: Long,
    val width: Int,
    val height: Int,
    val inputReady: Boolean,
    val privacyCurtain: RustPrivacyCurtainState,
)

data class RustDeviceStreamCloseEvent(
    val socketId: String,
    val generation: Long,
    val code: Int,
    val reason: String,
    val clean: Boolean,
    val refusalReason: String?,
    val error: String?,
)

interface RustDeviceStreamListener {
    fun onOpen(path: String)
    fun onImageFrame(frame: RustDeviceStreamBinaryFrame)
    fun onControlEvent(eventJson: String)
    fun onInputReady(ready: Boolean)
    fun onClose(event: RustDeviceStreamCloseEvent)
}

interface RustDeviceStreamSessionBinding : AutoCloseable {
    fun wsPath(): String
    fun open(options: PenOpenSocketRequest, listener: RustDeviceStreamListener)
    fun setAccessMode(mode: RustLiveViewAccessMode)
    fun setPrivacyCurtain(curtain: RustPrivacyCurtainState)
    fun sendInput(input: RustDeviceStreamInput)
    fun encodeInputJson(input: RustDeviceStreamInput): String
    fun ingestBinaryFrame(data: ByteArray): RustDeviceStreamBinaryFrame?
    fun ingestTextFrame(text: String)
    fun closeStream(reason: String): Boolean
    fun stats(): RustDeviceStreamSessionStats
    override fun close() = Unit
}

// ---- R-19D: LiveVoice v2 Binary WS & Transport Handle ----

data class RustLiveVoiceAudioChunk(
    val pcm16: ByteArray,
    val sampleRateHz: Int,
    val outputGeneration: String?,
    val sequence: Long,
) {
    override fun equals(other: Any?): Boolean {
        if (this === other) return true
        if (other !is RustLiveVoiceAudioChunk) return false
        return pcm16.contentEquals(other.pcm16) && sampleRateHz == other.sampleRateHz &&
            outputGeneration == other.outputGeneration && sequence == other.sequence
    }

    override fun hashCode(): Int {
        var result = pcm16.contentHashCode()
        result = 31 * result + sampleRateHz
        result = 31 * result + sequence.hashCode()
        return result
    }
}

data class RustLiveVoiceTransportClose(
    val code: Int,
    val reason: String,
    val clean: Boolean,
    val refusalReason: String?,
)

data class RustLiveVoiceTransportStats(
    val state: RustLiveVoiceState,
    val revision: Long,
    val socketOpen: Boolean,
    val sampleRateHz: Int,
    val uplinkFramesSent: Long,
    val uplinkBytesSent: Long,
    val downlinkFramesReceived: Long,
    val downlinkBytesReceived: Long,
    val downlinkFramesDroppedCut: Long,
    val controlsSent: Long,
    val bargeInCount: Long,
)

interface RustLiveVoiceV2TransportListener {
    fun onOpen(path: String)
    fun onAudioDownlink(chunk: RustLiveVoiceAudioChunk)
    fun onEvent(envelope: FfiLiveVoiceEnvelope)
    fun onBargeInCut(outputGeneration: String?)
    fun onClose(event: RustLiveVoiceTransportClose)
}

interface RustLiveVoiceV2TransportBinding : AutoCloseable {
    fun openSession(
        options: PenOpenSocketRequest,
        targetRef: String,
        startedJson: String,
        listener: RustLiveVoiceV2TransportListener,
    ): FfiLiveVoiceEnvelope
    fun sendPcm16Uplink(pcm16: ByteArray): Int
    fun triggerBargeIn(reason: String? = null): FfiLiveVoiceEnvelope
    fun sendTypedInput(text: String): FfiLiveVoiceEnvelope
    fun decideApproval(requestId: String, approve: Boolean): FfiLiveVoiceEnvelope
    fun cancelJob(jobId: String): FfiLiveVoiceEnvelope
    fun sendControlJson(controlJson: String)
    fun setMuted(muted: Boolean): FfiLiveVoiceEnvelope
    fun onAppBackgrounded(): FfiLiveVoiceEnvelope
    fun endSession(reason: String? = null): FfiLiveVoiceEnvelope
    fun ingestDownlinkPcm16(pcm16: ByteArray): RustLiveVoiceAudioChunk?
    fun ingestServerFrame(rawJson: String, nowMs: Long): FfiLiveVoiceEnvelope
    fun snapshotJson(): FfiLiveVoiceEnvelope
    fun stats(): RustLiveVoiceTransportStats
    override fun close() = Unit
}

// ---- R-17B/T1: Terminal Binary Output Frame ----

data class RustTerminalBinaryOutputFrame(
    val subId: String,
    val terminalId: String,
    val epoch: Long,
    val position: Long,
    val gap: Boolean,
    val reset: Boolean,
    val data: ByteArray,
) {
    override fun equals(other: Any?): Boolean {
        if (this === other) return true
        if (other !is RustTerminalBinaryOutputFrame) return false
        return subId == other.subId && terminalId == other.terminalId &&
            epoch == other.epoch && position == other.position &&
            gap == other.gap && reset == other.reset && data.contentEquals(other.data)
    }

    override fun hashCode(): Int {
        var result = subId.hashCode()
        result = 31 * result + terminalId.hashCode()
        result = 31 * result + position.hashCode()
        result = 31 * result + data.contentHashCode()
        return result
    }
}

// ---- R-19D: Canonical Push Notification Router ----

sealed interface RustCanonicalPushRoute {
    data class Thread(
        val environmentId: String?,
        val machineId: String?,
        val threadId: String,
        val messageId: String?,
    ) : RustCanonicalPushRoute
    data class Bot(
        val environmentId: String?,
        val machineId: String?,
        val botId: String?,
        val threadId: String?,
    ) : RustCanonicalPushRoute
    data class Decision(
        val environmentId: String?,
        val machineId: String?,
        val decisionId: String?,
        val requestId: String?,
        val threadId: String?,
    ) : RustCanonicalPushRoute
    data class Handoff(
        val environmentId: String?,
        val machineId: String?,
        val handoffId: String?,
        val threadId: String?,
    ) : RustCanonicalPushRoute
    data class PullRequest(
        val environmentId: String?,
        val machineId: String?,
        val repository: String?,
        val number: Long?,
        val host: String?,
        val threadId: String?,
    ) : RustCanonicalPushRoute
    data class Artifact(
        val environmentId: String?,
        val machineId: String?,
        val artifactId: String,
        val threadId: String?,
    ) : RustCanonicalPushRoute
    data class Inbox(
        val environmentId: String?,
        val machineId: String?,
        val filter: String?,
    ) : RustCanonicalPushRoute
    data class Pairing(val inviteCode: String?, val relayHint: String?) : RustCanonicalPushRoute
    data class Settings(val section: String?) : RustCanonicalPushRoute

    /** A page only the app knows: path and query, without the scheme. */
    data class Page(val address: String) : RustCanonicalPushRoute
    data class SilentDismiss(
        val environmentId: String?,
        val machineId: String?,
        val threadId: String?,
        val requestId: String?,
        val badgeCount: Int?,
    ) : RustCanonicalPushRoute
    data class Ignore(val reason: String) : RustCanonicalPushRoute
}

data class RustNormalizedPushNotification(
    val platform: RustPushPlatform?,
    val eventId: String?,
    val kind: String?,
    val environmentId: String?,
    val machineId: String?,
    val threadId: String?,
    val botId: String?,
    val requestId: String?,
    val badgeCount: Int?,
    val route: RustCanonicalPushRoute,
    val canonicalPath: String?,
    val details: RustPushDetails = RustPushDetails(),
)

/** What else a push says about the page it opens. */
data class RustPushDetails(
    val explicitUrl: String? = null,
    val projectId: String? = null,
    val version: Long? = null,
    val machineLabel: String? = null,
    val preview: String? = null,
)

/** A link that passed every check of Rust `links/app_link.rs`. [address] is its path and query as written. */
data class RustAppLink(val path: List<String>, val query: Map<String, String>, val address: String, val prompt: String?)
