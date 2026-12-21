package si.goat.mobile.core.ffi

import expo.modules.goatpenrs.core.DeviceStreamListener
import expo.modules.goatpenrs.core.DeviceStreamSessionHandle
import expo.modules.goatpenrs.core.FfiDeviceStreamBinaryFrame
import expo.modules.goatpenrs.core.FfiLiveVoiceAudioChunk
import expo.modules.goatpenrs.core.FfiLiveVoiceEnvelope as NativeLiveVoiceEnvelope
import expo.modules.goatpenrs.core.FfiLiveVoiceException
import expo.modules.goatpenrs.core.FfiLiveVoiceTransportClose
import expo.modules.goatpenrs.core.FfiNotificationException
import expo.modules.goatpenrs.core.LiveVoiceV2TransportHandle
import expo.modules.goatpenrs.core.LiveVoiceV2TransportListener
import expo.modules.goatpenrs.core.PenCloseEvent
import expo.modules.goatpenrs.core.PenPathKind
import expo.modules.goatpenrs.core.PenTransportException
import expo.modules.goatpenrs.core.PenTransportManager
import expo.modules.goatpenrs.core.normalizePushPayloadJson as nativeNormalizePushPayloadJson
import expo.modules.goatpenrs.core.normalizePushPayloadMap as nativeNormalizePushPayloadMap
import expo.modules.goatpenrs.core.penDecodeDeviceStreamFrame as nativePenDecodeDeviceStreamFrame
import expo.modules.goatpenrs.core.penDecodeTerminalBinaryFrame as nativePenDecodeTerminalBinaryFrame
import expo.modules.goatpenrs.core.penDecodeTerminalOutputJsonFallback as nativePenDecodeTerminalOutputJsonFallback
import expo.modules.goatpenrs.core.penEncodeDeviceStreamFrame as nativePenEncodeDeviceStreamFrame
import expo.modules.goatpenrs.core.penEncodeDeviceStreamInputJson as nativePenEncodeDeviceStreamInputJson
import expo.modules.goatpenrs.core.penEncodeTerminalBinaryFrame as nativePenEncodeTerminalBinaryFrame
import expo.modules.goatpenrs.core.penEncodeTerminalInputFrame as nativePenEncodeTerminalInputFrame
import expo.modules.goatpenrs.core.penIsDeviceStreamBinaryFrame as nativePenIsDeviceStreamBinaryFrame
import expo.modules.goatpenrs.core.penIsDeviceStreamRoute as nativePenIsDeviceStreamRoute
import expo.modules.goatpenrs.core.penIsLiveVoiceV2Route as nativePenIsLiveVoiceV2Route
import expo.modules.goatpenrs.core.penIsTerminalBinaryFrame as nativePenIsTerminalBinaryFrame
import expo.modules.goatpenrs.core.penNormalizeDeviceStreamWsPath as nativePenNormalizeDeviceStreamWsPath
import expo.modules.goatpenrs.core.penValidateLiveVoicePcm16 as nativePenValidateLiveVoicePcm16
import si.goat.mobile.core.push.RustPushPlatform
import si.goat.mobile.features.liveview.RustLiveViewAccessMode
import si.goat.mobile.features.liveview.RustPrivacyCurtainState
import si.goat.mobile.features.voice.live.FfiLiveVoiceEnvelope
import si.goat.mobile.features.voice.live.RustLiveVoiceError

/**
 * Direct compile-time UniFFI adapter (zero reflection, 100% R8-safe) for Wave 19-D & R-17B/T1:
 * - `DeviceStreamSessionHandle` + `DeviceStreamListener` + binary device-stream codecs/senders
 * - `LiveVoiceV2TransportHandle` + `LiveVoiceV2TransportListener` + binary PCM16/control senders
 * - `T1` (`terminal_ws.binary/1`) negotiation & binary PTY codecs/senders
 * - Canonical push notification payload router (`normalize_push_payload_{json,map}`)
 */
internal object DirectWave19BinaryWsAndPushUniFfi {
    const val IS_DIRECT_COMPILED: Boolean = true

    private val m = DirectWave19BinaryWsMappers

    // ---- DeviceStreamSessionHandle ----

    fun createDeviceStreamSession(
        rawPenTransport: Any?,
        config: RustDeviceStreamSessionConfig,
    ): RustDeviceStreamSessionBinding? =
        try {
            val nativeCfg = m.toFfiSessionConfig(config)
            val transport = rawPenTransport as? PenTransportManager
            val handle = if (transport != null) {
                DeviceStreamSessionHandle(transport, nativeCfg)
            } else {
                DeviceStreamSessionHandle.newStandalone(nativeCfg)
            }
            DirectDeviceStreamSessionBinding(handle)
        } catch (_: LinkageError) {
            null
        }

    // ---- LiveVoiceV2TransportHandle ----

    fun createLiveVoiceV2Transport(
        rawPenTransport: Any?,
        environmentId: String,
        sampleRateHz: Int,
    ): RustLiveVoiceV2TransportBinding? =
        try {
            mapLiveVoiceError {
                val transport = rawPenTransport as? PenTransportManager
                val handle = if (transport != null) {
                    LiveVoiceV2TransportHandle(transport, environmentId, sampleRateHz)
                } else {
                    LiveVoiceV2TransportHandle.newStandalone(environmentId, sampleRateHz)
                }
                DirectLiveVoiceV2TransportBinding(handle)
            }
        } catch (_: LinkageError) {
            null
        }

    // ---- R-19D DeviceStream & LiveVoice v2 Binary Free Functions ----

    fun penIsDeviceStreamRoute(wsPath: String): Boolean? =
        try { nativePenIsDeviceStreamRoute(wsPath) } catch (_: LinkageError) { null }

    fun penIsLiveVoiceV2Route(wsPath: String): Boolean? =
        try { nativePenIsLiveVoiceV2Route(wsPath) } catch (_: LinkageError) { null }

    fun penIsDeviceStreamBinaryFrame(data: ByteArray): Boolean? =
        try { nativePenIsDeviceStreamBinaryFrame(data) } catch (_: LinkageError) { null }

    fun penEncodeDeviceStreamFrame(
        seq: Long,
        width: Int,
        height: Int,
        timestampMs: Long,
        format: RustDeviceStreamImageFormat,
        keyframe: Boolean,
        data: ByteArray,
    ): ByteArray? =
        try {
            nativePenEncodeDeviceStreamFrame(
                seq = seq.coerceAtLeast(0L).toULong(),
                width = width.coerceAtLeast(0).toUInt(),
                height = height.coerceAtLeast(0).toUInt(),
                timestampMs = timestampMs.coerceAtLeast(0L).toULong(),
                format = m.toFfiImageFormat(format),
                keyframe = keyframe,
                data = data,
            )
        } catch (_: LinkageError) {
            null
        } catch (_: PenTransportException) {
            null
        }

    fun penDecodeDeviceStreamFrame(data: ByteArray): RustDeviceStreamBinaryFrame? =
        try {
            m.mapBinaryFrame(nativePenDecodeDeviceStreamFrame(data))
        } catch (_: LinkageError) {
            null
        } catch (_: PenTransportException) {
            null
        }

    fun penEncodeDeviceStreamInputJson(input: RustDeviceStreamInput): String? =
        try {
            nativePenEncodeDeviceStreamInputJson(m.toFfiDeviceInput(input))
        } catch (_: LinkageError) {
            null
        } catch (_: PenTransportException) {
            null
        }

    fun penNormalizeDeviceStreamWsPath(
        deviceId: String?,
        hostId: String?,
        platform: String?,
    ): String? =
        try {
            nativePenNormalizeDeviceStreamWsPath(deviceId, hostId, platform)
        } catch (_: LinkageError) {
            null
        } catch (_: PenTransportException) {
            null
        }

    fun penValidateLiveVoicePcm16(data: ByteArray): Int? =
        try {
            nativePenValidateLiveVoicePcm16(data)
        } catch (_: LinkageError) {
            null
        } catch (_: PenTransportException) {
            null
        }

    // ---- R-19D PenTransportManager Binary Send Methods ----

    fun sendDeviceStreamInput(rawPenTransport: Any?, socketId: String, input: RustDeviceStreamInput): Boolean {
        val transport = rawPenTransport as? PenTransportManager ?: return false
        return try {
            transport.sendDeviceStreamInput(socketId, m.toFfiDeviceInput(input))
            true
        } catch (_: LinkageError) {
            false
        } catch (_: PenTransportException) {
            false
        }
    }

    fun sendDeviceStreamBinary(rawPenTransport: Any?, socketId: String, data: ByteArray): Boolean {
        val transport = rawPenTransport as? PenTransportManager ?: return false
        return try {
            transport.sendDeviceStreamBinary(socketId, data)
            true
        } catch (_: LinkageError) {
            false
        } catch (_: PenTransportException) {
            false
        }
    }

    fun sendLiveVoicePcm16(rawPenTransport: Any?, socketId: String, pcm16: ByteArray): Int? {
        val transport = rawPenTransport as? PenTransportManager ?: return null
        return try {
            transport.sendLiveVoicePcm16(socketId, pcm16).toInt()
        } catch (_: LinkageError) {
            null
        } catch (_: PenTransportException) {
            null
        }
    }

    fun sendLiveVoiceControl(rawPenTransport: Any?, socketId: String, controlJson: String): Boolean {
        val transport = rawPenTransport as? PenTransportManager ?: return false
        return try {
            transport.sendLiveVoiceControl(socketId, controlJson)
            true
        } catch (_: LinkageError) {
            false
        } catch (_: PenTransportException) {
            false
        }
    }

    // ---- R-17B/T1 Terminal Binary PTY Codecs & Negotiation ----

    fun penIsTerminalBinaryFrame(data: ByteArray): Boolean? =
        try { nativePenIsTerminalBinaryFrame(data) } catch (_: LinkageError) { null }

    fun penDecodeTerminalBinaryFrame(data: ByteArray): RustTerminalBinaryOutputFrame? =
        try {
            m.mapTerminalBinaryFrame(nativePenDecodeTerminalBinaryFrame(data))
        } catch (_: LinkageError) {
            null
        } catch (_: PenTransportException) {
            null
        }

    fun penEncodeTerminalBinaryFrame(
        subId: String,
        terminalId: String,
        epoch: Long,
        position: Long,
        gap: Boolean,
        reset: Boolean,
        data: ByteArray,
    ): ByteArray? =
        try {
            nativePenEncodeTerminalBinaryFrame(
                subId = subId,
                terminalId = terminalId,
                epoch = epoch.coerceAtLeast(0L).toULong(),
                position = position.coerceAtLeast(0L).toULong(),
                gap = gap,
                reset = reset,
                data = data,
            )
        } catch (_: LinkageError) {
            null
        } catch (_: PenTransportException) {
            null
        }

    fun penDecodeTerminalOutputJsonFallback(json: String): RustTerminalBinaryOutputFrame? =
        try {
            m.mapTerminalBinaryFrame(nativePenDecodeTerminalOutputJsonFallback(json))
        } catch (_: LinkageError) {
            null
        } catch (_: PenTransportException) {
            null
        }

    fun penEncodeTerminalInputFrame(
        terminalId: String,
        data: String,
        threadId: String?,
        machineNodeId: String?,
        machineName: String?,
    ): String? =
        try {
            nativePenEncodeTerminalInputFrame(terminalId, data, threadId, machineNodeId, machineName)
        } catch (_: LinkageError) {
            null
        } catch (_: PenTransportException) {
            null
        }

    fun offerTerminalBinary(rawPenTransport: Any?, socketId: String, reqId: String): Boolean {
        val transport = rawPenTransport as? PenTransportManager ?: return false
        return try {
            transport.offerTerminalBinary(socketId, reqId)
            true
        } catch (_: LinkageError) {
            false
        } catch (_: PenTransportException) {
            false
        }
    }

    fun offerTransportCapabilities(
        rawPenTransport: Any?,
        socketId: String,
        reqId: String,
        includeZstd: Boolean,
        includeSchemaBinary: Boolean,
        includeTerminalBinary: Boolean,
    ): Boolean {
        val transport = rawPenTransport as? PenTransportManager ?: return false
        return try {
            transport.offerTransportCapabilities(socketId, reqId, includeZstd, includeSchemaBinary, includeTerminalBinary)
            true
        } catch (_: LinkageError) {
            false
        } catch (_: PenTransportException) {
            false
        }
    }

    fun isTerminalBinaryGranted(rawPenTransport: Any?, socketId: String): Boolean? {
        val transport = rawPenTransport as? PenTransportManager ?: return null
        return try {
            transport.isTerminalBinaryGranted(socketId)
        } catch (_: LinkageError) {
            null
        } catch (_: PenTransportException) {
            null
        }
    }

    fun sendTerminalInput(
        rawPenTransport: Any?,
        socketId: String,
        terminalId: String,
        data: String,
        threadId: String?,
        machineNodeId: String?,
        machineName: String?,
    ): Boolean {
        val transport = rawPenTransport as? PenTransportManager ?: return false
        return try {
            transport.sendTerminalInput(socketId, terminalId, data, threadId, machineNodeId, machineName)
            true
        } catch (_: LinkageError) {
            false
        } catch (_: PenTransportException) {
            false
        }
    }

    // ---- R-19D Canonical Push Router ----

    fun normalizePushPayloadJson(
        platform: RustPushPlatform?,
        payloadJson: String,
    ): RustNormalizedPushNotification? =
        try {
            m.mapNormalizedPush(nativeNormalizePushPayloadJson(m.toFfiPushPlatform(platform), payloadJson))
        } catch (_: LinkageError) {
            null
        } catch (_: FfiNotificationException) {
            null
        }

    fun normalizePushPayloadMap(
        platform: RustPushPlatform?,
        entries: Map<String, String>,
    ): RustNormalizedPushNotification? =
        try {
            m.mapNormalizedPush(nativeNormalizePushPayloadMap(m.toFfiPushPlatform(platform), entries))
        } catch (_: LinkageError) {
            null
        } catch (_: FfiNotificationException) {
            null
        }
}

private class DirectDeviceStreamSessionBinding(
    private val handle: DeviceStreamSessionHandle,
) : RustDeviceStreamSessionBinding {
    private val m = DirectWave19BinaryWsMappers

    override fun wsPath(): String = handle.wsPath()

    override fun open(options: PenOpenSocketRequest, listener: RustDeviceStreamListener) {
        val adapter = object : DeviceStreamListener {
            override fun onOpen(path: PenPathKind) = listener.onOpen(path.name)
            override fun onImageFrame(frame: FfiDeviceStreamBinaryFrame) =
                listener.onImageFrame(m.mapBinaryFrame(frame))
            override fun onControlEvent(eventJson: String) = listener.onControlEvent(eventJson)
            override fun onInputReady(ready: Boolean) = listener.onInputReady(ready)
            override fun onClose(event: PenCloseEvent) = listener.onClose(m.mapCloseEvent(event))
        }
        handle.open(m.toFfiOpenOptions(options), adapter)
    }

    override fun setAccessMode(mode: RustLiveViewAccessMode) = handle.setAccessMode(m.toFfiAccessMode(mode))
    override fun setPrivacyCurtain(curtain: RustPrivacyCurtainState) =
        handle.setPrivacyCurtain(m.toFfiCurtain(curtain))
    override fun sendInput(input: RustDeviceStreamInput) = handle.sendInput(m.toFfiDeviceInput(input))
    override fun encodeInputJson(input: RustDeviceStreamInput): String =
        handle.encodeInputJson(m.toFfiDeviceInput(input))
    override fun ingestBinaryFrame(data: ByteArray): RustDeviceStreamBinaryFrame? =
        handle.ingestBinaryFrame(data)?.let(m::mapBinaryFrame)
    override fun ingestTextFrame(text: String) = handle.ingestTextFrame(text)
    override fun closeStream(reason: String): Boolean = handle.close(reason)
    override fun stats(): RustDeviceStreamSessionStats = m.mapSessionStats(handle.stats())
    override fun close() {
        runCatching { handle.close("closed") }
        runCatching { handle.close() }
    }
}

private inline fun <T> mapLiveVoiceError(block: () -> T): T = try {
    block()
} catch (e: FfiLiveVoiceException.InvalidInput) {
    throw RustLiveVoiceError.InvalidInput(e.field, e.reason)
} catch (e: FfiLiveVoiceException.AuthRejected) {
    throw RustLiveVoiceError.AuthRejected(e.code, e.reason)
} catch (e: FfiLiveVoiceException.InvalidTransition) {
    throw RustLiveVoiceError.InvalidTransition(e.from, e.event, e.reason)
} catch (e: FfiLiveVoiceException.ProtocolException) {
    throw RustLiveVoiceError.ProtocolError(e.code, e.reason)
} catch (e: FfiLiveVoiceException.Serialization) {
    throw RustLiveVoiceError.ProtocolError("serialization", e.reason)
} catch (e: FfiLiveVoiceException.Poisoned) {
    throw RustLiveVoiceError.ProtocolError("poisoned", e.message ?: "poisoned")
}

private class DirectLiveVoiceV2TransportBinding(
    private val handle: LiveVoiceV2TransportHandle,
) : RustLiveVoiceV2TransportBinding {
    private val m = DirectWave19BinaryWsMappers

    override fun openSession(
        options: PenOpenSocketRequest,
        targetRef: String,
        startedJson: String,
        listener: RustLiveVoiceV2TransportListener,
    ): FfiLiveVoiceEnvelope = mapLiveVoiceError {
        val adapter = object : LiveVoiceV2TransportListener {
            override fun onOpen(path: PenPathKind) = listener.onOpen(path.name)
            override fun onAudioDownlink(chunk: FfiLiveVoiceAudioChunk) =
                listener.onAudioDownlink(m.mapVoiceAudioChunk(chunk))
            override fun onEvent(envelope: NativeLiveVoiceEnvelope) =
                listener.onEvent(m.mapVoiceEnvelope(envelope))
            override fun onBargeInCut(outputGeneration: String?) = listener.onBargeInCut(outputGeneration)
            override fun onClose(event: FfiLiveVoiceTransportClose) = listener.onClose(m.mapVoiceClose(event))
        }
        m.mapVoiceEnvelope(handle.openSession(m.toFfiOpenOptions(options), targetRef, startedJson, adapter))
    }

    override fun sendPcm16Uplink(pcm16: ByteArray): Int = mapLiveVoiceError { handle.sendPcm16Uplink(pcm16) }
    override fun triggerBargeIn(reason: String?): FfiLiveVoiceEnvelope =
        mapLiveVoiceError { m.mapVoiceEnvelope(handle.triggerBargeIn(reason)) }
    override fun sendTypedInput(text: String): FfiLiveVoiceEnvelope =
        mapLiveVoiceError { m.mapVoiceEnvelope(handle.sendTypedInput(text)) }
    override fun decideApproval(requestId: String, approve: Boolean): FfiLiveVoiceEnvelope =
        mapLiveVoiceError { m.mapVoiceEnvelope(handle.decideApproval(requestId, approve)) }
    override fun cancelJob(jobId: String): FfiLiveVoiceEnvelope =
        mapLiveVoiceError { m.mapVoiceEnvelope(handle.cancelJob(jobId)) }
    override fun sendControlJson(controlJson: String) = mapLiveVoiceError { handle.sendControlJson(controlJson) }
    override fun setMuted(muted: Boolean): FfiLiveVoiceEnvelope =
        mapLiveVoiceError { m.mapVoiceEnvelope(handle.setMuted(muted)) }
    override fun onAppBackgrounded(): FfiLiveVoiceEnvelope =
        mapLiveVoiceError { m.mapVoiceEnvelope(handle.onAppBackgrounded()) }
    override fun endSession(reason: String?): FfiLiveVoiceEnvelope =
        mapLiveVoiceError { m.mapVoiceEnvelope(handle.endSession(reason)) }
    override fun ingestDownlinkPcm16(pcm16: ByteArray): RustLiveVoiceAudioChunk? =
        mapLiveVoiceError { handle.ingestDownlinkPcm16(pcm16)?.let(m::mapVoiceAudioChunk) }
    override fun ingestServerFrame(rawJson: String, nowMs: Long): FfiLiveVoiceEnvelope =
        mapLiveVoiceError { m.mapVoiceEnvelope(handle.ingestServerFrame(rawJson, nowMs)) }
    override fun snapshotJson(): FfiLiveVoiceEnvelope =
        mapLiveVoiceError { m.mapVoiceEnvelope(handle.snapshotJson()) }
    override fun stats(): RustLiveVoiceTransportStats =
        mapLiveVoiceError { m.mapVoiceStats(handle.stats()) }
    override fun close() {
        runCatching { handle.endSession("closed") }
        runCatching { handle.close() }
    }
}
