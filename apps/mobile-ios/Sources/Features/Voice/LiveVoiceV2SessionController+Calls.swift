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
    /// The voice service the person picked. Nil follows the usual order.
    var chosenTransport: @MainActor () -> LiveVoiceV2Transport? = { LiveVoiceCallServiceStore.shared.service.transport }
}

// MARK: - GPT Live over WebRTC (codex_webrtc, openai_webrtc)

extension LiveVoiceV2SessionController {
    /// The service the person picked, where the computer offers it. Otherwise ChatGPT sign-in first, then an OpenAI key, as the web app picks them (liveVoiceCapabilities.ts), then Gemini and Grok.
    /// Local speech comes last. Nil when the computer offers only connections this device cannot make.
    nonisolated static func preferredOffer(
        for capabilities: LiveVoiceV2Capabilities?, hasWebRTC: Bool, chosen: LiveVoiceV2Transport? = nil
    ) -> LiveVoiceV2Offer? {
        if let chosen, let capabilities, capabilities.supportsTransport(chosen), hasWebRTC || !chosen.isWebRTC {
            switch chosen {
            case .codexWebrtc: return .codexWebrtc(offer: "")
            case .openaiWebrtc: return .openaiWebrtc(offer: "")
            case .geminiPcm, .xaiPcm, .localStt:
                // The computer offers the picked service, so this can only choose that one.
                return preferredPcmOffer(for: LiveVoiceV2Capabilities(
                    features: capabilities.features, transports: [chosen], providers: capabilities.providers
                ))
            }
        }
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
            await self?.rtcDidFail(nil, token: token, isReconnect: isReconnect)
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
        isMicrophoneInterrupted = false
        isProviderChannelOpen = false
    }

    private func rtcDidFail(_ cause: LiveVoiceErrorCause?, token: UInt64, isReconnect: Bool) async {
        // The phone was locked while the call came back. It is made again when the person returns.
        if isReconnect, isInBackground { return scheduleUnexpectedSocketDrop(token: token) }
        await failSession(cause: cause ?? (isReconnect ? .disconnected : .startFailed), detail: nil, token: token)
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
        case .interrupted(let isInterrupted):
            guard isInterrupted != isMicrophoneInterrupted else { return }
            isMicrophoneInterrupted = isInterrupted
            await applyMicrophone()
        case .failed(let cause):
            // A connection that worked and went away gets one new try. A microphone the system took is final.
            if call.isConnected, cause == nil { return scheduleUnexpectedSocketDrop(token: token) }
            await rtcDidFail(cause, token: token, isReconnect: isReconnect)
        case .channelOpen:
            isProviderChannelOpen = true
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

/// A finished sentence of the person that waits for the chat.
struct LiveVoiceQuestion {
    let sessionID: String
    let segmentID: String
    let text: String
}

extension LiveVoiceV2SessionController {
    static let replyPrefix = "reply:"

    /// The computer only writes down local speech. Each finished sentence goes to the chat like a typed message, and the phone
    /// speaks the answer (RN liveConversation.ts).
    func answerIfLocalSpeech(_ caption: LiveVoiceV2Caption) {
        guard case .localStt = activeSession?.media, let chatTurns, caption.role == .user, caption.op == .final, let sessionID = binding?.sessionID,
              let said = caption.text?.trimmingCharacters(in: .whitespacesAndNewlines), !said.isEmpty,
              answeredSegments.insert(sessionID + "/" + caption.segmentID).inserted else { return }
        // Finished only after the person muted the call or locked the phone: it stays unsent (RN liveConversation.ts).
        guard !isMuted, !isInBackground else { return }
        unanswered.append(LiveVoiceQuestion(sessionID: sessionID, segmentID: caption.segmentID, text: said))
        guard answerTask == nil else { return }
        let token = operationToken
        answerTask = Task { @MainActor [weak self] in
            while let self, self.isCurrent(token), !self.unanswered.isEmpty {
                let next = self.unanswered.removeFirst()
                await self.answer(next, with: chatTurns, token: token)
            }
            if let self, self.isCurrent(token) { self.answerTask = nil }
        }
    }

    private func answer(_ question: LiveVoiceQuestion, with chatTurns: any LiveVoiceChatTurning, token: UInt64) async {
        guard let target = activeTarget else { return }
        isAnswering = true
        phase = .thinking
        await applyMicrophone()
        do {
            let reply = try await chatTurns.reply(to: question.text, in: target) { [weak self] soFar in
                guard let self, self.isCurrent(token) else { return }
                self.showReply(soFar, to: question, isFinal: false)
            }
            guard isCurrent(token) else { return }
            if let reply {
                showReply(reply, to: question, isFinal: true)
                let spoken = String(ThreadReadAloud.spokenText(reply).prefix(3_500))
                if !isReplySilenced, !isAudioPausedForInterruption, !spoken.isEmpty {
                    phase = .speaking
                    await replySpeaker.speak(spoken)
                }
            }
        } catch is CancellationError {
            // A read that was given up is no reason to keep the microphone closed. An ended call stops at the next line.
        } catch {
            guard isCurrent(token) else { return }
            let isOffline = if case GoatCoreError.environmentOffline = error { true } else { error as? LiveVoiceV2Error == .environmentOffline }
            await failSession(cause: isOffline ? .hostOffline : .disconnected, detail: error.localizedDescription, token: token)
            return
        }
        guard isCurrent(token) else { return }
        isAnswering = false
        if phase == .thinking || phase == .speaking { phase = .listening }
        await applyMicrophone()
    }

    private func showReply(_ text: String, to question: LiveVoiceQuestion, isFinal: Bool) {
        // A reconnect starts the numbers again and files the earlier lines under their session.
        let session = question.sessionID == binding?.sessionID ? "" : question.sessionID + "/"
        let (asked, id) = (session + question.segmentID, session + Self.replyPrefix + question.segmentID)
        if let index = transcriptSegments.firstIndex(where: { $0.id == id }) {
            transcriptSegments[index].text = text
            transcriptSegments[index].isFinal = isFinal
            return
        }
        let line = LiveVoiceTranscriptSegment(id: id, utteranceID: id, turnID: id, role: .assistant, text: text, isFinal: isFinal)
        if let index = transcriptSegments.firstIndex(where: { $0.id == asked }) {
            transcriptSegments.insert(line, at: index + 1)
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
