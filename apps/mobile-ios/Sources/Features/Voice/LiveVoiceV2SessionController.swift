import Foundation
import Observation

/// `@Observable` full-duplex Live Voice v2 session coordinator backed by Rust `LiveVoiceSessionHandle`
/// (`RustLiveVoiceSessionBridge`), matching RN `liveV2.ts`, `liveConversation.ts`, and `liveRtc.ts`.
@Observable
@MainActor
public final class LiveVoiceV2SessionController {
    private let client: any GoatCoreLiveVoiceProviding
    private let socketFactory: (any LiveVoiceSocketChannelFactory)?
    private let audioManager: any LiveVoiceAudioSessionManaging
    private let permissionAuthorizer: any VoicePermissionAuthorizing
    private let reconnectDelayNanoseconds: UInt64

    public private(set) var phase: LiveVoiceV2SessionPhase = .idle
    public private(set) var capabilities: LiveVoiceV2Capabilities?
    public private(set) var activeTarget: LiveVoiceV2Target?
    public private(set) var activeSession: LiveVoiceV2Started?
    public private(set) var transcriptSegments: [LiveVoiceTranscriptSegment] = []
    public private(set) var workItems: [LiveVoiceV2Work] = []
    public private(set) var audioLevel: Double = 0
    public private(set) var audioLevels: [Double] = Array(repeating: 0, count: VoiceInputMetering.waveformSampleCount)
    public private(set) var elapsedSeconds: Int = 0
    public private(set) var isMuted: Bool = false
    public private(set) var isSpeakerEnabled: Bool = true
    public private(set) var isOutputCut: Bool = false
    public private(set) var needsResync: Bool = false
    public private(set) var lastSeq: UInt32 = 0
    public private(set) var reconnectCount: Int = 0
    public private(set) var errorCause: LiveVoiceErrorCause?
    public private(set) var errorDetail: String?
    public private(set) var downlinkSampleRateHz: Int = LiveVoicePcmConstants.defaultDownlinkSampleRateHz
    public private(set) var receivedAudioChunkCount: Int = 0
    public private(set) var receivedAudioByteCount: Int = 0
    public private(set) var droppedCutAudioChunkCount: Int = 0
    public private(set) var sentAudioChunkCount: Int = 0
    public private(set) var sentAudioByteCount: Int = 0
    public private(set) var droppedUplinkAudioChunkCount: Int = 0

    @ObservationIgnored var rustSession: RustLiveVoiceSessionBridge?
    private var capabilitiesByEnvironment: [String: LiveVoiceV2Capabilities] = [:]
    private var operationToken: UInt64 = 0
    private var activeOffer: LiveVoiceV2Offer?
    private var activeModel: String?
    private var activeVoice: String?
    private var activeLocale: String?
    private var binding: LiveVoiceV2Binding?
    private var activeSocket: (any LiveVoiceSocketChannel)?
    private var socketTask: Task<Void, Never>?
    private var reconnectTask: Task<Void, Never>?
    private var audioEventTask: Task<Void, Never>?
    private var audioEventContinuation: AsyncStream<LiveVoiceAudioEvent>.Continuation?
    private var uplinkQueue: LiveVoiceUplinkQueue?
    private var uplinkTask: Task<Void, Never>?
    private var elapsedTimerTask: Task<Void, Never>?
    private var activeOutputGeneration: String?
    private var stoppedOutputGeneration: String?
    private var resyncRequestedForSeq: UInt32?
    private var decidedRequestIDs: Set<String> = []
    private var hasAttemptedReconnectForSession = false
    private var isAudioPausedForInterruption = false
    private var v1SessionID: String?
    private var v1TurnID: UInt64 = 0
    private let uplinkGate = LiveVoiceUplinkDispatchGate()

    public init(
        client: any GoatCoreLiveVoiceProviding,
        audioManager: any LiveVoiceAudioSessionManaging = AVFoundationLiveVoiceAudioManager(),
        permissionAuthorizer: any VoicePermissionAuthorizing = SystemVoicePermissionAuthorizer(),
        socketFactory: (any LiveVoiceSocketChannelFactory)? = nil,
        reconnectDelayNanoseconds: UInt64 = 400_000_000
    ) {
        self.client = client; self.audioManager = audioManager
        self.permissionAuthorizer = permissionAuthorizer; self.socketFactory = socketFactory
        self.reconnectDelayNanoseconds = reconnectDelayNanoseconds
    }

    public var activeCaptionText: String? {
        transcriptSegments.last(where: { !$0.isFinal && !$0.text.isEmpty })?.text
            ?? transcriptSegments.last(where: { !$0.text.isEmpty })?.text
    }

    public var canBargeIn: Bool { !isOutputCut && (phase == .speaking || activeOutputGeneration != nil) }

    public var pendingApprovalCount: Int {
        workItems.filter { $0.state == .needsConfirmation && ($0.requestID.map { !decidedRequestIDs.contains($0) } ?? false) }.count
    }

    /// Selects the highest-capability binary PCM offer supported by the host, falling back to
    /// 16 kHz `local_stt` so unsupported hosts still surface canonical `setup_needed` recovery.
    public nonisolated static func preferredPcmOffer(for capabilities: LiveVoiceV2Capabilities?) -> LiveVoiceV2Offer {
        let rate = UInt32(LiveVoicePcmConstants.canonicalUplinkSampleRateHz)
        if let capabilities {
            if capabilities.supportsTransport(.geminiPcm) { return .geminiPcm(format: .pcm16, sampleRateHz: rate) }
            if capabilities.supportsTransport(.xaiPcm) { return .xaiPcm(format: .pcm16, sampleRateHz: rate) }
            if capabilities.supportsTransport(.localStt) { return .localStt(format: .pcm16, sampleRateHz: rate) }
        }
        return .localStt(format: .pcm16, sampleRateHz: rate)
    }

    @discardableResult
    public func discoverCapabilities(environmentID: String) async throws -> LiveVoiceV2Capabilities {
        let caps = try await client.fetchLiveVoiceV2Capabilities(environmentID: environmentID)
        capabilitiesByEnvironment[environmentID] = caps; capabilities = caps
        return caps
    }

    /// Advances `operationToken` and enters `.connecting` BEFORE capability discovery so
    /// concurrent `endSession()` or cancellation mid-discovery never leaks microphone activation.
    public func startBestPcmSession(
        target: LiveVoiceV2Target, model: String? = nil, voice: String? = nil,
        locale: String? = Locale.current.identifier, forceRefreshCapabilities: Bool = false
    ) async {
        guard let targetRef = target.targetRef else {
            transitionToError(.startFailed, detail: LiveVoiceV2Error.invalidTargetRef.localizedDescription)
            return
        }
        if phase.isActiveSession { await endSession(reason: "replaced_by_new_session") }
        let token = prepareNewSessionState(target: target, offer: nil, model: model, voice: voice, locale: locale)
        let discovered: LiveVoiceV2Capabilities?
        if !forceRefreshCapabilities, let cached = capabilitiesByEnvironment[target.environmentID] {
            discovered = cached; capabilities = cached
        } else {
            let fetched = try? await client.fetchLiveVoiceV2Capabilities(environmentID: target.environmentID)
            guard !Task.isCancelled, isCurrent(token) else { return }
            if let fetched {
                capabilitiesByEnvironment[target.environmentID] = fetched
                capabilities = fetched
            }
            discovered = fetched
        }
        guard !Task.isCancelled, isCurrent(token) else { return }
        let offer = Self.preferredPcmOffer(for: discovered)
        activeOffer = offer
        await activateAndEstablish(token: token, target: target, targetRef: targetRef, offer: offer, model: model, voice: voice, locale: locale)
    }

    /// Retries the most recent target, refreshing capabilities for PCM sessions so newly
    /// configured BYOK providers (`gemini_pcm` / `xai_pcm`) are picked up immediately.
    public func retryLastSession(fallbackTarget: LiveVoiceV2Target? = nil) async {
        guard let target = activeTarget ?? fallbackTarget else { return }
        let locale = activeLocale ?? Locale.current.identifier
        if let existingOffer = activeOffer, existingOffer.transport == .codexWebrtc || existingOffer.transport == .openaiWebrtc {
            await startSession(target: target, offer: existingOffer, model: activeModel, voice: activeVoice, locale: locale)
            return
        }
        capabilitiesByEnvironment.removeValue(forKey: target.environmentID)
        await startBestPcmSession(target: target, model: activeModel, voice: activeVoice, locale: locale, forceRefreshCapabilities: true)
    }

    // MARK: - Session Lifecycle

    public func startSession(
        target: LiveVoiceV2Target, offer: LiveVoiceV2Offer, model: String? = nil,
        voice: String? = nil, locale: String? = Locale.current.identifier
    ) async {
        guard let targetRef = target.targetRef else {
            transitionToError(.startFailed, detail: LiveVoiceV2Error.invalidTargetRef.localizedDescription)
            return
        }
        if phase.isActiveSession { await endSession(reason: "replaced_by_new_session") }
        let token = prepareNewSessionState(target: target, offer: offer, model: model, voice: voice, locale: locale)
        await activateAndEstablish(token: token, target: target, targetRef: targetRef, offer: offer, model: model, voice: voice, locale: locale)
    }

    private func prepareNewSessionState(
        target: LiveVoiceV2Target, offer: LiveVoiceV2Offer?, model: String?, voice: String?, locale: String?
    ) -> UInt64 {
        operationToken &+= 1
        let token = operationToken
        reconnectTask?.cancel(); reconnectTask = nil
        activeTarget = target; activeOffer = offer; activeModel = model; activeVoice = voice; activeLocale = locale
        errorCause = nil; errorDetail = nil; isMuted = false; isOutputCut = false; isAudioPausedForInterruption = false
        needsResync = false; lastSeq = 0; resyncRequestedForSeq = nil
        activeOutputGeneration = nil; stoppedOutputGeneration = nil
        decidedRequestIDs.removeAll(); hasAttemptedReconnectForSession = false
        elapsedSeconds = 0; audioLevel = 0
        audioLevels = Array(repeating: 0, count: VoiceInputMetering.waveformSampleCount)
        downlinkSampleRateHz = LiveVoicePcmConstants.defaultDownlinkSampleRateHz
        receivedAudioChunkCount = 0; receivedAudioByteCount = 0; droppedCutAudioChunkCount = 0
        sentAudioChunkCount = 0; sentAudioByteCount = 0; droppedUplinkAudioChunkCount = 0
        uplinkGate.setEnabled(false, queue: nil)
        phase = .connecting
        return token
    }

    private func activateAndEstablish(
        token: UInt64, target: LiveVoiceV2Target, targetRef: String, offer: LiveVoiceV2Offer,
        model: String?, voice: String?, locale: String?
    ) async {
        let rust = RustLiveVoiceSessionBridge(environmentID: target.environmentID)
        rustSession = rust
        try? rust.beginConnect(targetRef: targetRef, provider: nil, voice: voice, model: model)

        let permission = await permissionAuthorizer.requestMicrophonePermission()
        guard !Task.isCancelled, isCurrent(token) else { return }
        guard permission.granted else {
            transitionToError(.micDenied, detail: permission.reason)
            return
        }

        let audioSink = startAudioEventConsumer(for: token)
        do {
            try await audioManager.activateFullDuplex(speakerEnabled: isSpeakerEnabled, onEvent: audioSink)
            guard !Task.isCancelled, isCurrent(token) else {
                if isCurrent(token) { stopAudioEventConsumer() }
                if !phase.isActiveSession { await audioManager.deactivateAndTeardown(reason: .userEnded) }
                return
            }
        } catch {
            guard isCurrent(token) else { return }
            stopAudioEventConsumer()
            transitionToError(.micBusy, detail: "Could not activate full-duplex audio.")
            return
        }
        await establishSession(token: token, environmentID: target.environmentID, targetRef: targetRef, offer: offer, model: model, voice: voice, locale: locale, isReconnect: false)
    }

    public func bargeIn(reason: String = "user_barge_in") async {
        guard phase.isActiveSession, canBargeIn else { return }
        _ = rustSession?.triggerBargeIn(reason: reason)
        let targetGeneration = activeOutputGeneration
        activeOutputGeneration = nil
        isOutputCut = true
        if let targetGeneration { stoppedOutputGeneration = targetGeneration }
        await audioManager.cutAssistantPlayback()
        if phase == .speaking {
            audioLevel = 0
            phase = .listening
        }
        if let targetGeneration { await sendControl(.interrupt(outputGeneration: targetGeneration)) }
        if let v1ID = v1SessionID, let envID = activeTarget?.environmentID {
            let req = LiveVoiceBargeInRequest(expectedTurnID: v1TurnID > 0 ? v1TurnID : nil, reason: reason)
            if let resp = try? await client.bargeInLiveVoiceSession(environmentID: envID, sessionID: v1ID, request: req) {
                v1TurnID = resp.activeTurnID
            }
        }
    }

    public func toggleMute() async { await setMuted(!isMuted) }

    public func setMuted(_ muted: Bool) async {
        if !muted && isAudioPausedForInterruption && phase.isActiveSession {
            let token = operationToken
            let audioSink = startAudioEventConsumer(for: token)
            do {
                try await audioManager.activateFullDuplex(speakerEnabled: isSpeakerEnabled, onEvent: audioSink)
                guard isCurrent(token), phase.isActiveSession else {
                    if isCurrent(token) { stopAudioEventConsumer() }
                    if !phase.isActiveSession { await audioManager.deactivateAndTeardown(reason: .userEnded) }
                    return
                }
                isAudioPausedForInterruption = false
            } catch {
                guard isCurrent(token) else { return }
                stopAudioEventConsumer()
                await failSession(cause: .micBusy, detail: "Could not resume audio after interruption.", token: token)
                return
            }
        }
        isMuted = muted
        uplinkGate.setMuted(muted)
        if muted { audioLevel = 0 }
        _ = rustSession?.setMuted(muted)
        await audioManager.setMuted(muted)
    }

    public func toggleSpeaker() async { await setSpeakerEnabled(!isSpeakerEnabled) }

    public func setSpeakerEnabled(_ enabled: Bool) async {
        isSpeakerEnabled = enabled
        await audioManager.setSpeakerEnabled(enabled)
    }

    @discardableResult
    public func sendTypedInput(_ text: String) async -> Bool {
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard phase.isActiveSession, !trimmed.isEmpty, activeSession?.acceptedFeatures.canType == true else { return false }
        await sendControl(.typedInput(text: String(trimmed.prefix(4000))))
        return true
    }

    public func decideWork(requestID: String, approve: Bool) async {
        guard phase.isActiveSession, !decidedRequestIDs.contains(requestID),
              workItems.contains(where: { $0.requestID == requestID && $0.state == .needsConfirmation }) else { return }
        decidedRequestIDs.insert(requestID)
        await sendControl(.decide(requestID: requestID, approve: approve))
    }

    public func cancelWork(jobID: String) async {
        guard phase.isActiveSession else { return }
        await sendControl(.cancelJob(jobID: jobID))
    }

    public func endSession(reason: String = "user_end") async {
        let currentSocket = activeSocket
        let currentBinding = binding
        let currentV1ID = v1SessionID
        let currentEnvID = activeTarget?.environmentID

        _ = (reason == "background") ? rustSession?.onAppBackgrounded() : rustSession?.endSession(reason: reason)
        operationToken &+= 1
        reconnectTask?.cancel(); reconnectTask = nil
        stopUplinkPump()
        stopAudioEventConsumer()
        socketTask?.cancel(); socketTask = nil
        elapsedTimerTask?.cancel(); elapsedTimerTask = nil
        activeSocket = nil; binding = nil; activeSession = nil; v1SessionID = nil
        activeOutputGeneration = nil; stoppedOutputGeneration = nil
        isOutputCut = false; isAudioPausedForInterruption = false
        needsResync = false; resyncRequestedForSeq = nil; audioLevel = 0
        phase = .idle

        if let currentSocket, let currentBinding {
            let stopFrame = LiveVoiceV2Wire.encodeClientControl(binding: currentBinding, control: .stop, clientEventID: UUID().uuidString)
            try? await currentSocket.sendText(stopFrame)
            await currentSocket.close(reason: reason)
        }
        if let currentV1ID, let currentEnvID {
            try? await client.stopLiveVoiceSession(environmentID: currentEnvID, sessionID: currentV1ID)
        }
        await audioManager.deactivateAndTeardown(reason: reason == "background" ? .enteredBackground : .userEnded)
    }

    public func handleBackgroundTransition() async {
        guard phase.isActiveSession else {
            _ = rustSession?.onAppBackgrounded()
            await audioManager.deactivateAndTeardown(reason: .enteredBackground)
            return
        }
        await endSession(reason: "background")
    }

    public func handleAudioInterruption(began: Bool, shouldResume: Bool) async {
        let token = operationToken
        if began {
            isMuted = true
            uplinkGate.setMuted(true)
            audioLevel = 0
            if phase == .speaking {
                activeOutputGeneration = nil
                await audioManager.cutAssistantPlayback()
                phase = .listening
            }
            if phase.isActiveSession {
                isAudioPausedForInterruption = true
                await audioManager.pauseForInterruption()
            } else {
                await audioManager.deactivateAndTeardown(reason: .audioInterruption)
            }
        } else if phase.isActiveSession {
            guard shouldResume else {
                // Keep session explicitly paused-muted until the user taps Unmute (which reactivates
                // audio) or fails over cleanly; never leave uplink silently dead while claiming active.
                isAudioPausedForInterruption = true
                isMuted = true
                uplinkGate.setMuted(true)
                return
            }
            let audioSink = makeAudioEventSink()
            do {
                try await audioManager.activateFullDuplex(speakerEnabled: isSpeakerEnabled, onEvent: audioSink)
            } catch {
                guard isCurrent(token) else { return }
                await failSession(cause: .micBusy, detail: "Audio could not resume after interruption.", token: token)
                return
            }
            guard isCurrent(token), phase.isActiveSession else {
                if !phase.isActiveSession { await audioManager.deactivateAndTeardown(reason: .userEnded) }
                return
            }
            isAudioPausedForInterruption = false
            await audioManager.setMuted(isMuted)
        }
    }

    public func clearTranscript() { transcriptSegments.removeAll(); workItems.removeAll() }

    public func dismissError() {
        guard phase == .error else { return }
        errorCause = nil; errorDetail = nil; phase = .idle
    }

    // MARK: - Sequential Audio Event Consumer & FIFO Uplink Pump

    private func startAudioEventConsumer(for token: UInt64) -> @Sendable (LiveVoiceAudioEvent) -> Void {
        stopAudioEventConsumer()
        var cont: AsyncStream<LiveVoiceAudioEvent>.Continuation!
        let stream = AsyncStream<LiveVoiceAudioEvent> { continuation in
            cont = continuation
        }
        audioEventContinuation = cont
        audioEventTask = Task { @MainActor [weak self] in
            for await event in stream {
                guard let self, self.isCurrent(token) else { break }
                await self.handleAudioEvent(event, token: token)
            }
        }
        return makeAudioEventSink()
    }

    /// Returns a `@Sendable` sink that feeds raw `.capturedPcm16` straight into the lock-free-style
    /// FIFO `LiveVoiceUplinkQueue` (zero MainActor hop, strict FIFO ordering) and feeds all
    /// lifecycle/metering events into the single sequential `audioEventContinuation`.
    private func makeAudioEventSink() -> @Sendable (LiveVoiceAudioEvent) -> Void {
        let gate = uplinkGate
        let cont = audioEventContinuation
        return { event in
            if case .capturedPcm16(let pcmData, _) = event {
                gate.enqueueCapturedPcm16(pcmData)
                return
            }
            cont?.yield(event)
        }
    }

    private func stopAudioEventConsumer() {
        audioEventContinuation?.finish()
        audioEventContinuation = nil
        audioEventTask?.cancel()
        audioEventTask = nil
    }

    private func startUplinkPump(socket: any LiveVoiceSocketChannel, token: UInt64) {
        stopUplinkPump()
        let queue = LiveVoiceUplinkQueue(capacity: LiveVoicePcmConstants.maxUplinkQueueChunks)
        uplinkQueue = queue
        uplinkGate.setEnabled(true, queue: queue)
        uplinkGate.setMuted(isMuted)
        uplinkTask = Task { [weak self] in
            while !Task.isCancelled, let chunk = await queue.next() {
                if Task.isCancelled { break }
                do {
                    try await socket.sendBinary(chunk)
                    let droppedSnapshot = queue.droppedCount
                    await MainActor.run { [weak self] in
                        guard let self, self.isCurrent(token) else { return }
                        self.sentAudioChunkCount += 1
                        self.sentAudioByteCount += chunk.count
                        self.droppedUplinkAudioChunkCount = droppedSnapshot
                    }
                } catch {
                    let droppedSnapshot = queue.droppedCount
                    await MainActor.run { [weak self] in
                        guard let self, self.isCurrent(token) else { return }
                        self.droppedUplinkAudioChunkCount = droppedSnapshot
                        self.scheduleUnexpectedSocketDrop(token: token)
                    }
                    break
                }
            }
        }
    }

    private func stopUplinkPump() {
        uplinkGate.setEnabled(false, queue: nil)
        uplinkQueue?.finish()
        uplinkQueue = nil
        uplinkTask?.cancel()
        uplinkTask = nil
    }

    // MARK: - Internal Session Transport & Frame Reduction

    private func establishSession(
        token: UInt64, environmentID: String, targetRef: String, offer: LiveVoiceV2Offer,
        model: String?, voice: String?, locale: String?, isReconnect: Bool
    ) async {
        let request = LiveVoiceV2StartRequest(targetRef: targetRef, media: offer, model: model, voice: voice, locale: locale)
        do {
            let started = try await client.createLiveVoiceV2Session(environmentID: environmentID, request: request)
            guard isCurrent(token) else { return }
            let socket: any LiveVoiceSocketChannel
            if let socketFactory {
                socket = try await socketFactory.openLiveVoiceV2Socket(environmentID: environmentID, sessionID: started.sessionID)
            } else {
                socket = try await client.openLiveVoiceV2Socket(environmentID: environmentID, sessionID: started.sessionID)
            }
            guard isCurrent(token) else { await socket.close(reason: "superseded"); return }

            try? rustSession?.applySessionStarted(started)
            try? rustSession?.markMediaConnected()
            activeSession = started; binding = started.binding; activeSocket = socket
            downlinkSampleRateHz = LiveVoiceV2PcmAudioCodec.sanitizedSampleRateHz(
                started.media.pcmSampleRateHz ?? LiveVoicePcmConstants.defaultDownlinkSampleRateHz
            )
            lastSeq = 0; needsResync = false; resyncRequestedForSeq = nil
            activeOutputGeneration = nil; stoppedOutputGeneration = nil; isOutputCut = false
            decidedRequestIDs.removeAll()
            if isReconnect { reconnectCount += 1 }
            phase = .listening
            startElapsedTimer(for: token)
            if started.media.isPcmTransport {
                startUplinkPump(socket: socket, token: token)
            } else {
                stopUplinkPump()
            }
            startSocketPump(socket: socket, token: token)
        } catch let liveError as LiveVoiceV2Error {
            guard isCurrent(token) else { return }
            await failSession(cause: mapStartError(liveError, isReconnect: isReconnect), detail: liveError.localizedDescription, token: token)
        } catch {
            guard isCurrent(token) else { return }
            await failSession(cause: isReconnect ? .disconnected : .startFailed, detail: nil, token: token)
        }
    }

    private func startSocketPump(socket: any LiveVoiceSocketChannel, token: UInt64) {
        socketTask?.cancel()
        socketTask = Task { @MainActor [weak self] in
            for await event in socket.events {
                guard let self, self.isCurrent(token) else { break }
                switch event {
                case .opened: break
                case .binary(let pcmData): await self.handleInboundBinaryAudio(pcmData, token: token)
                case .text(let raw): await self.handleInboundTextFrame(raw, token: token)
                case .closed: self.scheduleUnexpectedSocketDrop(token: token); return
                }
            }
        }
    }

    private func handleInboundBinaryAudio(_ rawData: Data, token: UInt64) async {
        guard isCurrent(token), phase.isActiveSession else { return }
        if isOutputCut {
            droppedCutAudioChunkCount += 1
            return
        }
        let sanitized = LiveVoiceV2PcmAudioCodec.sanitizePcm16Data(rawData)
        guard !sanitized.isEmpty else { return }

        let sampleRate = downlinkSampleRateHz
        receivedAudioChunkCount += 1
        receivedAudioByteCount += sanitized.count

        let playbackLevel = LiveVoiceV2PcmAudioCodec.normalizedRmsLevel(pcm16Data: sanitized)
        if phase == .speaking || isMuted || playbackLevel > audioLevel {
            audioLevel = playbackLevel
            audioLevels = VoiceInputMetering.appendNormalizedLevel(playbackLevel, to: audioLevels)
        }

        await audioManager.enqueueDownlinkPcm16(sanitized, sampleRateHz: sampleRate)
    }

    private func handleInboundTextFrame(_ raw: String, token: UInt64) async {
        guard isCurrent(token), let currentBinding = binding else { return }
        _ = rustSession?.ingestServerFrame(rawJSON: raw, nowMs: Int64(Date().timeIntervalSince1970 * 1_000))
        guard let frame = LiveVoiceV2Wire.decodeServerFrame(raw: raw, binding: currentBinding) else { return }

        switch frame.payload {
        case .closed(let code, _, _):
            if let cause = LiveVoiceErrorCause.fromV2Code(code) { await failSession(cause: cause, detail: nil, token: token) }
            else { await endSession(reason: "host_closed_user_end") }
            return
        case .error(let code, let recoverable, _) where !recoverable:
            await failSession(cause: LiveVoiceErrorCause.fromV2Code(code) ?? .startFailed, detail: nil, token: token)
            return
        default: break
        }

        guard frame.scopeRevision >= currentBinding.scopeRevision else { return }
        if frame.scopeRevision > currentBinding.scopeRevision { binding?.scopeRevision = frame.scopeRevision }

        if case .snapshot(let snapshot) = frame.payload {
            if snapshot.throughSeq > lastSeq || (snapshot.throughSeq == lastSeq && (needsResync || lastSeq == 0)) {
                await applySnapshot(snapshot)
            }
            return
        }
        if frame.seq > lastSeq + 1 {
            needsResync = true
            if resyncRequestedForSeq != lastSeq {
                resyncRequestedForSeq = lastSeq
                await sendControl(.resync(afterSeq: lastSeq))
            }
            return
        }
        guard frame.seq > lastSeq, !needsResync else { return }
        lastSeq = frame.seq

        switch frame.payload {
        case .phase(let p): await applyPhasePayload(p)
        case .caption(let c): applyCaptionPayload(c)
        case .work(let w):
            if let idx = workItems.firstIndex(where: { $0.jobID == w.jobID }) {
                if w.revision >= workItems[idx].revision { workItems[idx] = w }
            } else { workItems.append(w) }
        case .snapshot, .error, .closed: break
        }
    }

    private func applyPhasePayload(_ payload: LiveVoiceV2Phase) async {
        if payload.output == .playing, let nextGen = payload.outputGeneration {
            if isOutputCut && nextGen == stoppedOutputGeneration { return }
            if isOutputCut { isOutputCut = false; stoppedOutputGeneration = nil }
            activeOutputGeneration = nextGen
            phase = .speaking
            return
        }
        if payload.input == .speech {
            if payload.output == .cut {
                stoppedOutputGeneration = payload.outputGeneration ?? activeOutputGeneration ?? stoppedOutputGeneration
                activeOutputGeneration = nil; isOutputCut = true
                await audioManager.cutAssistantPlayback()
            }
            phase = .listening
            return
        }
        switch payload.output {
        case .thinking: phase = .thinking
        case .playing: if !isOutputCut { phase = .speaking }
        case .cut:
            stoppedOutputGeneration = payload.outputGeneration ?? activeOutputGeneration ?? stoppedOutputGeneration
            activeOutputGeneration = nil; isOutputCut = true; phase = .listening
            await audioManager.cutAssistantPlayback()
        case .idle: activeOutputGeneration = nil; phase = .listening
        }
    }

    private func applyCaptionPayload(_ caption: LiveVoiceV2Caption) {
        let index = transcriptSegments.firstIndex(where: { $0.id == caption.segmentID })
        func makeSeg(_ text: String, isFinal: Bool) -> LiveVoiceTranscriptSegment {
            LiveVoiceTranscriptSegment(id: caption.segmentID, utteranceID: caption.utteranceID, turnID: caption.turnID, role: caption.role, text: text, isFinal: isFinal, outputGeneration: caption.outputGeneration, rev: caption.rev)
        }
        switch caption.op {
        case .discard: if let index { transcriptSegments.remove(at: index) }
        case .append:
            guard let chunk = caption.text else { return }
            if let index {
                guard caption.rev >= transcriptSegments[index].rev else { return }
                transcriptSegments[index].text += chunk; transcriptSegments[index].rev = caption.rev; transcriptSegments[index].isFinal = false
                if let gen = caption.outputGeneration { transcriptSegments[index].outputGeneration = gen }
            } else { transcriptSegments.append(makeSeg(chunk, isFinal: false)) }
        case .replace:
            guard let fullText = caption.text else { return }
            if let index {
                guard caption.rev >= transcriptSegments[index].rev else { return }
                transcriptSegments[index].text = fullText; transcriptSegments[index].rev = caption.rev; transcriptSegments[index].isFinal = false
            } else { transcriptSegments.append(makeSeg(fullText, isFinal: false)) }
        case .final:
            if let index {
                guard caption.rev >= transcriptSegments[index].rev else { return }
                if let text = caption.text { transcriptSegments[index].text = text }
                transcriptSegments[index].rev = caption.rev; transcriptSegments[index].isFinal = true
            } else if let text = caption.text { transcriptSegments.append(makeSeg(text, isFinal: true)) }
        case .interrupt:
            guard caption.role == .assistant else { return }
            if let index {
                if let text = caption.text { transcriptSegments[index].text = text }
                transcriptSegments[index].rev = max(transcriptSegments[index].rev, caption.rev)
                transcriptSegments[index].isFinal = true; transcriptSegments[index].isInterrupted = true
            }
            if phase == .speaking { phase = .listening }
        }
    }

    private func applySnapshot(_ snapshot: LiveVoiceV2Snapshot) async {
        lastSeq = snapshot.throughSeq; needsResync = false; resyncRequestedForSeq = nil
        transcriptSegments = (snapshot.recentFinals + snapshot.activeSegments)
            .sorted { $0.firstSeq < $1.firstSeq }
            .map { seg in
                let c = seg.caption
                return LiveVoiceTranscriptSegment(id: c.segmentID, utteranceID: c.utteranceID, turnID: c.turnID, role: c.role, text: c.text ?? "", isFinal: c.op == .final || c.op == .interrupt, isInterrupted: c.op == .interrupt, outputGeneration: c.outputGeneration, rev: c.rev)
            }
        workItems = snapshot.jobs
        if let latestGen = snapshot.generations.last {
            if latestGen.cut {
                activeOutputGeneration = nil; isOutputCut = true; stoppedOutputGeneration = latestGen.outputGeneration
                await audioManager.cutAssistantPlayback()
                if phase == .speaking { phase = .listening }
            } else {
                activeOutputGeneration = latestGen.outputGeneration
                if isOutputCut && latestGen.outputGeneration != stoppedOutputGeneration { isOutputCut = false; stoppedOutputGeneration = nil }
            }
        } else { activeOutputGeneration = nil }
    }

    private func scheduleUnexpectedSocketDrop(token: UInt64) {
        guard isCurrent(token), phase.isActiveSession, let droppedSocket = activeSocket else { return }
        activeSocket = nil
        stopUplinkPump()
        socketTask?.cancel(); socketTask = nil
        reconnectTask?.cancel()
        reconnectTask = Task { @MainActor [weak self] in
            await self?.completeUnexpectedSocketDrop(droppedSocket: droppedSocket, token: token)
        }
    }

    private func completeUnexpectedSocketDrop(droppedSocket: any LiveVoiceSocketChannel, token: UInt64) async {
        await audioManager.cutAssistantPlayback()
        await droppedSocket.close(reason: "transport_drop")
        guard !Task.isCancelled, isCurrent(token), phase.isActiveSession else { return }
        guard !hasAttemptedReconnectForSession, let target = activeTarget, let targetRef = target.targetRef, let offer = activeOffer else {
            await failSession(cause: .disconnected, detail: nil, token: token); return
        }
        hasAttemptedReconnectForSession = true; phase = .reconnecting
        if reconnectDelayNanoseconds > 0 { try? await Task.sleep(nanoseconds: reconnectDelayNanoseconds) }
        guard !Task.isCancelled, isCurrent(token), phase.isActiveSession else { return }
        await establishSession(token: token, environmentID: target.environmentID, targetRef: targetRef, offer: offer, model: activeModel, voice: activeVoice, locale: activeLocale, isReconnect: true)
    }

    private func handleAudioEvent(_ event: LiveVoiceAudioEvent, token: UInt64) async {
        guard isCurrent(token) else { return }
        switch event {
        case .inputLevel(let level):
            guard phase != .speaking else { return }
            let effective = isMuted ? 0 : min(1.0, max(0.0, level))
            audioLevel = effective
            audioLevels = VoiceInputMetering.appendNormalizedLevel(effective, to: audioLevels)
        case .capturedPcm16(let pcmData, _):
            uplinkGate.enqueueCapturedPcm16(pcmData)
        case .interruptionBegan: await handleAudioInterruption(began: true, shouldResume: false)
        case .interruptionEnded(let shouldResume): await handleAudioInterruption(began: false, shouldResume: shouldResume)
        case .routeChangedOldDeviceUnavailable: await setMuted(true)
        case .engineConfigurationChanged:
            guard phase.isActiveSession, !isAudioPausedForInterruption else { return }
            await audioManager.recoverFromConfigurationChange()
            guard isCurrent(token), phase.isActiveSession else { return }
            await audioManager.setMuted(isMuted)
        }
    }

    private func sendControl(_ control: LiveVoiceV2ClientControl) async {
        guard let socket = activeSocket, let currentBinding = binding else { return }
        try? await socket.sendText(LiveVoiceV2Wire.encodeClientControl(binding: currentBinding, control: control, clientEventID: UUID().uuidString))
    }

    private func startElapsedTimer(for token: UInt64) {
        elapsedTimerTask?.cancel()
        elapsedTimerTask = Task { @MainActor [weak self] in
            while let self, self.isCurrent(token), self.phase.isActiveSession {
                try? await Task.sleep(nanoseconds: 1_000_000_000)
                guard self.isCurrent(token), self.phase.isActiveSession else { break }
                self.elapsedSeconds += 1
            }
        }
    }

    private func failSession(cause: LiveVoiceErrorCause, detail: String?, token: UInt64) async {
        guard isCurrent(token) else { return }
        operationToken &+= 1
        let failedToken = operationToken
        reconnectTask?.cancel(); reconnectTask = nil
        stopUplinkPump()
        stopAudioEventConsumer()
        socketTask?.cancel(); socketTask = nil; elapsedTimerTask?.cancel(); elapsedTimerTask = nil
        let currentSocket = activeSocket
        activeSocket = nil
        binding = nil; activeSession = nil; audioLevel = 0; isAudioPausedForInterruption = false
        transitionToError(cause, detail: detail)
        if let currentSocket { await currentSocket.close(reason: cause.rawValue) }
        guard isCurrent(failedToken) else { return }
        await audioManager.deactivateAndTeardown(reason: .sessionFailed)
    }

    private func transitionToError(_ cause: LiveVoiceErrorCause, detail: String?) {
        errorCause = cause; errorDetail = detail; phase = .error
    }

    private func mapStartError(_ error: LiveVoiceV2Error, isReconnect: Bool) -> LiveVoiceErrorCause {
        if isReconnect { return .disconnected }
        switch error {
        case .environmentOffline: return .hostOffline
        case .permissionDenied: return .notAllowed
        case .transportUnavailable: return .setupNeeded
        case .serverError(let code, _): return LiveVoiceV2Code(rawValue: code).flatMap(LiveVoiceErrorCause.fromV2Code) ?? .startFailed
        case .invalidTargetRef, .invalidSessionID, .invalidPayload, .unsafeAuthPolicy: return .startFailed
        }
    }

    private func isCurrent(_ token: UInt64) -> Bool { operationToken == token }
}
