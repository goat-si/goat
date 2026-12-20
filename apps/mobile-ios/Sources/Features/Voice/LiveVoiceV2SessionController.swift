import Foundation
import Observation

/// `@Observable` full-duplex Live Voice v2 session coordinator matching RN `liveV2.ts`,
/// `liveConversation.ts`, and `liveRtc.ts`.
///
/// Guarantees:
/// - Explicit 7-state lifecycle: `idle`, `connecting`, `listening`, `thinking`, `speaking`,
///   `reconnecting`, `error`.
/// - Monotonic operation tokens prevent stale sockets or late callbacks from corrupting a
///   replacement session.
/// - Sequence-gap detection triggers one `resync(afterSeq:)` control per gap and recovers cleanly
///   from a server `snapshot`.
/// - Barge-in cuts active assistant output immediately, mutes late frames for the stopped output
///   generation, and dispatches WS `interrupt` (+ optional HTTP barge-in).
/// - Clean, idempotent audio teardown on background transitions, system audio interruptions,
///   socket close, or explicit session end.
@Observable
@MainActor
public final class LiveVoiceV2SessionController {
    private let client: any GoatCoreLiveVoiceProviding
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

    private var operationToken: UInt64 = 0
    private var activeOffer: LiveVoiceV2Offer?
    private var activeModel: String?
    private var activeVoice: String?
    private var activeLocale: String?
    private var binding: LiveVoiceV2Binding?
    private var activeSocket: (any LiveVoiceSocketChannel)?
    private var socketTask: Task<Void, Never>?
    private var elapsedTimerTask: Task<Void, Never>?
    private var activeOutputGeneration: String?
    private var stoppedOutputGeneration: String?
    private var resyncRequestedForSeq: UInt32?
    private var decidedRequestIDs: Set<String> = []
    private var hasAttemptedReconnectForSession = false
    private var v1SessionID: String?
    private var v1TurnID: UInt64 = 0

    public init(
        client: any GoatCoreLiveVoiceProviding,
        audioManager: any LiveVoiceAudioSessionManaging = AVFoundationLiveVoiceAudioManager(),
        permissionAuthorizer: any VoicePermissionAuthorizing = SystemVoicePermissionAuthorizer(),
        reconnectDelayNanoseconds: UInt64 = 400_000_000
    ) {
        self.client = client
        self.audioManager = audioManager
        self.permissionAuthorizer = permissionAuthorizer
        self.reconnectDelayNanoseconds = reconnectDelayNanoseconds
    }

    /// Latest live caption text (preferring active streaming segment, else most recent final).
    public var activeCaptionText: String? {
        if let streaming = transcriptSegments.last(where: { !$0.isFinal && !$0.text.isEmpty }) {
            return streaming.text
        }
        return transcriptSegments.last(where: { !$0.text.isEmpty })?.text
    }

    public var canBargeIn: Bool {
        phase == .speaking || activeOutputGeneration != nil
    }

    public var pendingApprovalCount: Int {
        workItems.filter {
            $0.state == .needsConfirmation
                && ($0.requestID.map { !decidedRequestIDs.contains($0) } ?? false)
        }.count
    }

    // MARK: - Capabilities Discovery

    @discardableResult
    public func discoverCapabilities(environmentID: String) async throws -> LiveVoiceV2Capabilities {
        let caps = try await client.fetchLiveVoiceV2Capabilities(environmentID: environmentID)
        capabilities = caps
        return caps
    }

    // MARK: - Session Lifecycle

    public func startSession(
        target: LiveVoiceV2Target,
        offer: LiveVoiceV2Offer,
        model: String? = nil,
        voice: String? = nil,
        locale: String? = Locale.current.identifier
    ) async {
        guard let targetRef = target.targetRef else {
            transitionToError(.startFailed, detail: LiveVoiceV2Error.invalidTargetRef.localizedDescription)
            return
        }

        // Tear down any previous session cleanly before starting a fresh one.
        if phase.isActiveSession {
            await endSession(reason: "replaced_by_new_session")
        }

        operationToken &+= 1
        let token = operationToken
        activeTarget = target
        activeOffer = offer
        activeModel = model
        activeVoice = voice
        activeLocale = locale
        errorCause = nil
        errorDetail = nil
        isMuted = false
        isOutputCut = false
        needsResync = false
        lastSeq = 0
        resyncRequestedForSeq = nil
        activeOutputGeneration = nil
        stoppedOutputGeneration = nil
        decidedRequestIDs.removeAll()
        hasAttemptedReconnectForSession = false
        elapsedSeconds = 0
        audioLevel = 0
        audioLevels = Array(repeating: 0, count: VoiceInputMetering.waveformSampleCount)
        phase = .connecting

        let permission = await permissionAuthorizer.requestMicrophonePermission()
        guard isCurrent(token) else { return }
        guard permission.granted else {
            transitionToError(.micDenied, detail: permission.reason)
            return
        }

        do {
            try await audioManager.activateFullDuplex(speakerEnabled: isSpeakerEnabled) { [weak self] event in
                Task { @MainActor [weak self] in
                    await self?.handleAudioEvent(event, token: token)
                }
            }
            guard isCurrent(token) else {
                await audioManager.deactivateAndTeardown(reason: .userEnded)
                return
            }
        } catch {
            guard isCurrent(token) else { return }
            transitionToError(.micBusy, detail: "Could not activate full-duplex audio.")
            return
        }

        await establishSession(
            token: token,
            environmentID: target.environmentID,
            targetRef: targetRef,
            offer: offer,
            model: model,
            voice: voice,
            locale: locale,
            isReconnect: false
        )
    }

    /// Cuts active assistant audio immediately, sends WS `interrupt`, and invokes HTTP barge-in
    /// when a v1 realtime session ID is attached.
    public func bargeIn(reason: String = "user_barge_in") async {
        guard phase.isActiveSession else { return }

        let targetGeneration = activeOutputGeneration
        isOutputCut = true
        if let targetGeneration {
            stoppedOutputGeneration = targetGeneration
        }
        await audioManager.cutAssistantPlayback()

        if phase == .speaking {
            phase = .listening
        }

        if let targetGeneration {
            await sendControl(.interrupt(outputGeneration: targetGeneration))
        }
        if let v1ID = v1SessionID, let envID = activeTarget?.environmentID {
            let req = LiveVoiceBargeInRequest(expectedTurnID: v1TurnID > 0 ? v1TurnID : nil, reason: reason)
            if let resp = try? await client.bargeInLiveVoiceSession(environmentID: envID, sessionID: v1ID, request: req) {
                v1TurnID = resp.activeTurnID
            }
        }
    }

    public func toggleMute() async {
        await setMuted(!isMuted)
    }

    public func setMuted(_ muted: Bool) async {
        isMuted = muted
        if muted {
            audioLevel = 0
        }
        await audioManager.setMuted(muted)
    }

    public func toggleSpeaker() async {
        await setSpeakerEnabled(!isSpeakerEnabled)
    }

    public func setSpeakerEnabled(_ enabled: Bool) async {
        isSpeakerEnabled = enabled
        await audioManager.setSpeakerEnabled(enabled)
    }

    @discardableResult
    public func sendTypedInput(_ text: String) async -> Bool {
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard phase.isActiveSession,
              !trimmed.isEmpty,
              activeSession?.acceptedFeatures.canType == true
        else {
            return false
        }
        await sendControl(.typedInput(text: String(trimmed.prefix(4000))))
        return true
    }

    public func decideWork(requestID: String, approve: Bool) async {
        guard phase.isActiveSession, !decidedRequestIDs.contains(requestID) else { return }
        guard workItems.contains(where: { $0.requestID == requestID && $0.state == .needsConfirmation }) else {
            return
        }
        decidedRequestIDs.insert(requestID)
        await sendControl(.decide(requestID: requestID, approve: approve))
    }

    public func cancelWork(jobID: String) async {
        guard phase.isActiveSession else { return }
        await sendControl(.cancelJob(jobID: jobID))
    }

    /// Cleanly stops the active session, sends WS `stop` (and v1 HTTP stop if attached), closes
    /// the socket, and tears down the audio session.
    public func endSession(reason: String = "user_end") async {
        let currentSocket = activeSocket
        let currentBinding = binding
        let currentV1ID = v1SessionID
        let currentEnvID = activeTarget?.environmentID

        operationToken &+= 1
        socketTask?.cancel()
        socketTask = nil
        elapsedTimerTask?.cancel()
        elapsedTimerTask = nil

        activeSocket = nil
        binding = nil
        activeSession = nil
        v1SessionID = nil
        activeOutputGeneration = nil
        stoppedOutputGeneration = nil
        isOutputCut = false
        needsResync = false
        resyncRequestedForSeq = nil
        audioLevel = 0
        phase = .idle

        if let currentSocket, let currentBinding {
            let stopFrame = LiveVoiceV2Wire.encodeClientControl(
                binding: currentBinding,
                control: .stop,
                clientEventID: UUID().uuidString
            )
            try? await currentSocket.sendText(stopFrame)
            await currentSocket.close(reason: reason)
        }
        if let currentV1ID, let currentEnvID {
            try? await client.stopLiveVoiceSession(environmentID: currentEnvID, sessionID: currentV1ID)
        }

        let teardownReason: LiveVoiceAudioTeardownReason = reason == "background" ? .enteredBackground : .userEnded
        await audioManager.deactivateAndTeardown(reason: teardownReason)
    }

    /// Guaranteed clean audio teardown when the app moves into the background.
    public func handleBackgroundTransition() async {
        guard phase.isActiveSession else {
            await audioManager.deactivateAndTeardown(reason: .enteredBackground)
            return
        }
        await endSession(reason: "background")
    }

    /// Cleanly handles system audio interruptions (phone call, Siri, alarm) without leaving a
    /// dangling audio session or losing the `.interruptionEnded` observer.
    public func handleAudioInterruption(began: Bool, shouldResume: Bool) async {
        if began {
            isMuted = true
            audioLevel = 0
            if phase == .speaking {
                await audioManager.cutAssistantPlayback()
                phase = .listening
            }
            if phase.isActiveSession {
                await audioManager.pauseForInterruption()
            } else {
                await audioManager.deactivateAndTeardown(reason: .audioInterruption)
            }
        } else if shouldResume, phase.isActiveSession {
            let token = operationToken
            do {
                try await audioManager.activateFullDuplex(speakerEnabled: isSpeakerEnabled) { [weak self] event in
                    Task { @MainActor [weak self] in
                        await self?.handleAudioEvent(event, token: token)
                    }
                }
            } catch {
                return
            }
            guard isCurrent(token), phase.isActiveSession else {
                await audioManager.deactivateAndTeardown(reason: .userEnded)
                return
            }
            await audioManager.setMuted(isMuted)
        }
    }

    public func clearTranscript() {
        transcriptSegments.removeAll()
        workItems.removeAll()
    }

    public func dismissError() {
        guard phase == .error else { return }
        errorCause = nil
        errorDetail = nil
        phase = .idle
    }

    // MARK: - Internal Session Transport & Frame Reduction

    private func establishSession(
        token: UInt64,
        environmentID: String,
        targetRef: String,
        offer: LiveVoiceV2Offer,
        model: String?,
        voice: String?,
        locale: String?,
        isReconnect: Bool
    ) async {
        let request = LiveVoiceV2StartRequest(
            targetRef: targetRef,
            media: offer,
            model: model,
            voice: voice,
            locale: locale
        )
        do {
            let started = try await client.createLiveVoiceV2Session(environmentID: environmentID, request: request)
            guard isCurrent(token) else { return }

            let socket = try await client.openLiveVoiceV2Socket(
                environmentID: environmentID,
                sessionID: started.sessionID
            )
            guard isCurrent(token) else {
                await socket.close(reason: "superseded")
                return
            }

            activeSession = started
            binding = started.binding
            activeSocket = socket
            lastSeq = 0
            needsResync = false
            resyncRequestedForSeq = nil
            // Reset per-epoch output cut and approval state so reconnects never bleed old generation IDs.
            activeOutputGeneration = nil
            stoppedOutputGeneration = nil
            isOutputCut = false
            decidedRequestIDs.removeAll()
            if isReconnect {
                reconnectCount += 1
            }
            phase = .listening
            startElapsedTimer(for: token)
            startSocketPump(socket: socket, token: token)
        } catch let liveError as LiveVoiceV2Error {
            guard isCurrent(token) else { return }
            let mapped = mapStartError(liveError, isReconnect: isReconnect)
            await failSession(cause: mapped, detail: liveError.localizedDescription, token: token)
        } catch {
            guard isCurrent(token) else { return }
            let cause: LiveVoiceErrorCause = isReconnect ? .disconnected : .startFailed
            await failSession(cause: cause, detail: nil, token: token)
        }
    }

    private func startSocketPump(socket: any LiveVoiceSocketChannel, token: UInt64) {
        socketTask?.cancel()
        socketTask = Task { @MainActor [weak self] in
            for await event in socket.events {
                guard let self, self.isCurrent(token) else { break }
                switch event {
                case .opened:
                    break
                case .text(let raw):
                    await self.handleInboundTextFrame(raw, token: token)
                case .binary:
                    // PCM audio frames handled by native playback bridge when audio transport is active.
                    break
                case .closed(_, _):
                    await self.handleUnexpectedSocketDrop(token: token)
                    return
                }
            }
        }
    }

    private func handleInboundTextFrame(_ raw: String, token: UInt64) async {
        guard isCurrent(token), let currentBinding = binding else { return }
        guard let frame = LiveVoiceV2Wire.decodeServerFrame(raw: raw, binding: currentBinding) else {
            return
        }

        // Terminal frames always apply regardless of sequence gap or scope revision.
        switch frame.payload {
        case .closed(let code, _, _):
            if let cause = LiveVoiceErrorCause.fromV2Code(code) {
                await failSession(cause: cause, detail: nil, token: token)
            } else {
                await endSession(reason: "host_closed_user_end")
            }
            return
        case .error(let code, let recoverable, _):
            if !recoverable {
                let cause = LiveVoiceErrorCause.fromV2Code(code) ?? .startFailed
                await failSession(cause: cause, detail: nil, token: token)
                return
            }
        default:
            break
        }

        // Drop non-terminal frames from older scope revisions (matching RN liveV2.ts).
        guard frame.scopeRevision >= currentBinding.scopeRevision else {
            return
        }
        if frame.scopeRevision > currentBinding.scopeRevision {
            binding?.scopeRevision = frame.scopeRevision
        }

        // Snapshot recovers from any sequence gap.
        if case .snapshot(let snapshot) = frame.payload {
            let recovering = needsResync || lastSeq == 0
            guard snapshot.throughSeq > lastSeq || (snapshot.throughSeq == lastSeq && recovering) else {
                return
            }
            applySnapshot(snapshot)
            return
        }

        // Sequence gap detection (including gaps from initial seq 0): trigger one resync per gap.
        if frame.seq > lastSeq + 1 {
            needsResync = true
            if resyncRequestedForSeq != lastSeq {
                resyncRequestedForSeq = lastSeq
                await sendControl(.resync(afterSeq: lastSeq))
            }
            return
        }

        // Ignore duplicate or older frames once aligned.
        guard frame.seq > lastSeq else { return }
        guard !needsResync else { return }
        lastSeq = frame.seq

        switch frame.payload {
        case .phase(let phasePayload):
            applyPhasePayload(phasePayload)
        case .caption(let captionPayload):
            applyCaptionPayload(captionPayload)
        case .work(let workPayload):
            applyWorkPayload(workPayload)
        case .snapshot, .error, .closed:
            break
        }
    }

    private func applyPhasePayload(_ payload: LiveVoiceV2Phase) {
        if payload.output == .playing, let nextGen = payload.outputGeneration {
            if isOutputCut && nextGen == stoppedOutputGeneration {
                // Keep cut gate active for the stopped generation; do not transition back to speaking.
                return
            }
            if isOutputCut && nextGen != stoppedOutputGeneration {
                isOutputCut = false
                stoppedOutputGeneration = nil
            }
            activeOutputGeneration = nextGen
            phase = .speaking
            return
        }

        if payload.input == .speech {
            phase = .listening
            return
        }

        switch payload.output {
        case .thinking:
            phase = .thinking
        case .playing:
            // When outputGeneration is nil while output is cut, keep cut gate active.
            if isOutputCut {
                return
            }
            phase = .speaking
        case .cut:
            stoppedOutputGeneration = payload.outputGeneration ?? activeOutputGeneration ?? stoppedOutputGeneration
            activeOutputGeneration = nil
            isOutputCut = true
            phase = .listening
        case .idle:
            activeOutputGeneration = nil
            phase = .listening
        }
    }

    private func applyCaptionPayload(_ caption: LiveVoiceV2Caption) {
        let index = transcriptSegments.firstIndex(where: { $0.id == caption.segmentID })

        switch caption.op {
        case .discard:
            if let index {
                transcriptSegments.remove(at: index)
            }
        case .append:
            guard let chunk = caption.text else { return }
            if let index {
                guard caption.rev >= transcriptSegments[index].rev else { return }
                transcriptSegments[index].text += chunk
                transcriptSegments[index].rev = caption.rev
                transcriptSegments[index].isFinal = false
                if let gen = caption.outputGeneration {
                    transcriptSegments[index].outputGeneration = gen
                }
            } else {
                transcriptSegments.append(LiveVoiceTranscriptSegment(
                    id: caption.segmentID,
                    utteranceID: caption.utteranceID,
                    turnID: caption.turnID,
                    role: caption.role,
                    text: chunk,
                    isFinal: false,
                    outputGeneration: caption.outputGeneration,
                    rev: caption.rev
                ))
            }
        case .replace:
            guard let fullText = caption.text else { return }
            if let index {
                guard caption.rev >= transcriptSegments[index].rev else { return }
                transcriptSegments[index].text = fullText
                transcriptSegments[index].rev = caption.rev
                transcriptSegments[index].isFinal = false
            } else {
                transcriptSegments.append(LiveVoiceTranscriptSegment(
                    id: caption.segmentID,
                    utteranceID: caption.utteranceID,
                    turnID: caption.turnID,
                    role: caption.role,
                    text: fullText,
                    isFinal: false,
                    outputGeneration: caption.outputGeneration,
                    rev: caption.rev
                ))
            }
        case .final:
            if let index {
                guard caption.rev >= transcriptSegments[index].rev else { return }
                if let text = caption.text {
                    transcriptSegments[index].text = text
                }
                transcriptSegments[index].rev = caption.rev
                transcriptSegments[index].isFinal = true
            } else if let text = caption.text {
                transcriptSegments.append(LiveVoiceTranscriptSegment(
                    id: caption.segmentID,
                    utteranceID: caption.utteranceID,
                    turnID: caption.turnID,
                    role: caption.role,
                    text: text,
                    isFinal: true,
                    outputGeneration: caption.outputGeneration,
                    rev: caption.rev
                ))
            }
        case .interrupt:
            guard caption.role == .assistant else { return }
            if let index {
                if let text = caption.text {
                    transcriptSegments[index].text = text
                }
                transcriptSegments[index].rev = max(transcriptSegments[index].rev, caption.rev)
                transcriptSegments[index].isFinal = true
                transcriptSegments[index].isInterrupted = true
            }
            if phase == .speaking {
                phase = .listening
            }
        }
    }

    private func applyWorkPayload(_ work: LiveVoiceV2Work) {
        if let idx = workItems.firstIndex(where: { $0.jobID == work.jobID }) {
            if work.revision >= workItems[idx].revision {
                workItems[idx] = work
            }
        } else {
            workItems.append(work)
        }
    }

    private func applySnapshot(_ snapshot: LiveVoiceV2Snapshot) {
        lastSeq = snapshot.throughSeq
        needsResync = false
        resyncRequestedForSeq = nil

        let combined = (snapshot.recentFinals + snapshot.activeSegments)
            .sorted { $0.firstSeq < $1.firstSeq }
        transcriptSegments = combined.map { seg in
            let c = seg.caption
            return LiveVoiceTranscriptSegment(
                id: c.segmentID,
                utteranceID: c.utteranceID,
                turnID: c.turnID,
                role: c.role,
                text: c.text ?? "",
                isFinal: c.op == .final || c.op == .interrupt,
                isInterrupted: c.op == .interrupt,
                outputGeneration: c.outputGeneration,
                rev: c.rev
            )
        }
        workItems = snapshot.jobs

        if let latestGen = snapshot.generations.last {
            if latestGen.cut {
                activeOutputGeneration = nil
                isOutputCut = true
                stoppedOutputGeneration = latestGen.outputGeneration
                if phase == .speaking {
                    phase = .listening
                }
            } else {
                activeOutputGeneration = latestGen.outputGeneration
                if isOutputCut && latestGen.outputGeneration != stoppedOutputGeneration {
                    isOutputCut = false
                    stoppedOutputGeneration = nil
                }
            }
        } else {
            activeOutputGeneration = nil
        }
    }

    private func handleUnexpectedSocketDrop(token: UInt64) async {
        guard isCurrent(token), phase.isActiveSession else { return }
        activeSocket = nil
        socketTask?.cancel()
        socketTask = nil

        // Single bounded reconnect attempt on an established session (matching RN `mayReconnect`).
        guard !hasAttemptedReconnectForSession,
              let target = activeTarget,
              let targetRef = target.targetRef,
              let offer = activeOffer
        else {
            await failSession(cause: .disconnected, detail: nil, token: token)
            return
        }

        hasAttemptedReconnectForSession = true
        phase = .reconnecting
        if reconnectDelayNanoseconds > 0 {
            try? await Task.sleep(nanoseconds: reconnectDelayNanoseconds)
        }
        guard isCurrent(token) else { return }

        await establishSession(
            token: token,
            environmentID: target.environmentID,
            targetRef: targetRef,
            offer: offer,
            model: activeModel,
            voice: activeVoice,
            locale: activeLocale,
            isReconnect: true
        )
    }

    private func handleAudioEvent(_ event: LiveVoiceAudioEvent, token: UInt64) async {
        guard isCurrent(token) else { return }
        switch event {
        case .inputLevel(let level):
            let effective = isMuted ? 0 : min(1.0, max(0.0, level))
            audioLevel = effective
            audioLevels = VoiceInputMetering.appendNormalizedLevel(effective, to: audioLevels)
        case .interruptionBegan:
            await handleAudioInterruption(began: true, shouldResume: false)
        case .interruptionEnded(let shouldResume):
            await handleAudioInterruption(began: false, shouldResume: shouldResume)
        case .routeChangedOldDeviceUnavailable:
            await setMuted(true)
        }
    }

    private func sendControl(_ control: LiveVoiceV2ClientControl) async {
        guard let socket = activeSocket, let currentBinding = binding else { return }
        let encoded = LiveVoiceV2Wire.encodeClientControl(
            binding: currentBinding,
            control: control,
            clientEventID: UUID().uuidString
        )
        try? await socket.sendText(encoded)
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
        socketTask?.cancel()
        socketTask = nil
        elapsedTimerTask?.cancel()
        elapsedTimerTask = nil
        if let socket = activeSocket {
            activeSocket = nil
            await socket.close(reason: cause.rawValue)
        }
        binding = nil
        activeSession = nil
        audioLevel = 0
        await audioManager.deactivateAndTeardown(reason: .sessionFailed)
        transitionToError(cause, detail: detail)
    }

    private func transitionToError(_ cause: LiveVoiceErrorCause, detail: String?) {
        errorCause = cause
        errorDetail = detail
        phase = .error
    }

    private func mapStartError(_ error: LiveVoiceV2Error, isReconnect: Bool) -> LiveVoiceErrorCause {
        if isReconnect {
            return .disconnected
        }
        switch error {
        case .environmentOffline: return .hostOffline
        case .permissionDenied: return .notAllowed
        case .transportUnavailable: return .setupNeeded
        case .serverError(let code, _):
            if let v2Code = LiveVoiceV2Code(rawValue: code),
               let cause = LiveVoiceErrorCause.fromV2Code(v2Code) {
                return cause
            }
            return .startFailed
        case .invalidTargetRef, .invalidSessionID, .invalidPayload, .unsafeAuthPolicy:
            return .startFailed
        }
    }

    private func isCurrent(_ token: UInt64) -> Bool {
        operationToken == token
    }
}
