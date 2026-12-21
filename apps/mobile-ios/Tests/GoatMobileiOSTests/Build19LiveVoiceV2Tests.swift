#if canImport(AVFoundation)
import AVFoundation
#endif
import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Build 19 P0-C8 + P1-C10 regression tests for iOS Live Voice V2 real AVAudioEngine/PlayerNode,
/// downlink/uplink binary PCM routing, barge-in flush, and Thread Detail Live Voice entry.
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

        // 3. Barge-in immediately flushes playback AND drops subsequent in-flight downlink PCM for cut generation.
        await controller.bargeIn(reason: "user_barge_in")
        XCTAssertEqual(audio.cutPlaybackCount, 1)
        XCTAssertTrue(controller.isOutputCut)
        XCTAssertEqual(controller.phase, .listening)

        socket.emitBinary(pcmChunk)
        await waitUntil { controller.droppedCutAudioChunkCount == 1 }
        XCTAssertEqual(audio.enqueuedDownlink.count, 2, "Stale cut-generation PCM must not reach playback")
        XCTAssertEqual(controller.droppedCutAudioChunkCount, 1)

        // 4. A new outputGeneration lifts the cut gate and resumes downlink PCM playback cleanly.
        socket.emitText(#"{"v":2,"sessionId":"b19-sess-1","epoch":"ep-1","seq":2,"scopeRevision":1,"payload":{"kind":"phase","turnId":"t-2","outputGeneration":"gen-2","input":"listening","output":"playing"}}"#)
        await waitUntil { controller.phase == .speaking && !controller.isOutputCut }
        socket.emitBinary(pcmChunk)
        await waitUntil { audio.enqueuedDownlink.count == 3 }
        XCTAssertEqual(audio.enqueuedDownlink.count, 3)

        // 5. Server-initiated output=.cut also immediately flushes local playback buffers.
        socket.emitText(#"{"v":2,"sessionId":"b19-sess-1","epoch":"ep-1","seq":3,"scopeRevision":1,"payload":{"kind":"phase","turnId":"t-2","outputGeneration":"gen-2","input":"speech","output":"cut"}}"#)
        await waitUntil { audio.cutPlaybackCount == 2 }
        XCTAssertEqual(audio.cutPlaybackCount, 2)
        XCTAssertTrue(controller.isOutputCut)

        await controller.endSession()
    }

    // MARK: - P0-C8: Uplink Binary PCM Routing, Chunk Bounds, Mute Suppression & Transport Protocol Seam

    @MainActor
    func testUplinkCapturedPcmRoutesOverBinarySocketWithChunkingMuteAndFactorySeam() async throws {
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

        // Oversized capture (> preferredUplinkChunkBytes = 3200B) splits cleanly into bounded even-aligned chunks.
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

    // MARK: - P0-C8: Real AVFoundation Audio Engine, Codec, Resampling, Backpressure & Teardown

    func testAudioSessionImplementsRealAVAudioEnginePlayerNodeAndInputTap() throws {
        let sourceURL = sourcesRoot().appendingPathComponent("Features/Voice/LiveVoiceV2AudioSession.swift")
        let source = try String(contentsOf: sourceURL, encoding: .utf8)
        XCTAssertTrue(source.contains("AVAudioEngine"), "LiveVoiceV2AudioSession must wire a real AVAudioEngine")
        XCTAssertTrue(source.contains("AVAudioPlayerNode"), "LiveVoiceV2AudioSession must wire a real AVAudioPlayerNode")
        XCTAssertTrue(source.contains("installTap("), "LiveVoiceV2AudioSession must install an inputNode capture tap")
        XCTAssertTrue(source.contains("setVoiceProcessingEnabled"), "LiveVoiceV2AudioSession must configure voice-processing IO AEC")
    }

    #if canImport(AVFoundation)
    func testPcm16CodecResamplingAndAVFoundationAudioManagerBackpressureAndFlush() async throws {
        // 1. PCM16 LE -> Float32 AVAudioPCMBuffer conversion fidelity.
        let tone24k = Self.makeSinePcm16(sampleCount: 480, amplitude: 16_384)
        let floatBuf = try XCTUnwrap(LiveVoiceV2PcmAudioCodec.pcm16DataToFloat32Buffer(tone24k, sampleRateHz: 24_000))
        XCTAssertEqual(Int(floatBuf.frameLength), 480)
        XCTAssertEqual(floatBuf.format.sampleRate, 24_000, accuracy: 0.5)
        XCTAssertEqual(floatBuf.format.channelCount, 1)

        // 2. Hardware 48 kHz Float32 input buffer -> 16 kHz mono Int16 LE uplink conversion.
        let hwFormat = try XCTUnwrap(AVAudioFormat(commonFormat: .pcmFormatFloat32, sampleRate: 48_000, channels: 1, interleaved: false))
        let hwBuffer = try XCTUnwrap(AVAudioPCMBuffer(pcmFormat: hwFormat, frameCapacity: 1_920))
        hwBuffer.frameLength = 1_920 // 40 ms @ 48 kHz -> ~640 samples @ 16 kHz = ~1,280 bytes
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

        // 3. Real AVFoundationLiveVoiceAudioManager in headlessEngine mode:
        // activation, uplink tap pipeline, mute suppression, downlink sample-rate switch, backpressure & barge-in flush.
        let manager = AVFoundationLiveVoiceAudioManager(
            hardwareMode: .headlessEngine,
            maxPendingDownlinkBuffers: 2,
            maxPendingDownlinkBytes: 4_096
        )
        let eventBox = Build19Box<[LiveVoiceAudioEvent]>([])
        try await manager.activateFullDuplex(speakerEnabled: true) { event in
            eventBox.withLock { $0.append(event) }
        }

        // Feed synthetic 48 kHz capture buffer -> emits .inputLevel + .capturedPcm16 @ 16 kHz.
        manager.processCapturedInputBuffer(hwBuffer)
        let eventsAfterCapture = eventBox.withLock { $0 }
        XCTAssertTrue(eventsAfterCapture.contains { if case .inputLevel(let lvl) = $0 { return lvl > 0.1 } else { return false } })
        XCTAssertTrue(eventsAfterCapture.contains { if case .capturedPcm16(let d, let sr) = $0 { return sr == 16_000 && !d.isEmpty && d.count % 2 == 0 } else { return false } })

        // Mute suppresses captured PCM16 emission.
        await manager.setMuted(true)
        let capturedCountBeforeMute = eventBox.withLock { events in
            events.filter { if case .capturedPcm16 = $0 { return true } else { return false } }.count
        }
        manager.processCapturedInputBuffer(hwBuffer)
        let capturedCountAfterMute = eventBox.withLock { events in
            events.filter { if case .capturedPcm16 = $0 { return true } else { return false } }.count
        }
        XCTAssertEqual(capturedCountBeforeMute, capturedCountAfterMute)

        // Downlink enqueue + backpressure ceiling (maxPendingDownlinkBuffers = 2).
        let chunk = Self.makeSinePcm16(sampleCount: 480, amplitude: 12_000) // 960 bytes
        await manager.enqueueDownlinkPcm16(chunk, sampleRateHz: 24_000)
        await manager.enqueueDownlinkPcm16(chunk, sampleRateHz: 16_000) // dynamic sample-rate switch
        await manager.enqueueDownlinkPcm16(chunk, sampleRateHz: 16_000) // 3rd buffer exceeds cap=2 -> dropped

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
        XCTAssertEqual(diagAfterFlush.flushCount, 1)

        // Pause for interruption + deterministic idempotent teardown.
        await manager.pauseForInterruption()
        await manager.deactivateAndTeardown(reason: .enteredBackground)
        await manager.deactivateAndTeardown(reason: .userEnded)
        let finalDiag = await manager.audioDiagnosticsSnapshot()
        XCTAssertFalse(finalDiag.isActivated)
        XCTAssertEqual(finalDiag.pendingDownlinkBuffers, 0)
    }
    #endif

    // MARK: - P1-C10: Thread Detail Live Voice Entry Policy, Store Lifecycle & Light/Dark UI

    func testThreadDetailComposerWiresLiveVoiceEntry() throws {
        let entryURL = sourcesRoot().appendingPathComponent("Features/Voice/ThreadLiveVoiceEntryView.swift")
        XCTAssertTrue(
            FileManager.default.fileExists(atPath: entryURL.path),
            "ThreadLiveVoiceEntryView.swift must exist for Thread Detail Live Voice entry"
        )
        let composerURL = sourcesRoot().appendingPathComponent("Features/Threads/Detail/ThreadComposerBarView.swift")
        let composerSource = try String(contentsOf: composerURL, encoding: .utf8)
        XCTAssertTrue(
            composerSource.contains("ThreadLiveVoice"),
            "ThreadComposerBarView must mount the additive ThreadLiveVoice entry"
        )
    }

    func testThreadLiveVoiceEntryPolicyMatchesRnRulesAndUnwrapsHostScopedIDs() {
        // 1. Empty draft on loaded connected thread -> .liveVoice enabled, unwrapping host-scoped thread ID.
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

        // 2. Non-empty draft -> .standardSend.
        let withDraft = ThreadLiveVoiceEntryPolicy.resolve(
            threadID: "thr-42", machineID: "env-mac", loadedMachineID: nil, threadTitle: "T",
            draftText: "hello", hasStagedAttachments: false, isEditingQueuedMessage: false,
            isThreadLoaded: true, isSending: false, isDictationBusy: false,
            connection: .connected, awaitingQuestionAnswer: false, isSessionActive: false
        )
        XCTAssertEqual(withDraft, .standardSend)

        // 3. Staged attachments or queued edit -> .standardSend.
        let withAttachment = ThreadLiveVoiceEntryPolicy.resolve(
            threadID: "thr-42", machineID: "env-mac", loadedMachineID: nil, threadTitle: "T",
            draftText: "", hasStagedAttachments: true, isEditingQueuedMessage: false,
            isThreadLoaded: true, isSending: false, isDictationBusy: false,
            connection: .connected, awaitingQuestionAnswer: false, isSessionActive: false
        )
        XCTAssertEqual(withAttachment, .standardSend)

        let editingQueued = ThreadLiveVoiceEntryPolicy.resolve(
            threadID: "thr-42", machineID: "env-mac", loadedMachineID: nil, threadTitle: "T",
            draftText: "", hasStagedAttachments: false, isEditingQueuedMessage: true,
            isThreadLoaded: true, isSending: false, isDictationBusy: false,
            connection: .connected, awaitingQuestionAnswer: false, isSessionActive: false
        )
        XCTAssertEqual(editingQueued, .standardSend)

        // 4. Remote-machine thread -> .standardSend (matches RN isRemoteMachineThread).
        let remoteThread = ThreadLiveVoiceEntryPolicy.resolve(
            threadID: "goat2-remote:node-2:thr-99", machineID: "env-mac", loadedMachineID: nil, threadTitle: "Remote",
            draftText: "", hasStagedAttachments: false, isEditingQueuedMessage: false,
            isThreadLoaded: true, isSending: false, isDictationBusy: false,
            connection: .connected, awaitingQuestionAnswer: false, isSessionActive: false
        )
        XCTAssertEqual(remoteThread, .standardSend)

        // 5. Offline thread disables starting new call, EXCEPT when a call is already active (re-expand stays enabled).
        let offlineIdle = ThreadLiveVoiceEntryPolicy.resolve(
            threadID: "thr-42", machineID: "env-mac", loadedMachineID: nil, threadTitle: "T",
            draftText: "", hasStagedAttachments: false, isEditingQueuedMessage: false,
            isThreadLoaded: true, isSending: false, isDictationBusy: false,
            connection: ComposerConnectionState(phase: .offline), awaitingQuestionAnswer: false, isSessionActive: false
        )
        if case .liveVoice(_, let enabled, let active) = offlineIdle {
            XCTAssertFalse(enabled)
            XCTAssertFalse(active)
        } else {
            XCTFail("Expected disabled .liveVoice for offline empty draft")
        }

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

        // Ending tears down cleanly.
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
    func testThreadLiveVoiceEntryLightDarkContrastAndAllSixVoiceStatesConstructCleanly() {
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

        let store = ThreadLiveVoiceSessionStore(
            audioManagerFactory: { Build19MockLiveVoiceAudioManager() },
            permissionAuthorizer: Build19StaticPermissionAuthorizer(status: .granted)
        )
        _ = ThreadLiveVoiceEntryButton(enabled: true, isSessionActive: false, action: {})
        _ = ThreadLiveVoiceEntryButton(enabled: false, isSessionActive: false, action: {})
        _ = ThreadLiveVoiceEntryButton(enabled: true, isSessionActive: true, action: {})
        _ = ThreadLiveVoicePillView(store: store)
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

    var events: AsyncStream<LiveVoiceSocketEvent> { pair.stream }
    var sentTexts: [String] { lock.withLock { _sentTexts } }
    var sentBinaries: [Data] { lock.withLock { _sentBinaries } }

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
    func sendBinary(_ data: Data) async throws { lock.withLock { _sentBinaries.append(data) } }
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

    var latestSocket: Build19MockLiveVoiceSocket? { lock.withLock { _latestSocket } }
    var lastStartRequest: LiveVoiceV2StartRequest? { lock.withLock { _lastStartRequest } }

    func fetchLiveVoiceV2Capabilities(environmentID: String) async throws -> LiveVoiceV2Capabilities {
        LiveVoiceV2Capabilities(
            features: LiveVoiceV2Features(canType: true, canSaveSummary: false, workScopes: [.thread], playbackFeedback: true, observations: [.thread]),
            transports: [.geminiPcm, .xaiPcm, .localStt],
            providers: [.gemini, .xai, .local]
        )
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
    private var _cutPlaybackCount = 0
    private var _teardownCount = 0

    var enqueuedDownlink: [(data: Data, sampleRateHz: Int)] { lock.withLock { _enqueuedDownlink } }
    var activateCount: Int { lock.withLock { _activateCount } }
    var cutPlaybackCount: Int { lock.withLock { _cutPlaybackCount } }
    var teardownCount: Int { lock.withLock { _teardownCount } }

    func emit(_ event: LiveVoiceAudioEvent) {
        let cb = lock.withLock { handler }
        cb?(event)
    }

    func activateFullDuplex(speakerEnabled: Bool, onEvent: @escaping @Sendable (LiveVoiceAudioEvent) -> Void) async throws {
        lock.withLock {
            _activateCount += 1
            handler = onEvent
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
    func pauseForInterruption() async {}
    func deactivateAndTeardown(reason: LiveVoiceAudioTeardownReason) async {
        lock.withLock {
            _teardownCount += 1
            handler = nil
        }
    }
}
