import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

final class LiveVoiceV2ParityTests: XCTestCase {

    // MARK: - Wire Contracts & Validation

    func testTargetRefBuilderMatchesRnAndRustBounds() {
        XCTAssertEqual(
            LiveVoiceV2TargetRefBuilder.build(threadID: "thr-123"),
            "thread:thr-123"
        )
        XCTAssertEqual(
            LiveVoiceV2TargetRefBuilder.build(threadID: "", botID: "bot-alpha"),
            "bot:bot-alpha"
        )
        XCTAssertEqual(
            LiveVoiceV2TargetRefBuilder.build(threadID: "thr-456", botID: "bot-alpha"),
            "bot:bot-alpha:thread:thr-456"
        )

        // Reject blank, whitespace-padded, colon-containing, or oversized parts.
        XCTAssertNil(LiveVoiceV2TargetRefBuilder.build(threadID: ""))
        XCTAssertNil(LiveVoiceV2TargetRefBuilder.build(threadID: " thr-1 "))
        XCTAssertNil(LiveVoiceV2TargetRefBuilder.build(threadID: "thr:1"))
        XCTAssertNil(LiveVoiceV2TargetRefBuilder.build(threadID: "thr-1", botID: "bot:bad"))
        XCTAssertNil(LiveVoiceV2TargetRefBuilder.build(threadID: String(repeating: "a", count: 256)))
    }

    func testCapabilitiesAndStartedDecodeEnforceContractBounds() throws {
        let capsJSON = """
        {
          "canType": true,
          "canSaveSummary": true,
          "workScopes": ["thread", "bot"],
          "playbackFeedback": true,
          "observations": ["thread", "screen"],
          "transports": ["codex_webrtc", "gemini_pcm", "xai_pcm", "local_stt"],
          "providers": ["codex", "openai", "gemini", "xai", "elevenlabs", "local"]
        }
        """
        let caps = try LiveVoiceV2Wire.decodeCapabilities(body: capsJSON, status: 200)
        XCTAssertTrue(caps.isUsable)
        XCTAssertTrue(caps.features.canType)
        XCTAssertTrue(caps.transports.contains(.codexWebrtc))
        XCTAssertTrue(caps.providers.contains(.elevenlabs))
        XCTAssertTrue(caps.providers.contains(.xai))

        let unavailableJSON = """
        {
          "canType": false,
          "canSaveSummary": false,
          "workScopes": [],
          "playbackFeedback": false,
          "observations": [],
          "transports": [],
          "providers": [],
          "unavailableReason": "transport_unavailable"
        }
        """
        let unavailable = try LiveVoiceV2Wire.decodeCapabilities(body: unavailableJSON, status: 200)
        XCTAssertFalse(unavailable.isUsable)
        XCTAssertEqual(unavailable.unavailableReason, .transportUnavailable)

        let startedJSON = """
        {
          "sessionId": "lv2_sess-01.ok",
          "epoch": "ep-1",
          "scopeRevision": 3,
          "acceptedFeatures": {
            "canType": true,
            "canSaveSummary": false,
            "workScopes": ["thread"],
            "playbackFeedback": true,
            "observations": ["thread"]
          },
          "media": {
            "kind": "gemini_pcm",
            "format": "pcm16",
            "sampleRateHz": 16000
          },
          "expiresAt": 1799999999000
        }
        """
        let started = try LiveVoiceV2Wire.decodeStarted(body: startedJSON, status: 201)
        XCTAssertEqual(started.sessionID, "lv2_sess-01.ok")
        XCTAssertEqual(started.epoch, "ep-1")
        XCTAssertEqual(started.scopeRevision, 3)
        XCTAssertEqual(started.media, .geminiPcm(format: .pcm16, sampleRateHz: 16_000))

        // Path traversal / invalid socket IDs must be rejected fail-closed.
        XCTAssertFalse(LiveVoiceV2Wire.isValidSessionID(".."))
        XCTAssertFalse(LiveVoiceV2Wire.isValidSessionID("."))
        XCTAssertFalse(LiveVoiceV2Wire.isValidSessionID("../evil"))
        XCTAssertFalse(LiveVoiceV2Wire.isValidSessionID("sess/1"))
        XCTAssertFalse(LiveVoiceV2Wire.isValidSessionID(""))
        XCTAssertTrue(LiveVoiceV2Wire.isValidSessionID("lv2_sess-01.ok"))

        let badStartedJSON = startedJSON.replacingOccurrences(of: "lv2_sess-01.ok", with: "../escape")
        XCTAssertThrowsError(try LiveVoiceV2Wire.decodeStarted(body: badStartedJSON, status: 201))
    }

    func testServerFrameDecoderRejectsForeignOversizedAndInvalidCaptions() {
        let binding = LiveVoiceV2Binding(sessionID: "sess-1", epoch: "ep-1", scopeRevision: 1)

        let validPhase = """
        {
          "v": 2,
          "sessionId": "sess-1",
          "epoch": "ep-1",
          "seq": 1,
          "scopeRevision": 1,
          "payload": {
            "kind": "phase",
            "turnId": "turn-1",
            "outputGeneration": "gen-1",
            "input": "listening",
            "output": "playing"
          }
        }
        """
        let decoded = LiveVoiceV2Wire.decodeServerFrame(raw: validPhase, binding: binding)
        XCTAssertNotNil(decoded)
        XCTAssertEqual(decoded?.seq, 1)

        // Wrong epoch is dropped.
        let wrongEpoch = validPhase.replacingOccurrences(of: "\"ep-1\"", with: "\"ep-2\"")
        XCTAssertNil(LiveVoiceV2Wire.decodeServerFrame(raw: wrongEpoch, binding: binding))

        // Wrong protocol version is dropped.
        let wrongVersion = validPhase.replacingOccurrences(of: "\"v\": 2", with: "\"v\": 1")
        XCTAssertNil(LiveVoiceV2Wire.decodeServerFrame(raw: wrongVersion, binding: binding))

        // User caption cannot carry op=interrupt (only assistant output can be interrupted).
        let invalidUserInterrupt = """
        {
          "v": 2,
          "sessionId": "sess-1",
          "epoch": "ep-1",
          "seq": 2,
          "scopeRevision": 1,
          "payload": {
            "kind": "caption",
            "turnId": "turn-1",
            "role": "user",
            "segmentId": "seg-1",
            "utteranceId": "utt-1",
            "rev": 1,
            "op": "interrupt"
          }
        }
        """
        XCTAssertNil(LiveVoiceV2Wire.decodeServerFrame(raw: invalidUserInterrupt, binding: binding))

        // Append without text must be rejected.
        let missingTextAppend = """
        {
          "v": 2,
          "sessionId": "sess-1",
          "epoch": "ep-1",
          "seq": 2,
          "scopeRevision": 1,
          "payload": {
            "kind": "caption",
            "turnId": "turn-1",
            "role": "assistant",
            "segmentId": "seg-1",
            "utteranceId": "utt-1",
            "rev": 1,
            "op": "append"
          }
        }
        """
        XCTAssertNil(LiveVoiceV2Wire.decodeServerFrame(raw: missingTextAppend, binding: binding))

        // Oversized > 256 KiB frame must be dropped before JSON decode.
        let huge = String(repeating: "x", count: LiveVoiceV2Wire.maxServerFrameBytes + 16)
        XCTAssertNil(LiveVoiceV2Wire.decodeServerFrame(raw: huge, binding: binding))
    }

    // MARK: - Full-Duplex Session State Machine, Resync, Barge-In, Reconnect & Teardown

    @MainActor
    func testSessionStateMachineLifecycleTranscriptResyncAndBargeIn() async throws {
        let client = MockLiveVoiceClient()
        let audio = MockLiveVoiceAudioManager()
        let controller = LiveVoiceV2SessionController(
            client: client,
            audioManager: audio,
            permissionAuthorizer: StaticVoicePermissionAuthorizer(status: .granted),
            reconnectDelayNanoseconds: 1_000_000
        )

        XCTAssertEqual(controller.phase, .idle)

        // 1. Capabilities discovery.
        let caps = try await controller.discoverCapabilities(environmentID: "env-1")
        XCTAssertTrue(caps.isUsable)

        // 2. Start session -> connecting -> listening.
        let target = LiveVoiceV2Target(environmentID: "env-1", threadID: "thr-1", title: "Live Build")
        await controller.startSession(
            target: target,
            offer: .geminiPcm(format: .pcm16, sampleRateHz: 16_000)
        )
        XCTAssertEqual(controller.phase, .listening)
        XCTAssertEqual(audio.activateCount, 1)
        XCTAssertEqual(client.openedSocketPaths, ["/ws/speech/live/v2/sess-v2-1"])

        let socket = try XCTUnwrap(client.latestSocket)

        // 3. Receive thinking phase -> .thinking.
        socket.emitText(#"{"v":2,"sessionId":"sess-v2-1","epoch":"ep-1","seq":1,"scopeRevision":1,"payload":{"kind":"phase","turnId":"t-1","input":"listening","output":"thinking"}}"#)
        await waitUntil { controller.phase == .thinking }
        XCTAssertEqual(controller.phase, .thinking)

        // 4. Receive speaking phase + streaming captions -> .speaking.
        socket.emitText(#"{"v":2,"sessionId":"sess-v2-1","epoch":"ep-1","seq":2,"scopeRevision":1,"payload":{"kind":"phase","turnId":"t-1","outputGeneration":"gen-1","input":"listening","output":"playing"}}"#)
        socket.emitText(#"{"v":2,"sessionId":"sess-v2-1","epoch":"ep-1","seq":3,"scopeRevision":1,"payload":{"kind":"caption","turnId":"t-1","outputGeneration":"gen-1","role":"assistant","segmentId":"seg-a","utteranceId":"utt-a","rev":1,"op":"append","text":"Hello "}}"#)
        socket.emitText(#"{"v":2,"sessionId":"sess-v2-1","epoch":"ep-1","seq":4,"scopeRevision":1,"payload":{"kind":"caption","turnId":"t-1","outputGeneration":"gen-1","role":"assistant","segmentId":"seg-a","utteranceId":"utt-a","rev":2,"op":"append","text":"world!"}}"#)
        await waitUntil { controller.lastSeq == 4 }
        XCTAssertEqual(controller.phase, .speaking)
        XCTAssertEqual(controller.transcriptSegments.last?.text, "Hello world!")
        XCTAssertEqual(controller.activeCaptionText, "Hello world!")

        // 5. Barge-in cuts playback immediately, transitions to .listening, sends WS interrupt control.
        await controller.bargeIn(reason: "user_tap")
        XCTAssertEqual(controller.phase, .listening)
        XCTAssertEqual(audio.cutPlaybackCount, 1)
        XCTAssertTrue(socket.sentTexts.contains { $0.contains(#""kind":"interrupt""#) && $0.contains(#""outputGeneration":"gen-1""#) })

        // Late speaking frame for the SAME cut generation must NOT re-enable playback.
        socket.emitText(#"{"v":2,"sessionId":"sess-v2-1","epoch":"ep-1","seq":5,"scopeRevision":1,"payload":{"kind":"phase","turnId":"t-1","outputGeneration":"gen-1","input":"listening","output":"playing"}}"#)
        await waitUntil { controller.lastSeq == 5 }
        XCTAssertTrue(controller.isOutputCut)
        XCTAssertEqual(controller.phase, .listening)

        // 6. Sequence gap triggers single resync request, then snapshot recovers cleanly.
        socket.emitText(#"{"v":2,"sessionId":"sess-v2-1","epoch":"ep-1","seq":8,"scopeRevision":1,"payload":{"kind":"phase","turnId":"t-2","input":"listening","output":"idle"}}"#)
        await waitUntil { controller.needsResync && sentResync(socket, afterSeq: 5) }
        XCTAssertTrue(controller.needsResync)

        let snapshotFrame = """
        {
          "v": 2,
          "sessionId": "sess-v2-1",
          "epoch": "ep-1",
          "seq": 9,
          "scopeRevision": 1,
          "payload": {
            "kind": "snapshot",
            "throughSeq": 9,
            "activeSegments": [],
            "recentFinals": [
              {
                "firstSeq": 3,
                "caption": {
                  "turnId": "t-1",
                  "outputGeneration": "gen-1",
                  "role": "assistant",
                  "segmentId": "seg-a",
                  "utteranceId": "utt-a",
                  "rev": 3,
                  "op": "final",
                  "text": "Hello world!"
                }
              }
            ],
            "jobs": [
              {
                "jobId": "job-1",
                "revision": 1,
                "state": "needs_confirmation",
                "targetRef": "thread:thr-1",
                "title": "Run swift test",
                "links": [],
                "requestId": "req-42",
                "actions": ["approve", "decline"]
              }
            ],
            "generations": [
              {"turnId": "t-1", "outputGeneration": "gen-1", "cut": true}
            ],
            "notices": []
          }
        }
        """
        socket.emitText(snapshotFrame)
        await waitUntil { !controller.needsResync && controller.lastSeq == 9 }
        XCTAssertFalse(controller.needsResync)
        XCTAssertEqual(controller.lastSeq, 9)
        XCTAssertEqual(controller.workItems.count, 1)
        XCTAssertEqual(controller.workItems.first?.requestID, "req-42")

        // Approve work item once (duplicate call is ignored).
        await controller.decideWork(requestID: "req-42", approve: true)
        await controller.decideWork(requestID: "req-42", approve: true)
        let decideFrames = socket.sentTexts.filter { $0.contains(#""kind":"decide""#) }
        XCTAssertEqual(decideFrames.count, 1)

        // 7. End session sends stop control, closes socket, tears down audio cleanly.
        await controller.endSession()
        XCTAssertEqual(controller.phase, .idle)
        XCTAssertTrue(socket.sentTexts.contains { $0.contains(#""kind":"stop""#) })
        XCTAssertEqual(audio.teardownCount, 1)
    }

    @MainActor
    func testReconnectOnDropAndCleanAudioTeardownOnBackgroundAndInterruption() async throws {
        let client = MockLiveVoiceClient()
        let audio = MockLiveVoiceAudioManager()
        let controller = LiveVoiceV2SessionController(
            client: client,
            audioManager: audio,
            permissionAuthorizer: StaticVoicePermissionAuthorizer(status: .granted),
            reconnectDelayNanoseconds: 0
        )

        let target = LiveVoiceV2Target(environmentID: "env-1", threadID: "thr-1", title: "Reconnect Test")
        await controller.startSession(
            target: target,
            offer: .geminiPcm(format: .pcm16, sampleRateHz: 16_000)
        )
        XCTAssertEqual(controller.phase, .listening)
        let firstSocket = try XCTUnwrap(client.latestSocket)

        // Unexpected socket drop enters .reconnecting and recovers on single retry.
        firstSocket.emitClosed(code: 1006, reason: "transport_drop")
        for _ in 0..<64 where controller.reconnectCount == 0 {
            await Task.yield()
        }
        XCTAssertTrue(controller.reconnectCount >= 1)
        XCTAssertEqual(controller.phase, .listening)

        // Audio interruption immediately pauses audio capture & mutes while keeping observers alive for resume.
        await controller.handleAudioInterruption(began: true, shouldResume: false)
        XCTAssertTrue(controller.isMuted)
        XCTAssertGreaterThanOrEqual(audio.pauseCount, 1)

        // The background closes the microphone and keeps the call. Ending it tears the audio down.
        let teardownsBeforeBg = audio.teardownCount
        await controller.handleBackgroundTransition()
        XCTAssertTrue(controller.phase.isActiveSession)
        XCTAssertEqual(audio.teardownCount, teardownsBeforeBg)
        await controller.endSession(reason: "background")
        XCTAssertEqual(controller.phase, .idle)
        XCTAssertGreaterThan(audio.teardownCount, teardownsBeforeBg)
        XCTAssertEqual(audio.lastTeardownReason, .enteredBackground)
    }

    @MainActor
    func testInitialSeqGapStaleScopeRevisionCutEdgeCasesAndCrossEpochReconnectReset() async throws {
        let client = MockLiveVoiceClient()
        let audio = MockLiveVoiceAudioManager()
        let controller = LiveVoiceV2SessionController(
            client: client,
            audioManager: audio,
            permissionAuthorizer: StaticVoicePermissionAuthorizer(status: .granted),
            reconnectDelayNanoseconds: 0
        )

        let target = LiveVoiceV2Target(environmentID: "env-1", threadID: "thr-1", title: "Edge Cases")
        await controller.startSession(
            target: target,
            offer: .geminiPcm(format: .pcm16, sampleRateHz: 16_000)
        )
        let firstSocket = try XCTUnwrap(client.latestSocket)

        // 1. Gap from initial seq 0 (seq == 2 arrives first) must trigger resync(afterSeq: 0).
        firstSocket.emitText(#"{"v":2,"sessionId":"sess-v2-1","epoch":"ep-1","seq":2,"scopeRevision":2,"payload":{"kind":"phase","turnId":"t-1","input":"listening","output":"thinking"}}"#)
        await waitUntil { controller.needsResync && sentResync(firstSocket, afterSeq: 0) }
        XCTAssertTrue(controller.needsResync)

        // Recover via snapshot at throughSeq=2, scopeRevision=2.
        firstSocket.emitText(#"{"v":2,"sessionId":"sess-v2-1","epoch":"ep-1","seq":2,"scopeRevision":2,"payload":{"kind":"snapshot","throughSeq":2,"activeSegments":[],"recentFinals":[],"jobs":[],"generations":[],"notices":[]}}"#)
        await waitUntil { !controller.needsResync && controller.lastSeq == 2 }

        // 2. Stale scopeRevision (1 < 2) must be ignored.
        firstSocket.emitText(#"{"v":2,"sessionId":"sess-v2-1","epoch":"ep-1","seq":3,"scopeRevision":1,"payload":{"kind":"phase","turnId":"t-1","input":"listening","output":"thinking"}}"#)
        for _ in 0..<16 { await Task.yield() }
        XCTAssertEqual(controller.lastSeq, 2)
        XCTAssertEqual(controller.phase, .listening)

        // 3. Server phase(output: .cut) records stopped generation and clears canBargeIn.
        firstSocket.emitText(#"{"v":2,"sessionId":"sess-v2-1","epoch":"ep-1","seq":3,"scopeRevision":2,"payload":{"kind":"phase","turnId":"t-1","outputGeneration":"gen-1","input":"listening","output":"playing"}}"#)
        await waitUntil { controller.phase == .speaking }
        XCTAssertTrue(controller.canBargeIn)

        firstSocket.emitText(#"{"v":2,"sessionId":"sess-v2-1","epoch":"ep-1","seq":4,"scopeRevision":2,"payload":{"kind":"phase","turnId":"t-1","outputGeneration":"gen-1","input":"listening","output":"cut"}}"#)
        await waitUntil { controller.lastSeq == 4 }
        XCTAssertTrue(controller.isOutputCut)
        XCTAssertFalse(controller.canBargeIn)
        XCTAssertEqual(controller.phase, .listening)

        // 4. Playing phase with nil outputGeneration must NOT bypass cut gate.
        firstSocket.emitText(#"{"v":2,"sessionId":"sess-v2-1","epoch":"ep-1","seq":5,"scopeRevision":2,"payload":{"kind":"phase","turnId":"t-1","input":"listening","output":"playing"}}"#)
        await waitUntil { controller.lastSeq == 5 }
        XCTAssertEqual(controller.phase, .listening)

        // 5. Reconnect must reset cut state so identical generation ID "gen-1" in new epoch plays cleanly.
        firstSocket.emitClosed(code: 1006, reason: "network_drop")
        await waitUntil { controller.reconnectCount == 1 }
        XCTAssertFalse(controller.isOutputCut)

        let secondSocket = try XCTUnwrap(client.latestSocket)
        secondSocket.emitText(#"{"v":2,"sessionId":"sess-v2-1","epoch":"ep-1","seq":1,"scopeRevision":1,"payload":{"kind":"phase","turnId":"t-1","outputGeneration":"gen-1","input":"listening","output":"playing"}}"#)
        await waitUntil { controller.phase == .speaking }
        XCTAssertEqual(controller.phase, .speaking)
    }

    @MainActor
    func testAudioInterruptionResumeGuardsAgainstConcurrentSessionEnd() async throws {
        let client = MockLiveVoiceClient()
        let audio = MockLiveVoiceAudioManager()
        let controller = LiveVoiceV2SessionController(
            client: client,
            audioManager: audio,
            permissionAuthorizer: StaticVoicePermissionAuthorizer(status: .granted)
        )

        let target = LiveVoiceV2Target(environmentID: "env-1", threadID: "thr-1", title: "Resume Race")
        await controller.startSession(
            target: target,
            offer: .geminiPcm(format: .pcm16, sampleRateHz: 16_000)
        )
        await controller.handleAudioInterruption(began: true, shouldResume: false)
        XCTAssertEqual(audio.pauseCount, 1)

        // Suspend activateFullDuplex during resume, then call endSession concurrently.
        audio.suspendNextActivation = true
        let resumeTask = Task { @MainActor in
            await controller.handleAudioInterruption(began: false, shouldResume: true)
        }
        await waitUntil { audio.hasPendingActivationContinuation }
        let teardownsBeforeEnd = audio.teardownCount
        await controller.endSession(reason: "user_end")
        audio.resumePendingActivation()
        await resumeTask.value

        // Both endSession AND the superseded resume branch must tear down cleanly (no dangling AVAudioSession).
        XCTAssertEqual(controller.phase, .idle)
        XCTAssertGreaterThanOrEqual(audio.teardownCount, teardownsBeforeEnd + 2)
    }

    func testScopePreChecksAndTransportErrorClassification() async throws {
        let (bootstrap, gated, bridge, envID, cleanupDir) = try await Self.makeConnectedLiveStack(
            scopes: ["orchestration:operate"] // missing orchestration:read and settings:write
        )
        defer {
            _ = bootstrap
            try? FileManager.default.removeItem(at: cleanupDir)
        }

        let httpCallCount = LiveVoiceTestBox<Int>(0)
        bridge.penHttpRequestHandler = { _ in
            httpCallCount.withLock { $0 += 1 }
            return PenHttpUploadResponse(status: 200, body: "{}")
        }

        // Missing settings:write must fail closed BEFORE transmitting any BYOK API key!
        do {
            _ = try await gated.saveLiveVoiceByokProviderKey(
                environmentID: envID,
                provider: .openai,
                apiKey: "sk-must-not-be-sent"
            )
            XCTFail("Expected permissionDenied without settings:write")
        } catch let error as LiveVoiceV2Error {
            if case .permissionDenied = error {
                // Expected.
            } else {
                XCTFail("Unexpected error: \(error)")
            }
        }
        XCTAssertEqual(httpCallCount.withLock { $0 }, 0)

        // Missing orchestration:read must fail closed before calling Live Voice v2 capabilities!
        do {
            _ = try await gated.fetchLiveVoiceV2Capabilities(environmentID: envID)
            XCTFail("Expected permissionDenied without orchestration:read")
        } catch let error as LiveVoiceV2Error {
            if case .permissionDenied = error {
                // Expected.
            } else {
                XCTFail("Unexpected error: \(error)")
            }
        }
        XCTAssertEqual(httpCallCount.withLock { $0 }, 0)

        // Transport method-unsupported errors must classify as transportUnavailable, NOT environmentOffline.
        bridge.penHttpRequestHandler = { _ in
            throw GoatCoreError.rpcFailure(message: "upload method must be POST, PUT, or PATCH")
        }
        do {
            _ = try await gated.fetchLiveVoiceCapabilities(environmentID: envID)
            XCTFail("Expected transportUnavailable")
        } catch let error as LiveVoiceV2Error {
            if case .transportUnavailable = error {
                // Expected.
            } else {
                XCTFail("Expected transportUnavailable, got \(error)")
            }
        }
    }

    @MainActor
    func testMicPermissionDeniedAndNonRecoverableErrorTransitionToErrorState() async {
        let client = MockLiveVoiceClient()
        let audio = MockLiveVoiceAudioManager()
        let controller = LiveVoiceV2SessionController(
            client: client,
            audioManager: audio,
            permissionAuthorizer: StaticVoicePermissionAuthorizer(status: .deniedPermanently)
        )

        let target = LiveVoiceV2Target(environmentID: "env-1", threadID: "thr-1", title: "Denied Test")
        await controller.startSession(
            target: target,
            offer: .localStt(format: .pcm16, sampleRateHz: 16_000)
        )
        XCTAssertEqual(controller.phase, .error)
        XCTAssertEqual(controller.errorCause, .micDenied)
        XCTAssertEqual(audio.activateCount, 0)
    }

    // MARK: - BYOK Secret Hygiene & LiveGoatCoreClient Pen HTTP Wire Tests

    func testByokKeyRequestRedactsSecretInLogsAndDescriptions() {
        let sentinel = "sk_live_voice_super_secret_987654321"
        let req = LiveVoiceKeySetRequest(apiKey: sentinel)
        XCTAssertFalse(String(describing: req).contains(sentinel))
        XCTAssertFalse(String(reflecting: req).contains(sentinel))
        XCTAssertTrue(String(describing: req).contains("<redacted>"))
    }

    @MainActor
    func testByokViewModelNeverPersistsSecretsInUserDefaultsAndWipesDrafts() async throws {
        let client = MockLiveVoiceClient()
        let vm = LiveVoiceByokViewModel(client: client, environmentID: "env-1")
        let sentinel = "sk_byok_never_persist_424242"

        await vm.load()
        XCTAssertEqual(vm.providers.count, 4)
        XCTAssertEqual(vm.providers.map(\.provider), [.elevenlabs, .openai, .gemini, .xai])

        vm.beginEditingKey(for: .elevenlabs)
        vm.updateDraftKey(sentinel, for: .elevenlabs)
        let saved = await vm.saveKey(for: .elevenlabs)
        XCTAssertTrue(saved)
        // Draft key must be wiped immediately after save.
        XCTAssertEqual(vm.draftKey(for: .elevenlabs), "")
        XCTAssertFalse(vm.isEditingKey(for: .elevenlabs))

        // Verify ZERO trace of the API key in UserDefaults.standard!
        let defaultsDump = UserDefaults.standard.dictionaryRepresentation().description
        XCTAssertFalse(defaultsDump.contains(sentinel))

        // Update hearing & speaking providers and voice choice.
        await vm.selectHearingProvider(.elevenlabs)
        await vm.selectSpeakingProvider(.openai)
        await vm.selectVoice(provider: .openai, voiceID: "marin")
        XCTAssertEqual(vm.settings.hearingProvider, .elevenlabs)
        XCTAssertEqual(vm.settings.speakingProvider, .openai)
        XCTAssertEqual(vm.settings.voices["openai"], "marin")

        // Remove key roundtrip.
        await vm.removeKey(for: .elevenlabs)
        XCTAssertEqual(client.removedKeyProviders, [.elevenlabs])

        // Error during save also wipes draft key (matching RN LiveVoiceSettingsSection.tsx).
        client.failNextSaveKey = true
        vm.beginEditingKey(for: .xai)
        vm.updateDraftKey("xai-secret-fail", for: .xai)
        let failedSave = await vm.saveKey(for: .xai)
        XCTAssertFalse(failedSave)
        XCTAssertEqual(vm.draftKey(for: .xai), "")
        XCTAssertNotNil(vm.errorMessage(for: .xai))
    }

    func testByokSnapshotRejectsConsumerOauthProxyingFailClosed() {
        let unsafeSnapshot = """
        {
          "consumerOauthProxyingAllowed": true,
          "providers": [],
          "settings": {
            "hearingProvider": "local",
            "speakingProvider": "auto",
            "voices": {},
            "models": {}
          }
        }
        """
        XCTAssertThrowsError(try LiveVoiceV2Wire.decodeByokConfigSnapshot(body: unsafeSnapshot, status: 200))
    }

    func testLiveGoatCoreClientPenHttpEndpointsAndPreCutoverSafety() async throws {
        // 1. Pre-cutover safety: locked device CutoverGatedGoatCoreClient must block Live Voice calls without initializing live client.
        let freshTempDir = FileManager.default.temporaryDirectory
            .appendingPathComponent("lv2-precutover-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: freshTempDir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: freshTempDir) }

        let freshBootstrap = GoatAppBootstrap(
            identity: .preview,
            protectedDataGate: ProtectedDataGate(provider: FakeProtectedDataProvider(available: false)),
            taskRunner: NoOpBgTaskRunner(),
            keychainBackend: InMemoryKeychainForRealHub(),
            cacheDirectoryOverride: freshTempDir,
            bridgeFactory: { _, _, _ in FakeNativeClientBridge() }
        )
        let gatedLiveVoice = try XCTUnwrap(freshBootstrap.coreClient as? any GoatCoreLiveVoiceProviding)
        do {
            _ = try await gatedLiveVoice.fetchLiveVoiceV2Capabilities(environmentID: "env-1")
            XCTFail("Expected pre-cutover gate to block Live Voice v2 capabilities call")
        } catch {
            // Expected cutover block; live client must remain uninitialized.
            XCTAssertNil(freshBootstrap.existingLiveClientIfInitialized())
        }

        // 2. LiveGoatCoreClient + CutoverGatedGoatCoreClient Pen HTTP routing for v2 capabilities, v2 sessions, barge-in, stop, and BYOK endpoints.
        let (bootstrap, gated, bridge, envID, cleanupDir) = try await Self.makeConnectedLiveStack()
        defer {
            _ = bootstrap
            try? FileManager.default.removeItem(at: cleanupDir)
        }

        let recorded = LiveVoiceTestBox<[(method: String, path: String, body: String?)]>([])
        bridge.penHttpRequestHandler = { req in
            recorded.withLock { $0.append((req.method, req.path, req.bodyText)) }
            switch (req.method, req.path) {
            case ("GET", "/api/speech/live/v2/capabilities"):
                return PenHttpUploadResponse(status: 200, body: Self.sampleV2CapabilitiesJSON)
            case ("POST", "/api/speech/live/v2/sessions"):
                return PenHttpUploadResponse(status: 201, body: Self.sampleV2StartedJSON)
            case ("POST", "/api/speech/live/sessions/lv-99/barge-in"):
                return PenHttpUploadResponse(status: 200, body: #"{"sessionId":"lv-99","accepted":true,"cancelledTurnId":2,"activeTurnId":3,"state":"interrupted"}"#)
            case ("POST", "/api/speech/live/sessions/lv-99/stop"):
                return PenHttpUploadResponse(status: 200, body: #"{"ok":true}"#)
            case ("GET", "/api/speech/live/providers"):
                return PenHttpUploadResponse(status: 200, body: Self.sampleByokSnapshotJSON)
            case ("PUT", "/api/speech/live/providers/openai/key"):
                return PenHttpUploadResponse(status: 200, body: Self.sampleByokSnapshotJSON)
            case ("DELETE", "/api/speech/live/providers/openai/key"):
                return PenHttpUploadResponse(status: 200, body: Self.sampleByokSnapshotJSON)
            case ("PUT", "/api/speech/live/settings"):
                return PenHttpUploadResponse(status: 200, body: Self.sampleByokSnapshotJSON)
            case ("GET", "/api/speech/live/providers/elevenlabs/voices"):
                return PenHttpUploadResponse(status: 200, body: #"[{"id":"v1","name":"Rachel","category":"premade"}]"#)
            default:
                return PenHttpUploadResponse(status: 404, body: #"{"ok":false,"message":"not found"}"#)
            }
        }
        bridge.penHttpFetchHandler = { req, _ in
            recorded.withLock { $0.append((req.method, req.path, req.bodyText)) }
            return PenHttpBinaryResponse(status: 200, contentType: "audio/mpeg", data: Data([0x49, 0x44, 0x33]))
        }

        let caps = try await gated.fetchLiveVoiceV2Capabilities(environmentID: envID)
        XCTAssertTrue(caps.isUsable)

        let started = try await gated.createLiveVoiceV2Session(
            environmentID: envID,
            request: LiveVoiceV2StartRequest(
                targetRef: "thread:thr-1",
                media: .geminiPcm(format: .pcm16, sampleRateHz: 16_000),
                locale: "en-US"
            )
        )
        XCTAssertEqual(started.sessionID, "sess-live-1")

        let barge = try await gated.bargeInLiveVoiceSession(
            environmentID: envID,
            sessionID: "lv-99",
            request: LiveVoiceBargeInRequest(expectedTurnID: 2, reason: "user_spoke")
        )
        XCTAssertTrue(barge.accepted)
        XCTAssertEqual(barge.activeTurnID, 3)

        try await gated.stopLiveVoiceSession(environmentID: envID, sessionID: "lv-99")

        let byok = try await gated.fetchLiveVoiceByokProviders(environmentID: envID)
        XCTAssertFalse(byok.consumerOauthProxyingAllowed)
        XCTAssertEqual(byok.providers.count, 4)

        _ = try await gated.saveLiveVoiceByokProviderKey(
            environmentID: envID,
            provider: .openai,
            apiKey: "sk-test-key"
        )
        _ = try await gated.removeLiveVoiceByokProviderKey(environmentID: envID, provider: .openai)
        _ = try await gated.updateLiveVoiceByokSettings(
            environmentID: envID,
            settings: LiveVoiceSettings(hearingProvider: .openai, speakingProvider: .elevenlabs)
        )
        let voices = try await gated.fetchLiveVoiceByokProviderVoices(environmentID: envID, provider: .elevenlabs)
        XCTAssertEqual(voices.first?.name, "Rachel")

        let ttsBytes = try await gated.synthesizeLiveVoiceByokTts(
            environmentID: envID,
            request: LiveVoiceTtsRequest(text: "Build passed", provider: .elevenlabs)
        )
        XCTAssertEqual(ttsBytes, Data([0x49, 0x44, 0x33]))

        let paths = recorded.withLock { $0.map { "\($0.method) \($0.path)" } }
        XCTAssertTrue(paths.contains("GET /api/speech/live/v2/capabilities"))
        XCTAssertTrue(paths.contains("POST /api/speech/live/v2/sessions"))
        XCTAssertTrue(paths.contains("POST /api/speech/live/sessions/lv-99/barge-in"))
        XCTAssertTrue(paths.contains("POST /api/speech/live/sessions/lv-99/stop"))
        XCTAssertTrue(paths.contains("GET /api/speech/live/providers"))
        XCTAssertTrue(paths.contains("PUT /api/speech/live/providers/openai/key"))
        XCTAssertTrue(paths.contains("DELETE /api/speech/live/providers/openai/key"))
        XCTAssertTrue(paths.contains("PUT /api/speech/live/settings"))
        XCTAssertTrue(paths.contains("GET /api/speech/live/providers/elevenlabs/voices"))
        XCTAssertTrue(paths.contains("POST /api/speech/live/tts"))

        // Path-injection session IDs must be rejected before any Pen HTTP call.
        do {
            try await gated.stopLiveVoiceSession(environmentID: envID, sessionID: "../escape")
            XCTFail("Expected invalid session ID to throw")
        } catch let error as LiveVoiceV2Error {
            XCTAssertEqual(error, .invalidSessionID)
        }
    }

    // MARK: - Design System Contrast & Overlay Construction

    @MainActor
    func testOverlayAndByokViewsWCAGContrastAndStateConstruction() {
        for palette in [GoatColorPalette.light, GoatColorPalette.dark] {
            // Normal text on screen/card/sheet must meet WCAG AA >= 4.5:1.
            XCTAssertGreaterThanOrEqual(palette.foreground.contrastRatio(against: palette.screen), 4.5)
            XCTAssertGreaterThanOrEqual(palette.foreground.contrastRatio(against: palette.card), 4.5)
            XCTAssertGreaterThanOrEqual(palette.foregroundMuted.contrastRatio(against: palette.card), 4.5)
            XCTAssertGreaterThanOrEqual(palette.primaryForeground.contrastRatio(against: palette.primary), 4.5)
            XCTAssertGreaterThanOrEqual(palette.danger.contrastRatio(against: palette.card), 4.5)
        }

        let client = MockLiveVoiceClient()
        let controller = LiveVoiceV2SessionController(
            client: client,
            audioManager: MockLiveVoiceAudioManager(),
            permissionAuthorizer: StaticVoicePermissionAuthorizer(status: .granted)
        )
        let byokVM = LiveVoiceByokViewModel(client: client, environmentID: "env-1")

        // Verify all 7 session phases construct cleanly in the Velvet Orb and Overlay views.
        for phase in LiveVoiceV2SessionPhase.allCases {
            _ = LiveVoiceVelvetOrbView(phase: phase, audioLevel: 0.45, isMuted: false, reduceMotion: false)
            _ = LiveVoiceVelvetOrbView(phase: phase, audioLevel: 0.0, isMuted: true, reduceMotion: true)
        }
        _ = LiveVoiceV2OverlayView(
            controller: controller,
            byokViewModel: byokVM,
            target: LiveVoiceV2Target(environmentID: "env-1", threadID: "thr-1", title: "Main Thread"),
            computerName: "Mac Studio",
            onDismiss: {}
        )
        _ = LiveVoiceByokSettingsView(viewModel: byokVM)
    }

    // MARK: - Test Doubles

    private static let sampleV2CapabilitiesJSON = """
    {
      "canType": true,
      "canSaveSummary": true,
      "workScopes": ["thread", "bot"],
      "playbackFeedback": true,
      "observations": ["thread"],
      "transports": ["codex_webrtc", "gemini_pcm", "xai_pcm", "local_stt"],
      "providers": ["codex", "openai", "gemini", "xai", "elevenlabs", "local"]
    }
    """

    private static let sampleV2StartedJSON = """
    {
      "sessionId": "sess-live-1",
      "epoch": "ep-live-1",
      "scopeRevision": 1,
      "acceptedFeatures": {
        "canType": true,
        "canSaveSummary": false,
        "workScopes": ["thread"],
        "playbackFeedback": true,
        "observations": []
      },
      "media": {
        "kind": "gemini_pcm",
        "format": "pcm16",
        "sampleRateHz": 16000
      },
      "expiresAt": 1799999999000
    }
    """

    private static let sampleByokSnapshotJSON = """
    {
      "consumerOauthProxyingAllowed": false,
      "providers": [
        {"provider":"elevenlabs","label":"ElevenLabs","hasStoredKey":false,"keySource":"none","ready":false,"supportsRealtime":false,"supportsStt":true,"supportsTts":true,"defaultVoice":"21m00Tcm4TlvDq8ikWAM","voices":[{"id":"21m00Tcm4TlvDq8ikWAM","name":"Rachel"}]},
        {"provider":"openai","label":"OpenAI","hasStoredKey":true,"keySource":"vault","ready":true,"supportsRealtime":true,"supportsStt":true,"supportsTts":true,"defaultVoice":"marin","voices":[{"id":"marin","name":"Marin"},{"id":"alloy","name":"Alloy"}]},
        {"provider":"gemini","label":"Gemini","hasStoredKey":false,"keySource":"none","ready":false,"supportsRealtime":true,"supportsStt":true,"supportsTts":true,"defaultVoice":"Aoede","voices":[{"id":"Aoede","name":"Aoede"}]},
        {"provider":"xai","label":"Grok (xAI)","hasStoredKey":false,"keySource":"none","ready":false,"supportsRealtime":true,"supportsStt":true,"supportsTts":true,"defaultVoice":"ara","voices":[{"id":"ara","name":"Ara"}]}
      ],
      "settings": {
        "hearingProvider": "local",
        "speakingProvider": "auto",
        "voices": {"openai": "marin"},
        "models": {}
      }
    }
    """

    private static func makeConnectedLiveStack(
        scopes: [String] = ["orchestration:read", "orchestration:operate", "settings:write"]
    ) async throws -> (GoatAppBootstrap, CutoverGatedGoatCoreClient, FakeNativeClientBridge, String, URL) {
        let envID = "env-lv2-test"
        let tempDir = FileManager.default.temporaryDirectory
            .appendingPathComponent("lv2-live-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: tempDir, withIntermediateDirectories: true)

        let bridge = FakeNativeClientBridge()
        let keychain = InMemoryKeychainForRealHub()
        let identity = GoatAppIdentity(
            bundleIdentifier: "si.goat.mobile.tests",
            displayName: "GOAT Tests",
            urlScheme: "goat2",
            keychainAccessGroup: "group.si.goat.tests",
            appGroupIdentifier: "group.si.goat.tests",
            penChannel: .dev
        )
        let store = NativePairedMachineStore(backend: keychain, accessGroup: identity.keychainAccessGroup)
        let phoneIdentity = try bridge.newPhoneIdentity()
        let keyRef = "goat.native.phone.identity.\(envID)"
        _ = keychain.upsert(NativeKeychainWriteItem(
            service: LegacyExpoSecureStoreReader.defaultNativeService,
            logicalKey: keyRef,
            valueData: Data(phoneIdentity.noiseKeyB64.utf8),
            accessGroup: identity.keychainAccessGroup,
            accessibility: .whenUnlockedThisDeviceOnly
        ))
        store.savePairedMachines([
            PersistedPairedMachineRecord(
                environmentID: envID,
                nodeID: "node-lv2-hub",
                displayName: "Mac Studio",
                remoteNoisePubB64: "remote-pub-b64",
                relays: ["https://relay.goat.test"],
                direct: ["192.168.1.50:4040"],
                hostAddress: "192.168.1.50:4040",
                routeKindRaw: ConnectionRouteKind.directLAN.rawValue,
                phoneKeyRef: keyRef
            ),
        ])

        let gate = ProtectedDataGate(provider: MutableProtectedDataProvider(initial: true))
        let bootstrap = GoatAppBootstrap(
            identity: identity,
            protectedDataGate: gate,
            taskRunner: NoOpBgTaskRunner(),
            keychainBackend: keychain,
            cacheDirectoryOverride: tempDir,
            bridgeFactory: { _, _, _ in bridge }
        )
        let cutoverState = await bootstrap.awaitCutoverMigration(waitForUnlock: false)
        XCTAssertTrue(cutoverState.allowsClientStartup)

        let gated = try XCTUnwrap(bootstrap.coreClient as? CutoverGatedGoatCoreClient)
        let deferred = try XCTUnwrap(gated.underlying as? DeferredLiveGoatCoreClient)
        _ = try await gated.loadWorkspaceSnapshot()
        let live = try XCTUnwrap(deferred.resolveForPenPairing() as? LiveGoatCoreClient)

        let activeSocketID = bridge.openedSockets.last?.socketID ?? "sock-lv2-main"
        let phoneHello = LiveGoatCoreClientProjections.encodeJSON([
            "type": "phone_hello",
            "environmentId": envID,
            "label": "Mac Studio",
            "trustLevel": "owner",
            "platform": "darwin",
            "hello": [
                "protocolVersion": 1,
                "minProtocolVersion": 1,
                "capabilities": ["speech", "http_tunnel"],
            ],
            "scopes": scopes,
        ])
        bridge.emitInboundFrame(environmentID: envID, socketID: activeSocketID, rawJSON: phoneHello)
        await live.waitForDrainIdle()
        return (bootstrap, gated, bridge, envID, tempDir)
    }

    @MainActor
    /// Bounded by time, so a busy machine cannot run out of turns before a frame is handled.
    private func waitUntil(_ condition: @MainActor () -> Bool, line: UInt = #line) async {
        await waitUntilPolled("the awaited session state", line: line) { condition() }
    }

    private func sentResync(_ socket: MockLiveVoiceSocketChannel, afterSeq: Int) -> Bool {
        socket.sentTexts.contains { $0.contains(#""kind":"resync""#) && $0.contains(#""afterSeq":\#(afterSeq)"#) }
    }
}

private final class LiveVoiceTestBox<T>: @unchecked Sendable {
    private let lock = NSLock()
    private var value: T

    init(_ value: T) {
        self.value = value
    }

    func withLock<R>(_ body: (inout T) -> R) -> R {
        lock.withLock { body(&value) }
    }
}

private struct StaticVoicePermissionAuthorizer: VoicePermissionAuthorizing {
    let status: VoicePermissionStatus
    func requestMicrophonePermission() async -> VoicePermissionStatus { status }
}

private final class MockLiveVoiceAudioManager: LiveVoiceAudioSessionManaging, @unchecked Sendable {
    private let lock = NSLock()
    private var _activateCount = 0
    private var _pauseCount = 0
    private var _teardownCount = 0
    private var _cutPlaybackCount = 0
    private var _lastTeardownReason: LiveVoiceAudioTeardownReason?
    private var _muted = false
    private var _speaker = true
    private var _suspendNextActivation = false
    private var _pendingActivation: CheckedContinuation<Void, Never>?

    var activateCount: Int { lock.withLock { _activateCount } }
    var pauseCount: Int { lock.withLock { _pauseCount } }
    var teardownCount: Int { lock.withLock { _teardownCount } }
    var cutPlaybackCount: Int { lock.withLock { _cutPlaybackCount } }
    var lastTeardownReason: LiveVoiceAudioTeardownReason? { lock.withLock { _lastTeardownReason } }
    var suspendNextActivation: Bool {
        get { lock.withLock { _suspendNextActivation } }
        set { lock.withLock { _suspendNextActivation = newValue } }
    }
    var hasPendingActivationContinuation: Bool { lock.withLock { _pendingActivation != nil } }

    func resumePendingActivation() {
        let cont = lock.withLock { () -> CheckedContinuation<Void, Never>? in
            let current = _pendingActivation
            _pendingActivation = nil
            return current
        }
        cont?.resume()
    }

    func activateFullDuplex(speakerEnabled: Bool, onEvent: @escaping @Sendable (LiveVoiceAudioEvent) -> Void) async throws {
        let shouldSuspend = lock.withLock { () -> Bool in
            _activateCount += 1
            _speaker = speakerEnabled
            _muted = false
            if _suspendNextActivation {
                _suspendNextActivation = false
                return true
            }
            return false
        }
        if shouldSuspend {
            await withCheckedContinuation { continuation in
                lock.withLock { _pendingActivation = continuation }
            }
        }
    }

    func setMuted(_ muted: Bool) async {
        lock.withLock { _muted = muted }
    }

    func setSpeakerEnabled(_ enabled: Bool) async {
        lock.withLock { _speaker = enabled }
    }

    func cutAssistantPlayback() async {
        lock.withLock { _cutPlaybackCount += 1 }
    }

    func pauseForInterruption() async {
        lock.withLock {
            _pauseCount += 1
            _muted = true
        }
    }

    func deactivateAndTeardown(reason: LiveVoiceAudioTeardownReason) async {
        lock.withLock {
            _teardownCount += 1
            _lastTeardownReason = reason
        }
    }
}

private final class MockLiveVoiceSocketChannel: LiveVoiceSocketChannel, @unchecked Sendable {
    private let lock = NSLock()
    private var _sentTexts: [String] = []
    private var _closed = false
    private let streamPair: (stream: AsyncStream<LiveVoiceSocketEvent>, continuation: AsyncStream<LiveVoiceSocketEvent>.Continuation)

    var sentTexts: [String] { lock.withLock { _sentTexts } }
    var events: AsyncStream<LiveVoiceSocketEvent> { streamPair.stream }

    init() {
        var cont: AsyncStream<LiveVoiceSocketEvent>.Continuation!
        let stream = AsyncStream<LiveVoiceSocketEvent> { continuation in
            cont = continuation
        }
        self.streamPair = (stream, cont)
    }

    func emitText(_ text: String) {
        streamPair.continuation.yield(.text(text))
    }

    func emitClosed(code: UInt16, reason: String) {
        streamPair.continuation.yield(.closed(code: code, reason: reason))
        streamPair.continuation.finish()
    }

    func sendText(_ text: String) async throws {
        lock.withLock { _sentTexts.append(text) }
    }

    func sendBinary(_ data: Data) async throws {}

    func close(reason: String) async {
        let shouldFinish = lock.withLock { () -> Bool in
            guard !_closed else { return false }
            _closed = true
            return true
        }
        if shouldFinish {
            streamPair.continuation.finish()
        }
    }
}

private final class MockLiveVoiceClient: GoatCoreLiveVoiceProviding, @unchecked Sendable {
    private let lock = NSLock()
    private var _openedSocketPaths: [String] = []
    private var _latestSocket: MockLiveVoiceSocketChannel?
    private var _removedKeyProviders: [LiveVoiceByokProvider] = []
    private var _settings = LiveVoiceSettings(
        hearingProvider: .local,
        speakingProvider: .auto,
        voices: ["openai": "marin"],
        models: [:]
    )
    private var _hasKey: [LiveVoiceByokProvider: Bool] = [.openai: true]
    var failNextSaveKey = false

    var openedSocketPaths: [String] { lock.withLock { _openedSocketPaths } }
    var latestSocket: MockLiveVoiceSocketChannel? { lock.withLock { _latestSocket } }
    var removedKeyProviders: [LiveVoiceByokProvider] { lock.withLock { _removedKeyProviders } }

    func fetchLiveVoiceV2Capabilities(environmentID: String) async throws -> LiveVoiceV2Capabilities {
        LiveVoiceV2Capabilities(
            features: LiveVoiceV2Features(
                canType: true,
                canSaveSummary: true,
                workScopes: [.thread, .bot],
                playbackFeedback: true,
                observations: [.thread]
            ),
            transports: [.codexWebrtc, .geminiPcm, .xaiPcm, .localStt],
            providers: [.codex, .openai, .gemini, .xai, .elevenlabs, .local],
            unavailableReason: nil
        )
    }

    func createLiveVoiceV2Session(
        environmentID: String,
        request: LiveVoiceV2StartRequest
    ) async throws -> LiveVoiceV2Started {
        LiveVoiceV2Started(
            sessionID: "sess-v2-1",
            epoch: "ep-1",
            scopeRevision: 1,
            acceptedFeatures: LiveVoiceV2Features(
                canType: true,
                canSaveSummary: false,
                workScopes: [.thread],
                playbackFeedback: true,
                observations: []
            ),
            media: .geminiPcm(format: .pcm16, sampleRateHz: 16_000),
            expiresAt: 1_799_999_999_000
        )
    }

    func openLiveVoiceV2Socket(environmentID: String, sessionID: String) async throws -> any LiveVoiceSocketChannel {
        let socket = MockLiveVoiceSocketChannel()
        lock.withLock {
            _openedSocketPaths.append(LiveVoiceV2Wire.wsPath(sessionID: sessionID))
            _latestSocket = socket
        }
        return socket
    }

    func fetchLiveVoiceCapabilities(environmentID: String) async throws -> LiveVoiceCapabilitiesSnapshot {
        LiveVoiceCapabilitiesSnapshot(
            consumerOauthProxyingAllowed: false,
            modes: [.threadLive, .botLive],
            transports: [],
            activeSessionCount: 0,
            maxConcurrentSessions: 2
        )
    }

    func bargeInLiveVoiceSession(
        environmentID: String,
        sessionID: String,
        request: LiveVoiceBargeInRequest
    ) async throws -> LiveVoiceBargeInResponse {
        LiveVoiceBargeInResponse(
            sessionID: sessionID,
            accepted: true,
            cancelledTurnID: request.expectedTurnID ?? 1,
            activeTurnID: (request.expectedTurnID ?? 1) + 1,
            state: .interrupted
        )
    }

    func stopLiveVoiceSession(environmentID: String, sessionID: String) async throws {}

    private func makeSnapshotLocked() -> LiveVoiceByokConfigSnapshot {
        let providers = LiveVoiceByokProvider.allCases.map { provider -> LiveVoiceProviderStatus in
            let stored = _hasKey[provider] ?? false
            return LiveVoiceProviderStatus(
                provider: provider,
                label: provider.displayName,
                hasStoredKey: stored,
                keySource: stored ? .vault : .none,
                ready: stored,
                supportsRealtime: provider != .elevenlabs,
                supportsStt: true,
                supportsTts: true,
                defaultVoice: provider.defaultVoiceFallback,
                voices: [LiveVoiceVoiceOption(id: provider.defaultVoiceFallback, name: provider.defaultVoiceFallback.capitalized)],
                reason: nil
            )
        }
        return LiveVoiceByokConfigSnapshot(
            consumerOauthProxyingAllowed: false,
            providers: providers,
            settings: _settings
        )
    }

    func fetchLiveVoiceByokProviders(environmentID: String) async throws -> LiveVoiceByokConfigSnapshot {
        lock.withLock { makeSnapshotLocked() }
    }

    func saveLiveVoiceByokProviderKey(
        environmentID: String,
        provider: LiveVoiceByokProvider,
        apiKey: String
    ) async throws -> LiveVoiceByokConfigSnapshot {
        try lock.withLock {
            if failNextSaveKey {
                failNextSaveKey = false
                throw LiveVoiceV2Error.serverError(code: "invalid_key", message: "Key rejected by provider.")
            }
            _hasKey[provider] = true
            return makeSnapshotLocked()
        }
    }

    func removeLiveVoiceByokProviderKey(
        environmentID: String,
        provider: LiveVoiceByokProvider
    ) async throws -> LiveVoiceByokConfigSnapshot {
        lock.withLock {
            _hasKey[provider] = false
            _removedKeyProviders.append(provider)
            return makeSnapshotLocked()
        }
    }

    func updateLiveVoiceByokSettings(
        environmentID: String,
        settings: LiveVoiceSettings
    ) async throws -> LiveVoiceByokConfigSnapshot {
        lock.withLock {
            _settings = settings
            return makeSnapshotLocked()
        }
    }

    func fetchLiveVoiceByokProviderVoices(
        environmentID: String,
        provider: LiveVoiceByokProvider
    ) async throws -> [LiveVoiceVoiceOption] {
        [LiveVoiceVoiceOption(id: "voice-1", name: "Studio Voice", category: "custom")]
    }

    func synthesizeLiveVoiceByokTts(
        environmentID: String,
        request: LiveVoiceTtsRequest
    ) async throws -> Data {
        Data([0x49, 0x44, 0x33])
    }
}
