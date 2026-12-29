import CoreGraphics
import Foundation
import XCTest
@testable import GoatMobileiOSCore

// MARK: - Thread-Safe Test Box

private final class Build19LockedBox<T>: @unchecked Sendable {
    private let lock = NSLock()
    private var value: T

    init(_ value: T) {
        self.value = value
    }

    func withLock<R>(_ body: (inout T) throws -> R) rethrows -> R {
        try lock.withLock { try body(&value) }
    }
}

// MARK: - Fake Device Hub WebSocket Channel

private final class FakeDeviceHubSocketChannel: DeviceHubSocketChannel, @unchecked Sendable {
    let wsPath: String
    private let lock = NSLock()
    private var sentTextsStorage: [String] = []
    private var sentBinariesStorage: [Data] = []
    private var closedReasonStorage: String?
    private let continuation: AsyncStream<DeviceHubSocketEvent>.Continuation
    let events: AsyncStream<DeviceHubSocketEvent>

    init(wsPath: String) {
        self.wsPath = wsPath
        var captured: AsyncStream<DeviceHubSocketEvent>.Continuation!
        self.events = AsyncStream<DeviceHubSocketEvent>(bufferingPolicy: .bufferingNewest(64)) { cont in
            captured = cont
        }
        self.continuation = captured
    }

    var sentTexts: [String] { lock.withLock { sentTextsStorage } }
    var sentBinaries: [Data] { lock.withLock { sentBinariesStorage } }
    var closedReason: String? { lock.withLock { closedReasonStorage } }

    func emit(_ event: DeviceHubSocketEvent) {
        continuation.yield(event)
    }

    func sendText(_ text: String) async throws {
        let isClosed = lock.withLock { closedReasonStorage != nil }
        if isClosed { throw DevicePreviewError.transport("Socket is closed.") }
        lock.withLock { sentTextsStorage.append(text) }
    }

    func sendBinary(_ data: Data) async throws {
        let isClosed = lock.withLock { closedReasonStorage != nil }
        if isClosed { throw DevicePreviewError.transport("Socket is closed.") }
        lock.withLock { sentBinariesStorage.append(data) }
    }

    func close(reason: String) async {
        let shouldFinish: Bool = lock.withLock {
            guard closedReasonStorage == nil else { return false }
            closedReasonStorage = reason
            return true
        }
        if shouldFinish {
            continuation.finish()
        }
    }
}

// MARK: - Build 19 Lane iOS-19H Tests

final class Build19DevicePreviewTests: XCTestCase {
    private static let hubEnvID = "env-b19-device-preview"
    private static let threadID = "thr-b19-device-preview"

    /// Minimal valid 390x844 PNG IHDR header for dimension decoding tests.
    private static let samplePngData = Data([
        0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A,
        0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52,
        0x00, 0x00, 0x01, 0x86, // width 390
        0x00, 0x00, 0x03, 0x4C, // height 844
        0x08, 0x02, 0x00, 0x00, 0x00,
    ])

    // MARK: - 2. DeviceHubStreamCodec Wire Parity Tests

    func testIosSimulatorBinaryWireCodecAndOrientationRawPointRemapping() throws {
        // Portrait framebuffer rotated to landscape_left: rawPoint(x, y) -> (y, 1 - x) (stream.ts:1525-1540).
        let landscapeLeft = DeviceHubScreenConfig(width: 390, height: 844, orientation: "landscape_left")
        let mappedLeft = landscapeLeft.rawPoint(DeviceNormalizedPoint(x: 0.2, y: 0.7), platform: .ios)
        XCTAssertEqual(mappedLeft.x, 0.7, accuracy: 0.0001)
        XCTAssertEqual(mappedLeft.y, 0.8, accuracy: 0.0001)

        let landscapeRight = DeviceHubScreenConfig(width: 390, height: 844, orientation: "landscape_right")
        let mappedRight = landscapeRight.rawPoint(DeviceNormalizedPoint(x: 0.2, y: 0.7), platform: .ios)
        XCTAssertEqual(mappedRight.x, 0.3, accuracy: 0.0001)
        XCTAssertEqual(mappedRight.y, 0.2, accuracy: 0.0001)

        let upsideDown = DeviceHubScreenConfig(width: 390, height: 844, orientation: "portrait_upside_down")
        let mappedUp = upsideDown.rawPoint(DeviceNormalizedPoint(x: 0.2, y: 0.7), platform: .ios)
        XCTAssertEqual(mappedUp.x, 0.8, accuracy: 0.0001)
        XCTAssertEqual(mappedUp.y, 0.3, accuracy: 0.0001)

        // Encode iOS touch (`0x03`), button (`0x04`), key (`0x06`), rotate (`0x07`).
        let touchFrames = DeviceHubStreamCodec.encodeOutbound(
            .touch(.begin, DeviceNormalizedPoint(x: 0.2, y: 0.7)),
            platform: .ios,
            screen: landscapeLeft
        )
        XCTAssertEqual(touchFrames.count, 1)
        guard case .binary(let touchData) = touchFrames[0] else { return XCTFail("Expected binary touch frame") }
        XCTAssertEqual(touchData.first, DeviceHubStreamCodec.iosMsgTouch)
        let touchObj = try XCTUnwrap(JSONSerialization.jsonObject(with: touchData.dropFirst()) as? [String: Any])
        XCTAssertEqual(touchObj["type"] as? String, "begin")
        XCTAssertEqual((touchObj["x"] as? NSNumber)?.doubleValue ?? -1, 0.7, accuracy: 0.0001)
        XCTAssertEqual((touchObj["y"] as? NSNumber)?.doubleValue ?? -1, 0.8, accuracy: 0.0001)

        let homeFrames = DeviceHubStreamCodec.encodeOutbound(.button(.home), platform: .ios)
        guard case .binary(let homeData) = try XCTUnwrap(homeFrames.first) else { return XCTFail("Expected binary home") }
        XCTAssertEqual(homeData.first, DeviceHubStreamCodec.iosMsgButton)
        let homeObj = try XCTUnwrap(JSONSerialization.jsonObject(with: homeData.dropFirst()) as? [String: Any])
        XCTAssertEqual(homeObj["button"] as? String, "home")

        let keyFrames = DeviceHubStreamCodec.encodeOutbound(
            .key(DeviceKeyPress(hidUsage: 0x04, characters: "a", command: false, control: false), isDown: true),
            platform: .ios
        )
        guard case .binary(let keyData) = try XCTUnwrap(keyFrames.first) else { return XCTFail("Expected binary key") }
        XCTAssertEqual(keyData.first, DeviceHubStreamCodec.iosMsgKey)
        let keyObj = try XCTUnwrap(JSONSerialization.jsonObject(with: keyData.dropFirst()) as? [String: Any])
        XCTAssertEqual(keyObj["type"] as? String, "down")
        XCTAssertEqual(keyObj["usage"] as? Int, 0x04)

        let rotateFrames = DeviceHubStreamCodec.encodeOutbound(
            .button(.rotate),
            platform: .ios,
            nextOrientation: "landscape_left"
        )
        guard case .binary(let rotateData) = try XCTUnwrap(rotateFrames.first) else { return XCTFail("Expected binary rotate") }
        XCTAssertEqual(rotateData.first, DeviceHubStreamCodec.iosMsgOrientation)
        let rotateObj = try XCTUnwrap(JSONSerialization.jsonObject(with: rotateData.dropFirst()) as? [String: Any])
        XCTAssertEqual(rotateObj["orientation"] as? String, "landscape_left")

        // Inbound 0x82 screen config & 0x83 input admitted.
        let screenPacket = try XCTUnwrap(DeviceHubStreamCodec.taggedJSON(
            tag: DeviceHubStreamCodec.iosTagScreenConfig,
            payload: ["width": 390, "height": 844, "orientation": "landscape_left", "inputUnavailable": false]
        ))
        XCTAssertEqual(
            DeviceHubStreamCodec.decodeInboundBinary(screenPacket, platform: .ios),
            .screenConfig(DeviceHubScreenConfig(width: 390, height: 844, orientation: "landscape_left", inputUnavailable: false))
        )
        XCTAssertEqual(
            DeviceHubStreamCodec.decodeInboundBinary(Data([DeviceHubStreamCodec.iosTagInputAdmitted]), platform: .ios),
            .inputAdmitted
        )
    }

    func testAndroidEmulatorTextWireCodecAndInboundFrameDecoding() throws {
        // Touch phases map begin/move/end -> down/move/up.
        let beginFrames = DeviceHubStreamCodec.encodeOutbound(
            .touch(.begin, DeviceNormalizedPoint(x: 0.4, y: 0.6)),
            platform: .android
        )
        guard case .text(let beginJSON) = try XCTUnwrap(beginFrames.first) else { return XCTFail("Expected text touch") }
        let beginObj = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(beginJSON))
        XCTAssertEqual(beginObj["type"] as? String, "touch")
        XCTAssertEqual(beginObj["action"] as? String, "down")

        // Swipe produces begin + interpolated moves + end.
        let swipeFrames = DeviceHubStreamCodec.encodeOutbound(
            .swipe(from: DeviceNormalizedPoint(x: 0.5, y: 0.8), to: DeviceNormalizedPoint(x: 0.5, y: 0.2), durationMs: 200),
            platform: .android
        )
        XCTAssertGreaterThanOrEqual(swipeFrames.count, 4)

        // Buttons & keys.
        guard case .text(let recentsJSON) = try XCTUnwrap(DeviceHubStreamCodec.encodeOutbound(.button(.appSwitcher), platform: .android).first) else {
            return XCTFail("Expected recents text frame")
        }
        XCTAssertEqual(LiveGoatCoreClientProjections.parseJSONObject(recentsJSON)?["type"] as? String, "recents")

        guard case .text(let textKeyJSON) = try XCTUnwrap(DeviceHubStreamCodec.encodeOutbound(
            .key(DeviceKeyPress(hidUsage: 0x04, characters: "k", command: false, control: false), isDown: true),
            platform: .android
        ).first) else { return XCTFail("Expected text key frame") }
        let textKeyObj = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(textKeyJSON))
        XCTAssertEqual(textKeyObj["type"] as? String, "text")
        XCTAssertEqual(textKeyObj["text"] as? String, "k")

        // Inbound JSON frame & raw PNG frame decoding.
        let frameJSON = LiveGoatCoreClientProjections.encodeJSON([
            "type": "frame",
            "width": 390,
            "height": 844,
            "data": Self.samplePngData.base64EncodedString(),
        ])
        XCTAssertEqual(
            DeviceHubStreamCodec.decodeInboundText(frameJSON),
            .rawFrame(width: 390, height: 844, data: Self.samplePngData)
        )
        XCTAssertEqual(
            DeviceHubStreamCodec.decodeInboundBinary(Self.samplePngData, platform: .android),
            .rawFrame(width: 390, height: 844, data: Self.samplePngData)
        )
        XCTAssertEqual(DeviceHubStreamCodec.decodeInboundText(#"{"type":"unauthorized"}"#), .unauthorized)
    }

    func testRound1RegressionFixesCancellationCloseSessionIsolationInputUnavailableAndWsReconnect() async throws {
        let (client, bridge, tempDir) = try await Self.makeConnectedClient()
        defer { try? FileManager.default.removeItem(at: tempDir) }

        let stateJSON = Self.deviceStateJSON(threadID: Self.threadID)
        let httpInputCalls = Build19LockedBox<Int>(0)
        bridge.penHttpRequestHandler = { req in
            if req.path == "/api/device/state" {
                return PenHttpUploadResponse(status: 200, body: stateJSON)
            }
            if req.path == DeviceHubProxyEndpoints.inputPath {
                httpInputCalls.withLock { $0 += 1 }
                return PenHttpUploadResponse(status: 200, body: "{}")
            }
            return PenHttpUploadResponse(status: 404, body: "{}")
        }
        bridge.penHttpFetchHandler = { _, _ in
            // HTTP screenshots return 404 to verify WS-only stream is NOT killed by HTTP 404s (P2 #8).
            PenHttpBinaryResponse(status: 404, contentType: "application/json", data: Data("{}".utf8))
        }

        let createdChannels = Build19LockedBox<[FakeDeviceHubSocketChannel]>([])
        client.frames.livePreview.setDeviceHubSocketOpener { _, wsPath in
            let fake = FakeDeviceHubSocketChannel(wsPath: wsPath)
            createdChannels.withLock { $0.append(fake) }
            return fake
        }

        _ = try await client.devicePreviewLoadSnapshot(environmentID: Self.hubEnvID, threadID: Self.threadID)
        let iosKey = ThreadDevicePreviews.key(hostId: "local", deviceId: "IOS-SIM-1")

        // Open stream #1.
        let stream1 = try await client.devicePreviewOpenStream(environmentID: Self.hubEnvID, deviceKey: iosKey)
        let events1 = Build19LockedBox<[DeviceStreamEvent]>([])
        let consumer1 = Task {
            for await ev in stream1 { events1.withLock { $0.append(ev) } }
        }
        await waitUntilPolled("stream #1 hub socket opened") { createdChannels.withLock { $0.count == 1 } }
        let ch1 = try XCTUnwrap(createdChannels.withLock { $0[0] })

        // P1 #5: 0x82 with inputUnavailable=false before 0x83 must NOT emit a spurious .inputConnected(false) flicker.
        let cfgOk = try XCTUnwrap(DeviceHubStreamCodec.taggedJSON(
            tag: DeviceHubStreamCodec.iosTagScreenConfig,
            payload: ["width": 390, "height": 844, "orientation": "portrait", "inputUnavailable": false]
        ))
        ch1.emit(.binary(cfgOk))
        ch1.emit(.binary(Data([DeviceHubStreamCodec.iosTagInputAdmitted])))
        await waitUntilPolled("stream #1 input admitted") {
            events1.withLock { $0.contains(.inputConnected(true)) }
        }
        XCTAssertFalse(
            events1.withLock { $0.contains(.inputConnected(false)) },
            "0x82 before 0x83 must not flicker inputConnected(false)"
        )

        // P2 #9: inputUnavailable=true fails closed immediately in devicePreviewSend without HTTP fallback.
        let cfgRestricted = try XCTUnwrap(DeviceHubStreamCodec.taggedJSON(
            tag: DeviceHubStreamCodec.iosTagScreenConfig,
            payload: ["width": 390, "height": 844, "orientation": "portrait", "inputUnavailable": true]
        ))
        ch1.emit(.binary(cfgRestricted))
        await waitUntilPolled("inputConnected(false) on inputUnavailable=true") {
            events1.withLock { $0.contains(.inputConnected(false)) }
        }
        do {
            try await client.devicePreviewSend(environmentID: Self.hubEnvID, command: .button(.home), deviceKey: iosKey)
            XCTFail("Expected inputUnavailable=true to fail closed immediately")
        } catch let err as DevicePreviewError {
            XCTAssertTrue(err.localizedDescription.lowercased().contains("not available"))
        }
        XCTAssertEqual(httpInputCalls.withLock { $0 }, 0, "inputUnavailable=true must NOT fall through to HTTP /api/device/input")

        // P1 #4: Opening replacement stream #2 and cancelling stream #1 must NOT clobber stream #2's hub session!
        let stream2 = try await client.devicePreviewOpenStream(environmentID: Self.hubEnvID, deviceKey: iosKey)
        let events2 = Build19LockedBox<[DeviceStreamEvent]>([])
        let consumer2 = Task {
            for await ev in stream2 { events2.withLock { $0.append(ev) } }
        }
        await waitUntilPolled("stream #2 hub socket opened") { createdChannels.withLock { $0.count == 2 } }
        let ch2 = try XCTUnwrap(createdChannels.withLock { $0[1] })
        consumer1.cancel()
        await waitUntilPolled("stream #1 channel closed") { ch1.closedReason != nil }
        XCTAssertNil(ch2.closedReason, "Cancelling stream #1 must NEVER close replacement stream #2's socket")
        XCTAssertNotNil(client.frames.livePreview.activeHubSession(environmentID: Self.hubEnvID, deviceKey: iosKey))

        // P2 #7: Transient non-auth close on ch2 emits inputConnected(false) and triggers reconnect (ch3).
        ch2.emit(.binary(cfgOk))
        ch2.emit(.binary(Data([DeviceHubStreamCodec.iosTagInputAdmitted])))
        await waitUntilPolled("stream #2 admitted") { events2.withLock { $0.contains(.inputConnected(true)) } }
        ch2.emit(.closed(code: 1006, reason: "network_drop"))
        await waitUntilPolled("stream #2 reconnected with channel #3") {
            createdChannels.withLock { $0.count >= 3 }
        }
        XCTAssertTrue(events2.withLock { $0.contains(.inputConnected(false)) })
        consumer2.cancel()
        let ch3 = try XCTUnwrap(createdChannels.withLock { $0.last })
        await waitUntilPolled("reconnected channel closed on stream termination") { ch3.closedReason != nil }

        // P2 #7: Handshake .unauthorized error propagates directly instead of being swallowed.
        client.frames.livePreview.setDeviceHubSocketOpener { _, _ in
            throw DevicePreviewError.unauthorized
        }
        let streamAuth = try await client.devicePreviewOpenStream(environmentID: Self.hubEnvID, deviceKey: iosKey)
        let authEvents = Build19LockedBox<[DeviceStreamEvent]>([])
        for await ev in streamAuth {
            authEvents.withLock { $0.append(ev) }
        }
        XCTAssertTrue(authEvents.withLock { $0.contains(.unauthorized) })
    }

    // MARK: - 3. LiveGoatCoreClient End-to-End Simulator & Emulator Live Input

    func testPenHttpDeviceInputEndpointRoutesSynthesizedInputAndFailsClosedOn404() async throws {
        let (client, bridge, tempDir) = try await Self.makeConnectedClient()
        defer { try? FileManager.default.removeItem(at: tempDir) }

        let stateJSON = Self.deviceStateJSON(threadID: Self.threadID)
        let capturedInputs = Build19LockedBox<[String]>([])
        let inputStatus = Build19LockedBox<Int>(200)

        bridge.penHttpRequestHandler = { req in
            if req.path == "/api/device/state" {
                return PenHttpUploadResponse(status: 200, body: stateJSON)
            }
            if req.path == DeviceHubProxyEndpoints.inputPath {
                if let body = req.bodyText { capturedInputs.withLock { $0.append(body) } }
                return PenHttpUploadResponse(status: inputStatus.withLock { $0 }, body: "{}")
            }
            return PenHttpUploadResponse(status: 404, body: "{}")
        }

        _ = try await client.devicePreviewLoadSnapshot(environmentID: Self.hubEnvID, threadID: Self.threadID)
        let iosKey = ThreadDevicePreviews.key(hostId: "local", deviceId: "IOS-SIM-1")
        let androidKey = ThreadDevicePreviews.key(hostId: "local", deviceId: "emulator-5554")

        // When no live hub WS is open, touch phases synthesize into an atomic swipe over POST /api/device/input.
        try await client.devicePreviewSend(environmentID: Self.hubEnvID, command: .touch(.begin, DeviceNormalizedPoint(x: 0.5, y: 0.8)), deviceKey: iosKey)
        try await client.devicePreviewSend(environmentID: Self.hubEnvID, command: .touch(.move, DeviceNormalizedPoint(x: 0.5, y: 0.5)), deviceKey: iosKey)
        try await client.devicePreviewSend(environmentID: Self.hubEnvID, command: .touch(.end, DeviceNormalizedPoint(x: 0.5, y: 0.2)), deviceKey: iosKey)
        try await client.devicePreviewSend(environmentID: Self.hubEnvID, command: .button(.home), deviceKey: iosKey)
        try await client.devicePreviewSend(environmentID: Self.hubEnvID, command: .button(.back), deviceKey: androidKey)
        try await client.devicePreviewSend(
            environmentID: Self.hubEnvID,
            command: .key(DeviceKeyPress(hidUsage: 0x28, characters: "\r", command: false, control: false), isDown: true),
            deviceKey: androidKey
        )

        let bodies = capturedInputs.withLock { $0 }
        XCTAssertEqual(bodies.count, 4)
        XCTAssertTrue(bodies[0].contains("\"type\":\"swipe\"") && bodies[0].contains("\"deviceId\":\"IOS-SIM-1\""))
        XCTAssertTrue(bodies[1].contains("\"type\":\"button\"") && bodies[1].contains("\"name\":\"home\""))
        XCTAssertTrue(bodies[2].contains("\"type\":\"button\"") && bodies[2].contains("\"name\":\"back\""))
        XCTAssertTrue(bodies[3].contains("\"type\":\"pressKey\"") && bodies[3].contains("\"key\":\"Enter\""))

        // 401 -> unauthorized.
        inputStatus.withLock { $0 = 401 }
        do {
            try await client.devicePreviewSend(environmentID: Self.hubEnvID, command: .button(.home), deviceKey: iosKey)
            XCTFail("Expected .unauthorized on HTTP 401")
        } catch let err as DevicePreviewError {
            XCTAssertEqual(err, .unauthorized)
        }

        // 404 -> honest fail closed without touching LocalUiOnly device_settings RPC.
        inputStatus.withLock { $0 = 404 }
        do {
            try await client.devicePreviewSend(environmentID: Self.hubEnvID, command: .button(.home), deviceKey: iosKey)
            XCTFail("Expected honest fail-closed transport error on HTTP 404")
        } catch let err as DevicePreviewError {
            XCTAssertTrue(err.localizedDescription.lowercased().contains("not available"))
        }
        XCTAssertTrue(bridge.recordedRPCs.filter { $0.method == "device_settings" }.isEmpty)
    }

    // MARK: - Helpers

    private static func makeConnectedClient() async throws -> (LiveGoatCoreClient, FakeNativeClientBridge, URL) {
        let tempDir = FileManager.default.temporaryDirectory
            .appendingPathComponent("b19-device-preview-\(UUID().uuidString)", isDirectory: true)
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
        let keyRef = "goat.native.phone.identity.\(hubEnvID)"
        _ = keychain.upsert(NativeKeychainWriteItem(
            service: LegacyExpoSecureStoreReader.defaultNativeService,
            logicalKey: keyRef,
            valueData: Data(phoneIdentity.noiseKeyB64.utf8),
            accessGroup: identity.keychainAccessGroup,
            accessibility: .whenUnlockedThisDeviceOnly
        ))
        store.savePairedMachines([
            PersistedPairedMachineRecord(
                environmentID: hubEnvID,
                nodeID: "node-b19-hub",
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

        let activeSocketID = bridge.openedSockets.last?.socketID ?? "sock-b19-1"
        bridge.emitInboundFrame(
            environmentID: hubEnvID,
            socketID: activeSocketID,
            rawJSON: LiveGoatCoreClientProjections.encodeJSON([
                "type": "phone_hello",
                "environmentId": hubEnvID,
                "label": "Mac Studio",
                "trustLevel": "owner",
                "platform": "darwin",
                "hello": [
                    "protocolVersion": 1,
                    "minProtocolVersion": 1,
                    "capabilities": ["live_access/1", "browser_preview_frames", "live_view_control"],
                ],
                "scopes": ["orchestration:read", "orchestration:operate", "settings:write"],
            ])
        )
        await live.waitForDrainIdle()
        return (live, bridge, tempDir)
    }

    private static func deviceStateJSON(threadID: String) -> String {
        LiveGoatCoreClientProjections.encodeJSON([
            "hosts": [["id": "local", "label": "Mac Studio"]],
            "hostStatuses": ["local": ["status": "ready"]],
            "devices": [
                [
                    "hostId": "local",
                    "id": "IOS-SIM-1",
                    "platform": "ios",
                    "name": "iPhone 17e",
                    "version": "26.2",
                    "booted": true,
                    "physical": false,
                ],
                [
                    "hostId": "local",
                    "id": "emulator-5554",
                    "platform": "android",
                    "name": "Pixel 9",
                    "version": "16",
                    "booted": true,
                    "physical": false,
                ],
            ],
            "sessions": [
                [
                    "threadId": threadID,
                    "hostId": "local",
                    "deviceId": "IOS-SIM-1",
                    "platform": "ios",
                    "openedAt": "2026-12-22T00:00:00Z",
                ],
                [
                    "threadId": threadID,
                    "hostId": "local",
                    "deviceId": "emulator-5554",
                    "platform": "android",
                    "openedAt": "2026-12-22T00:01:00Z",
                ],
            ],
        ])
    }
}
