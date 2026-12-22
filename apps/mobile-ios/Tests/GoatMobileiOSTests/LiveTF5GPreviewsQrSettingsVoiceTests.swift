import Foundation
import XCTest
@testable import GoatMobileiOSCore

final class LiveTF5GPreviewsQrSettingsVoiceTests: XCTestCase {
    private static let hubEnvID = "env-tf5g-hub"
    private static let peerNodeID = "node-tf5g-peer"
    private static let threadID = "thr-tf5g-1"

    // MARK: - Test Harness

    private static func makeBootstrappedLiveStack(
        capabilities: [String] = [
            "preview_frames",
            "browser_preview_frames",
            "live_view_control",
            "desktop_live_view_control",
            "computer_use_stop",
            "live_access/1",
            "http_tunnel",
            "speech",
        ],
        scopes: [String] = [
            "settings:write",
            "orchestration:read",
            "orchestration:operate",
            "filesystem:read",
            "filesystem:write",
            "diagnostics:read",
            "providers:manage",
        ]
    ) async throws -> (
        bootstrap: GoatAppBootstrap,
        gated: CutoverGatedGoatCoreClient,
        live: LiveGoatCoreClient,
        bridge: FakeNativeClientBridge,
        socketID: String,
        tempDir: URL
    ) {
        let tempDir = FileManager.default.temporaryDirectory
            .appendingPathComponent("tf5g-\(UUID().uuidString)", isDirectory: true)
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
                nodeID: "node-tf5g-hub",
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

        let activeSocketID = bridge.openedSockets.last?.socketID ?? "sock-tf5g-1"
        let phoneHello = LiveGoatCoreClientProjections.encodeJSON([
            "type": "phone_hello",
            "environmentId": hubEnvID,
            "label": "Mac Studio",
            "trustLevel": "owner",
            "platform": "darwin",
            "hello": [
                "protocolVersion": 1,
                "minProtocolVersion": 1,
                "capabilities": capabilities,
            ],
            "scopes": scopes,
        ])
        bridge.emitInboundFrame(environmentID: hubEnvID, socketID: activeSocketID, rawJSON: phoneHello)
        await live.waitForDrainIdle()
        return (bootstrap, gated, live, bridge, activeSocketID, tempDir)
    }

    private func cleanup(_ dir: URL) {
        try? FileManager.default.removeItem(at: dir)
    }

    private static var samplePngData: Data {
        Data([
            0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A,
            0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52,
            0x00, 0x00, 0x01, 0x86, // 390
            0x00, 0x00, 0x03, 0x4C, // 844
        ])
    }

    private static var sampleWavData: Data {
        var bytes = Data()
        let pcmCount: UInt32 = 32_000 // 1.0 second @ 16kHz 16-bit mono
        let chunkSize: UInt32 = 36 + pcmCount
        func appendU16LE(_ v: UInt16) {
            bytes.append(UInt8(v & 0xFF))
            bytes.append(UInt8((v >> 8) & 0xFF))
        }
        func appendU32LE(_ v: UInt32) {
            bytes.append(UInt8(v & 0xFF))
            bytes.append(UInt8((v >> 8) & 0xFF))
            bytes.append(UInt8((v >> 16) & 0xFF))
            bytes.append(UInt8((v >> 24) & 0xFF))
        }
        bytes.append(contentsOf: "RIFF".utf8)
        appendU32LE(chunkSize)
        bytes.append(contentsOf: "WAVE".utf8)
        bytes.append(contentsOf: "fmt ".utf8)
        appendU32LE(16)
        appendU16LE(1) // PCM
        appendU16LE(1) // mono
        appendU32LE(16_000)
        appendU32LE(32_000) // byteRate
        appendU16LE(2) // blockAlign
        appendU16LE(16) // bitsPerSample
        bytes.append(contentsOf: "data".utf8)
        appendU32LE(pcmCount)
        bytes.append(Data(repeating: 0, count: Int(pcmCount)))
        return bytes
    }

    // MARK: - 1. P0-18: Device Preview Hub Proxy, Swipe Synthesis & Rotate

    func testP018DevicePreviewUsesDeviceHubProxyScreenshotAndSetOrientationAndSynthesizesSwipe() async throws {
        let stack = try await Self.makeBootstrappedLiveStack()
        defer { cleanup(stack.tempDir) }

        let deviceClient = try XCTUnwrap(stack.gated.makeLiveSurfaceClients().device)
        let capturedPaths = LockedBox<[String]>([])
        let capturedActionBodies = LockedBox<[String]>([])
        let png = Self.samplePngData
        let tid = Self.threadID

        let stateJSON = LiveGoatCoreClientProjections.encodeJSON([
            "hosts": [["id": "local", "label": "Mac Studio"]],
            "hostStatuses": ["local": ["status": "ready"]],
            "devices": [
                [
                    "hostId": "local",
                    "id": "IOS-SIM-1",
                    "platform": "ios",
                    "name": "iPhone 17 Pro",
                    "version": "26.1",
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
                    "threadId": tid,
                    "hostId": "local",
                    "deviceId": "IOS-SIM-1",
                    "platform": "ios",
                    "openedAt": "2026-12-20T09:00:00Z",
                ],
                [
                    "threadId": tid,
                    "hostId": "local",
                    "deviceId": "emulator-5554",
                    "platform": "android",
                    "openedAt": "2026-12-20T09:01:00Z",
                ],
            ],
        ])

        // JSON/POST endpoints use `penHttpRequest` (preserving POST bodyText, BS3 P0-13),
        // while binary PNG screenshots use `penHttpFetchData`.
        stack.bridge.penHttpRequestHandler = { req in
            capturedPaths.withLock { $0.append("\(req.method) \(req.path)") }
            if req.path == "/api/device/state" {
                return PenHttpUploadResponse(status: 200, body: stateJSON)
            }
            if req.path == "/api/device/action" {
                if let body = req.bodyText {
                    capturedActionBodies.withLock { $0.append(body) }
                }
                return PenHttpUploadResponse(status: 200, body: "{}")
            }
            return PenHttpUploadResponse(status: 404, body: "{}")
        }
        stack.bridge.penHttpFetchHandler = { req, _ in
            capturedPaths.withLock { $0.append("\(req.method) \(req.path)") }
            if req.path.hasPrefix("/api/device-hub/vendor/serve-sim/api/screenshot")
                || req.path.hasPrefix("/api/device-hub/vendor/serve-emu/api/screenshot") {
                return PenHttpBinaryResponse(status: 200, contentType: "image/png", data: png)
            }
            return PenHttpBinaryResponse(status: 404, contentType: "application/json", data: Data("{}".utf8))
        }

        let snap = try await deviceClient.loadSnapshot(threadId: Self.threadID)
        XCTAssertEqual(snap.devices.count, 2)
        XCTAssertTrue(
            stack.bridge.recordedRPCs.filter { $0.method == "device_settings" }.isEmpty,
            "Snapshot must use /api/device/state and never touch LocalUiOnly device_settings"
        )

        // iOS simulator & Android emulator stream frames via /api/device-hub/vendor/{serve-sim,serve-emu}/api/screenshot.
        let iosKey = ThreadDevicePreviews.key(hostId: "local", deviceId: "IOS-SIM-1")
        let iosStream = try await deviceClient.openStream(deviceKey: iosKey)
        var gotIosFrame = false
        for await event in iosStream {
            if case .frame(let f) = event {
                XCTAssertEqual(f.width, 390)
                XCTAssertEqual(f.height, 844)
                gotIosFrame = true
                break
            }
        }
        XCTAssertTrue(gotIosFrame)

        let androidKey = ThreadDevicePreviews.key(hostId: "local", deviceId: "emulator-5554")
        let androidStream = try await deviceClient.openStream(deviceKey: androidKey)
        var gotAndroidFrame = false
        for await event in androidStream {
            if case .frame(let f) = event {
                XCTAssertEqual(f.width, 390)
                XCTAssertEqual(f.height, 844)
                gotAndroidFrame = true
                break
            }
        }
        XCTAssertTrue(gotAndroidFrame)
        XCTAssertTrue(
            stack.bridge.recordedRPCs.filter { $0.method == "device_settings" }.isEmpty,
            "Hub screenshot streaming must not call LocalUiOnly device_settings"
        )
        let paths = capturedPaths.withLock { $0 }
        XCTAssertTrue(paths.contains { $0.contains("/api/device-hub/vendor/serve-sim/api/screenshot?device=IOS-SIM-1") })
        XCTAssertTrue(paths.contains { $0.contains("/api/device-hub/vendor/serve-emu/api/screenshot?device=emulator-5554") })

        // Rotate sends POST /api/device/action { type: "setOrientation", value: "landscape_left" } then "portrait_upside_down".
        try await deviceClient.send(.button(.rotate), deviceKey: iosKey)
        try await deviceClient.send(.button(.rotate), deviceKey: iosKey)
        let actions = capturedActionBodies.withLock { $0 }
        XCTAssertEqual(actions.count, 2)
        XCTAssertTrue(actions[0].contains("\"setOrientation\"") && actions[0].contains("\"landscape_left\""))
        XCTAssertTrue(actions[1].contains("\"setOrientation\"") && actions[1].contains("\"portrait_upside_down\""))

        // Non-physical remote touch fails closed cleanly without calling `LocalUiOnly` `device_settings` (BS3 P0-18).
        try await deviceClient.send(.touch(.begin, DeviceNormalizedPoint(x: 0.5, y: 0.8)), deviceKey: iosKey)
        try await deviceClient.send(.touch(.move, DeviceNormalizedPoint(x: 0.5, y: 0.5)), deviceKey: iosKey)
        do {
            try await deviceClient.send(.touch(.end, DeviceNormalizedPoint(x: 0.5, y: 0.2)), deviceKey: iosKey)
            XCTFail("Expected non-physical paired phone touch end to fail closed without sending LocalUiOnly device_settings")
        } catch let err as DevicePreviewError {
            XCTAssertTrue(err.localizedDescription.lowercased().contains("not available"))
        }
        XCTAssertTrue(
            stack.bridge.recordedRPCs.filter { $0.method == "device_settings" }.isEmpty,
            "Paired phone must never send LocalUiOnly device_settings RPCs"
        )
    }

    // MARK: - 2. P1-26: Remote Machine Live Preview Forwarding & Agent Cursor Overlay

    func testP126RemoteMachineLivePreviewForwardsMachineRelaysFramesAndParsesAgentCursor() async throws {
        let stack = try await Self.makeBootstrappedLiveStack()
        defer { cleanup(stack.tempDir) }

        // Seed fleet peer via `fleet` frame so `goat2-remote:<peer>:<thread>` resolves to hub transport + peer machine ref.
        stack.bridge.emitInboundFrame(
            environmentID: Self.hubEnvID,
            socketID: stack.socketID,
            rawJSON: LiveGoatCoreClientProjections.encodeJSON([
                "type": "fleet",
                "snapshot": [
                    "machines": [[
                        "status": [
                            "machine": ["nodeId": Self.peerNodeID, "name": "Build Linux"],
                            "online": true,
                        ],
                    ]],
                ],
            ])
        )
        await stack.live.waitForDrainIdle()

        let browser = try XCTUnwrap(stack.gated.makeLiveSurfaceClients().browser)
        let remoteThreadID = "goat2-remote:\(Self.peerNodeID):\(Self.threadID)"

        // Relayed browser_tab_owner with `machine` MUST be delivered to remote subscriber and NOT leak to local hub!
        stack.bridge.emitInboundFrame(
            environmentID: Self.hubEnvID,
            socketID: stack.socketID,
            rawJSON: LiveGoatCoreClientProjections.encodeJSON([
                "type": "browser_tab_owner",
                "machine": ["nodeId": Self.peerNodeID, "name": "Build Linux"],
                "threadId": Self.threadID,
                "tabId": "remote-tab-1",
                "owner": "agent",
                "sequence": 1,
                "closed": false,
            ])
        )
        let remoteTabs = try await browser.listTabs(threadId: remoteThreadID)
        XCTAssertEqual(remoteTabs, [RemoteBrowserTab(id: "remote-tab-1", owner: .agent)])
        let localTabs = try await browser.listTabs(threadId: Self.threadID)
        XCTAssertTrue(localTabs.isEmpty, "Relayed remote-machine tabs must never leak into local hub thread tabs")

        // Subscribe to preview frames on remote thread: emits `subscribe_preview_frames` WITH `machine` & decodes `point.fx/fy` cursor!
        let fakeJpeg = Data([0xFF, 0xD8, 0xFF, 0xD9])
        let frameTask = Task<RemoteBrowserFrameEvent?, Never> {
            for await event in browser.frames(surface: .browser, threadId: remoteThreadID, tabId: "remote-tab-1") {
                return event
            }
            return nil
        }
        let sawSub = await waitUntilPolled("remote subscribe_preview_frames emitted") {
            stack.bridge.rawFramesSent.contains { $0.text.contains("subscribe_preview_frames") && $0.text.contains(Self.peerNodeID) }
        }
        XCTAssertTrue(sawSub)
        let subText = try XCTUnwrap(stack.bridge.rawFramesSent.last { $0.text.contains("subscribe_preview_frames") }?.text)
        let subObj = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(subText))
        let subID = try XCTUnwrap(subObj["subId"] as? String)
        XCTAssertEqual(subObj["threadId"] as? String, Self.threadID)
        XCTAssertEqual((subObj["machine"] as? [String: Any])?["nodeId"] as? String, Self.peerNodeID)

        // Emit frame with canonical Rust `AgentCursorSnapshot` (`cursorState.point.{fx,fy}`).
        stack.bridge.emitInboundFrame(
            environmentID: Self.hubEnvID,
            socketID: stack.socketID,
            rawJSON: LiveGoatCoreClientProjections.encodeJSON([
                "type": "preview_frame",
                "subId": subID,
                "threadId": Self.threadID,
                "event": [
                    "type": "frame",
                    "seq": 12,
                    "width": 800,
                    "height": 600,
                    "mime": "image/jpeg",
                    "data": fakeJpeg.base64EncodedString(),
                    "cursorState": [
                        "phase": "acting",
                        "point": ["fx": 0.42, "fy": 0.68],
                    ],
                ],
            ])
        )
        let received = await frameTask.value
        guard case .frame(let decoded)? = received else {
            return XCTFail("Expected frame event, got \(String(describing: received))")
        }
        XCTAssertEqual(decoded.cursorPhase, "acting")
        XCTAssertEqual(decoded.cursor?.x ?? -1, 0.42, accuracy: 0.0001)
        XCTAssertEqual(decoded.cursor?.y ?? -1, 0.68, accuracy: 0.0001)

        // Also verify legacy `PreviewFrameCursor` (`cursor.point.{fx,fy}`) and `hidden` clearing.
        let legacyCursorEvent = LivePreviewRelayBroker.parsePreviewFrameEvent([
            "type": "frame",
            "seq": 13,
            "width": 640,
            "height": 480,
            "mime": "image/jpeg",
            "data": fakeJpeg.base64EncodedString(),
            "cursor": [
                "windowId": 1,
                "phase": "moving",
                "point": ["fx": 0.25, "fy": 0.75],
            ],
        ], tabID: "remote-tab-1")
        if case .frame(let f)? = legacyCursorEvent {
            XCTAssertEqual(f.cursorPhase, "moving")
            XCTAssertEqual(f.cursor?.x ?? -1, 0.25, accuracy: 0.0001)
            XCTAssertEqual(f.cursor?.y ?? -1, 0.75, accuracy: 0.0001)
        } else {
            XCTFail("Expected parsed frame with cursor.point.fx/fy")
        }
        let hiddenCursorEvent = LivePreviewRelayBroker.parsePreviewFrameEvent([
            "type": "frame",
            "seq": 14,
            "width": 640,
            "height": 480,
            "mime": "image/jpeg",
            "data": fakeJpeg.base64EncodedString(),
            "cursorState": [
                "phase": "hidden",
                "point": ["fx": 0.5, "fy": 0.5],
            ],
        ], tabID: "remote-tab-1")
        if case .frame(let f)? = hiddenCursorEvent {
            XCTAssertNil(f.cursor, "hidden cursor phase must clear cursor point")
        } else {
            XCTFail("Expected parsed frame")
        }

        // Control updates relayed with `machine` reach remote subscriber.
        let controlStream = stack.live.liveViewControlUpdates(
            environmentID: Self.hubEnvID,
            surface: .browser,
            threadID: remoteThreadID,
            tabID: "remote-tab-1"
        )
        let controlTask = Task<RemoteBrowserControlState?, Never> {
            for await state in controlStream {
                return state
            }
            return nil
        }
        stack.bridge.emitInboundFrame(
            environmentID: Self.hubEnvID,
            socketID: stack.socketID,
            rawJSON: LiveGoatCoreClientProjections.encodeJSON([
                "type": "live_view_control_changed",
                "machine": ["nodeId": Self.peerNodeID, "name": "Build Linux"],
                "control": [
                    "threadId": Self.threadID,
                    "surface": "browser",
                    "tabId": "remote-tab-1",
                    "controller": "you",
                    "canOperate": true,
                    "generation": 9,
                ],
            ])
        )
        let relayedControl = await controlTask.value
        XCTAssertEqual(relayedControl?.controller, .you)
        XCTAssertEqual(relayedControl?.generation, 9)

        // All mutating RPCs + stopBrowserControl(threadId:) MUST include `"machine"`.
        stack.bridge.rpcResponder = { method, _ in
            if method == "live_view_input" || method == "stop_computer_use" {
                return (true, "{}", nil)
            }
            return (true, LiveGoatCoreClientProjections.encodeJSON([
                "liveViewControl": [
                    "threadId": Self.threadID,
                    "surface": "browser",
                    "tabId": "remote-tab-1",
                    "controller": "you",
                    "canOperate": true,
                    "generation": 10,
                ],
            ]), nil)
        }
        _ = try await browser.takeControl(surface: .browser, threadId: remoteThreadID, tabId: "remote-tab-1")
        _ = try await browser.sendInput(
            surface: .browser,
            threadId: remoteThreadID,
            tabId: "remote-tab-1",
            event: .text("hi"),
            session: nil
        )
        _ = try await browser.navigate(threadId: remoteThreadID, tabId: "remote-tab-1", url: "https://example.com")
        _ = try await browser.releaseControl(surface: .browser, threadId: remoteThreadID, tabId: "remote-tab-1")
        try await browser.stopBrowserControl(surface: .desktop, threadId: remoteThreadID, reason: "Emergency stop remote")

        for method in [
            "live_view_take_control",
            "live_view_input",
            "live_view_navigate",
            "live_view_release_control",
            "stop_computer_use",
        ] {
            let rpc = try XCTUnwrap(stack.bridge.recordedRPCs.last { $0.method == method }, "Missing RPC \(method)")
            let params = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(rpc.paramsJSON))
            XCTAssertEqual(
                (params["machine"] as? [String: Any])?["nodeId"] as? String,
                Self.peerNodeID,
                "\(method) must forward remote machine ref"
            )
            if method == "live_view_input" {
                XCTAssertNil(rpc.clientRequestID)
            }
        }
    }

    // MARK: - 3. P0-19: QR Desktop Approval Wiring

    @MainActor
    func testP019QrDesktopApprovalWiresToQrApprovalSheetViewAndNeverFreezesScanner() async throws {
        let nowMs = Int64(Date().timeIntervalSince1970 * 1_000)
        let expSec = (nowMs / 1_000) + 90
        let challenge22 = String(repeating: "C", count: 22)
        let hash43 = String(repeating: "A", count: 43)
        let requestID = "req_0123456789ab"
        let validMeshQR = "goat2-approve:mesh/v1?c=\(challenge22)&p=\(hash43)&m=mesh-1&a=node-hub&r=\(requestID)&e=\(expSec)"

        let stack = try await Self.makeBootstrappedLiveStack()
        defer { cleanup(stack.tempDir) }

        let workspace = WorkspaceViewModel(client: stack.gated, identity: .dev)
        await workspace.refresh()

        let model = GoatAppDestinations.pairingModel(
            for: AddEnvironmentRoute(),
            presentation: .card,
            workspace: workspace
        )

        let scanned = await model.handleClassifiedInput(validMeshQR, source: .qr)
        XCTAssertTrue(scanned)
        XCTAssertTrue(model.approvalSheetOpen)
        let approvalVM = try XCTUnwrap(model.activeApprovalViewModel)
        XCTAssertEqual(approvalVM.request.kind, .meshJoin)
        XCTAssertEqual(approvalVM.request.challengeID, requestID)

        model.approvalSheetClosed()
        XCTAssertFalse(model.approvalSheetOpen)
        XCTAssertNil(model.activeApprovalViewModel)

        // When `workspace.snapshot` is loaded with empty `machines`, QR approval factory must fall back to `model.machines`.
        let emptyTempDir = FileManager.default.temporaryDirectory
            .appendingPathComponent("tf5g-empty-workspace-\(UUID().uuidString)", isDirectory: true)
        defer { cleanup(emptyTempDir) }
        let emptyBootstrap = GoatAppBootstrap(
            identity: .preview,
            protectedDataGate: ProtectedDataGate(provider: FakeProtectedDataProvider(available: true)),
            taskRunner: NoOpBgTaskRunner(),
            keychainBackend: InMemoryKeychainForRealHub(),
            cacheDirectoryOverride: emptyTempDir,
            bridgeFactory: { _, _, _ in FakeNativeClientBridge() }
        )
        _ = await emptyBootstrap.cutoverGate.awaitMigration(waitForUnlock: false)
        let fallbackWorkspace = WorkspaceViewModel(client: emptyBootstrap.coreClient, identity: .dev)
        await fallbackWorkspace.refresh()
        XCTAssertNotNil(fallbackWorkspace.snapshot)
        XCTAssertTrue(fallbackWorkspace.snapshot?.machines.isEmpty == true)

        let fallbackModel = PairingViewModel(client: stack.gated, identity: .dev, route: AddEnvironmentRoute())
        await fallbackModel.load()
        XCTAssertEqual(fallbackModel.machines.map(\.id), [Self.hubEnvID])

        let fallbackFactory = GoatAppDestinations.makeApprovalViewModelFactory(
            workspace: fallbackWorkspace,
            model: fallbackModel
        )
        let fallbackApprovalVM = try XCTUnwrap(fallbackFactory(validMeshQR))
        XCTAssertEqual(fallbackApprovalVM.hosts.map(\.id), [Self.hubEnvID])
        XCTAssertEqual(fallbackApprovalVM.hosts.first?.label, "Mac Studio")

        // When no approval handler or factory is wired, scanner must fail closed instead of freezing `approvalSheetOpen`.
        let unwired = PairingViewModel(
            client: GoatCorePairingClient(stack.gated),
            identity: .dev,
            services: PairingServices(
                pen: UnattachedPenPairingService(),
                approvalScan: { _ in .approval },
                camera: SystemPairingCameraAccess(),
                clipboard: SystemPairingClipboard(),
                hubStore: UnattachedPairingHubStore(),
                isNetworkOffline: { false }
            )
        )
        let acceptedUnwired = await unwired.handleClassifiedInput("goat2-approve://mesh/v1?...", source: .qr)
        XCTAssertFalse(acceptedUnwired)
        XCTAssertFalse(unwired.approvalSheetOpen)
        XCTAssertNotNil(unwired.penError)
    }

    // MARK: - 4. P1-27: Usage Limits, Mesh Devices, Provider Policy, Paired Hosts & Appearance Sync

    func testP127UsageLimitsPopulatedFromProvidersAndResetCreditFailsCleanly() async throws {
        let stack = try await Self.makeBootstrappedLiveStack()
        defer { cleanup(stack.tempDir) }

        // Publish a `providers` frame carrying canonical `ProviderWireUsage` windows + reset credits.
        stack.bridge.emitInboundFrame(
            environmentID: Self.hubEnvID,
            socketID: stack.socketID,
            rawJSON: LiveGoatCoreClientProjections.encodeJSON([
                "type": "providers",
                "providers": [[
                    "instanceId": "codex-work",
                    "driver": "codex",
                    "displayName": "Codex Work",
                    "enabled": true,
                    "setup": ["canAuthenticate": true],
                    "probe": [
                        "installed": true,
                        "status": "ready",
                        "catalogFreshness": "live",
                        "checkedAt": "2026-12-20T09:00:00Z",
                        "auth": [
                            "status": "authenticated",
                            "email": "dev@example.com",
                            "canLogout": true,
                        ],
                    ],
                    "usage": [
                        "providerInstanceId": "codex-work",
                        "checkedAt": "2026-12-20T09:05:00Z",
                        "status": "ready",
                        "accountKey": "acct1_0123456789abcdef0123456789abcdef",
                        "accountLabel": "d•••@example.com",
                        "plan": "Pro",
                        "windows": [[
                            "id": "weekly",
                            "kind": "weekly",
                            "label": "Weekly",
                            "usedPercent": 42.5,
                            "resetsAt": "2026-12-27T00:00:00Z",
                            "windowDurationMins": 10080,
                        ]],
                        "resetCredits": [
                            "availableCount": 2,
                            "expiresIn": "4d",
                        ],
                    ],
                ]],
            ])
        )
        await stack.live.waitForDrainIdle()

        // Verify Provider Accounts obeys `phone_policy.rs:732-748` (`LocalUiOnly` for ProviderAuth*).
        let providerEnv = try await stack.live.loadProviderAccounts(environmentID: Self.hubEnvID)
        XCTAssertFalse(providerEnv.canManageProviders)
        XCTAssertTrue(providerEnv.canRefreshProviders)
        XCTAssertEqual(providerEnv.providers.first?.canAuthenticate, false)
        XCTAssertEqual(providerEnv.providers.first?.canLogout, false)

        let rpcCountBeforeAuth = stack.bridge.recordedRPCs.count
        do {
            _ = try await stack.live.startProviderAuth(environmentID: Self.hubEnvID, instanceID: "codex-work", methodID: nil)
            XCTFail("Expected desktop-only refusal")
        } catch let err as GoatCoreError {
            XCTAssertTrue(err.localizedDescription.lowercased().contains("desktop"))
        }
        do {
            _ = try await stack.live.logoutProviderAuth(environmentID: Self.hubEnvID, instanceID: "codex-work")
            XCTFail("Expected desktop-only refusal")
        } catch let err as GoatCoreError {
            XCTAssertTrue(err.localizedDescription.lowercased().contains("desktop"))
        }
        XCTAssertEqual(stack.bridge.recordedRPCs.count, rpcCountBeforeAuth, "LocalUiOnly provider auth must never transmit RPCs")

        // Verify UsageService populates real limits from provider frame!
        stack.bridge.rpcResponder = { method, _ in
            guard method == "query_usage" else { return (true, "{}", nil) }
            return (true, LiveGoatCoreClientProjections.encodeJSON([
                "usageLedger": [
                    "week7d": [
                        "totals": ["totalTokens": 12000, "effectiveCostUsd": 0.45, "eventCount": 3],
                        "byProvider": [],
                        "byModel": [],
                        "byDay": [],
                        "bySession": [],
                    ],
                ],
            ]), nil)
        }
        let usageService = ClientUsageService(client: stack.gated)
        let window = UsageWindow(sinceDay: "2026-12-14", untilDay: "2026-12-20", timeZone: "UTC", resolution: "day")
        let usageSnapshot = try await usageService.loadUsage(window: window)
        let envRecord = try XCTUnwrap(usageSnapshot.environments.first { $0.id == Self.hubEnvID })
        XCTAssertEqual(envRecord.limits.count, 1)
        let limit = try XCTUnwrap(envRecord.limits.first)
        XCTAssertEqual(limit.provider, .codex)
        XCTAssertEqual(limit.plan, "Pro")
        XCTAssertEqual(limit.email, "d•••@example.com")
        XCTAssertEqual(limit.status, .ready)
        XCTAssertEqual(limit.windows.first?.usedPercent, 42.5)
        XCTAssertEqual(limit.resetCredits?.availableCount, 2)
        XCTAssertEqual(limit.resetCredits?.canManage, true, "A connected computer with credits offers the action")

        // The request reaches the host, and an answer without an outcome is an error, never a silent success.
        do {
            _ = try await usageService.consumeResetCredit(accountID: limit.id)
            XCTFail("An unconfirmed redemption must not be reported as done")
        } catch {
            XCTAssertEqual(error as? GoatCoreError, .rpcFailure(message: "Host did not confirm reset credit redemption."))
        }
        let redeemCalls = stack.bridge.recordedRPCs.filter { $0.method == LiveGoatCoreClient.providerConsumeResetCreditMethod }
        XCTAssertEqual(redeemCalls.map(\.environmentID), [Self.hubEnvID])
        XCTAssertEqual(
            LiveGoatCoreClientProjections.parseJSONObject(redeemCalls.first?.paramsJSON)?["instanceId"] as? String,
            limit.id
        )
    }

    @MainActor
    func testP127MeshDevicesSkipsLocalUiOnlySubscribePhonesAndRevokesPeerWithCompromised() async throws {
        let stack = try await Self.makeBootstrappedLiveStack()
        defer { cleanup(stack.tempDir) }

        stack.bridge.emitInboundFrame(
            environmentID: Self.hubEnvID,
            socketID: stack.socketID,
            rawJSON: LiveGoatCoreClientProjections.encodeJSON([
                "type": "fleet",
                "snapshot": [
                    "machines": [
                        ["status": ["machine": ["nodeId": "node-tf5g-hub", "name": "Mac Studio"], "online": true]],
                        ["status": ["machine": ["nodeId": Self.peerNodeID, "name": "Mac mini"], "online": true]],
                    ],
                ],
            ])
        )
        await stack.live.waitForDrainIdle()

        let revokeBodies = LockedBox<[String]>([])
        stack.bridge.penHttpRequestHandler = { req in
            if req.path == "/api/account/status" {
                let body = LiveGoatCoreClientProjections.encodeJSON([
                    "authenticated": true,
                    "account": ["accountId": "acct_1", "email": "owner@example.com"],
                ])
                return PenHttpUploadResponse(status: 200, body: body)
            }
            if req.path == "/api/account/devices/revoke" {
                if let text = req.bodyText { revokeBodies.withLock { $0.append(text) } }
                return PenHttpUploadResponse(status: 200, body: #"{"revoked":true}"#)
            }
            return PenHttpUploadResponse(status: 404, body: "{}")
        }

        let service = try XCTUnwrap(LiveSettingsAccountService.make(stack.gated))
        _ = try await service.loadStatus(machineID: Self.hubEnvID)

        let meshDevices = try await service.loadMeshDevices(machineID: Self.hubEnvID)
        XCTAssertEqual(meshDevices.map(\.id), ["node:\(Self.peerNodeID)"])
        XCTAssertTrue(
            stack.bridge.subscribedTopics.filter { $0.topic == "subscribe_phones" }.isEmpty,
            "Must never subscribe to LocalUiOnly subscribe_phones"
        )

        try await service.revokeMeshDevice(machineID: Self.hubEnvID, deviceID: "node:\(Self.peerNodeID)")
        let sent = try XCTUnwrap(revokeBodies.withLock(\.first))
        let parsed = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(sent))
        XCTAssertEqual(parsed["nodeId"] as? String, Self.peerNodeID)
        XCTAssertEqual(parsed["compromised"] as? Bool, true)
    }

    @MainActor
    func testP127PairedHostsExecutionMachineOverridesDiagnosticsAndAppearanceSync() async throws {
        let stack = try await Self.makeBootstrappedLiveStack()
        defer { cleanup(stack.tempDir) }

        // Seed settings.defaultExecutionMachine + fleet peer.
        stack.bridge.emitInboundFrame(
            environmentID: Self.hubEnvID,
            socketID: stack.socketID,
            rawJSON: LiveGoatCoreClientProjections.encodeJSON([
                "type": "settings",
                "settings": [
                    "defaultExecutionMachine": "last",
                ],
            ])
        )
        stack.bridge.emitInboundFrame(
            environmentID: Self.hubEnvID,
            socketID: stack.socketID,
            rawJSON: LiveGoatCoreClientProjections.encodeJSON([
                "type": "fleet",
                "snapshot": [
                    "home": ["nodeId": "node-tf5g-hub"],
                    "machines": [[
                        "status": ["machine": ["nodeId": Self.peerNodeID, "name": "Mac mini"], "online": true],
                    ]],
                ],
            ])
        )
        await stack.live.waitForDrainIdle()

        stack.bridge.rpcResponder = { method, _ in
            switch method {
            case "update_settings":
                return (true, "{}", nil)
            case "read_appearance":
                return (true, LiveGoatCoreClientProjections.encodeJSON([
                    "appearance": [
                        "themeMode": "dark",
                        "themeId": "ocean",
                        "environmentTheme": ["id": "ocean"],
                        "layout": ["sidebar": "compact"],
                    ],
                ]), nil)
            case "update_appearance":
                return (true, "{}", nil)
            case "computer_use_permissions":
                return (true, LiveGoatCoreClientProjections.encodeJSON([
                    "computerUsePermissions": [
                        "enabled": true,
                        "state": "ready",
                        "screenRecording": "granted",
                        "accessibility": "granted",
                        "driverState": "installed",
                    ],
                ]), nil)
            default:
                return (true, "{}", nil)
            }
        }

        // 1. Default Execution Machine (`hostExecution`) loads & saves via `update_settings`.
        let execService = LiveHostExecutionMachineService(
            client: stack.gated,
            machines: { [SettingsMachineRecord(id: Self.hubEnvID, label: "Mac Studio", status: .online)] }
        )
        let loadedExecSnap = try await execService.load()
        let execSnap = try XCTUnwrap(loadedExecSnap)
        XCTAssertEqual(execSnap.selectedID, "last")
        XCTAssertTrue(execSnap.canWrite)
        XCTAssertTrue(execSnap.choices.contains { $0.id == Self.peerNodeID })
        let saved = try await execService.save(machineID: Self.peerNodeID)
        XCTAssertTrue(saved)
        let updateSettingsRPC = try XCTUnwrap(stack.bridge.recordedRPCs.last { $0.method == "update_settings" })
        XCTAssertTrue(updateSettingsRPC.paramsJSON.contains("\"defaultExecutionMachine\":\"\(Self.peerNodeID)\""))

        // 2. Paired Hosts enrichment (directConnection, computerUse, permissionScopes) & persisted overrides!
        let suiteName = "tf5g.overrides.\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suiteName))
        defer { defaults.removePersistentDomain(forName: suiteName) }
        let overrides = SettingsMachineDeviceOverridesStore(defaults: defaults, keyPrefix: "test.")
        let machinesClient = GoatCoreMachinesClient(client: stack.gated, overridesStore: overrides)
        let enriched = try await machinesClient.loadMachines()
        let studio = try XCTUnwrap(enriched.first { $0.id == Self.hubEnvID })
        XCTAssertEqual(studio.directConnection?.activePathLabel, "Direct LAN")
        XCTAssertEqual(studio.directConnection?.directAddresses.first?.address, "192.168.1.50:4040")
        XCTAssertEqual(studio.computerUse?.summary, "Computer Use is ready on this computer.")
        XCTAssertTrue(studio.permissionScopes.contains { $0.id == "orchestration:operate" && $0.granted })

        // Canonical `"enabled": false` must report turned off even when permissions are granted and state is ready.
        stack.bridge.rpcResponder = { method, _ in
            if method == "computer_use_permissions" {
                return (true, LiveGoatCoreClientProjections.encodeJSON([
                    "computerUsePermissions": [
                        "enabled": false,
                        "state": "ready",
                        "screenRecording": "granted",
                        "accessibility": "granted",
                        "driverState": "installed",
                    ],
                ]), nil)
            }
            return (true, "{}", nil)
        }
        let disabledEnriched = try await machinesClient.loadMachines()
        let disabledStudio = try XCTUnwrap(disabledEnriched.first { $0.id == Self.hubEnvID })
        XCTAssertEqual(disabledStudio.computerUse?.summary, "Computer Use is turned off on this computer.")

        // Non-ready `state` (`driver_unavailable`) + `driverState == "missing"` + `nextStep` must never report ready.
        stack.bridge.rpcResponder = { method, _ in
            if method == "computer_use_permissions" {
                return (true, LiveGoatCoreClientProjections.encodeJSON([
                    "computerUsePermissions": [
                        "enabled": true,
                        "state": "driver_unavailable",
                        "screenRecording": "granted",
                        "accessibility": "granted",
                        "driverState": "missing",
                        "nextStep": "Open GOAT Desktop to restore the Computer Use driver.",
                    ],
                ]), nil)
            }
            return (true, "{}", nil)
        }
        let unavailableEnriched = try await machinesClient.loadMachines()
        let unavailableStudio = try XCTUnwrap(unavailableEnriched.first { $0.id == Self.hubEnvID })
        XCTAssertEqual(unavailableStudio.computerUse?.summary, "Computer Use driver is unavailable on this computer.")
        XCTAssertTrue(
            unavailableStudio.computerUse?.steps.contains("Open GOAT Desktop to restore the Computer Use driver.") == true
        )

        // Restore appearance/settings responder for the rest of the test.
        stack.bridge.rpcResponder = { method, _ in
            switch method {
            case "update_settings", "update_appearance":
                return (true, "{}", nil)
            case "read_appearance":
                return (true, LiveGoatCoreClientProjections.encodeJSON([
                    "appearance": [
                        "themeMode": "dark",
                        "themeId": "ocean",
                        "environmentTheme": ["id": "ocean"],
                        "layout": ["sidebar": "compact"],
                    ],
                ]), nil)
            default:
                return (true, "{}", nil)
            }
        }

        // Verify enable/disable, direct LAN address, and Set-as-Hub persist across Detail ViewModel re-creation!
        let detailVM1 = SettingsMachineDetailViewModel(
            environmentID: Self.hubEnvID,
            client: machinesClient,
            onSetAsHub: { overrides.setSelectedHubID($0) },
            overridesStore: overrides
        )
        await detailVM1.load()
        detailVM1.setConnectionEnabled(false)
        detailVM1.directAddressInput = "100.64.1.9:4040"
        detailVM1.addDirectAddress()
        XCTAssertEqual(detailVM1.userAddedDirectAddresses.map(\.address), ["100.64.1.9:4040"])
        overrides.setSelectedHubID(Self.hubEnvID)

        let detailVM2 = SettingsMachineDetailViewModel(
            environmentID: Self.hubEnvID,
            client: machinesClient,
            overridesStore: overrides
        )
        XCTAssertFalse(detailVM2.isConnectionEnabled)
        XCTAssertEqual(detailVM2.userAddedDirectAddresses.map(\.address), ["100.64.1.9:4040"])
        XCTAssertEqual(detailVM2.customHubID, Self.hubEnvID)

        // 3. Appearance "Sync computer theme" reads `read_appearance` & resets with `{ themeAction: { kind: "resetToDefault" } }`.
        let prefs = SettingsPreferences(storage: MemoryPreferenceStorage())
        prefs.update {
            $0.themeMode = .light
            $0.themeId = GoatThemePaletteID.stock.rawValue
            $0.syncHostTheme = true
        }
        let appearanceService = LiveHostAppearanceService(
            client: stack.gated,
            preferences: prefs,
            machines: { [SettingsMachineRecord(id: Self.hubEnvID, label: "Mac Studio", status: .online)] }
        )
        let hostAppearance = await appearanceService.current()
        XCTAssertEqual(hostAppearance?.isCustomized, true)
        XCTAssertEqual(prefs.document.resolvedThemeMode, .dark)
        XCTAssertEqual(prefs.document.resolvedDarkThemeID, .ocean)

        await appearanceService.resetToDefault()
        let resetRPC = try XCTUnwrap(stack.bridge.recordedRPCs.last { $0.method == "update_appearance" })
        let resetParams = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(resetRPC.paramsJSON))
        XCTAssertEqual((resetParams["themeAction"] as? [String: Any])?["kind"] as? String, "resetToDefault")
        XCTAssertNil(resetParams["themeMode"])
        XCTAssertNil(resetParams["themeId"])
        XCTAssertNil(resetParams["customThemes"])
    }

    // MARK: - 5. P1-09: Voice Transcription Pen HTTP Fallback, Settings Routing & Mic Priority

    @MainActor
    func testP109VoiceTranscriptionFallbackSettingsRoutingAndMicPriority() async throws {
        let stack = try await Self.makeBootstrappedLiveStack()
        defer { cleanup(stack.tempDir) }

        // 1. Pre-cutover safety: uninitialized deferred client returns [] without initializing live client.
        let freshTempDir = FileManager.default.temporaryDirectory
            .appendingPathComponent("tf5g-voice-precutover-\(UUID().uuidString)", isDirectory: true)
        defer { cleanup(freshTempDir) }
        let freshBootstrap = GoatAppBootstrap(
            identity: .preview,
            protectedDataGate: ProtectedDataGate(provider: FakeProtectedDataProvider(available: true)),
            taskRunner: NoOpBgTaskRunner(),
            keychainBackend: InMemoryKeychainForRealHub(),
            cacheDirectoryOverride: freshTempDir,
            bridgeFactory: { _, _, _ in FakeNativeClientBridge() }
        )
        let gatedVoice = try XCTUnwrap(freshBootstrap.coreClient as? any GoatCoreVoiceTranscribing)
        XCTAssertTrue(gatedVoice.availableVoiceTranscriptionTargets().isEmpty)
        XCTAssertNil(freshBootstrap.existingLiveClientIfInitialized())

        // Even when CutoverGatedGoatCoreClient wraps a LIVE voice-capable client directly, a blocked
        // cutover gate (`allowsClientStartupSync == false`) must never leak voice targets pre-cutover.
        XCTAssertFalse(freshBootstrap.cutoverGate.allowsClientStartupSync)
        let blockedOverLive = CutoverGatedGoatCoreClient(
            underlying: stack.live,
            cutoverGate: freshBootstrap.cutoverGate
        )
        XCTAssertFalse(stack.live.availableVoiceTranscriptionTargets().isEmpty)
        XCTAssertTrue(blockedOverLive.availableVoiceTranscriptionTargets().isEmpty)

        // 2. When on-device iOS 26 SpeechTranscriber is unavailable, ComposerDictationEngine falls back to Pen HTTP `/api/voice/transcribe`!
        let prefs = SettingsPreferences(storage: MemoryPreferenceStorage())
        let voiceRequests = LockedBox<[(path: String, body: String?)]>([])
        stack.bridge.penHttpRequestHandler = { req in
            voiceRequests.withLock { $0.append((req.path, req.bodyText)) }
            if req.path == "/api/voice/prewarm" {
                return PenHttpUploadResponse(status: 200, body: #"{"ok":true,"ready":true}"#)
            }
            if req.path == "/api/voice/transcribe" {
                return PenHttpUploadResponse(status: 200, body: #"{"text":"Hello from Pen HTTP voice"}"#)
            }
            return PenHttpUploadResponse(status: 404, body: "{}")
        }

        let resolvedFallback = ComposerDictationEngine.resolveTranscriber(
            client: stack.gated,
            preferences: prefs,
            locale: Locale(identifier: "ko-KR"),
            onDeviceFactory: { _ in nil }
        )
        let remoteFallback = try XCTUnwrap(resolvedFallback as? RemoteEnvironmentVoiceTranscriber)
        XCTAssertEqual(remoteFallback.environmentID, Self.hubEnvID)
        XCTAssertEqual(remoteFallback.location, .remote(label: "Mac Studio"))

        // Explicit Settings > Microphone `voiceTranscriptionEnvironmentId` overrides on-device transcriber!
        struct StubOnDeviceTranscriber: VoiceAudioTranscribing {
            let location: VoiceTranscriptionLocation = .thisDevice
            let locale: String = "en-US"
            func prepare() async throws {}
            func transcribe(audioURL: URL) async throws -> String { "on-device" }
        }
        prefs.update { $0.voiceTranscriptionEnvironmentId = Self.hubEnvID }
        let overridden = ComposerDictationEngine.resolveTranscriber(
            client: stack.gated,
            preferences: prefs,
            locale: Locale(identifier: "en-US"),
            onDeviceFactory: { _ in StubOnDeviceTranscriber() }
        )
        let overriddenRemote = try XCTUnwrap(overridden)
        XCTAssertEqual(overriddenRemote.location, .remote(label: "Mac Studio"))

        // End-to-end prepare + WAV transcribe over Pen HTTP `/api/voice/prewarm` & `/api/voice/transcribe`!
        let wavURL = stack.tempDir.appendingPathComponent("voice-sample.wav")
        try Self.sampleWavData.write(to: wavURL)
        try await remoteFallback.prepare()
        let transcript = try await remoteFallback.transcribe(audioURL: wavURL)
        XCTAssertEqual(transcript, "Hello from Pen HTTP voice")

        let recordedVoice = voiceRequests.withLock { $0 }
        XCTAssertTrue(recordedVoice.contains { $0.path == "/api/voice/prewarm" })
        let transcribeReq = try XCTUnwrap(recordedVoice.last { $0.path == "/api/voice/transcribe" })
        let transcribeObj = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(transcribeReq.body))
        XCTAssertEqual(transcribeObj["mimeType"] as? String, "audio/wav")
        XCTAssertEqual(transcribeObj["sampleRateHz"] as? Int, 16_000)
        XCTAssertEqual(transcribeObj["locale"] as? String, "ko-KR")
        XCTAssertEqual((transcribeObj["durationMs"] as? NSNumber)?.doubleValue ?? 0, 1_000.0, accuracy: 5.0)
        XCTAssertEqual(transcribeObj["audioBase64"] as? String, Self.sampleWavData.base64EncodedString())

        // 3. Dynamic VoiceInputViewModel availability reacts when Settings > Microphone or host availability changes.
        var activeRemote: (any VoiceAudioTranscribing)? = nil
        let dynamicVM = VoiceInputViewModel(transcriberResolver: { activeRemote })
        XCTAssertFalse(dynamicVM.isAvailable)
        activeRemote = remoteFallback
        XCTAssertTrue(dynamicVM.isAvailable)

        // 4. Preferred microphone priority order (`VoiceMicrophonePriority`).
        let builtIn = VoiceAudioInputDescriptor(uid: "builtin-1", name: "iPhone Mic", kind: .builtIn)
        let airPods = VoiceAudioInputDescriptor(uid: "bt-airpods", name: "AirPods Pro", kind: .bluetooth)
        let sonyXM5 = VoiceAudioInputDescriptor(uid: "bt-sony", name: "WH-1000XM5", kind: .bluetooth)
        let usbMic = VoiceAudioInputDescriptor(uid: "usb-shure", name: "Shure MV7", kind: .wired)
        let order: [SettingsMicrophoneEntry] = [
            SettingsMicrophoneEntry(kind: .bluetooth, uid: "bt-airpods", name: "AirPods Pro"),
            SettingsMicrophoneEntry(kind: .wired),
            SettingsMicrophoneEntry(kind: .builtIn),
        ]
        XCTAssertEqual(
            VoiceMicrophonePriority.selectPreferredInput(available: [builtIn, usbMic, airPods], preferredOrder: order),
            airPods
        )
        XCTAssertEqual(
            VoiceMicrophonePriority.selectPreferredInput(available: [builtIn, usbMic], preferredOrder: order),
            usbMic
        )
        // Demoted explicit device below `.builtIn` must NOT be hijacked by an earlier `.bluetooth` wildcard,
        // while an unlisted Bluetooth headset still matches the `.bluetooth` wildcard.
        let demotedOrder: [SettingsMicrophoneEntry] = [
            SettingsMicrophoneEntry(kind: .bluetooth),
            SettingsMicrophoneEntry(kind: .builtIn),
            SettingsMicrophoneEntry(kind: .bluetooth, uid: "bt-airpods", name: "AirPods Pro"),
        ]
        XCTAssertEqual(
            VoiceMicrophonePriority.selectPreferredInput(available: [builtIn, airPods], preferredOrder: demotedOrder),
            builtIn
        )
        XCTAssertEqual(
            VoiceMicrophonePriority.selectPreferredInput(available: [builtIn, airPods, sonyXM5], preferredOrder: demotedOrder),
            sonyXM5
        )
    }
}

private final class LockedBox<T>: @unchecked Sendable {
    private let lock = NSLock()
    private var value: T

    init(_ value: T) {
        self.value = value
    }

    func withLock<R>(_ body: (inout T) -> R) -> R {
        lock.lock()
        defer { lock.unlock() }
        return body(&value)
    }
}
