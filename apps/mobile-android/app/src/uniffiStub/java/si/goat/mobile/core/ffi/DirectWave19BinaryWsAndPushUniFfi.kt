package si.goat.mobile.core.ffi

import si.goat.mobile.core.push.RustPushPlatform

/**
 * Compile-time stub seam used ONLY on headless CI hosts when generated UniFFI bindings
 * (`expo.modules.goatpenrs.core.*`) are absent. Zero reflection; release builds always compile
 * `src/uniffiDirect/java` instead (`-PgoatRequireNativeFfi=true`).
 */
internal object DirectWave19BinaryWsAndPushUniFfi {
    const val IS_DIRECT_COMPILED: Boolean = false

    fun createDeviceStreamSession(
        rawPenTransport: Any?,
        config: RustDeviceStreamSessionConfig,
    ): RustDeviceStreamSessionBinding? = null

    fun createLiveVoiceV2Transport(
        rawPenTransport: Any?,
        environmentId: String,
        sampleRateHz: Int,
    ): RustLiveVoiceV2TransportBinding? = null

    fun penIsDeviceStreamRoute(wsPath: String): Boolean? = null
    fun penIsLiveVoiceV2Route(wsPath: String): Boolean? = null
    fun penIsDeviceStreamBinaryFrame(data: ByteArray): Boolean? = null

    fun penEncodeDeviceStreamFrame(
        seq: Long,
        width: Int,
        height: Int,
        timestampMs: Long,
        format: RustDeviceStreamImageFormat,
        keyframe: Boolean,
        data: ByteArray,
    ): ByteArray? = null

    fun penDecodeDeviceStreamFrame(data: ByteArray): RustDeviceStreamBinaryFrame? = null
    fun penEncodeDeviceStreamInputJson(input: RustDeviceStreamInput): String? = null
    fun penNormalizeDeviceStreamWsPath(deviceId: String?, hostId: String?, platform: String?): String? = null
    fun penValidateLiveVoicePcm16(data: ByteArray): Int? = null

    fun sendDeviceStreamInput(rawPenTransport: Any?, socketId: String, input: RustDeviceStreamInput): Boolean = false
    fun sendDeviceStreamBinary(rawPenTransport: Any?, socketId: String, data: ByteArray): Boolean = false
    fun sendLiveVoicePcm16(rawPenTransport: Any?, socketId: String, pcm16: ByteArray): Int? = null
    fun sendLiveVoiceControl(rawPenTransport: Any?, socketId: String, controlJson: String): Boolean = false

    fun penIsTerminalBinaryFrame(data: ByteArray): Boolean? = null
    fun penDecodeTerminalBinaryFrame(data: ByteArray): RustTerminalBinaryOutputFrame? = null

    fun penEncodeTerminalBinaryFrame(
        subId: String,
        terminalId: String,
        epoch: Long,
        position: Long,
        gap: Boolean,
        reset: Boolean,
        data: ByteArray,
    ): ByteArray? = null

    fun penDecodeTerminalOutputJsonFallback(json: String): RustTerminalBinaryOutputFrame? = null

    fun penEncodeTerminalInputFrame(
        terminalId: String,
        data: String,
        threadId: String?,
        machineNodeId: String?,
        machineName: String?,
    ): String? = null

    fun offerTerminalBinary(rawPenTransport: Any?, socketId: String, reqId: String): Boolean = false

    fun offerTransportCapabilities(
        rawPenTransport: Any?,
        socketId: String,
        reqId: String,
        includeZstd: Boolean,
        includeSchemaBinary: Boolean,
        includeTerminalBinary: Boolean,
    ): Boolean = false

    fun isTerminalBinaryGranted(rawPenTransport: Any?, socketId: String): Boolean? = null

    fun sendTerminalInput(
        rawPenTransport: Any?,
        socketId: String,
        terminalId: String,
        data: String,
        threadId: String?,
        machineNodeId: String?,
        machineName: String?,
    ): Boolean = false

    fun normalizePushPayloadJson(
        platform: RustPushPlatform?,
        payloadJson: String,
    ): RustNormalizedPushNotification? = null

    fun normalizePushPayloadMap(
        platform: RustPushPlatform?,
        entries: Map<String, String>,
    ): RustNormalizedPushNotification? = null
}
