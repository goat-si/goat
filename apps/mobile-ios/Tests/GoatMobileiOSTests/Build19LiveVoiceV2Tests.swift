#if canImport(AVFoundation)
import AVFoundation
#endif
import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Build 19 P0-C8 + P1-C10 regression tests for iOS Live Voice V2 real AVAudioEngine/PlayerNode,
/// downlink/uplink binary PCM routing, barge-in flush, interruption/recovery, and Thread Detail entry.
final class Build19LiveVoiceV2Tests: XCTestCase {

    private func sourcesRoot() -> URL {
        URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .appendingPathComponent("Sources")
    }

    // MARK: - P0-C8: Downlink Binary PCM Routing, Sample Rate, Alignment & Barge-In Cut Gate

    @MainActor
    func testDownlinkBinaryPcmIsRoutedToAudioPlaybackWithNegotiatedSampleRateAndBargeInGate() async throws {
        let sourceURL = sourcesRoot().appendingPathComponent("Features/Voice/LiveVoiceV2SessionController.swift")
        let source = try String(contentsOf: sourceURL, encoding: .utf8)
        XCTAssertFalse(
            source.contains("case .opened, .binary: break"),
            "LiveVoiceV2SessionController must not silently drop .binary downlink PCM frames"
        )

        let client = Build19MockLiveVoiceClient()
        let audio = Build19MockLiveVoiceAudioManager()
        let controller = LiveVoiceV2SessionController(
            client: client,
            audioManager: audio,
            permissionAuthorizer: Build19StaticPermissionAuthorizer(status: .granted),
            reconnectDelayNanoseconds: 0
        )

        let target = LiveVoiceV2Target(environmentID: "env-1", threadID: "thr-1", title: "Voice Thread")
        await controller.startSession(
            target: target,
            offer: .geminiPcm(format: .pcm16, sampleRateHz: 16_000)
        )
        XCTAssertEqual(controller.phase, .listening)
        XCTAssertEqual(controller.downlinkSampleRateHz, 24_000)

        let socket = try XCTUnwrap(client.latestSocket)
        socket.emitText(#"{"v":2,"sessionId":"b19-sess-1","epoch":"ep-1","seq":1,"scopeRevision":1,"payload":{"kind":"phase","turnId":"t-1","outputGeneration":"gen-1","input":"listening","output":"playing"}}"#)
        await waitUntil { controller.phase == .speaking }
        XCTAssertTrue(controller.canBargeIn)

        // 1. Valid 24 kHz PCM16 tone chunk routes to audio playback and drives speaking level.
        let pcmChunk = Self.makeSinePcm16(sampleCount: 480, amplitude: 16_000)
        socket.emitBinary(pcmChunk)
        await waitUntil { audio.enqueuedDownlink.count == 1 }

        XCTAssertEqual(audio.enqueuedDownlink.count, 1)
        XCTAssertEqual(audio.enqueuedDownlink.first?.data, pcmChunk)
        XCTAssertEqual(audio.enqueuedDownlink.first?.sampleRateHz, 24_000)
        XCTAssertEqual(controller.receivedAudioChunkCount, 1)
        XCTAssertEqual(controller.receivedAudioByteCount, pcmChunk.count)
        XCTAssertGreaterThan(controller.audioLevel, 0.05)

        // 2. Odd-length binary chunk trims stray trailing byte to preserve PCM16 alignment.
        var oddChunk = Self.makeSinePcm16(sampleCount: 40, amplitude: 8_000)
        oddChunk.append(0xAB)
        socket.emitBinary(oddChunk)
        await waitUntil { audio.enqueuedDownlink.count == 2 }
        XCTAssertEqual(audio.enqueuedDownlink[1].data.count, 80)
        XCTAssertEqual(audio.enqueuedDownlink[1].data.count % 2, 0)

        // 3. Barge-in immediately flushes playback, clears canBargeIn (preventing duplicate interrupt),
        //    and drops subsequent in-flight downlink PCM for the cut generation.
        await controller.bargeIn(reason: "user_barge_in")
        XCTAssertEqual(audio.cutPlaybackCount, 1)
        XCTAssertTrue(controller.isOutputCut)
        XCTAssertFalse(controller.canBargeIn, "bargeIn() must clear activeOutputGeneration so canBargeIn becomes false")
        XCTAssertEqual(controller.phase, .listening)

        let interruptsBeforeSecondTap = socket.sentTexts.filter { $0.contains(#""kind":"interrupt""#) }.count
        await controller.bargeIn(reason: "duplicate_tap")
        let interruptsAfterSecondTap = socket.sentTexts.filter { $0.contains(#""kind":"interrupt""#) }.count
        XCTAssertEqual(interruptsBeforeSecondTap, 1)
        XCTAssertEqual(interruptsAfterSecondTap, 1, "Duplicate bargeIn must not send duplicate interrupt frames")

        socket.emitBinary(pcmChunk)
        await waitUntil { controller.droppedCutAudioChunkCount == 1 }
        XCTAssertEqual(audio.enqueuedDownlink.count, 2, "Stale cut-generation PCM must not reach playback")
        XCTAssertEqual(controller.droppedCutAudioChunkCount, 1)

        // 4. A new outputGeneration lifts the cut gate and resumes downlink PCM playback cleanly.
        socket.emitText(#"{"v":2,"sessionId":"b19-sess-1","epoch":"ep-1","seq":2,"scopeRevision":1,"payload":{"kind":"phase","turnId":"t-2","outputGeneration":"gen-2","input":"listening","output":"playing"}}"#)
        await waitUntil { controller.phase == .speaking && !controller.isOutputCut }
        XCTAssertTrue(controller.canBargeIn)
        socket.emitBinary(pcmChunk)
        await waitUntil { audio.enqueuedDownlink.count == 3 }
        XCTAssertEqual(audio.enqueuedDownlink.count, 3)

        // 5. Server-initiated output=.cut also immediately flushes local playback buffers.
        socket.emitText(#"{"v":2,"sessionId":"b19-sess-1","epoch":"ep-1","seq":3,"scopeRevision":1,"payload":{"kind":"phase","turnId":"t-2","outputGeneration":"gen-2","input":"speech","output":"cut"}}"#)
        await waitUntil { audio.cutPlaybackCount == 2 }
        XCTAssertEqual(audio.cutPlaybackCount, 2)
        XCTAssertTrue(controller.isOutputCut)
        XCTAssertFalse(controller.canBargeIn)

        await controller.endSession()
    }

    // MARK: - P0-C8: Uplink Binary PCM Routing, Strict FIFO Queue, Backpressure & Error Recovery

    @MainActor
    func testUplinkCapturedPcmRoutesOverBinarySocketWithChunkingMuteFactoryAndErrorRecovery() async throws {
        let client = Build19MockLiveVoiceClient()
        let customFactory = Build19MockSocketFactory()
        let audio = Build19MockLiveVoiceAudioManager()
        let controller = LiveVoiceV2SessionController(
            client: client,
            audioManager: audio,
            permissionAuthorizer: Build19StaticPermissionAuthorizer(status: .granted),
            socketFactory: customFactory,
            reconnectDelayNanoseconds: 0
        )

        let target = LiveVoiceV2Target(environmentID: "env-1", threadID: "thr-1", title: "Uplink Thread")
        await controller.startBestPcmSession(target: target)
        XCTAssertEqual(controller.phase, .listening)
        XCTAssertEqual(customFactory.openedSessionIDs, ["b19-sess-1"], "Injected LiveVoiceSocketChannelFactory seam must be used")
        XCTAssertEqual(client.lastStartRequest?.media, .geminiPcm(format: .pcm16, sampleRateHz: 16_000))

        let socket = try XCTUnwrap(customFactory.latestSocket)

        // Oversized capture (> preferredUplinkChunkBytes = 3200B) splits cleanly in strict FIFO order.
        let largeUplink = Self.makeSinePcm16(sampleCount: 2_000, amplitude: 10_000) // 4,000 bytes
        audio.emit(.capturedPcm16(largeUplink, sampleRateHz: 16_000))
        await waitUntil { socket.sentBinaries.count == 2 && controller.sentAudioChunkCount == 2 }

        XCTAssertEqual(socket.sentBinaries.count, 2)
        XCTAssertEqual(socket.sentBinaries[0].count, LiveVoicePcmConstants.preferredUplinkChunkBytes)
        XCTAssertEqual(socket.sentBinaries[1].count, 800)
        XCTAssertEqual(socket.sentBinaries[0] + socket.sentBinaries[1], largeUplink)
        XCTAssertEqual(controller.sentAudioChunkCount, 2)
        XCTAssertEqual(controller.sentAudioByteCount, 4_000)

        // Muting suppresses uplink binary audio completely.
        await controller.setMuted(true)
        audio.emit(.capturedPcm16(Self.makeSinePcm16(sampleCount: 320, amplitude: 12_000), sampleRateHz: 16_000))
        await waitUntil(maxYields: 20) { false }
        XCTAssertEqual(socket.sentBinaries.count, 2)

        // Unmuting resumes uplink binary streaming.
        await controller.setMuted(false)
        let smallUplink = Self.makeSinePcm16(sampleCount: 320, amplitude: 12_000)
        audio.emit(.capturedPcm16(smallUplink, sampleRateHz: 16_000))
        await waitUntil { socket.sentBinaries.count == 3 }
        XCTAssertEqual(socket.sentBinaries[2], smallUplink)

        // Fatal sendBinary error + simultaneous socket .closed event must coalesce into ONE reconnect (not failSession).
        socket.failNextBinarySend = true
        audio.emit(.capturedPcm16(smallUplink, sampleRateHz: 16_000))
        socket.emitClosed(code: 1006, reason: "simultaneous_drop")
        await waitUntil(maxYields: 128) { controller.reconnectCount == 1 && controller.phase == .listening }
        XCTAssertEqual(controller.reconnectCount, 1)
        XCTAssertEqual(controller.phase, .listening)

        await controller.endSession()
    }

    func testUplinkQueueEnforcesStrictFifoAndAccurateBackpressureDropCount() async {
        let queue = LiveVoiceUplinkQueue(capacity: 2)
        let c1 = Data([1, 0])
        let c2 = Data([2, 0])
        let c3 = Data([3, 0])

        XCTAssertFalse(queue.enqueue(c1))
        XCTAssertFalse(queue.enqueue(c2))
        XCTAssertTrue(queue.enqueue(c3), "3rd chunk into cap-2 queue must evict oldest chunk")
        XCTAssertEqual(queue.droppedCount, 1)

        let firstOut = await queue.next()
        let secondOut = await queue.next()
        XCTAssertEqual(firstOut, c2)
        XCTAssertEqual(secondOut, c3)
        queue.finish()
        let done = await queue.next()
        XCTAssertNil(done)
    }

    // MARK: - P0-C8: Interruption Recovery, Discovery Cancellation & Per-Env Capability Refresh

    @MainActor
    func testInterruptionShouldResumeFalseReactivatesOnExplicitUnmuteAndFailsClosedOnError() async throws {
        let client = Build19MockLiveVoiceClient()
        let audio = Build19MockLiveVoiceAudioManager()
        let controller = LiveVoiceV2SessionController(
            client: client,
            audioManager: audio,
            permissionAuthorizer: Build19StaticPermissionAuthorizer(status: .granted),
            reconnectDelayNanoseconds: 0
        )
        let target = LiveVoiceV2Target(environmentID: "env-1", threadID: "thr-1", title: "Interrupt Test")
        await controller.startSession(target: target, offer: .geminiPcm(format: .pcm16, sampleRateHz: 16_000))
        XCTAssertEqual(audio.activateCount, 1)

        // Interruption begins, then ends with shouldResume == false -> remains muted & paused.
        await controller.handleAudioInterruption(began: true, shouldResume: false)
        XCTAssertEqual(audio.pauseCount, 1)
        XCTAssertTrue(controller.isMuted)
        await controller.handleAudioInterruption(began: false, shouldResume: false)
        XCTAssertEqual(audio.activateCount, 1)
        XCTAssertTrue(controller.isMuted)

        // User explicitly unmutes -> reactivates audioManager instead of leaving session silently deaf.
        await controller.setMuted(false)
        XCTAssertEqual(audio.activateCount, 2)
        XCTAssertFalse(controller.isMuted)

        // If reactivation fails during interruption resume, controller surfaces explicit recoverable error.
        await controller.handleAudioInterruption(began: true, shouldResume: false)
        audio.failNextActivation = true
        await controller.handleAudioInterruption(began: false, shouldResume: true)
        XCTAssertEqual(controller.phase, .error)
        XCTAssertEqual(controller.errorCause, .micBusy)
    }

    @MainActor
    func testStartBestPcmSessionCancellationMidDiscoveryAndRetryRefreshesCapabilities() async throws {
        let client = Build19MockLiveVoiceClient()
        let audio = Build19MockLiveVoiceAudioManager()
        let controller = LiveVoiceV2SessionController(
            client: client,
            audioManager: audio,
            permissionAuthorizer: Build19StaticPermissionAuthorizer(status: .granted),
            reconnectDelayNanoseconds: 0
        )
        let target = LiveVoiceV2Target(environmentID: "env-1", threadID: "thr-1", title: "Discovery Guard")

        // 1. Suspend capability discovery, then endSession() concurrently: mic must NEVER activate.
        client.suspendNextCapabilities = true
        let startTask = Task { @MainActor in
            await controller.startBestPcmSession(target: target)
        }
        await waitUntil { client.hasPendingCapabilitiesContinuation }
        XCTAssertEqual(controller.phase, .connecting, "Must enter .connecting before capability discovery awaits")

        await controller.endSession(reason: "user_cancelled_discovery")
        client.resumePendingCapabilities(with: .success(client.defaultCapabilities))
        await startTask.value

        XCTAssertEqual(controller.phase, .idle)
        XCTAssertEqual(audio.activateCount, 0, "Cancelled discovery must never activate microphone")

        // 2. Initial local_stt-only capabilities -> retryLastSession refreshes capabilities and upgrades to gemini_pcm.
        client.overrideTransports = [.localStt]
        await controller.startBestPcmSession(target: target)
        XCTAssertEqual(client.lastStartRequest?.media, .localStt(format: .pcm16, sampleRateHz: 16_000))

        client.overrideTransports = [.geminiPcm, .localStt]
        await controller.retryLastSession(fallbackTarget: target)
        XCTAssertEqual(
            client.lastStartRequest?.media,
            .geminiPcm(format: .pcm16, sampleRateHz: 16_000),
            "retryLastSession must refresh capabilities so newly configured BYOK providers are negotiated"
        )
        await controller.endSession()
    }

    func testPreferredPcmOfferNegotiationOrder() {
        let feats = LiveVoiceV2Features(canType: true, canSaveSummary: false, workScopes: [.thread], playbackFeedback: true, observations: [])
        let allCaps = LiveVoiceV2Capabilities(features: feats, transports: [.localStt, .xaiPcm, .geminiPcm], providers: [.gemini, .xai, .local])
        XCTAssertEqual(
            LiveVoiceV2SessionController.preferredPcmOffer(for: allCaps),
            .geminiPcm(format: .pcm16, sampleRateHz: 16_000)
        )

        let xaiOnly = LiveVoiceV2Capabilities(features: feats, transports: [.localStt, .xaiPcm], providers: [.xai, .local])
        XCTAssertEqual(
            LiveVoiceV2SessionController.preferredPcmOffer(for: xaiOnly),
            .xaiPcm(format: .pcm16, sampleRateHz: 16_000)
        )

        let localOnly = LiveVoiceV2Capabilities(features: feats, transports: [.localStt], providers: [.local])
        XCTAssertEqual(
            LiveVoiceV2SessionController.preferredPcmOffer(for: localOnly),
            .localStt(format: .pcm16, sampleRateHz: 16_000)
        )

        XCTAssertEqual(
            LiveVoiceV2SessionController.preferredPcmOffer(for: nil),
            .localStt(format: .pcm16, sampleRateHz: 16_000)
        )
    }

    // MARK: - P0-C8: Real AVFoundation Audio Engine, Codec, Interleaved Fallback, Backpressure & Teardown

    func testAudioSessionInvariantsNoSelfRouteLoopAndRealEngineGraph() throws {
        let sourceURL = sourcesRoot().appendingPathComponent("Features/Voice/LiveVoiceV2AudioSession.swift")
        let source = try String(contentsOf: sourceURL, encoding: .utf8)
        let graph = try String(contentsOf: sourcesRoot().appendingPathComponent("Features/Voice/LiveVoiceEngineGraph.swift"), encoding: .utf8)
        XCTAssertTrue(source.contains("try LiveVoiceEngineGraph("), "LiveVoiceV2AudioSession must run on the engine graph")
        XCTAssertTrue(graph.contains("= AVAudioEngine()"), "LiveVoiceEngineGraph must wire a real AVAudioEngine")
        XCTAssertTrue(graph.contains("= AVAudioPlayerNode()"), "LiveVoiceEngineGraph must wire a real AVAudioPlayerNode")
        XCTAssertTrue(graph.contains(".installTap("), "LiveVoiceEngineGraph must install an inputNode capture tap")
        XCTAssertTrue(graph.contains("setVoiceProcessingEnabled(true)"), "LiveVoiceEngineGraph must configure voice-processing IO AEC")
        XCTAssertTrue(source.contains("engineQueue"), "LiveVoiceV2AudioSession must serialize engine mutations on engineQueue")
        XCTAssertTrue(source.contains("isAudioSessionActive"), "LiveVoiceV2AudioSession must track AVAudioSession activation independently")
        XCTAssertFalse(
            source.contains("case .newDeviceAvailable, .categoryChange, .override:"),
            "Route change observer must not map .override/.categoryChange into self-reinforcing engine rebuild loops"
        )
    }

    #if canImport(AVFoundation)
    func testPcm16CodecResamplingInterleavedFallbackAndAVFoundationAudioManagerBackpressureAndFlush() async throws {
        // 1. PCM16 LE -> Float32 AVAudioPCMBuffer conversion fidelity.
        let tone24k = Self.makeSinePcm16(sampleCount: 480, amplitude: 16_384)
        let floatBuf = try XCTUnwrap(LiveVoiceV2PcmAudioCodec.pcm16DataToFloat32Buffer(tone24k, sampleRateHz: 24_000))
        XCTAssertEqual(Int(floatBuf.frameLength), 480)
        XCTAssertEqual(floatBuf.format.sampleRate, 24_000, accuracy: 0.5)
        XCTAssertEqual(floatBuf.format.channelCount, 1)

        // 2. Interleaved stereo Float32 buffer through linearResampleFloat32Fallback (no OOB read!).
        let stereoInterleavedFmt = try XCTUnwrap(
            AVAudioFormat(commonFormat: .pcmFormatFloat32, sampleRate: 48_000, channels: 2, interleaved: true)
        )
        let stereoBuffer = try XCTUnwrap(AVAudioPCMBuffer(pcmFormat: stereoInterleavedFmt, frameCapacity: 480))
        stereoBuffer.frameLength = 480
        if let base = stereoBuffer.floatChannelData?[0] {
            for i in 0..<480 {
                let v = Float(0.5 * sin(Double(i) / 48.0 * 2.0 * Double.pi))
                base[i * 2] = v
                base[i * 2 + 1] = v
            }
        }
        let stereoPcm = try XCTUnwrap(
            LiveVoiceV2PcmAudioCodec.linearResampleFloat32Fallback(stereoBuffer, targetRate: 16_000)
        )
        XCTAssertEqual(stereoPcm.count, 320) // 160 samples @ 16 kHz = 320 bytes
        XCTAssertGreaterThan(LiveVoiceV2PcmAudioCodec.normalizedRmsLevel(pcm16Data: stereoPcm), 0.1)
        // Non-positive / non-finite targetRate must fail closed returning nil (never trap).
        XCTAssertNil(LiveVoiceV2PcmAudioCodec.linearResampleFloat32Fallback(stereoBuffer, targetRate: 0))
        XCTAssertNil(LiveVoiceV2PcmAudioCodec.linearResampleFloat32Fallback(stereoBuffer, targetRate: -16_000))
        XCTAssertNil(LiveVoiceV2PcmAudioCodec.linearResampleFloat32Fallback(stereoBuffer, targetRate: .nan))
        XCTAssertNil(LiveVoiceV2PcmAudioCodec.linearResampleFloat32Fallback(stereoBuffer, targetRate: .infinity))

        // 3. Hardware 48 kHz Float32 input buffer -> 16 kHz mono Int16 LE uplink conversion.
        let hwFormat = try XCTUnwrap(AVAudioFormat(commonFormat: .pcmFormatFloat32, sampleRate: 48_000, channels: 1, interleaved: false))
        let hwBuffer = try XCTUnwrap(AVAudioPCMBuffer(pcmFormat: hwFormat, frameCapacity: 1_920))
        hwBuffer.frameLength = 1_920
        if let ch = hwBuffer.floatChannelData?[0] {
            for i in 0..<1_920 {
                ch[i] = Float(0.5 * sin(Double(i) / 48.0 * 2.0 * Double.pi))
            }
        }
        var converter: AVAudioConverter?
        let uplinkPcm = try XCTUnwrap(LiveVoiceV2PcmAudioCodec.convertInputBufferToPcm16Data(hwBuffer, converterCache: &converter))
        XCTAssertEqual(uplinkPcm.count % 2, 0)
        XCTAssertGreaterThan(uplinkPcm.count, 900)
        XCTAssertLessThanOrEqual(uplinkPcm.count, 1_600)
        XCTAssertGreaterThan(LiveVoiceV2PcmAudioCodec.normalizedRmsLevel(pcm16Data: uplinkPcm), 0.1)

        // 4. Real AVFoundationLiveVoiceAudioManager in headlessEngine mode:
        // activation, uplink tap pipeline, mute suppression, format switch flush, backpressure & barge-in flush.
        let manager = AVFoundationLiveVoiceAudioManager(
            hardwareMode: .headlessEngine,
            maxPendingDownlinkBuffers: 2,
            maxPendingDownlinkBytes: 4_096
        )
        let eventBox = Build19Box<[LiveVoiceAudioEvent]>([])
        try await manager.activateFullDuplex(speakerEnabled: true) { event in
            eventBox.withLock { $0.append(event) }
        }

        manager.processCapturedInputBuffer(hwBuffer)
        let eventsAfterCapture = eventBox.withLock { $0 }
        XCTAssertTrue(eventsAfterCapture.contains { if case .inputLevel(let lvl) = $0 { return lvl > 0.1 } else { return false } })
        XCTAssertTrue(eventsAfterCapture.contains { if case .capturedPcm16(let d, let sr) = $0 { return sr == 16_000 && !d.isEmpty && d.count % 2 == 0 } else { return false } })

        await manager.setMuted(true)
        let capturedCountBeforeMute = eventBox.withLock { events in
            events.filter { if case .capturedPcm16 = $0 { return true } else { return false } }.count
        }
        manager.processCapturedInputBuffer(hwBuffer)
        let capturedCountAfterMute = eventBox.withLock { events in
            events.filter { if case .capturedPcm16 = $0 { return true } else { return false } }.count
        }
        XCTAssertEqual(capturedCountBeforeMute, capturedCountAfterMute)

        // Downlink enqueue + dynamic sample-rate switch flushes prior rate cleanly + backpressure cap=2.
        let chunk = Self.makeSinePcm16(sampleCount: 480, amplitude: 12_000) // 960 bytes
        await manager.enqueueDownlinkPcm16(chunk, sampleRateHz: 24_000)
        await manager.enqueueDownlinkPcm16(chunk, sampleRateHz: 16_000) // switches 24k -> 16k (flushes old gen, enqueues 1)
        await manager.enqueueDownlinkPcm16(chunk, sampleRateHz: 16_000) // enqueues 2 (at cap=2)
        await manager.enqueueDownlinkPcm16(chunk, sampleRateHz: 16_000) // 3rd exceeds cap=2 -> dropped

        let diagBeforeFlush = await manager.audioDiagnosticsSnapshot()
        XCTAssertTrue(diagBeforeFlush.isActivated)
        XCTAssertEqual(diagBeforeFlush.configuredDownlinkSampleRateHz, 16_000)
        XCTAssertEqual(diagBeforeFlush.pendingDownlinkBuffers, 2)
        XCTAssertEqual(diagBeforeFlush.droppedBackpressureBuffers, 1)

        // Barge-in flush clears pending queue immediately and increments generation; stale drain is ignored.
        let oldGen = diagBeforeFlush.playbackGeneration
        await manager.cutAssistantPlayback()
        manager.simulateHeadlessPlaybackDrain(generation: oldGen, byteCount: chunk.count)

        let diagAfterFlush = await manager.audioDiagnosticsSnapshot()
        XCTAssertEqual(diagAfterFlush.pendingDownlinkBuffers, 0)
        XCTAssertEqual(diagAfterFlush.pendingDownlinkBytes, 0)
        XCTAssertEqual(diagAfterFlush.completedDownlinkBuffers, 0, "Stale pre-flush completion must be ignored")
        XCTAssertGreaterThan(diagAfterFlush.playbackGeneration, oldGen)

        // Pause for interruption + deterministic idempotent teardown.
        await manager.pauseForInterruption()
        await manager.deactivateAndTeardown(reason: .enteredBackground)
        await manager.deactivateAndTeardown(reason: .userEnded)
        let finalDiag = await manager.audioDiagnosticsSnapshot()
        XCTAssertFalse(finalDiag.isActivated)
        XCTAssertFalse(finalDiag.isAudioSessionActive)
        XCTAssertEqual(finalDiag.pendingDownlinkBuffers, 0)
    }
    #endif

    // MARK: - P1-C10: Thread Detail Live Voice Entry Policy, Store Lifecycle & Light/Dark UI

    func testThreadDetailComposerWiresLiveVoiceEntryWithoutFullScreenCoverOnDisappearKill() throws {
        let entryURL = sourcesRoot().appendingPathComponent("Features/Voice/ThreadLiveVoiceEntryView.swift")
        XCTAssertTrue(FileManager.default.fileExists(atPath: entryURL.path))
        let entrySource = try String(contentsOf: entryURL, encoding: .utf8)
        XCTAssertFalse(
            entrySource.contains("endAndDismiss(reason: \"view_disappeared\")"),
            "ThreadLiveVoicePresentationModifier must not tear down fullScreenCover sessions on .onDisappear"
        )
        XCTAssertTrue(
            entrySource.contains("handlesBackgroundTransitions: false"),
            "ThreadLiveVoicePresentationModifier must deduplicate background teardown with LiveVoiceV2OverlayView"
        )

        let overlayURL = sourcesRoot().appendingPathComponent("Features/Voice/LiveVoiceV2OverlayView.swift")
        let overlaySource = try String(contentsOf: overlayURL, encoding: .utf8)
        XCTAssertFalse(
            overlaySource.contains(".opacity(isDisabled ? 0.38 : 1.0)"),
            "LiveVoiceV2OverlayView dock must use opaque disabled colors without murky 0.38 opacity"
        )

        let composerURL = sourcesRoot().appendingPathComponent("Features/Threads/Detail/ThreadComposerBarView.swift")
        let composerSource = try String(contentsOf: composerURL, encoding: .utf8)
        XCTAssertTrue(composerSource.contains("ThreadLiveVoice"))
    }

    func testThreadLiveVoiceEntryPolicyMatchesRnRulesAndUnwrapsHostScopedIDs() {
        let scoped = ThreadLiveVoiceEntryPolicy.resolve(
            threadID: "env-mac::thr-42",
            machineID: nil,
            loadedMachineID: "env-fallback",
            threadTitle: "Fix Audio Engine",
            draftText: "   ",
            hasStagedAttachments: false,
            isEditingQueuedMessage: false,
            isThreadLoaded: true,
            isSending: false,
            isDictationBusy: false,
            connection: ComposerConnectionState(phase: .connected, machineLabel: "Mac Studio"),
            isMachineOffline: false,
            isStagingAttachments: false,
            awaitingQuestionAnswer: false,
            isSessionActive: false
        )
        XCTAssertEqual(
            scoped,
            .liveVoice(
                target: LiveVoiceV2Target(environmentID: "env-mac", threadID: "thr-42", title: "Fix Audio Engine"),
                enabled: true,
                isSessionActive: false
            )
        )

        // Non-empty draft, staged attachment, queued edit, or remote thread -> .standardSend.
        XCTAssertEqual(
            ThreadLiveVoiceEntryPolicy.resolve(
                threadID: "thr-42", machineID: "env-mac", loadedMachineID: nil, threadTitle: "T",
                draftText: "hello", hasStagedAttachments: false, isEditingQueuedMessage: false,
                isThreadLoaded: true, isSending: false, isDictationBusy: false,
                connection: .connected, awaitingQuestionAnswer: false, isSessionActive: false
            ),
            .standardSend
        )
        XCTAssertEqual(
            ThreadLiveVoiceEntryPolicy.resolve(
                threadID: "goat2-remote:node-2:thr-99", machineID: "env-mac", loadedMachineID: nil, threadTitle: "Remote",
                draftText: "", hasStagedAttachments: false, isEditingQueuedMessage: false,
                isThreadLoaded: true, isSending: false, isDictationBusy: false,
                connection: .connected, awaitingQuestionAnswer: false, isSessionActive: false
            ),
            .standardSend
        )

        // Machine offline or staging attachments disables new call while idle.
        let machineOffline = ThreadLiveVoiceEntryPolicy.resolve(
            threadID: "thr-42", machineID: "env-mac", loadedMachineID: nil, threadTitle: "T",
            draftText: "", hasStagedAttachments: false, isEditingQueuedMessage: false,
            isThreadLoaded: true, isSending: false, isDictationBusy: false,
            connection: .connected, isMachineOffline: true, isStagingAttachments: false,
            awaitingQuestionAnswer: false, isSessionActive: false
        )
        if case .liveVoice(_, let enabled, _) = machineOffline {
            XCTAssertFalse(enabled)
        } else {
            XCTFail("Expected disabled .liveVoice when machine is offline")
        }

        let staging = ThreadLiveVoiceEntryPolicy.resolve(
            threadID: "thr-42", machineID: "env-mac", loadedMachineID: nil, threadTitle: "T",
            draftText: "", hasStagedAttachments: false, isEditingQueuedMessage: false,
            isThreadLoaded: true, isSending: false, isDictationBusy: false,
            connection: .connected, isMachineOffline: false, isStagingAttachments: true,
            awaitingQuestionAnswer: false, isSessionActive: false
        )
        if case .liveVoice(_, let enabled, _) = staging {
            XCTAssertFalse(enabled)
        } else {
            XCTFail("Expected disabled .liveVoice while staging attachments")
        }

        // Offline active call remains enabled so user can re-open minimized pill.
        let offlineActive = ThreadLiveVoiceEntryPolicy.resolve(
            threadID: "thr-42", machineID: "env-mac", loadedMachineID: nil, threadTitle: "T",
            draftText: "", hasStagedAttachments: false, isEditingQueuedMessage: false,
            isThreadLoaded: true, isSending: false, isDictationBusy: false,
            connection: ComposerConnectionState(phase: .offline), awaitingQuestionAnswer: false, isSessionActive: true
        )
        if case .liveVoice(_, let enabled, let active) = offlineActive {
            XCTAssertTrue(enabled)
            XCTAssertTrue(active)
        } else {
            XCTFail("Expected enabled .liveVoice to re-open active call")
        }
    }

    @MainActor
    func testThreadLiveVoiceSessionStoreMinimizeResumeWithoutRestartAndTeardown() async throws {
        let client = Build19MockLiveVoiceClient()
        let audio = Build19MockLiveVoiceAudioManager()
        let store = ThreadLiveVoiceSessionStore(
            audioManagerFactory: { audio },
            permissionAuthorizer: Build19StaticPermissionAuthorizer(status: .granted)
        )
        let target = LiveVoiceV2Target(environmentID: "env-1", threadID: "thr-1", title: "Thread Voice")

        store.openOrResume(target: target, computerName: "Mac Studio", client: client)
        await waitUntil { store.controller?.phase == .listening }
        XCTAssertTrue(store.isExpanded)
        XCTAssertTrue(store.isSessionActive)
        XCTAssertFalse(store.showsMinimizedPill)
        XCTAssertEqual(audio.activateCount, 1)

        // Minimizing collapses overlay to compact pill without tearing down audio or restarting session.
        store.minimize()
        XCTAssertFalse(store.isExpanded)
        XCTAssertTrue(store.showsMinimizedPill)
        XCTAssertEqual(audio.teardownCount, 0)

        // Tapping Live Voice trigger again re-expands the exact same controller without restarting.
        let originalController = store.controller
        store.openOrResume(target: target, computerName: "Mac Studio", client: client)
        XCTAssertTrue(store.isExpanded)
        XCTAssertTrue(store.controller === originalController)
        XCTAssertEqual(audio.activateCount, 1)

        await store.endAndDismiss(reason: "user_end")
        XCTAssertFalse(store.isExpanded)
        XCTAssertFalse(store.isSessionActive)
        XCTAssertNil(store.controller)
        XCTAssertEqual(audio.teardownCount, 1)

        // Unattached (Preview) client fails closed with .setupNeeded (never silently falls back to dictation).
        store.openOrResume(target: target, computerName: "Preview", client: nil)
        await waitUntil { store.controller?.phase == .error }
        XCTAssertEqual(store.controller?.phase, .error)
        XCTAssertEqual(store.controller?.errorCause, .setupNeeded)
        await store.endAndDismiss(reason: "user_end")
    }

    @MainActor
    func testThreadLiveVoiceEntryLightDarkContrastAndAllSixVoiceStatesConstructCleanly() async throws {
        for palette in [GoatColorPalette.light, GoatColorPalette.dark] {
            let style = ComposerCapsuleStyle.resolved(for: palette)
            XCTAssertGreaterThanOrEqual(
                style.sendEnabledForeground.contrastRatio(against: style.sendEnabledBackground),
                4.5,
                "Enabled Live Voice waveform trigger must satisfy WCAG AA >= 4.5:1"
            )
            XCTAssertGreaterThanOrEqual(
                palette.foreground.contrastRatio(against: palette.card),
                4.5,
                "Minimized Live Voice pill text must satisfy WCAG AA >= 4.5:1"
            )
            XCTAssertGreaterThanOrEqual(
                palette.danger.contrastRatio(against: palette.card),
                4.5,
                "Error Live Voice status must satisfy WCAG AA >= 4.5:1"
            )
        }

        let client = Build19MockLiveVoiceClient()
        let audio = Build19MockLiveVoiceAudioManager()
        let store = ThreadLiveVoiceSessionStore(
            audioManagerFactory: { audio },
            permissionAuthorizer: Build19StaticPermissionAuthorizer(status: .granted)
        )
        let target = LiveVoiceV2Target(environmentID: "env-1", threadID: "thr-1", title: "Six States")

        // Render helper installing each view in a real SwiftUI environment (zero State/Environment warnings).
        func assertRenders<V: View>(_ view: V, size: CGSize, label: String) {
            for (schemeName, palette) in [("light", GoatColorPalette.light), ("dark", GoatColorPalette.dark)] {
                let renderer = ImageRenderer(
                    content: view
                        .frame(width: size.width, height: size.height)
                        .environment(\.goatPalette, palette)
                )
                renderer.scale = 1
                XCTAssertNotNil(renderer.cgImage, "\(label) must render cleanly in \(schemeName) mode")
            }
        }

        // State 1: connecting (suspended discovery)
        client.suspendNextCapabilities = true
        store.openOrResume(target: target, computerName: "Mac Studio", client: client)
        await waitUntil { store.controller?.phase == .connecting }
        store.minimize()
        XCTAssertEqual(store.controller?.phase, .connecting)
        assertRenders(ThreadLiveVoicePillView(store: store), size: CGSize(width: 360, height: 64), label: "Pill connecting")

        // State 2: listening
        client.resumePendingCapabilities(with: .success(client.defaultCapabilities))
        await waitUntil { store.controller?.phase == .listening }
        let controller = try XCTUnwrap(store.controller)
        let byok = try XCTUnwrap(store.byokViewModel)
        assertRenders(ThreadLiveVoicePillView(store: store), size: CGSize(width: 360, height: 64), label: "Pill listening")
        assertRenders(
            LiveVoiceV2OverlayView(controller: controller, byokViewModel: byok, target: target, handlesBackgroundTransitions: false, onMinimize: {}, onDismiss: {}),
            size: CGSize(width: 390, height: 760),
            label: "Overlay listening"
        )

        // State 3: speaking
        let socket = try XCTUnwrap(client.latestSocket)
        socket.emitText(#"{"v":2,"sessionId":"b19-sess-1","epoch":"ep-1","seq":1,"scopeRevision":1,"payload":{"kind":"phase","turnId":"t-1","outputGeneration":"gen-1","input":"listening","output":"playing"}}"#)
        await waitUntil { controller.phase == .speaking }
        XCTAssertTrue(controller.canBargeIn)
        assertRenders(ThreadLiveVoicePillView(store: store), size: CGSize(width: 360, height: 64), label: "Pill speaking")
        assertRenders(
            LiveVoiceV2OverlayView(controller: controller, byokViewModel: byok, target: target, handlesBackgroundTransitions: false, onMinimize: {}, onDismiss: {}),
            size: CGSize(width: 390, height: 760),
            label: "Overlay speaking"
        )

        // State 4: barge-in -> listening with cut gate
        await controller.bargeIn(reason: "ui_barge_in")
        XCTAssertEqual(controller.phase, .listening)
        XCTAssertFalse(controller.canBargeIn)
        assertRenders(ThreadLiveVoicePillView(store: store), size: CGSize(width: 360, height: 64), label: "Pill post-barge-in")

        // State 5: muted
        await controller.setMuted(true)
        XCTAssertTrue(controller.isMuted)
        assertRenders(ThreadLiveVoicePillView(store: store), size: CGSize(width: 360, height: 64), label: "Pill muted")
        assertRenders(
            LiveVoiceV2OverlayView(controller: controller, byokViewModel: byok, target: target, handlesBackgroundTransitions: false, onMinimize: {}, onDismiss: {}),
            size: CGSize(width: 390, height: 760),
            label: "Overlay muted"
        )

        // State 6: error
        await store.endAndDismiss(reason: "reset_for_error")
        store.openOrResume(target: target, computerName: "Preview", client: nil)
        await waitUntil { store.controller?.phase == .error }
        if let errCtrl = store.controller, let errByok = store.byokViewModel {
            assertRenders(
                LiveVoiceV2OverlayView(controller: errCtrl, byokViewModel: errByok, target: target, handlesBackgroundTransitions: false, onMinimize: {}, onDismiss: {}),
                size: CGSize(width: 390, height: 760),
                label: "Overlay error"
            )
        }
        await store.endAndDismiss(reason: "done")

        assertRenders(ThreadLiveVoiceEntryButton(enabled: true, isSessionActive: false, action: {}), size: CGSize(width: 44, height: 44), label: "Entry enabled")
        assertRenders(ThreadLiveVoiceEntryButton(enabled: false, isSessionActive: false, action: {}), size: CGSize(width: 44, height: 44), label: "Entry disabled")
        assertRenders(ThreadLiveVoiceEntryButton(enabled: true, isSessionActive: true, action: {}), size: CGSize(width: 44, height: 44), label: "Entry active")
    }

    // MARK: - Helpers

    private static func makeSinePcm16(sampleCount: Int, amplitude: Int16) -> Data {
        var data = Data(capacity: sampleCount * 2)
        for i in 0..<sampleCount {
            let phase = (Double(i) / 48.0) * 2.0 * Double.pi
            let sample = Int16(clamping: Int(Double(amplitude) * sin(phase)))
            var le = sample.littleEndian
            withUnsafeBytes(of: &le) { data.append(contentsOf: $0) }
        }
        return data
    }

    @MainActor
    private func waitUntil(maxYields: Int = 96, condition: () -> Bool) async {
        for _ in 0..<maxYields {
            if condition() { return }
            await Task.yield()
        }
    }
}

// MARK: - Test Doubles

private final class Build19Box<T>: @unchecked Sendable {
    private let lock = NSLock()
    private var value: T
    init(_ value: T) { self.value = value }
    func withLock<R>(_ body: (inout T) -> R) -> R { lock.withLock { body(&value) } }
}

private struct Build19StaticPermissionAuthorizer: VoicePermissionAuthorizing {
    let status: VoicePermissionStatus
    func requestMicrophonePermission() async -> VoicePermissionStatus { status }
}

private final class Build19MockLiveVoiceSocket: LiveVoiceSocketChannel, @unchecked Sendable {
    private let lock = NSLock()
    private let pair: (stream: AsyncStream<LiveVoiceSocketEvent>, continuation: AsyncStream<LiveVoiceSocketEvent>.Continuation)
    private var _sentTexts: [String] = []
    private var _sentBinaries: [Data] = []
    private var _closed = false
    private var _failNextBinarySend = false

    var events: AsyncStream<LiveVoiceSocketEvent> { pair.stream }
    var sentTexts: [String] { lock.withLock { _sentTexts } }
    var sentBinaries: [Data] { lock.withLock { _sentBinaries } }
    var failNextBinarySend: Bool {
        get { lock.withLock { _failNextBinarySend } }
        set { lock.withLock { _failNextBinarySend = newValue } }
    }

    init() {
        var cont: AsyncStream<LiveVoiceSocketEvent>.Continuation!
        let stream = AsyncStream<LiveVoiceSocketEvent> { cont = $0 }
        self.pair = (stream, cont)
    }

    func emitText(_ raw: String) { pair.continuation.yield(.text(raw)) }
    func emitBinary(_ data: Data) { pair.continuation.yield(.binary(data)) }
    func emitClosed(code: UInt16 = 1006, reason: String = "drop") {
        pair.continuation.yield(.closed(code: code, reason: reason))
        pair.continuation.finish()
    }

    func sendText(_ text: String) async throws { lock.withLock { _sentTexts.append(text) } }
    func sendBinary(_ data: Data) async throws {
        let shouldFail = lock.withLock { () -> Bool in
            if _failNextBinarySend {
                _failNextBinarySend = false
                return true
            }
            _sentBinaries.append(data)
            return false
        }
        if shouldFail {
            throw LiveVoiceV2Error.transportUnavailable("Simulated binary write failure")
        }
    }
    func close(reason: String) async {
        let shouldFinish = lock.withLock { () -> Bool in
            guard !_closed else { return false }
            _closed = true
            return true
        }
        if shouldFinish { pair.continuation.finish() }
    }
}

private final class Build19MockSocketFactory: LiveVoiceSocketChannelFactory, @unchecked Sendable {
    private let lock = NSLock()
    private var _openedSessionIDs: [String] = []
    private var _latestSocket: Build19MockLiveVoiceSocket?

    var openedSessionIDs: [String] { lock.withLock { _openedSessionIDs } }
    var latestSocket: Build19MockLiveVoiceSocket? { lock.withLock { _latestSocket } }

    func openLiveVoiceV2Socket(environmentID: String, sessionID: String) async throws -> any LiveVoiceSocketChannel {
        // Mirror PenLiveVoiceSocketChannel.waitUntilOpen(): fail immediately if invoked on a cancelled task.
        try Task.checkCancellation()
        let socket = Build19MockLiveVoiceSocket()
        lock.withLock {
            _openedSessionIDs.append(sessionID)
            _latestSocket = socket
        }
        return socket
    }
}

private final class Build19MockLiveVoiceClient: GoatCoreLiveVoiceProviding, @unchecked Sendable {
    private let lock = NSLock()
    private var _latestSocket: Build19MockLiveVoiceSocket?
    private var _lastStartRequest: LiveVoiceV2StartRequest?
    private var _suspendNextCapabilities = false
    private var _pendingCapabilitiesContinuation: CheckedContinuation<LiveVoiceV2Capabilities, any Error>?
    private var _overrideTransports: [LiveVoiceV2Transport]?

    var latestSocket: Build19MockLiveVoiceSocket? { lock.withLock { _latestSocket } }
    var lastStartRequest: LiveVoiceV2StartRequest? { lock.withLock { _lastStartRequest } }
    var suspendNextCapabilities: Bool {
        get { lock.withLock { _suspendNextCapabilities } }
        set { lock.withLock { _suspendNextCapabilities = newValue } }
    }
    var hasPendingCapabilitiesContinuation: Bool { lock.withLock { _pendingCapabilitiesContinuation != nil } }
    var overrideTransports: [LiveVoiceV2Transport]? {
        get { lock.withLock { _overrideTransports } }
        set { lock.withLock { _overrideTransports = newValue } }
    }

    var defaultCapabilities: LiveVoiceV2Capabilities {
        let transports = lock.withLock { _overrideTransports } ?? [.geminiPcm, .xaiPcm, .localStt]
        return LiveVoiceV2Capabilities(
            features: LiveVoiceV2Features(canType: true, canSaveSummary: false, workScopes: [.thread], playbackFeedback: true, observations: [.thread]),
            transports: transports,
            providers: [.gemini, .xai, .local]
        )
    }

    func resumePendingCapabilities(with result: Result<LiveVoiceV2Capabilities, any Error>) {
        let cont = lock.withLock { () -> CheckedContinuation<LiveVoiceV2Capabilities, any Error>? in
            let c = _pendingCapabilitiesContinuation
            _pendingCapabilitiesContinuation = nil
            return c
        }
        cont?.resume(with: result)
    }

    func fetchLiveVoiceV2Capabilities(environmentID: String) async throws -> LiveVoiceV2Capabilities {
        let shouldSuspend = lock.withLock { () -> Bool in
            if _suspendNextCapabilities {
                _suspendNextCapabilities = false
                return true
            }
            return false
        }
        if shouldSuspend {
            return try await withCheckedThrowingContinuation { cont in
                lock.withLock { _pendingCapabilitiesContinuation = cont }
            }
        }
        return defaultCapabilities
    }

    func createLiveVoiceV2Session(environmentID: String, request: LiveVoiceV2StartRequest) async throws -> LiveVoiceV2Started {
        lock.withLock { _lastStartRequest = request }
        let media: LiveVoiceV2Media
        switch request.media {
        case .geminiPcm: media = .geminiPcm(format: .pcm16, sampleRateHz: 24_000)
        case .xaiPcm: media = .xaiPcm(format: .pcm16, sampleRateHz: 24_000)
        case .localStt(_, let rate): media = .localStt(format: .pcm16, sampleRateHz: rate)
        case .codexWebrtc: media = .codexWebrtc(answer: "v=0")
        case .openaiWebrtc: media = .openaiWebrtc(answer: "v=0")
        }
        return LiveVoiceV2Started(
            sessionID: "b19-sess-1",
            epoch: "ep-1",
            scopeRevision: 1,
            acceptedFeatures: LiveVoiceV2Features(canType: true, canSaveSummary: false, workScopes: [.thread], playbackFeedback: true, observations: [.thread]),
            media: media,
            expiresAt: 1_800_000_000_000
        )
    }

    func openLiveVoiceV2Socket(environmentID: String, sessionID: String) async throws -> any LiveVoiceSocketChannel {
        // Mirror PenLiveVoiceSocketChannel.waitUntilOpen(): fail immediately if invoked on a cancelled task.
        try Task.checkCancellation()
        let socket = Build19MockLiveVoiceSocket()
        lock.withLock { _latestSocket = socket }
        return socket
    }

    func fetchLiveVoiceCapabilities(environmentID: String) async throws -> LiveVoiceCapabilitiesSnapshot {
        LiveVoiceCapabilitiesSnapshot(consumerOauthProxyingAllowed: false, modes: [], transports: [], activeSessionCount: 0, maxConcurrentSessions: 1)
    }
    func bargeInLiveVoiceSession(environmentID: String, sessionID: String, request: LiveVoiceBargeInRequest) async throws -> LiveVoiceBargeInResponse {
        LiveVoiceBargeInResponse(sessionID: sessionID, accepted: true, cancelledTurnID: 1, activeTurnID: 2, state: .interrupted)
    }
    func stopLiveVoiceSession(environmentID: String, sessionID: String) async throws {}
    func fetchLiveVoiceByokProviders(environmentID: String) async throws -> LiveVoiceByokConfigSnapshot {
        LiveVoiceByokConfigSnapshot(consumerOauthProxyingAllowed: false, providers: [], settings: LiveVoiceSettings())
    }
    func saveLiveVoiceByokProviderKey(environmentID: String, provider: LiveVoiceByokProvider, apiKey: String) async throws -> LiveVoiceByokConfigSnapshot {
        LiveVoiceByokConfigSnapshot(consumerOauthProxyingAllowed: false, providers: [], settings: LiveVoiceSettings())
    }
    func removeLiveVoiceByokProviderKey(environmentID: String, provider: LiveVoiceByokProvider) async throws -> LiveVoiceByokConfigSnapshot {
        LiveVoiceByokConfigSnapshot(consumerOauthProxyingAllowed: false, providers: [], settings: LiveVoiceSettings())
    }
    func updateLiveVoiceByokSettings(environmentID: String, settings: LiveVoiceSettings) async throws -> LiveVoiceByokConfigSnapshot {
        LiveVoiceByokConfigSnapshot(consumerOauthProxyingAllowed: false, providers: [], settings: settings)
    }
    func fetchLiveVoiceByokProviderVoices(environmentID: String, provider: LiveVoiceByokProvider) async throws -> [LiveVoiceVoiceOption] { [] }
    func synthesizeLiveVoiceByokTts(environmentID: String, request: LiveVoiceTtsRequest) async throws -> Data { Data() }
}

private final class Build19MockLiveVoiceAudioManager: LiveVoiceAudioSessionManaging, @unchecked Sendable {
    private let lock = NSLock()
    private var handler: (@Sendable (LiveVoiceAudioEvent) -> Void)?
    private var _enqueuedDownlink: [(data: Data, sampleRateHz: Int)] = []
    private var _activateCount = 0
    private var _pauseCount = 0
    private var _cutPlaybackCount = 0
    private var _teardownCount = 0
    private var _failNextActivation = false

    var enqueuedDownlink: [(data: Data, sampleRateHz: Int)] { lock.withLock { _enqueuedDownlink } }
    var activateCount: Int { lock.withLock { _activateCount } }
    var pauseCount: Int { lock.withLock { _pauseCount } }
    var cutPlaybackCount: Int { lock.withLock { _cutPlaybackCount } }
    var teardownCount: Int { lock.withLock { _teardownCount } }
    var failNextActivation: Bool {
        get { lock.withLock { _failNextActivation } }
        set { lock.withLock { _failNextActivation = newValue } }
    }

    func emit(_ event: LiveVoiceAudioEvent) {
        let cb = lock.withLock { handler }
        cb?(event)
    }

    func activateFullDuplex(speakerEnabled: Bool, onEvent: @escaping @Sendable (LiveVoiceAudioEvent) -> Void) async throws {
        let shouldFail = lock.withLock { () -> Bool in
            if _failNextActivation {
                _failNextActivation = false
                return true
            }
            _activateCount += 1
            handler = onEvent
            return false
        }
        if shouldFail {
            throw LiveVoiceV2Error.transportUnavailable("Simulated activation failure")
        }
    }
    func setMuted(_ muted: Bool) async {}
    func setSpeakerEnabled(_ enabled: Bool) async {}
    func enqueueDownlinkPcm16(_ data: Data, sampleRateHz: Int) async {
        lock.withLock { _enqueuedDownlink.append((data, sampleRateHz)) }
    }
    func cutAssistantPlayback() async {
        lock.withLock { _cutPlaybackCount += 1 }
    }
    func pauseForInterruption() async {
        lock.withLock { _pauseCount += 1 }
    }
    func deactivateAndTeardown(reason: LiveVoiceAudioTeardownReason) async {
        lock.withLock {
            _teardownCount += 1
            handler = nil
        }
    }
}
