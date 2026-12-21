import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// Build 20 FFI Wiring Lane 4 (`R-19D` + `R-17B`):
/// Proves canonical Rust FFI wiring and SwiftPM contract parity for:
/// 1. Binary WS `DeviceStreamSessionHandle` (`D1` framing, route guard, input codec, privacy curtain/access mode)
/// 2. `LiveVoiceV2TransportHandle` (`sendLiveVoicePcm16`/`Control`, PCM16 validation, cut-gate & lifecycle parity)
/// 3. Terminal PTY `T1` (`terminal_ws.binary/1` raw-byte decode/encode, legacy JSON fallback, `terminal_input` codec)
final class Build20FfiWire4BinaryWsVoicePtyTests: XCTestCase {
    private static let samplePngData = Data([
        0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A,
        0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52,
        0x00, 0x00, 0x01, 0x86, // width 390
        0x00, 0x00, 0x03, 0x4C, // height 844
        0x08, 0x02, 0x00, 0x00, 0x00,
    ])

    /// Minimal valid WebP VP8L header encoding 320x240 (`(w-1)=319`, `(h-1)=239`).
    private static let sampleWebpVp8lData: Data = {
        let bits: UInt32 = (319 & 0x3FFF) | ((239 & 0x3FFF) << 14)
        var d = Data("RIFF".utf8)
        d.append(contentsOf: [0x14, 0x00, 0x00, 0x00])
        d.append(contentsOf: "WEBPVP8L".utf8)
        d.append(contentsOf: [0x08, 0x00, 0x00, 0x00, 0x2F])
        var le = bits.littleEndian
        withUnsafeBytes(of: &le) { d.append(contentsOf: $0) }
        return d
    }()

    private func sourceText(_ relativePath: String) throws -> String {
        let url = NativeDesignGateTests.sourcesDirectory.appendingPathComponent(relativePath)
        return try String(contentsOf: url, encoding: .utf8)
    }

    // MARK: - 1. DeviceStream R-19D Route Validation, D1 Framing & Access/Curtain Gates

    func testDeviceStreamRouteValidationAndNormalizationMatchRustContracts() throws {
        XCTAssertTrue(DeviceHubStreamCodec.isDeviceStreamRoute("/ws/device-stream"))
        XCTAssertTrue(DeviceHubStreamCodec.isDeviceStreamRoute("/ws/device-stream?device=IOS-SIM-1&platform=ios"))
        XCTAssertTrue(DeviceHubStreamCodec.isDeviceStreamRoute("/ws/device-stream/session-1"))
        XCTAssertEqual(
            DeviceHubWireEncoding.forPath("/ws/device-stream?device=IOS-SIM-1&platform=ios", platform: .ios),
            .unifiedJsonText
        )

        // Strict `pen_is_device_stream_route` parity: reject traversal, percent-encoding, whitespace, double-slash, backslash.
        for bad in [
            "/ws/device-stream/../escape",
            "/ws/device-stream/.",
            "/ws/device-stream%2Fevil",
            "/ws/device-stream//double",
            "/ws/device-stream\\win",
            "/ws/device-stream/ ",
            "/ws/device-stream/",
            "/ws/other",
        ] {
            XCTAssertFalse(DeviceHubStreamCodec.isDeviceStreamRoute(bad), "Must reject `\(bad)`")
            XCTAssertNotEqual(DeviceHubWireEncoding.forPath(bad, platform: .ios), .unifiedJsonText)
        }

        // Canonical path normalization (`pen_normalize_device_stream_ws_path`).
        XCTAssertEqual(
            try DeviceHubStreamCodec.normalizeDeviceStreamWsPath(deviceId: "IOS-SIM-1", hostId: "local", platform: .ios),
            "/ws/device-stream?device=IOS-SIM-1&hostId=local&platform=ios"
        )
        XCTAssertEqual(
            try DeviceHubStreamCodec.normalizeDeviceStreamWsPath(deviceId: nil, hostId: nil, platform: nil),
            "/ws/device-stream"
        )
        XCTAssertThrowsError(try DeviceHubStreamCodec.normalizeDeviceStreamWsPath(deviceId: "../evil", hostId: "local", platform: .ios))
        XCTAssertThrowsError(try DeviceHubStreamCodec.normalizeDeviceStreamWsPath(deviceId: "ok", hostId: ".hidden", platform: .android))
    }

    func testDeviceStreamCodecDecodesD1FramedBinaryPacketsAndWebpImages() throws {
        let d1Png = try DeviceHubStreamCodec.encodeD1Frame(
            seq: 42,
            width: 390,
            height: 844,
            timestampMs: 1_700_000_000_123,
            format: .png,
            keyframe: true,
            data: Self.samplePngData
        )
        XCTAssertTrue(DeviceHubStreamCodec.isBinaryFrame(d1Png))
        let decoded = try DeviceHubStreamCodec.decodeBinaryFrame(d1Png)
        XCTAssertEqual(decoded.seq, 42)
        XCTAssertEqual(decoded.width, 390)
        XCTAssertEqual(decoded.height, 844)
        XCTAssertEqual(decoded.timestampMs, 1_700_000_000_123)
        XCTAssertEqual(decoded.format, .png)
        XCTAssertTrue(decoded.keyframe)
        XCTAssertEqual(decoded.data, Self.samplePngData)

        XCTAssertEqual(
            DeviceHubStreamCodec.decodeInboundBinary(d1Png, platform: .ios),
            .rawFrame(width: 390, height: 844, data: Self.samplePngData)
        )

        // D1 header with width=0/height=0 infers dimensions from embedded PNG IHDR.
        let d1Inferred = try DeviceHubStreamCodec.encodeD1Frame(
            seq: 43, width: 0, height: 0, timestampMs: 1_700_000_000_200,
            format: .png, keyframe: false, data: Self.samplePngData
        )
        XCTAssertEqual(
            DeviceHubStreamCodec.decodeInboundBinary(d1Inferred, platform: .android),
            .rawFrame(width: 390, height: 844, data: Self.samplePngData)
        )

        // Raw WebP VP8L frame detection & dimension decoding.
        XCTAssertTrue(DeviceHubStreamCodec.isBinaryFrame(Self.sampleWebpVp8lData))
        let decodedWebp = try DeviceHubStreamCodec.decodeBinaryFrame(Self.sampleWebpVp8lData)
        XCTAssertEqual(decodedWebp.format, .webp)
        XCTAssertEqual(decodedWebp.width, 320)
        XCTAssertEqual(decodedWebp.height, 240)

        // Malformed D1 frame with reserved flag bits (0x02) or empty data must fail closed.
        var badFlags = d1Png
        badFlags[3] = 0x02
        XCTAssertNil(DeviceHubStreamCodec.decodeInboundBinary(badFlags, platform: .ios))
        XCTAssertThrowsError(try DeviceHubStreamCodec.decodeBinaryFrame(badFlags))
        XCTAssertThrowsError(try DeviceHubStreamCodec.encodeD1Frame(seq: 1, width: 10, height: 10, timestampMs: 1, format: .png, keyframe: true, data: Data()))
        XCTAssertFalse(DeviceHubStreamCodec.isBinaryFrame(Data([0x00, 0x01, 0x02])))
    }

    func testDeviceHubActiveSessionEnforcesAccessModeAndPrivacyCurtainAndBrokerSettingsSync() async throws {
        final class StubChannel: DeviceHubSocketChannel, @unchecked Sendable {
            private let pair: (AsyncStream<DeviceHubSocketEvent>, AsyncStream<DeviceHubSocketEvent>.Continuation)
            private let lock = NSLock()
            private var texts: [String] = []
            var events: AsyncStream<DeviceHubSocketEvent> { pair.0 }
            var sentTexts: [String] { lock.withLock { texts } }
            init() {
                var c: AsyncStream<DeviceHubSocketEvent>.Continuation!
                pair = (AsyncStream { c = $0 }, c)
            }
            func sendText(_ text: String) async throws { lock.withLock { texts.append(text) } }
            func sendBinary(_ data: Data) async throws {}
            func close(reason: String) async { pair.1.finish() }
        }

        let ch = StubChannel()
        let session = DeviceHubActiveSession(platform: .ios, encoding: .unifiedJsonText, channel: ch)
        XCTAssertTrue(session.isInputReady)

        // Privacy curtain blocks input immediately fail-closed.
        session.setPrivacyCurtain(.secureField)
        XCTAssertFalse(session.isInputReady)
        XCTAssertTrue(session.hasExplicitInputRestriction)
        let sentWhileCurtained = try await session.send(.tap(DeviceNormalizedPoint(x: 0.5, y: 0.5)), nextOrientation: nil)
        XCTAssertFalse(sentWhileCurtained)
        XCTAssertTrue(ch.sentTexts.isEmpty)

        // Clearing curtain restores input; broker `settings` frame with devices=view disables input.
        session.setPrivacyCurtain(nil)
        XCTAssertTrue(session.isInputReady)
        let broker = LivePreviewRelayBroker()
        broker.registerHubSession(environmentID: "env-1", deviceKey: "k-1", session: session)
        broker.handleFrame(
            "settings",
            root: ["settings": ["remoteLiveAccess": ["devices": "view", "desktop": "control", "browser": "control"]]],
            environmentID: "env-1"
        )
        XCTAssertFalse(session.isInputReady)
        XCTAssertTrue(session.hasExplicitInputRestriction)

        broker.handleFrame(
            "settings",
            root: ["settings": ["remoteLiveAccess": ["devices": "control"]]],
            environmentID: "env-1"
        )
        XCTAssertTrue(session.isInputReady)
        let sentAfterRestore = try await session.send(.tap(DeviceNormalizedPoint(x: 0.5, y: 0.5)), nextOrientation: nil)
        XCTAssertTrue(sentAfterRestore)
        XCTAssertEqual(ch.sentTexts.count, 1)
        XCTAssertTrue(ch.sentTexts[0].contains(#""type":"tap""#))
        XCTAssertTrue(ch.sentTexts[0].contains(#""x":5000"#))
        await session.close(reason: "test_done")
    }

    // MARK: - 2. Live Voice v2 R-19D Transport Bridge, Route Guard & PCM16 Validation

    func testLiveVoiceV2RouteAndPcm16UplinkDownlinkValidationAndCutGate() throws {
        // Strict `pen_is_live_voice_v2_route` parity.
        XCTAssertTrue(RustLiveVoiceV2TransportBridge.isLiveVoiceV2Route("/ws/speech/live/v2/sess_01-a.b"))
        XCTAssertTrue(LiveVoiceV2Wire.isValidSessionID("sess_01-a.b"))
        for bad in [
            "/ws/speech/live/v2/",
            "/ws/speech/live/v2/.",
            "/ws/speech/live/v2/..",
            "/ws/speech/live/v2/a/b",
            "/ws/speech/live/v2/sess?foo=1",
            "/ws/speech/live/v2/sess#frag",
            "/ws/speech/live/v2/sess%20id",
            "/ws/speech/live/v1/sess",
        ] {
            XCTAssertFalse(RustLiveVoiceV2TransportBridge.isLiveVoiceV2Route(bad), "Must reject `\(bad)`")
        }

        // `pen_validate_live_voice_pcm16` parity: even bytes <= 64 KiB returns sample count (`bytes / 2`).
        XCTAssertEqual(try RustLiveVoiceV2TransportBridge.validatePcm16Uplink(Data(repeating: 0x01, count: 640)), 320)
        XCTAssertEqual(try RustLiveVoiceV2TransportBridge.validatePcm16Uplink(Data(repeating: 0x02, count: 65_536)), 32_768)
        XCTAssertThrowsError(try RustLiveVoiceV2TransportBridge.validatePcm16Uplink(Data()))
        XCTAssertThrowsError(try RustLiveVoiceV2TransportBridge.validatePcm16Uplink(Data([0x01, 0x02, 0x03])))
        XCTAssertThrowsError(try RustLiveVoiceV2TransportBridge.validatePcm16Uplink(Data(repeating: 0x01, count: 65_538)))

        // Downlink PCM16 cut-gate & stats telemetry.
        let bridge = RustLiveVoiceV2TransportBridge(environmentID: "env-voice", sampleRateHz: 24_000)
        let okChunk = Data(repeating: 0x10, count: 960)
        XCTAssertEqual(bridge.ingestDownlinkPcm16(okChunk, isOutputCut: false), okChunk)
        XCTAssertNil(bridge.ingestDownlinkPcm16(okChunk, isOutputCut: true))
        XCTAssertNil(bridge.ingestDownlinkPcm16(Data(repeating: 0x10, count: 256 * 1024 + 2), isOutputCut: false))
        bridge.recordUplinkSent(byteCount: 640)
        bridge.triggerBargeIn(reason: "test")
        let stats = bridge.stats()
        XCTAssertEqual(stats.sampleRateHz, 24_000)
        XCTAssertEqual(stats.downlinkFramesReceived, 1)
        XCTAssertEqual(stats.downlinkBytesReceived, 960)
        XCTAssertEqual(stats.downlinkFramesDroppedCut, 1)
        XCTAssertEqual(stats.uplinkFramesSent, 1)
        XCTAssertEqual(stats.uplinkBytesSent, 640)
        XCTAssertEqual(stats.bargeInCount, 1)
    }

    // MARK: - 3. Terminal PTY T1 (`terminal_ws.binary/1`) Codec & Broker Delivery

    func testTerminalT1BinaryCodecRoundTripRawNonUtf8BytesAndFailClosedValidation() throws {
        // Raw ANSI + invalid UTF-8 bytes MUST survive round-trip untouched (never lossy UTF-8!).
        let rawPtyBytes = Data([0x1B, 0x5B, 0x33, 0x31, 0x6D, 0xFF, 0xFE, 0x80, 0x00, 0x41])
        let encoded = try TerminalBinaryWireCodec.encodeBinaryFrame(
            subID: "sub-term-42",
            terminalID: "term-1",
            epoch: 7,
            position: 4096,
            gap: true,
            reset: true,
            data: rawPtyBytes
        )
        XCTAssertTrue(TerminalBinaryWireCodec.isBinaryFrame(encoded))
        XCTAssertFalse(TerminalBinaryWireCodec.isBinaryFrame(Data("Z1payload".utf8)))
        XCTAssertFalse(TerminalBinaryWireCodec.isBinaryFrame(Data("{\"type\":\"terminal_output\"}".utf8)))

        let decoded = try TerminalBinaryWireCodec.decodeBinaryFrame(encoded)
        XCTAssertEqual(decoded.subID, "sub-term-42")
        XCTAssertEqual(decoded.terminalID, "term-1")
        XCTAssertEqual(decoded.epoch, 7)
        XCTAssertEqual(decoded.position, 4096)
        XCTAssertTrue(decoded.gap)
        XCTAssertTrue(decoded.reset)
        XCTAssertEqual(decoded.data, rawPtyBytes)
        XCTAssertEqual(decoded.cursor, TerminalCursor(epoch: 7, byteOffset: 4096))

        // Fail-closed malformed T1 cases.
        XCTAssertThrowsError(try TerminalBinaryWireCodec.decodeBinaryFrame(Data([0x54, 0x31, 0x01]))) // truncated
        var badMagic = encoded; badMagic[0] = 0x5A
        XCTAssertThrowsError(try TerminalBinaryWireCodec.decodeBinaryFrame(badMagic))
        var badVersion = encoded; badVersion[2] = 0x02
        XCTAssertThrowsError(try TerminalBinaryWireCodec.decodeBinaryFrame(badVersion))
        var reservedFlag = encoded; reservedFlag[3] = 0x04
        XCTAssertThrowsError(try TerminalBinaryWireCodec.decodeBinaryFrame(reservedFlag))
        var trailingByte = encoded; trailingByte.append(0x00)
        XCTAssertThrowsError(try TerminalBinaryWireCodec.decodeBinaryFrame(trailingByte))
        XCTAssertThrowsError(try TerminalBinaryWireCodec.encodeBinaryFrame(
            subID: "", terminalID: "term-1", epoch: 1, position: 0, gap: false, reset: false, data: Data()
        ))
        XCTAssertThrowsError(try TerminalBinaryWireCodec.encodeBinaryFrame(
            subID: "sub-1", terminalID: "term-1", epoch: (1 << 53), position: 0, gap: false, reset: false, data: Data()
        ))

        // Legacy JSON fallback & terminal_input canonical encoding.
        let legacyJSON = #"{"type":"terminal_output","subId":"sub-legacy","terminalId":"t-9","cursor":{"epoch":3,"position":128},"gap":false,"reset":true,"data":"hello"}"#
        let legacy = try TerminalBinaryWireCodec.decodeLegacyOutputJSON(legacyJSON)
        XCTAssertEqual(legacy.subID, "sub-legacy")
        XCTAssertEqual(legacy.terminalID, "t-9")
        XCTAssertEqual(legacy.epoch, 3)
        XCTAssertEqual(legacy.position, 128)
        XCTAssertTrue(legacy.reset)
        XCTAssertEqual(legacy.data, Data("hello".utf8))
        XCTAssertThrowsError(try TerminalBinaryWireCodec.decodeLegacyOutputJSON(#"{"type":"other"}"#))

        let inputJSON = try TerminalBinaryWireCodec.encodeInputFrame(
            terminalID: "t-9", data: "ls\n", threadID: "thr-1", machineNodeID: "node-2", machineName: "Mac Mini"
        )
        let inputObj = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(inputJSON))
        XCTAssertEqual(inputObj["type"] as? String, "terminal_input")
        XCTAssertEqual(inputObj["terminalId"] as? String, "t-9")
        XCTAssertEqual(inputObj["data"] as? String, "ls\n")
        XCTAssertEqual(inputObj["threadId"] as? String, "thr-1")
        let machine = try XCTUnwrap(inputObj["machine"] as? [String: Any])
        XCTAssertEqual(machine["nodeId"] as? String, "node-2")
        XCTAssertEqual(machine["name"] as? String, "Mac Mini")
        // Half-specified remote machine or blank terminalId must throw.
        XCTAssertThrowsError(try TerminalBinaryWireCodec.encodeInputFrame(terminalID: "t-9", data: "x", machineNodeID: "node-2", machineName: nil))
        XCTAssertThrowsError(try TerminalBinaryWireCodec.encodeInputFrame(terminalID: "   ", data: "x"))
    }

    func testLiveTerminalOutputBrokerPublishesT1BinaryFramesAndUpdatesCursor() async throws {
        let broker = LiveTerminalOutputBroker()
        let rawPtyBytes = Data([0x1B, 0x5B, 0x32, 0x4A, 0xFF, 0x00, 0x4F, 0x4B])
        let dataStream = broker.subscribeData(
            subID: "sub-bin-1", environmentID: "env-term", remoteNodeID: "peer-1", rawTerminalID: "t-1", onCancel: {}
        )
        let eventStream = broker.subscribeEvents(
            subID: "sub-bin-2", environmentID: "env-term", remoteNodeID: nil, rawTerminalID: "t-2", onCancel: {}
        )

        let frame1 = try TerminalBinaryWireCodec.encodeBinaryFrame(
            subID: "sub-bin-1", terminalID: "t-1", epoch: 2, position: 512, gap: false, reset: true, data: rawPtyBytes
        )
        let decoded1 = try broker.publishBinaryFrame(environmentID: "env-term", data: frame1)
        XCTAssertEqual(decoded1.data, rawPtyBytes)
        XCTAssertEqual(
            broker.savedCursor(environmentID: "env-term", remoteNodeID: "peer-1", rawTerminalID: "t-1"),
            TerminalCursor(epoch: 2, byteOffset: 512)
        )

        let legacy2 = #"{"type":"terminal_output","subId":"sub-bin-2","terminalId":"t-2","cursor":{"epoch":4,"position":99},"gap":false,"reset":false,"data":"ok"}"#
        _ = try broker.publishLegacyOutputJSON(environmentID: "env-term", json: legacy2)
        XCTAssertEqual(
            broker.savedCursor(environmentID: "env-term", remoteNodeID: nil, rawTerminalID: "t-2"),
            TerminalCursor(epoch: 4, byteOffset: 99)
        )

        broker.finishAll()

        var receivedChunks: [Data] = []
        for try await chunk in dataStream { receivedChunks.append(chunk) }
        // reset: true yields 0-byte reset marker followed by exact untouched raw PTY bytes.
        XCTAssertEqual(receivedChunks, [Data(), rawPtyBytes])

        var receivedEvents: [LiveTerminalStreamEvent] = []
        for try await ev in eventStream { receivedEvents.append(ev) }
        XCTAssertEqual(receivedEvents, [.output(data: Data("ok".utf8), reset: false)])
    }

    // MARK: - 4. Canonical Rust FFI Export Wiring Invariants (R-19D + R-17B)

    func testCanonicalRustFfiExportsAreWiredAcrossAllThreeDomains() throws {
        let deviceChannelSrc = try sourceText("Features/LiveView/DeviceHubStreamChannel.swift")
        for symbol in [
            "DeviceStreamSessionHandle",
            "DeviceStreamListener",
            "penIsDeviceStreamRoute",
            "penIsDeviceStreamBinaryFrame",
            "penEncodeDeviceStreamFrame",
            "penDecodeDeviceStreamFrame",
            "penEncodeDeviceStreamInputJson",
            "penNormalizeDeviceStreamWsPath",
            "sendDeviceStreamBinary",
        ] {
            XCTAssertTrue(deviceChannelSrc.contains(symbol), "DeviceHubStreamChannel.swift must wire `\(symbol)`")
        }

        let voiceSocketSrc = try sourceText("Features/Voice/LiveVoiceV2PenSocket.swift")
        let voiceWireSrc = try sourceText("Features/Voice/LiveVoiceV2Wire.swift")
        let voiceControllerSrc = try sourceText("Features/Voice/LiveVoiceV2SessionController.swift")
        for symbol in [
            "LiveVoiceV2TransportHandle",
            "LiveVoiceV2TransportListener",
            "sendLiveVoicePcm16",
            "sendLiveVoiceControl",
            "penValidateLiveVoicePcm16",
        ] {
            XCTAssertTrue(voiceSocketSrc.contains(symbol), "LiveVoiceV2PenSocket.swift must wire `\(symbol)`")
        }
        XCTAssertTrue(voiceWireSrc.contains("penIsLiveVoiceV2Route"))
        XCTAssertTrue(voiceControllerSrc.contains("RustLiveVoiceV2TransportBridge"))

        let terminalBrokerSrc = try sourceText("Core/RPC/LiveTerminalOutputBroker.swift")
        for symbol in [
            "penIsTerminalBinaryFrame",
            "penDecodeTerminalBinaryFrame",
            "penEncodeTerminalBinaryFrame",
            "penDecodeTerminalOutputJsonFallback",
            "penEncodeTerminalInputFrame",
            "offerTerminalBinary",
            "offerTransportCapabilities",
            "isTerminalBinaryGranted",
            "sendTerminalInput",
        ] {
            XCTAssertTrue(terminalBrokerSrc.contains(symbol), "LiveTerminalOutputBroker.swift must wire `\(symbol)`")
        }
    }
}
