import Foundation

/// What a call is built from besides its computer, its audio and its microphone permission. Tests replace these.
struct LiveVoiceCallParts {
    /// Nil when this device cannot make WebRTC calls.
    var makeRtcPeer: @MainActor (_ forwardsProviderEvents: Bool) -> (any LiveVoiceRtcPeer)? = {
        LiveVoiceRtcWebPeer.platformDefault(forwardsProviderEvents: $0)
    }
    /// Where a call over local speech sends what it heard. Nil uses the client's chats.
    var chatTurns: (any LiveVoiceChatTurning)?
    var replySpeaker: (any LiveVoiceReplySpeaking)?
    var screenAwake: VoiceScreenAwake?
}

// MARK: - GPT Live over WebRTC (codex_webrtc, openai_webrtc)

extension LiveVoiceV2SessionController {
    /// ChatGPT sign-in first, then an OpenAI key, as the web app picks them (liveVoiceCapabilities.ts), then Gemini and Grok.
    /// Local speech comes last. Nil when the computer offers only connections this device cannot make.
    nonisolated static func preferredOffer(for capabilities: LiveVoiceV2Capabilities?, hasWebRTC: Bool) -> LiveVoiceV2Offer? {
        if hasWebRTC, let capabilities {
            // The peer writes the real offer when the connection opens.
            if capabilities.supportsTransport(.codexWebrtc) { return .codexWebrtc(offer: "") }
            if capabilities.supportsTransport(.openaiWebrtc) { return .openaiWebrtc(offer: "") }
        }
        return capabilities?.needsWebRTC == true ? nil : preferredPcmOffer(for: capabilities)
    }

    /// A new peer with a new offer, for the start and for every reconnect.
    func openRtc(_ transport: LiveVoiceV2Transport, token: UInt64) async throws -> LiveVoiceV2Offer {
        stopRtc()
        guard let peer = parts.makeRtcPeer(transport == .openaiWebrtc) else { throw LiveVoiceRtcFailure.unsupported }
        let call = LiveVoiceRtcCall(peer: peer, transport: transport)
        rtc = call
        let sdp = try await call.open()
        guard isCurrent(token), rtc === call else {
            call.stop()
            throw CancellationError()
        }
        return transport == .openaiWebrtc ? .openaiWebrtc(offer: sdp) : .codexWebrtc(offer: sdp)
    }

    /// The computer's socket is open, so nothing the provider says from here on is lost.
    func connectRtc(_ started: LiveVoiceV2Started, token: UInt64, isReconnect: Bool) throws {
        guard let call = rtc, let answer = started.media.answer(for: call.transport) else {
            throw LiveVoiceV2Error.invalidPayload("Invalid Live Voice v2 session start payload.")
        }
        if call.transport == .openaiWebrtc, let target = activeTarget, let targetRef = target.targetRef {
            call.channel = LiveVoiceOpenAIChannel(
                targetRef: targetRef, isBot: target.botID != nil, canPropose: !started.acceptedFeatures.workScopes.isEmpty
            )
        }
        rtcTask = Task { @MainActor [weak self] in
            for await event in call.events {
                guard let self, self.isCurrent(token), self.rtc === call else { break }
                await self.handleRtc(event, call: call, token: token, isReconnect: isReconnect)
            }
        }
        rtcDeadline = Task { @MainActor [weak self] in
            guard (try? await Task.sleep(for: .seconds(20))) != nil, !call.isConnected else { return }
            await self?.failSession(cause: isReconnect ? .disconnected : .startFailed, detail: nil, token: token)
        }
        call.send(LiveVoiceRtcCommand(answer: answer, mute: isMicrophoneClosed, speaker: !isReplySilenced))
    }

    func stopRtc() {
        rtcDeadline?.cancel()
        rtcDeadline = nil
        rtcTask?.cancel()
        rtcTask = nil
        rtc?.stop()
        rtc = nil
    }

    private func handleRtc(_ event: LiveVoiceRtcEvent, call: LiveVoiceRtcCall, token: UInt64, isReconnect: Bool) async {
        switch event {
        case .connected:
            guard !call.isConnected else { return }
            call.isConnected = true
            rtcDeadline?.cancel()
            phase = .listening
            startElapsedTimer(for: token)
        case .level(let level):
            audioLevel = isMicrophoneClosed ? 0 : level
            audioLevels = VoiceInputMetering.appendNormalizedLevel(audioLevel, to: audioLevels)
        case .failed(let cause):
            // A connection that worked and went away gets one new try. A microphone the system took is final.
            if call.isConnected, cause == nil { return scheduleUnexpectedSocketDrop(token: token) }
            await failSession(cause: cause ?? (isReconnect ? .disconnected : .startFailed), detail: nil, token: token)
        case .channelOpen:
            if let actions = call.channel?.opened() { await perform(actions, on: call) }
        case .provider(let raw):
            if let actions = call.channel?.receive(raw) { await perform(actions, on: call) }
        case .offer, .unsupported: break
        }
    }

    /// In order, one at a time: the order in which events reach the computer is the order of the conversation.
    func perform(_ actions: [LiveVoiceOpenAIChannel.Action], on call: LiveVoiceRtcCall) async {
        for action in actions {
            guard rtc === call else { return }
            switch action {
            case .report(let event): await sendControl(.providerEvent(event))
            case .propose(let callID, let event):
                let arrived = await sendControl(.providerEvent(event))
                await perform(LiveVoiceOpenAIChannel.proposalOutput(callID: callID, arrived: arrived), on: call)
            case .send(let json): call.send(LiveVoiceRtcCommand(channel: json))
            case .replyStarted:
                // The sound of the new reply starts before its first words reach the computer.
                call.setCut(false)
                if phase == .listening { phase = .thinking }
            case .replyEnded: if phase == .thinking { phase = .listening }
            case .endCall: await endSession(reason: "user_end")
            }
        }
    }

    // MARK: - The microphone and the locked phone

    /// Muted by the person, by a locked phone, or while the phone reads an answer aloud and would hear itself.
    var isMicrophoneClosed: Bool { isMuted || isInBackground || isAnswering }

    func applyMicrophone() async {
        let isClosed = isMicrophoneClosed
        uplinkGate.setMuted(isClosed)
        if isClosed { audioLevel = 0 }
        rtc?.send(LiveVoiceRtcCommand(mute: isClosed))
        rustTransport?.setMuted(isClosed)
        await audioManager.setMuted(isClosed)
    }

    /// Locking the phone or leaving the app closes the microphone and keeps the call (RN liveConversation.ts).
    public func handleBackgroundTransition() async {
        guard phase.isActiveSession else {
            rustTransport?.endSession(reason: "background")
            await audioManager.deactivateAndTeardown(reason: .enteredBackground)
            return
        }
        isInBackground = true
        await applyMicrophone()
    }

    /// The microphone returns to what the person chose. A connection lost meanwhile is made again.
    public func handleForegroundTransition() async {
        guard isInBackground else { return }
        isInBackground = false
        hasAttemptedReconnectForSession = false
        await applyMicrophone()
        guard waitsForForeground else { return }
        waitsForForeground = false
        let token = operationToken
        reconnectTask = Task { @MainActor [weak self] in await self?.reconnect(token: token) }
    }

    /// The call goes on without the sound of its replies. Captions stay.
    public func toggleReplySilence() async {
        isReplySilenced.toggle()
        rtc?.send(LiveVoiceRtcCommand(speaker: !isReplySilenced))
        guard isReplySilenced else { return }
        replySpeaker.stop()
        if rtc == nil { await audioManager.cutAssistantPlayback() }
    }
}

// MARK: - Local speech: the chat answers

extension LiveVoiceV2SessionController {
    static let replyPrefix = "reply:"

    /// The computer only writes down local speech. Each finished sentence goes to the chat like a typed message, and the phone
    /// speaks the answer (RN liveConversation.ts).
    func answerIfLocalSpeech(_ caption: LiveVoiceV2Caption) {
        guard case .localStt = activeSession?.media, let chatTurns, caption.role == .user, caption.op == .final, let sessionID = binding?.sessionID,
              let said = caption.text?.trimmingCharacters(in: .whitespacesAndNewlines), !said.isEmpty,
              answeredSegments.insert(sessionID + "/" + caption.segmentID).inserted else { return }
        unanswered.append((caption.segmentID, said))
        guard answerTask == nil else { return }
        let token = operationToken
        answerTask = Task { @MainActor [weak self] in
            while let self, self.isCurrent(token), !self.unanswered.isEmpty {
                let next = self.unanswered.removeFirst()
                await self.answer(next.text, segmentID: next.segmentID, with: chatTurns, token: token)
            }
            if let self, self.isCurrent(token) { self.answerTask = nil }
        }
    }

    private func answer(_ said: String, segmentID: String, with chatTurns: any LiveVoiceChatTurning, token: UInt64) async {
        guard let target = activeTarget else { return }
        isAnswering = true
        phase = .thinking
        await applyMicrophone()
        do {
            let reply = try await chatTurns.reply(to: said, in: target) { [weak self] soFar in
                guard let self, self.isCurrent(token) else { return }
                self.showReply(soFar, to: segmentID, isFinal: false)
            }
            guard isCurrent(token) else { return }
            if let reply {
                showReply(reply, to: segmentID, isFinal: true)
                let spoken = String(ThreadReadAloud.spokenText(reply).prefix(3_500))
                if !isReplySilenced, !spoken.isEmpty {
                    phase = .speaking
                    await replySpeaker.speak(spoken)
                }
            }
        } catch {
            guard !(error is CancellationError), isCurrent(token) else { return }
            let isOffline = if case GoatCoreError.environmentOffline = error { true } else { error as? LiveVoiceV2Error == .environmentOffline }
            await failSession(cause: isOffline ? .hostOffline : .disconnected, detail: error.localizedDescription, token: token)
            return
        }
        guard isCurrent(token) else { return }
        isAnswering = false
        if phase == .thinking || phase == .speaking { phase = .listening }
        await applyMicrophone()
    }

    private func showReply(_ text: String, to segmentID: String, isFinal: Bool) {
        let id = Self.replyPrefix + segmentID
        if let index = transcriptSegments.firstIndex(where: { $0.id == id }) {
            transcriptSegments[index].text = text
            transcriptSegments[index].isFinal = isFinal
            return
        }
        let line = LiveVoiceTranscriptSegment(id: id, utteranceID: id, turnID: id, role: .assistant, text: text, isFinal: isFinal)
        if let question = transcriptSegments.firstIndex(where: { $0.id == segmentID }) {
            transcriptSegments.insert(line, at: question + 1)
        } else {
            transcriptSegments.append(line)
        }
    }

    /// A snapshot knows the computer's own words only. The answers go back under the sentences they belong to.
    func keepingReplies(in snapshot: [LiveVoiceTranscriptSegment]) -> [LiveVoiceTranscriptSegment] {
        let replies = Dictionary(
            transcriptSegments.filter { $0.id.hasPrefix(Self.replyPrefix) }.map { ($0.id, $0) }, uniquingKeysWith: { first, _ in first }
        )
        return snapshot.flatMap { line in [line] + (replies[Self.replyPrefix + line.id].map { [$0] } ?? []) }
    }
}
