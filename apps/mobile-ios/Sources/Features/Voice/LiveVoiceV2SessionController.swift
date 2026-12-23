import Foundation
import Observation

/// `@Observable` full-duplex Live Voice v2 session coordinator backed by Rust
/// `LiveVoiceV2TransportHandle` / `LiveVoiceSessionHandle` (`RustLiveVoiceV2TransportBridge`).
@Observable
@MainActor
public final class LiveVoiceV2SessionController {
    private let client: any GoatCoreLiveVoiceProviding
    private let socketFactory: (any LiveVoiceSocketChannelFactory)?
    private let audioManager: any LiveVoiceAudioSessionManaging
    private let permissionAuthorizer: any VoicePermissionAuthorizing
    private let reconnectDelayNanoseconds: UInt64
    private let isMicrophoneTaken: @MainActor (LiveVoiceV2SessionController) -> Bool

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

    @ObservationIgnored let typedReply = LiveVoiceTypedReply()
    @ObservationIgnored var rustTransport: RustLiveVoiceV2TransportBridge?
    @ObservationIgnored private var capabilitiesByEnvironment: [String: LiveVoiceV2Capabilities] = [:]
    @ObservationIgnored private var operationToken: UInt64 = 0
    @ObservationIgnored private var activeOffer: LiveVoiceV2Offer?
    @ObservationIgnored private var activeModel: String?
    @ObservationIgnored private var activeVoice: String?
    @ObservationIgnored private var activeLocale: String?
    @ObservationIgnored private var binding: LiveVoiceV2Binding?
    @ObservationIgnored private var activeSocket: (any LiveVoiceSocketChannel)?
    @ObservationIgnored private var socketTask: Task<Void, Never>?
    @ObservationIgnored private var reconnectTask: Task<Void, Never>?
    @ObservationIgnored private var audioEventTask: Task<Void, Never>?
    @ObservationIgnored private var audioEventContinuation: AsyncStream<LiveVoiceAudioEvent>.Continuation?
    @ObservationIgnored private var uplinkQueue: LiveVoiceUplinkQueue?
    @ObservationIgnored private var uplinkTask: Task<Void, Never>?
    @ObservationIgnored private var elapsedTimerTask: Task<Void, Never>?
    @ObservationIgnored private var activeOutputGeneration: String?
    @ObservationIgnored private var stoppedOutputGeneration: String?
    @ObservationIgnored private var resyncRequestedForSeq: UInt32?
    @ObservationIgnored private var decidedRequestIDs: Set<String> = []
    @ObservationIgnored private var hasAttemptedReconnectForSession = false
    @ObservationIgnored private var isAudioPausedForInterruption = false
    @ObservationIgnored private var v1SessionID: String?
    @ObservationIgnored private var v1TurnID: UInt64 = 0
    @ObservationIgnored private let uplinkGate = LiveVoiceUplinkDispatchGate()

    public init(
        client: any GoatCoreLiveVoiceProviding,
        audioManager: any LiveVoiceAudioSessionManaging = AVFoundationLiveVoiceAudioManager(),
        permissionAuthorizer: any VoicePermissionAuthorizing = SystemVoicePermissionAuthorizer(),
        socketFactory: (any LiveVoiceSocketChannelFactory)? = nil,
        reconnectDelayNanoseconds: UInt64 = 400_000_000,
        isMicrophoneTaken: @escaping @MainActor (LiveVoiceV2SessionController) -> Bool = { $0.isMicrophoneTakenInApp }
    ) {
        self.isMicrophoneTaken = isMicrophoneTaken
        self.client = client; self.audioManager = audioManager; self.permissionAuthorizer = permissionAuthorizer
        self.socketFactory = socketFactory; self.reconnectDelayNanoseconds = reconnectDelayNanoseconds
    }

    public var activeCaptionText: String? { transcriptSegments.last(where: { !$0.isFinal && !$0.text.isEmpty })?.text ?? transcriptSegments.last(where: { !$0.text.isEmpty })?.text }
    public var canType: Bool { phase.isActiveSession && activeSession?.acceptedFeatures.canType == true }
    /// The app-wide dictation or another call that outlived its thread holds the microphone. Starting would cut it off.
    public var isMicrophoneTakenInApp: Bool {
        let call = ThreadLiveVoiceSessionStore.shared
        return GlobalVoiceInputStore.shared.isBusy || (call.isSessionActive && call.controller !== self)
    }
    public var canBargeIn: Bool { !isOutputCut && (phase == .speaking || activeOutputGeneration != nil) }
    public var pendingApprovalCount: Int { workItems.filter { $0.state == .needsConfirmation && ($0.requestID.map { !decidedRequestIDs.contains($0) } ?? false) }.count }

    public nonisolated static func preferredPcmOffer(for capabilities: LiveVoiceV2Capabilities?) -> LiveVoiceV2Offer {
        let rate = UInt32(LiveVoicePcmConstants.canonicalUplinkSampleRateHz)
        if let c = capabilities {
            if c.supportsTransport(.geminiPcm) { return .geminiPcm(format: .pcm16, sampleRateHz: rate) }
            if c.supportsTransport(.xaiPcm) { return .xaiPcm(format: .pcm16, sampleRateHz: rate) }
        }
        return .localStt(format: .pcm16, sampleRateHz: rate)
    }

    @discardableResult
    public func discoverCapabilities(environmentID: String) async throws -> LiveVoiceV2Capabilities {
        let caps = try await client.fetchLiveVoiceV2Capabilities(environmentID: environmentID)
        capabilitiesByEnvironment[environmentID] = caps; capabilities = caps; return caps
    }

    public func startBestPcmSession(target: LiveVoiceV2Target, model: String? = nil, voice: String? = nil, locale: String? = Locale.current.identifier, forceRefreshCapabilities: Bool = false, continuesCall: Bool = false) async {
        guard let targetRef = target.targetRef else { transitionToError(.startFailed, detail: LiveVoiceV2Error.invalidTargetRef.localizedDescription); return }
        if phase.isActiveSession { await endSession(reason: "replaced_by_new_session") }
        let token = prepareNewSessionState(target: target, offer: nil, model: model, voice: voice, locale: locale, continuesCall: continuesCall)
        let discovered: LiveVoiceV2Capabilities?
        if !forceRefreshCapabilities, let cached = capabilitiesByEnvironment[target.environmentID] { discovered = cached; capabilities = cached }
        else {
            let fetched = try? await client.fetchLiveVoiceV2Capabilities(environmentID: target.environmentID)
            guard !Task.isCancelled, isCurrent(token) else { return }
            if let fetched { capabilitiesByEnvironment[target.environmentID] = fetched; capabilities = fetched }
            discovered = fetched
        }
        guard !Task.isCancelled, isCurrent(token) else { return }
        if discovered?.needsWebRTC == true {
            // Read again on the next try: the person may have added a key since.
            capabilitiesByEnvironment.removeValue(forKey: target.environmentID)
            transitionToError(.connectionUnsupported, detail: nil)
            return
        }
        let offer = Self.preferredPcmOffer(for: discovered); activeOffer = offer
        await activateAndEstablish(token: token, target: target, targetRef: targetRef, offer: offer, model: model, voice: voice, locale: locale)
    }

    public func retryLastSession(fallbackTarget: LiveVoiceV2Target? = nil) async {
        guard let target = activeTarget ?? fallbackTarget else { return }
        let locale = activeLocale ?? Locale.current.identifier
        if let o = activeOffer, o.transport == .codexWebrtc || o.transport == .openaiWebrtc {
            await startSession(target: target, offer: o, model: activeModel, voice: activeVoice, locale: locale); return
        }
        capabilitiesByEnvironment.removeValue(forKey: target.environmentID)
        await startBestPcmSession(target: target, model: activeModel, voice: activeVoice, locale: locale, forceRefreshCapabilities: true)
    }

    public func startSession(target: LiveVoiceV2Target, offer: LiveVoiceV2Offer, model: String? = nil, voice: String? = nil, locale: String? = Locale.current.identifier) async {
        guard let targetRef = target.targetRef else { transitionToError(.startFailed, detail: LiveVoiceV2Error.invalidTargetRef.localizedDescription); return }
        if phase.isActiveSession { await endSession(reason: "replaced_by_new_session") }
        let token = prepareNewSessionState(target: target, offer: offer, model: model, voice: voice, locale: locale)
        await activateAndEstablish(token: token, target: target, targetRef: targetRef, offer: offer, model: model, voice: voice, locale: locale)
    }

    private func prepareNewSessionState(target: LiveVoiceV2Target, offer: LiveVoiceV2Offer?, model: String?, voice: String?, locale: String?, continuesCall: Bool = false) -> UInt64 {
        operationToken &+= 1; let token = operationToken
        reconnectTask?.cancel(); reconnectTask = nil
        activeTarget = target; activeOffer = offer; activeModel = model; activeVoice = voice; activeLocale = locale
        errorCause = nil; errorDetail = nil; isMuted = continuesCall && isMuted; isOutputCut = false; isAudioPausedForInterruption = false
        needsResync = false; lastSeq = 0; resyncRequestedForSeq = nil; activeOutputGeneration = nil; stoppedOutputGeneration = nil
        decidedRequestIDs.removeAll(); hasAttemptedReconnectForSession = false; audioLevel = 0; if !continuesCall { elapsedSeconds = 0 }
        audioLevels = Array(repeating: 0, count: VoiceInputMetering.waveformSampleCount)
        downlinkSampleRateHz = LiveVoicePcmConstants.defaultDownlinkSampleRateHz
        receivedAudioChunkCount = 0; receivedAudioByteCount = 0; droppedCutAudioChunkCount = 0
        sentAudioChunkCount = 0; sentAudioByteCount = 0; droppedUplinkAudioChunkCount = 0
        uplinkGate.setEnabled(false, queue: nil); phase = .connecting
        return token
    }

    private func activateAndEstablish(token: UInt64, target: LiveVoiceV2Target, targetRef: String, offer: LiveVoiceV2Offer, model: String?, voice: String?, locale: String?) async {
        guard !isMicrophoneTaken(self) else { transitionToError(.micBusy, detail: nil); return }
        let bridge = RustLiveVoiceV2TransportBridge(environmentID: target.environmentID, sampleRateHz: downlinkSampleRateHz)
        rustTransport = bridge; bridge.beginConnect(targetRef: targetRef, voice: voice, model: model)
        let permission = await permissionAuthorizer.requestMicrophonePermission()
        guard !Task.isCancelled, isCurrent(token) else { return }
        guard permission.granted else { transitionToError(.micDenied, detail: permission.reason); return }
        guard await activateAudioForSession(token: token, failureDetail: "Could not activate full-duplex audio.", useFailSession: false) else { return }
        if isMuted { bridge.setMuted(true); await audioManager.setMuted(true) }
        await establishSession(token: token, environmentID: target.environmentID, targetRef: targetRef, offer: offer, model: model, voice: voice, locale: locale, isReconnect: false)
    }

    private func activateAudioForSession(token: UInt64, failureDetail: String, useFailSession: Bool) async -> Bool {
        let sink = startAudioEventConsumer(for: token)
        do {
            try await audioManager.activateFullDuplex(speakerEnabled: isSpeakerEnabled, onEvent: sink)
            guard !Task.isCancelled, isCurrent(token), phase.isActiveSession else {
                if isCurrent(token) { stopAudioEventConsumer() }
                if !phase.isActiveSession { await audioManager.deactivateAndTeardown(reason: .userEnded) }
                return false
            }
            return true
        } catch {
            guard isCurrent(token) else { return false }
            stopAudioEventConsumer()
            if useFailSession { await failSession(cause: .micBusy, detail: failureDetail, token: token) } else { transitionToError(.micBusy, detail: failureDetail) }
            return false
        }
    }

    public func bargeIn(reason: String = "user_barge_in") async {
        guard phase.isActiveSession, canBargeIn else { return }
        rustTransport?.triggerBargeIn(reason: reason)
        let targetGen = activeOutputGeneration; activeOutputGeneration = nil; isOutputCut = true
        if let targetGen { stoppedOutputGeneration = targetGen }
        await audioManager.cutAssistantPlayback()
        if phase == .speaking { audioLevel = 0; phase = .listening }
        if let targetGen { await sendControl(.interrupt(outputGeneration: targetGen)) }
        if let v1ID = v1SessionID, let envID = activeTarget?.environmentID,
           let resp = try? await client.bargeInLiveVoiceSession(environmentID: envID, sessionID: v1ID, request: LiveVoiceBargeInRequest(expectedTurnID: v1TurnID > 0 ? v1TurnID : nil, reason: reason)) {
            v1TurnID = resp.activeTurnID
        }
    }

    public func toggleMute() async { await setMuted(!isMuted) }
    public func setMuted(_ muted: Bool) async {
        if !muted && isAudioPausedForInterruption && phase.isActiveSession {
            guard await activateAudioForSession(token: operationToken, failureDetail: "Could not resume audio after interruption.", useFailSession: true) else { return }
            isAudioPausedForInterruption = false
        }
        isMuted = muted; uplinkGate.setMuted(muted); if muted { audioLevel = 0 }
        rustTransport?.setMuted(muted); await audioManager.setMuted(muted)
    }

    public func toggleSpeaker() async { await setSpeakerEnabled(!isSpeakerEnabled) }
    public func setSpeakerEnabled(_ enabled: Bool) async { isSpeakerEnabled = enabled; await audioManager.setSpeakerEnabled(enabled) }

    @discardableResult
    public func sendTypedInput(_ text: String) async -> Bool {
        let t = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard canType, !t.isEmpty else { return false }
        return await sendControl(.typedInput(text: String(t.prefix(4000))))
    }

    public func decideWork(requestID: String, approve: Bool) async {
        guard phase.isActiveSession, !decidedRequestIDs.contains(requestID),
              workItems.contains(where: { $0.requestID == requestID && $0.state == .needsConfirmation }) else { return }
        decidedRequestIDs.insert(requestID); await sendControl(.decide(requestID: requestID, approve: approve))
    }

    public func cancelWork(jobID: String) async { guard phase.isActiveSession else { return }; await sendControl(.cancelJob(jobID: jobID)) }

    public func endSession(reason: String = "user_end") async {
        let curSocket = activeSocket, curBinding = binding, curV1ID = v1SessionID, curEnvID = activeTarget?.environmentID
        rustTransport?.endSession(reason: reason); operationToken &+= 1; tearDownTransportTasks()
        activeSocket = nil; binding = nil; activeSession = nil; v1SessionID = nil
        activeOutputGeneration = nil; stoppedOutputGeneration = nil; isOutputCut = false; isAudioPausedForInterruption = false
        needsResync = false; resyncRequestedForSeq = nil; audioLevel = 0; phase = .idle
        if let curSocket, let curBinding {
            try? await curSocket.sendText(LiveVoiceV2Wire.encodeClientControl(binding: curBinding, control: .stop, clientEventID: UUID().uuidString))
            await curSocket.close(reason: reason)
        }
        if let curV1ID, let curEnvID { try? await client.stopLiveVoiceSession(environmentID: curEnvID, sessionID: curV1ID) }
        await audioManager.deactivateAndTeardown(reason: reason == "background" ? .enteredBackground : .userEnded)
    }

    public func handleBackgroundTransition() async {
        if phase.isActiveSession { await endSession(reason: "background"); return }
        rustTransport?.endSession(reason: "background"); await audioManager.deactivateAndTeardown(reason: .enteredBackground)
    }

    public func handleAudioInterruption(began: Bool, shouldResume: Bool) async {
        let token = operationToken
        if began {
            isMuted = true; uplinkGate.setMuted(true); audioLevel = 0
            if phase == .speaking { activeOutputGeneration = nil; await audioManager.cutAssistantPlayback(); phase = .listening }
            if phase.isActiveSession { isAudioPausedForInterruption = true; await audioManager.pauseForInterruption() }
            else { await audioManager.deactivateAndTeardown(reason: .audioInterruption) }
        } else if phase.isActiveSession {
            guard shouldResume else { isAudioPausedForInterruption = true; isMuted = true; uplinkGate.setMuted(true); return }
            do { try await audioManager.activateFullDuplex(speakerEnabled: isSpeakerEnabled, onEvent: makeAudioEventSink()) }
            catch { guard isCurrent(token) else { return }; await failSession(cause: .micBusy, detail: "Audio could not resume after interruption.", token: token); return }
            guard isCurrent(token), phase.isActiveSession else { if !phase.isActiveSession { await audioManager.deactivateAndTeardown(reason: .userEnded) }; return }
            isAudioPausedForInterruption = false; await audioManager.setMuted(isMuted)
        }
    }

    public func clearTranscript() { transcriptSegments.removeAll(); workItems.removeAll() }
    public func dismissError() { guard phase == .error else { return }; errorCause = nil; errorDetail = nil; phase = .idle }

    // MARK: - Sequential Audio Event Consumer & FIFO Uplink Pump

    private func startAudioEventConsumer(for token: UInt64) -> @Sendable (LiveVoiceAudioEvent) -> Void {
        stopAudioEventConsumer()
        var cont: AsyncStream<LiveVoiceAudioEvent>.Continuation!
        let stream = AsyncStream<LiveVoiceAudioEvent> { cont = $0 }
        audioEventContinuation = cont
        audioEventTask = Task { @MainActor [weak self] in
            for await event in stream { guard let self, self.isCurrent(token) else { break }; await self.handleAudioEvent(event, token: token) }
        }
        return makeAudioEventSink()
    }

    private func makeAudioEventSink() -> @Sendable (LiveVoiceAudioEvent) -> Void {
        let gate = uplinkGate, cont = audioEventContinuation
        return { if case .capturedPcm16(let pcm, _) = $0 { gate.enqueueCapturedPcm16(pcm) } else { cont?.yield($0) } }
    }

    private func stopAudioEventConsumer() { audioEventContinuation?.finish(); audioEventContinuation = nil; audioEventTask?.cancel(); audioEventTask = nil }

    private func startUplinkPump(socket: any LiveVoiceSocketChannel, token: UInt64) {
        stopUplinkPump()
        let queue = LiveVoiceUplinkQueue(capacity: LiveVoicePcmConstants.maxUplinkQueueChunks), bridge = rustTransport
        uplinkQueue = queue; uplinkGate.setEnabled(true, queue: queue); uplinkGate.setMuted(isMuted)
        uplinkTask = Task { [weak self] in
            while !Task.isCancelled, let chunk = await queue.next() {
                if Task.isCancelled { break }
                guard (try? RustLiveVoiceV2TransportBridge.validatePcm16Uplink(chunk)) != nil else { continue }
                do {
                    try await socket.sendBinary(chunk); bridge?.recordUplinkSent(byteCount: chunk.count)
                    let dropped = queue.droppedCount
                    await MainActor.run { [weak self] in
                        guard let self, self.isCurrent(token) else { return }
                        self.sentAudioChunkCount += 1; self.sentAudioByteCount += chunk.count; self.droppedUplinkAudioChunkCount = dropped
                    }
                } catch {
                    let dropped = queue.droppedCount
                    await MainActor.run { [weak self] in guard let self, self.isCurrent(token) else { return }; self.droppedUplinkAudioChunkCount = dropped; self.scheduleUnexpectedSocketDrop(token: token) }
                    break
                }
            }
        }
    }

    private func stopUplinkPump() { uplinkGate.setEnabled(false, queue: nil); uplinkQueue?.finish(); uplinkQueue = nil; uplinkTask?.cancel(); uplinkTask = nil }
    private func tearDownTransportTasks() { reconnectTask?.cancel(); reconnectTask = nil; stopUplinkPump(); stopAudioEventConsumer(); socketTask?.cancel(); socketTask = nil; elapsedTimerTask?.cancel(); elapsedTimerTask = nil }

    // MARK: - Internal Session Transport & Frame Reduction

    private func establishSession(token: UInt64, environmentID: String, targetRef: String, offer: LiveVoiceV2Offer, model: String?, voice: String?, locale: String?, isReconnect: Bool) async {
        do {
            let started = try await client.createLiveVoiceV2Session(environmentID: environmentID, request: LiveVoiceV2StartRequest(targetRef: targetRef, media: offer, model: model, voice: voice, locale: locale))
            guard isCurrent(token) else { return }
            let socket: any LiveVoiceSocketChannel = if let socketFactory { try await socketFactory.openLiveVoiceV2Socket(environmentID: environmentID, sessionID: started.sessionID) }
            else { try await client.openLiveVoiceV2Socket(environmentID: environmentID, sessionID: started.sessionID) }
            guard isCurrent(token) else { await socket.close(reason: "superseded"); return }
            activeSession = started; binding = started.binding; activeSocket = socket
            downlinkSampleRateHz = LiveVoiceV2PcmAudioCodec.sanitizedSampleRateHz(started.media.pcmSampleRateHz ?? LiveVoicePcmConstants.defaultDownlinkSampleRateHz)
            rustTransport?.updateDownlinkSampleRateHz(downlinkSampleRateHz); rustTransport?.applySessionStarted(started)
            lastSeq = 0; needsResync = false; resyncRequestedForSeq = nil; activeOutputGeneration = nil; stoppedOutputGeneration = nil; isOutputCut = false; decidedRequestIDs.removeAll()
            if isReconnect { reconnectCount += 1 }
            phase = .listening; startElapsedTimer(for: token)
            if started.media.isPcmTransport { startUplinkPump(socket: socket, token: token) } else { stopUplinkPump() }
            startSocketPump(socket: socket, token: token)
        } catch let e as LiveVoiceV2Error { guard isCurrent(token) else { return }; await failSession(cause: mapStartError(e, isReconnect: isReconnect), detail: e.localizedDescription, token: token) }
        catch { guard isCurrent(token) else { return }; await failSession(cause: isReconnect ? .disconnected : .startFailed, detail: nil, token: token) }
    }

    private func startSocketPump(socket: any LiveVoiceSocketChannel, token: UInt64) {
        socketTask?.cancel()
        socketTask = Task { @MainActor [weak self] in
            for await event in socket.events {
                guard let self, self.isCurrent(token) else { break }
                switch event {
                case .opened: break
                case .binary(let pcm): await self.handleInboundBinaryAudio(pcm, token: token)
                case .text(let raw): await self.handleInboundTextFrame(raw, token: token)
                case .closed: self.scheduleUnexpectedSocketDrop(token: token); return
                }
            }
        }
    }

    private func handleInboundBinaryAudio(_ rawData: Data, token: UInt64) async {
        guard isCurrent(token), phase.isActiveSession else { return }
        guard let sanitized = rustTransport?.ingestDownlinkPcm16(rawData, isOutputCut: isOutputCut) else { if isOutputCut { droppedCutAudioChunkCount += 1 }; return }
        receivedAudioChunkCount += 1; receivedAudioByteCount += sanitized.count
        let lvl = LiveVoiceV2PcmAudioCodec.normalizedRmsLevel(pcm16Data: sanitized)
        if phase == .speaking || isMuted || lvl > audioLevel { audioLevel = lvl; audioLevels = VoiceInputMetering.appendNormalizedLevel(lvl, to: audioLevels) }
        await audioManager.enqueueDownlinkPcm16(sanitized, sampleRateHz: downlinkSampleRateHz)
    }

    private func handleInboundTextFrame(_ raw: String, token: UInt64) async {
        guard isCurrent(token), let curBinding = binding else { return }
        rustTransport?.ingestServerFrame(rawJSON: raw, nowMs: Int64(Date().timeIntervalSince1970 * 1_000))
        guard let frame = LiveVoiceV2Wire.decodeServerFrame(raw: raw, binding: curBinding) else { return }
        switch frame.payload {
        case .closed(let code, _, _):
            if let c = LiveVoiceErrorCause.fromV2Code(code) { await failSession(cause: c, detail: nil, token: token) } else { await endSession(reason: "host_closed_user_end") }; return
        case .error(let code, let rec, _) where !rec: await failSession(cause: LiveVoiceErrorCause.fromV2Code(code) ?? .startFailed, detail: nil, token: token); return
        default: break
        }
        guard frame.scopeRevision >= curBinding.scopeRevision else { return }
        if frame.scopeRevision > curBinding.scopeRevision { binding?.scopeRevision = frame.scopeRevision }
        if case .snapshot(let s) = frame.payload { if s.throughSeq > lastSeq || (s.throughSeq == lastSeq && (needsResync || lastSeq == 0)) { await applySnapshot(s) }; return }
        if frame.seq > lastSeq + 1 { needsResync = true; if resyncRequestedForSeq != lastSeq { resyncRequestedForSeq = lastSeq; await sendControl(.resync(afterSeq: lastSeq)) }; return }
        guard frame.seq > lastSeq, !needsResync else { return }
        lastSeq = frame.seq
        switch frame.payload {
        case .phase(let p): await applyPhasePayload(p)
        case .caption(let c): applyCaptionPayload(c)
        case .work(let w):
            if let i = workItems.firstIndex(where: { $0.jobID == w.jobID }) { if w.revision >= workItems[i].revision { workItems[i] = w } } else { workItems.append(w) }
        case .snapshot, .error, .closed: break
        }
    }

    private func applyPhasePayload(_ p: LiveVoiceV2Phase) async {
        if p.output == .playing, let gen = p.outputGeneration {
            if isOutputCut && gen == stoppedOutputGeneration { return }
            if isOutputCut { isOutputCut = false; stoppedOutputGeneration = nil }
            activeOutputGeneration = gen; phase = .speaking; return
        }
        if p.output == .cut {
            stoppedOutputGeneration = p.outputGeneration ?? activeOutputGeneration ?? stoppedOutputGeneration
            activeOutputGeneration = nil; isOutputCut = true; phase = .listening; await audioManager.cutAssistantPlayback(); return
        }
        if p.input == .speech { phase = .listening; return }
        switch p.output { case .thinking: phase = .thinking; case .playing: if !isOutputCut { phase = .speaking }; case .idle: activeOutputGeneration = nil; phase = .listening; case .cut: break }
    }

    private func applyCaptionPayload(_ c: LiveVoiceV2Caption) {
        let idx = transcriptSegments.firstIndex(where: { $0.id == c.segmentID })
        func seg(_ t: String, _ fin: Bool) -> LiveVoiceTranscriptSegment { LiveVoiceTranscriptSegment(id: c.segmentID, utteranceID: c.utteranceID, turnID: c.turnID, role: c.role, text: t, isFinal: fin, outputGeneration: c.outputGeneration, rev: c.rev) }
        switch c.op {
        case .discard: if let idx { transcriptSegments.remove(at: idx) }
        case .append:
            guard let chunk = c.text else { return }
            if let idx { guard c.rev >= transcriptSegments[idx].rev else { return }; transcriptSegments[idx].text += chunk; transcriptSegments[idx].rev = c.rev; transcriptSegments[idx].isFinal = false; if let g = c.outputGeneration { transcriptSegments[idx].outputGeneration = g } }
            else { transcriptSegments.append(seg(chunk, false)) }
        case .replace:
            guard let t = c.text else { return }
            if let idx { guard c.rev >= transcriptSegments[idx].rev else { return }; transcriptSegments[idx].text = t; transcriptSegments[idx].rev = c.rev; transcriptSegments[idx].isFinal = false }
            else { transcriptSegments.append(seg(t, false)) }
        case .final:
            if let idx { guard c.rev >= transcriptSegments[idx].rev else { return }; if let t = c.text { transcriptSegments[idx].text = t }; transcriptSegments[idx].rev = c.rev; transcriptSegments[idx].isFinal = true }
            else if let t = c.text { transcriptSegments.append(seg(t, true)) }
        case .interrupt:
            guard c.role == .assistant else { return }
            if let idx { if let t = c.text { transcriptSegments[idx].text = t }; transcriptSegments[idx].rev = max(transcriptSegments[idx].rev, c.rev); transcriptSegments[idx].isFinal = true; transcriptSegments[idx].isInterrupted = true }
            if phase == .speaking { phase = .listening }
        }
    }

    private func applySnapshot(_ s: LiveVoiceV2Snapshot) async {
        lastSeq = s.throughSeq; needsResync = false; resyncRequestedForSeq = nil; workItems = s.jobs
        transcriptSegments = (s.recentFinals + s.activeSegments).sorted { $0.firstSeq < $1.firstSeq }.map {
            let c = $0.caption
            return LiveVoiceTranscriptSegment(id: c.segmentID, utteranceID: c.utteranceID, turnID: c.turnID, role: c.role, text: c.text ?? "", isFinal: c.op == .final || c.op == .interrupt, isInterrupted: c.op == .interrupt, outputGeneration: c.outputGeneration, rev: c.rev)
        }
        if let latest = s.generations.last {
            if latest.cut { activeOutputGeneration = nil; isOutputCut = true; stoppedOutputGeneration = latest.outputGeneration; await audioManager.cutAssistantPlayback(); if phase == .speaking { phase = .listening } }
            else { activeOutputGeneration = latest.outputGeneration; if isOutputCut && latest.outputGeneration != stoppedOutputGeneration { isOutputCut = false; stoppedOutputGeneration = nil } }
        } else { activeOutputGeneration = nil }
    }

    private func scheduleUnexpectedSocketDrop(token: UInt64) {
        guard isCurrent(token), phase.isActiveSession, let dropped = activeSocket else { return }
        activeSocket = nil; stopUplinkPump(); socketTask?.cancel(); socketTask = nil; reconnectTask?.cancel()
        reconnectTask = Task { @MainActor [weak self] in await self?.completeUnexpectedSocketDrop(droppedSocket: dropped, token: token) }
    }

    private func completeUnexpectedSocketDrop(droppedSocket: any LiveVoiceSocketChannel, token: UInt64) async {
        await audioManager.cutAssistantPlayback(); await droppedSocket.close(reason: "transport_drop")
        guard !Task.isCancelled, isCurrent(token), phase.isActiveSession else { return }
        guard !hasAttemptedReconnectForSession, let target = activeTarget, let targetRef = target.targetRef, let offer = activeOffer else { await failSession(cause: .disconnected, detail: nil, token: token); return }
        hasAttemptedReconnectForSession = true; phase = .reconnecting
        if reconnectDelayNanoseconds > 0 { try? await Task.sleep(nanoseconds: reconnectDelayNanoseconds) }
        guard !Task.isCancelled, isCurrent(token), phase.isActiveSession else { return }
        await establishSession(token: token, environmentID: target.environmentID, targetRef: targetRef, offer: offer, model: activeModel, voice: activeVoice, locale: activeLocale, isReconnect: true)
    }

    private func handleAudioEvent(_ event: LiveVoiceAudioEvent, token: UInt64) async {
        guard isCurrent(token) else { return }
        switch event {
        case .inputLevel(let lvl): guard phase != .speaking else { return }; let e = isMuted ? 0 : min(1.0, max(0.0, lvl)); audioLevel = e; audioLevels = VoiceInputMetering.appendNormalizedLevel(e, to: audioLevels)
        case .capturedPcm16(let pcm, _): uplinkGate.enqueueCapturedPcm16(pcm)
        case .interruptionBegan: await handleAudioInterruption(began: true, shouldResume: false)
        case .interruptionEnded(let resume): await handleAudioInterruption(began: false, shouldResume: resume)
        case .routeChangedOldDeviceUnavailable: await setMuted(true)
        case .engineConfigurationChanged:
            guard phase.isActiveSession, !isAudioPausedForInterruption else { return }
            await audioManager.recoverFromConfigurationChange()
            guard isCurrent(token), phase.isActiveSession else { return }
            await audioManager.setMuted(isMuted)
        }
    }

    /// False when there is no socket or it refused the frame.
    @discardableResult
    private func sendControl(_ control: LiveVoiceV2ClientControl) async -> Bool {
        guard let socket = activeSocket, let curBinding = binding else { return false }
        do {
            try await socket.sendText(LiveVoiceV2Wire.encodeClientControl(binding: curBinding, control: control, clientEventID: UUID().uuidString))
            return true
        } catch {
            return false
        }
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
        operationToken &+= 1; let failedToken = operationToken; tearDownTransportTasks()
        let curSocket = activeSocket; activeSocket = nil; binding = nil; activeSession = nil; audioLevel = 0; isAudioPausedForInterruption = false
        transitionToError(cause, detail: detail)
        if let curSocket { await curSocket.close(reason: cause.rawValue) }
        guard isCurrent(failedToken) else { return }
        await audioManager.deactivateAndTeardown(reason: .sessionFailed)
    }

    private func transitionToError(_ cause: LiveVoiceErrorCause, detail: String?) { errorCause = cause; errorDetail = detail; phase = .error }

    private func mapStartError(_ error: LiveVoiceV2Error, isReconnect: Bool) -> LiveVoiceErrorCause {
        if isReconnect { return .disconnected }
        switch error {
        case .environmentOffline: return .hostOffline; case .permissionDenied: return .notAllowed; case .transportUnavailable: return .setupNeeded
        case .serverError(let code, _): return LiveVoiceV2Code(rawValue: code).flatMap(LiveVoiceErrorCause.fromV2Code) ?? .startFailed
        case .invalidTargetRef, .invalidSessionID, .invalidPayload, .unsafeAuthPolicy: return .startFailed
        }
    }

    private func isCurrent(_ token: UInt64) -> Bool { operationToken == token }
}
