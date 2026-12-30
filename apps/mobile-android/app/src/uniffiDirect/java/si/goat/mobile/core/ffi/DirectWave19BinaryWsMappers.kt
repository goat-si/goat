package si.goat.mobile.core.ffi

import expo.modules.goatpenrs.core.FfiCanonicalPushRoute
import expo.modules.goatpenrs.core.FfiDeviceStreamBinaryFrame
import expo.modules.goatpenrs.core.FfiDeviceStreamButton
import expo.modules.goatpenrs.core.FfiDeviceStreamImageFormat
import expo.modules.goatpenrs.core.FfiDeviceStreamInput
import expo.modules.goatpenrs.core.FfiDeviceStreamSessionConfig
import expo.modules.goatpenrs.core.FfiDeviceStreamSessionStats
import expo.modules.goatpenrs.core.FfiDeviceStreamTouchPhase
import expo.modules.goatpenrs.core.FfiLiveViewAccessMode
import expo.modules.goatpenrs.core.FfiLiveVoiceAudioChunk
import expo.modules.goatpenrs.core.FfiLiveVoiceEnvelope as NativeLiveVoiceEnvelope
import expo.modules.goatpenrs.core.FfiLiveVoiceTransportClose
import expo.modules.goatpenrs.core.FfiLiveVoiceTransportStats
import expo.modules.goatpenrs.core.FfiNormalizedPushNotification
import expo.modules.goatpenrs.core.FfiPrivacyCurtainReason
import expo.modules.goatpenrs.core.FfiPrivacyCurtainState
import expo.modules.goatpenrs.core.FfiPushPlatform
import expo.modules.goatpenrs.core.FfiTerminalBinaryOutputFrame
import expo.modules.goatpenrs.core.PenCloseEvent
import expo.modules.goatpenrs.core.PenOpenOptions
import si.goat.mobile.core.push.RustPushPlatform
import si.goat.mobile.features.liveview.RustLiveViewAccessMode
import si.goat.mobile.features.liveview.RustPrivacyCurtainReason
import si.goat.mobile.features.liveview.RustPrivacyCurtainState
import si.goat.mobile.features.voice.live.FfiLiveVoiceEnvelope
import si.goat.mobile.features.voice.live.RustLiveVoiceState

/**
 * Compile-time mappers for Wave 19-D (DeviceStream, LiveVoiceV2, Push Router) & Wave 17-B/T1.
 */
internal object DirectWave19BinaryWsMappers {
    fun toFfiOpenOptions(options: PenOpenSocketRequest): PenOpenOptions = PenOpenOptions(
        socketId = options.socketId,
        generation = options.generation.coerceAtLeast(0L).toULong(),
        nodeId = options.nodeId,
        remoteNoisePubB64 = options.remoteNoisePubB64,
        localNoiseKeyB64 = options.localNoiseKeyB64,
        localSignKeyB64 = options.localSignKeyB64,
        relays = options.relays,
        fallbackRelays = options.fallbackRelays,
        direct = options.direct,
        service = options.service,
        wsPath = options.wsPath,
        timeoutMs = options.timeoutMs.coerceAtLeast(0L).toULong(),
    )

    fun toFfiAccessMode(mode: RustLiveViewAccessMode): FfiLiveViewAccessMode =
        FfiLiveViewAccessMode.valueOf(mode.name)

    fun toFfiCurtain(curtain: RustPrivacyCurtainState): FfiPrivacyCurtainState = when (curtain) {
        RustPrivacyCurtainState.Clear -> FfiPrivacyCurtainState.Clear
        is RustPrivacyCurtainState.Engaged ->
            FfiPrivacyCurtainState.Engaged(FfiPrivacyCurtainReason.valueOf(curtain.reason.name))
    }

    fun mapCurtain(curtain: FfiPrivacyCurtainState): RustPrivacyCurtainState = when (curtain) {
        FfiPrivacyCurtainState.Clear -> RustPrivacyCurtainState.Clear
        is FfiPrivacyCurtainState.Engaged ->
            RustPrivacyCurtainState.Engaged(RustPrivacyCurtainReason.valueOf(curtain.reason.name))
    }

    fun toFfiImageFormat(fmt: RustDeviceStreamImageFormat): FfiDeviceStreamImageFormat =
        FfiDeviceStreamImageFormat.valueOf(fmt.name)

    fun mapBinaryFrame(raw: FfiDeviceStreamBinaryFrame): RustDeviceStreamBinaryFrame = RustDeviceStreamBinaryFrame(
        seq = raw.seq.toLong(),
        width = raw.width.toInt(),
        height = raw.height.toInt(),
        timestampMs = raw.timestampMs.toLong(),
        format = RustDeviceStreamImageFormat.valueOf(raw.format.name),
        keyframe = raw.keyframe,
        data = raw.data,
    )

    fun toFfiDeviceInput(input: RustDeviceStreamInput): FfiDeviceStreamInput = when (input) {
        is RustDeviceStreamInput.Tap -> FfiDeviceStreamInput.Tap(input.x, input.y)
        is RustDeviceStreamInput.Swipe -> FfiDeviceStreamInput.Swipe(
            startX = input.startX,
            startY = input.startY,
            endX = input.endX,
            endY = input.endY,
            durationMs = input.durationMs.coerceAtLeast(0).toUInt(),
        )
        is RustDeviceStreamInput.Touch -> FfiDeviceStreamInput.Touch(
            phase = FfiDeviceStreamTouchPhase.valueOf(input.phase.name),
            x = input.x,
            y = input.y,
        )
        is RustDeviceStreamInput.Key -> FfiDeviceStreamInput.Key(input.key, input.down)
        is RustDeviceStreamInput.Text -> FfiDeviceStreamInput.Text(input.text)
        is RustDeviceStreamInput.Button -> FfiDeviceStreamInput.Button(FfiDeviceStreamButton.valueOf(input.button.name))
        is RustDeviceStreamInput.SetOrientation -> FfiDeviceStreamInput.SetOrientation(input.orientation)
        RustDeviceStreamInput.ReleaseHid -> FfiDeviceStreamInput.ReleaseHid
    }

    fun toFfiSessionConfig(cfg: RustDeviceStreamSessionConfig): FfiDeviceStreamSessionConfig =
        FfiDeviceStreamSessionConfig(
            environmentId = cfg.environmentId,
            deviceId = cfg.deviceId,
            hostId = cfg.hostId,
            platform = cfg.platform,
            accessMode = toFfiAccessMode(cfg.accessMode),
        )

    fun mapSessionStats(raw: FfiDeviceStreamSessionStats): RustDeviceStreamSessionStats =
        RustDeviceStreamSessionStats(
            state = RustDeviceStreamSessionState.valueOf(raw.state.name),
            framesReceived = raw.framesReceived.toLong(),
            bytesReceived = raw.bytesReceived.toLong(),
            invalidFramesDropped = raw.invalidFramesDropped.toLong(),
            inputsSent = raw.inputsSent.toLong(),
            lastSeq = raw.lastSeq.toLong(),
            width = raw.width.toInt(),
            height = raw.height.toInt(),
            inputReady = raw.inputReady,
            privacyCurtain = mapCurtain(raw.privacyCurtain),
        )

    fun mapCloseEvent(raw: PenCloseEvent): RustDeviceStreamCloseEvent = RustDeviceStreamCloseEvent(
        socketId = raw.socketId,
        generation = raw.generation.toLong(),
        code = raw.code.toInt(),
        reason = raw.reason,
        clean = raw.clean,
        refusalReason = raw.refusalReason,
        error = raw.error,
    )

    fun mapVoiceEnvelope(raw: NativeLiveVoiceEnvelope): FfiLiveVoiceEnvelope = FfiLiveVoiceEnvelope(
        schemaVersion = raw.schemaVersion,
        revision = raw.revision,
        state = RustLiveVoiceState.valueOf(raw.state.name),
        payloadJson = raw.payloadJson,
    )

    fun mapVoiceAudioChunk(raw: FfiLiveVoiceAudioChunk): RustLiveVoiceAudioChunk = RustLiveVoiceAudioChunk(
        pcm16 = raw.pcm16,
        sampleRateHz = raw.sampleRateHz,
        outputGeneration = raw.outputGeneration,
        sequence = raw.sequence,
    )

    fun mapVoiceClose(raw: FfiLiveVoiceTransportClose): RustLiveVoiceTransportClose = RustLiveVoiceTransportClose(
        code = raw.code,
        reason = raw.reason,
        clean = raw.clean,
        refusalReason = raw.refusalReason,
    )

    fun mapVoiceStats(raw: FfiLiveVoiceTransportStats): RustLiveVoiceTransportStats = RustLiveVoiceTransportStats(
        state = RustLiveVoiceState.valueOf(raw.state.name),
        revision = raw.revision,
        socketOpen = raw.socketOpen,
        sampleRateHz = raw.sampleRateHz,
        uplinkFramesSent = raw.uplinkFramesSent,
        uplinkBytesSent = raw.uplinkBytesSent,
        downlinkFramesReceived = raw.downlinkFramesReceived,
        downlinkBytesReceived = raw.downlinkBytesReceived,
        downlinkFramesDroppedCut = raw.downlinkFramesDroppedCut,
        controlsSent = raw.controlsSent,
        bargeInCount = raw.bargeInCount,
    )

    fun mapTerminalBinaryFrame(raw: FfiTerminalBinaryOutputFrame): RustTerminalBinaryOutputFrame =
        RustTerminalBinaryOutputFrame(
            subId = raw.subId,
            terminalId = raw.terminalId,
            epoch = raw.epoch.toLong(),
            position = raw.position.toLong(),
            gap = raw.gap,
            reset = raw.reset,
            data = raw.data,
        )

    fun toFfiPushPlatform(platform: RustPushPlatform?): FfiPushPlatform? =
        platform?.let { FfiPushPlatform.valueOf(it.name) }

    fun mapNormalizedPush(raw: FfiNormalizedPushNotification): RustNormalizedPushNotification =
        RustNormalizedPushNotification(
            platform = raw.platform?.let { RustPushPlatform.valueOf(it.name) },
            eventId = raw.eventId,
            kind = raw.kind,
            environmentId = raw.environmentId,
            machineId = raw.machineId,
            threadId = raw.threadId,
            botId = raw.botId,
            requestId = raw.requestId,
            badgeCount = raw.badgeCount?.toInt(),
            route = mapPushRoute(raw.route),
            canonicalPath = raw.canonicalPath,
            details = raw.details.run { RustPushDetails(explicitUrl, projectId, version?.toLong(), machineLabel, preview) },
        )

    private fun mapPushRoute(route: FfiCanonicalPushRoute): RustCanonicalPushRoute = when (route) {
        is FfiCanonicalPushRoute.Thread ->
            RustCanonicalPushRoute.Thread(route.environmentId, route.machineId, route.threadId, route.messageId)
        is FfiCanonicalPushRoute.Bot ->
            RustCanonicalPushRoute.Bot(route.environmentId, route.machineId, route.botId, route.threadId)
        is FfiCanonicalPushRoute.Decision ->
            RustCanonicalPushRoute.Decision(route.environmentId, route.machineId, route.decisionId, route.requestId, route.threadId)
        is FfiCanonicalPushRoute.Handoff ->
            RustCanonicalPushRoute.Handoff(route.environmentId, route.machineId, route.handoffId, route.threadId)
        is FfiCanonicalPushRoute.PullRequest ->
            RustCanonicalPushRoute.PullRequest(
                route.environmentId, route.machineId, route.repository, route.number?.toLong(), route.host, route.threadId,
            )
        is FfiCanonicalPushRoute.Artifact ->
            RustCanonicalPushRoute.Artifact(route.environmentId, route.machineId, route.artifactId, route.threadId)
        is FfiCanonicalPushRoute.Inbox ->
            RustCanonicalPushRoute.Inbox(route.environmentId, route.machineId, route.filter)
        is FfiCanonicalPushRoute.Pairing ->
            RustCanonicalPushRoute.Pairing(route.inviteCode, route.relayHint)
        is FfiCanonicalPushRoute.Settings ->
            RustCanonicalPushRoute.Settings(route.section)
        is FfiCanonicalPushRoute.Page -> RustCanonicalPushRoute.Page(route.address)
        is FfiCanonicalPushRoute.SilentDismiss ->
            RustCanonicalPushRoute.SilentDismiss(
                route.environmentId, route.machineId, route.threadId, route.requestId, route.badgeCount?.toInt(),
            )
        is FfiCanonicalPushRoute.Ignore -> RustCanonicalPushRoute.Ignore(route.reason)
    }
}
