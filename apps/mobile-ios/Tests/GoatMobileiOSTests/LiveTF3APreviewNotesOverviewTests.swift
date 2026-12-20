import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

final class LiveTF3APreviewNotesOverviewTests: XCTestCase {
    private static let envID = "env-tf3a-studio"
    private static let threadID = "thr-tf3a-1"
    private static let socketID = "sock-tf3a-1"

    private var envID: String { Self.envID }
    private var threadID: String { Self.threadID }
    private var socketID: String { Self.socketID }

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
        ]
    ) async throws -> (
        bootstrap: GoatAppBootstrap,
        gated: CutoverGatedGoatCoreClient,
        deferred: DeferredLiveGoatCoreClient,
        live: LiveGoatCoreClient,
        bridge: FakeNativeClientBridge,
        socketID: String,
        tempDir: URL
    ) {
        let tempDir = FileManager.default.temporaryDirectory
            .appendingPathComponent("tf3a-preview-notes-\(UUID().uuidString)", isDirectory: true)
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
                nodeID: "node-tf3a-studio",
                displayName: "Mac Studio",
                remoteNoisePubB64: "remote-pub-b64",
                relays: ["https://relay.goat.test"],
                direct: [],
                hostAddress: "https://relay.goat.test",
                routeKindRaw: ConnectionRouteKind.penRelay.rawValue,
                phoneKeyRef: keyRef
            ),
        ])

        let protectedData = MutableProtectedDataProvider(initial: true)
        let gate = ProtectedDataGate(provider: protectedData)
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

        let activeSocketID = bridge.openedSockets.last?.socketID ?? socketID
        let phoneHello = LiveGoatCoreClientProjections.encodeJSON([
            "type": "phone_hello",
            "environmentId": envID,
            "label": "Mac Studio",
            "trustLevel": "owner",
            "platform": "darwin",
            "hello": [
                "protocolVersion": 1,
                "minProtocolVersion": 1,
                "capabilities": capabilities,
            ],
            "scopes": [
                "settings:write",
                "orchestration:read",
                "orchestration:operate",
                "filesystem:read",
                "filesystem:write",
            ],
        ])
        bridge.emitInboundFrame(environmentID: envID, socketID: activeSocketID, rawJSON: phoneHello)
        await live.waitForDrainIdle()
        return (bootstrap, gated, deferred, live, bridge, activeSocketID, tempDir)
    }

    private func cleanup(_ dir: URL) {
        try? FileManager.default.removeItem(at: dir)
    }

    // MARK: - 1. LiveSurfaceClients Browser & Desktop Preview Relay

    @MainActor
    func testLiveSurfaceClientsResolveAndRegisterOnLiveStack() async throws {
        let stack = try await Self.makeBootstrappedLiveStack()
        defer { cleanup(stack.tempDir) }

        let workspace = WorkspaceViewModel(client: stack.gated, identity: .dev)
        XCTAssertNotNil(workspace.liveSurfaceClients.browser)
        XCTAssertNotNil(workspace.liveSurfaceClients.device)

        GoatAppDestinations.register(into: workspace.navigator.registry, workspace: workspace)
        XCTAssertTrue(workspace.navigator.canOpen(.threadBrowserPreview))
        XCTAssertTrue(workspace.navigator.canOpen(.threadDevicePreview))
        XCTAssertTrue(workspace.navigator.canOpen(.threadInspectorFullscreen))
        XCTAssertTrue(workspace.navigator.canOpen(.notes))
        XCTAssertTrue(workspace.navigator.canOpen(.note))
        XCTAssertTrue(workspace.navigator.canOpen(.noteConflict))
        XCTAssertTrue(workspace.navigator.canOpen(.noteStartWork))
        XCTAssertTrue(workspace.navigator.canOpen(.settingsProjectOverview))
    }

    func testLiveBrowserPreviewRelayCapabilitiesTabsFramesControlInputNavigateStopAndUnsubscribe() async throws {
        let stack = try await Self.makeBootstrappedLiveStack()
        defer { cleanup(stack.tempDir) }

        let browser = try XCTUnwrap(stack.gated.makeLiveSurfaceClients().browser)

        // Capabilities & remoteLiveAccess settings
        let caps = try await browser.capabilities()
        XCTAssertTrue(caps.previewFrames)
        XCTAssertTrue(caps.liveControl)
        XCTAssertTrue(caps.computerUseStop)
        XCTAssertTrue(caps.canOperate)

        let settingsFrame = LiveGoatCoreClientProjections.encodeJSON([
            "type": "settings",
            "settings": [
                "remoteLiveAccess": [
                    "browser": "control",
                    "desktop": "view",
                    "devices": "off",
                ],
            ],
        ])
        stack.bridge.emitInboundFrame(environmentID: envID, socketID: stack.socketID, rawJSON: settingsFrame)
        let browserAccess = try await browser.liveAccess(surface: .browser)
        let desktopAccess = try await browser.liveAccess(surface: .desktop)
        XCTAssertEqual(browserAccess, .watchAndControl)
        XCTAssertEqual(desktopAccess, .viewOnly)

        // Browser tab ownership frames (monotonic sequence + closed removal)
        stack.bridge.emitInboundFrame(
            environmentID: envID,
            socketID: stack.socketID,
            rawJSON: LiveGoatCoreClientProjections.encodeJSON([
                "type": "browser_tab_owner",
                "subId": "sub-thr-1",
                "threadId": threadID,
                "tabId": "tab-agent-1",
                "generation": 1,
                "owner": "agent",
                "sequence": 2,
                "closed": false,
            ])
        )
        stack.bridge.emitInboundFrame(
            environmentID: envID,
            socketID: stack.socketID,
            rawJSON: LiveGoatCoreClientProjections.encodeJSON([
                "type": "browser_tab_owner",
                "subId": "sub-thr-1",
                "threadId": threadID,
                "tabId": "tab-person-1",
                "generation": 1,
                "owner": "person",
                "sequence": 1,
                "closed": false,
            ])
        )
        let tabs = try await browser.listTabs(threadId: threadID)
        XCTAssertEqual(tabs, [
            RemoteBrowserTab(id: "tab-agent-1", owner: .agent),
            RemoteBrowserTab(id: "tab-person-1", owner: .person),
        ])

        // Subscribe to preview frames, receive decoded JPEG frame, and verify unsubscribe on cancel.
        let fakeJpeg = Data([0xFF, 0xD8, 0xFF, 0xD9])
        let streamThreadID = threadID
        let frameTask = Task<RemoteBrowserFrameEvent?, Never> {
            for await event in browser.frames(surface: .browser, threadId: streamThreadID, tabId: "tab-agent-1") {
                return event
            }
            return nil
        }
        let subscribed = await waitUntilPolled("subscribe_preview_frames emitted") {
            stack.bridge.rawFramesSent.contains(where: { $0.text.contains("subscribe_preview_frames") })
        }
        XCTAssertTrue(subscribed)
        let resolvedSubText = try XCTUnwrap(
            stack.bridge.rawFramesSent.last(where: { $0.text.contains("subscribe_preview_frames") })?.text
        )
        let subObj = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(resolvedSubText))
        let subID = try XCTUnwrap(subObj["subId"] as? String)
        XCTAssertEqual(subObj["threadId"] as? String, threadID)
        XCTAssertEqual(subObj["surface"] as? String, "browser")
        XCTAssertEqual(subObj["tabId"] as? String, "tab-agent-1")
        XCTAssertEqual(subObj["maxWidth"] as? Int, 960)
        XCTAssertEqual(subObj["frameIntervalMs"] as? Int, 200)

        stack.bridge.emitInboundFrame(
            environmentID: envID,
            socketID: stack.socketID,
            rawJSON: LiveGoatCoreClientProjections.encodeJSON([
                "type": "preview_frame",
                "subId": subID,
                "threadId": threadID,
                "event": [
                    "type": "frame",
                    "seq": 7,
                    "width": 640,
                    "height": 480,
                    "viewportWidth": 1280,
                    "viewportHeight": 960,
                    "mime": "image/jpeg",
                    "data": fakeJpeg.base64EncodedString(),
                ],
            ])
        )
        let received = await frameTask.value
        guard case .frame(let decoded)? = received else {
            return XCTFail("Expected decoded preview frame, got \(String(describing: received))")
        }
        XCTAssertEqual(decoded.seq, 7)
        XCTAssertEqual(decoded.width, 640)
        XCTAssertEqual(decoded.height, 480)
        XCTAssertEqual(decoded.viewportWidth, 1280)
        XCTAssertEqual(decoded.data, fakeJpeg)

        // Verify unsubscribe frame was emitted when stream terminated.
        let sawUnsub = await waitUntilPolled("ClientFrame::Unsubscribe emitted for \(subID)") {
            stack.bridge.rawFramesSent.contains(where: { $0.text.contains("\"unsubscribe\"") && $0.text.contains(subID) })
        }
        XCTAssertTrue(sawUnsub, "Ending preview frame stream must emit ClientFrame::Unsubscribe for \(subID)")

        // RPC handler for takeControl, live_view_input (NO clientRequestId!), navigate, releaseControl, stop_computer_use
        let tid = threadID
        stack.bridge.rpcResponder = { method, _ in
            switch method {
            case "live_view_take_control":
                return (true, LiveGoatCoreClientProjections.encodeJSON([
                    "liveViewControl": [
                        "threadId": tid,
                        "surface": "browser",
                        "tabId": "tab-agent-1",
                        "controller": "you",
                        "canOperate": true,
                        "generation": 4,
                        "viewportWidth": 1280,
                        "viewportHeight": 960,
                    ],
                ]), nil)
            case "live_view_input":
                return (true, LiveGoatCoreClientProjections.encodeJSON([
                    "liveViewInput": ["accepted": true],
                ]), nil)
            case "live_view_navigate":
                return (true, LiveGoatCoreClientProjections.encodeJSON([
                    "liveViewControl": [
                        "threadId": tid,
                        "surface": "browser",
                        "tabId": "tab-agent-2",
                        "controller": "you",
                        "canOperate": true,
                        "generation": 5,
                    ],
                ]), nil)
            case "live_view_release_control":
                return (true, LiveGoatCoreClientProjections.encodeJSON([
                    "liveViewControl": [
                        "threadId": tid,
                        "surface": "browser",
                        "tabId": "tab-agent-1",
                        "controller": "agent",
                        "canOperate": false,
                        "generation": 6,
                    ],
                ]), nil)
            case "stop_computer_use":
                return (true, "{}", nil)
            default:
                return (true, "{}", nil)
            }
        }

        let taken = try await browser.takeControl(surface: .browser, threadId: threadID, tabId: "tab-agent-1")
        XCTAssertEqual(taken?.controller, .you)
        XCTAssertEqual(taken?.canOperate, true)
        XCTAssertEqual(taken?.generation, 4)

        let gen = try await browser.sendInput(
            surface: .browser,
            threadId: threadID,
            tabId: "tab-agent-1",
            event: .mouse(action: .down, x: 100, y: 200, button: .left, buttons: 1, clickCount: 1, modifiers: 0),
            session: nil
        )
        XCTAssertGreaterThan(gen, 0)
        let inputRPC = try XCTUnwrap(stack.bridge.recordedRPCs.last(where: { $0.method == "live_view_input" }))
        XCTAssertNil(inputRPC.clientRequestID, "ClientFrame::LiveViewInput schema forbids clientRequestId")

        // Wrong session generation must fail closed with .disconnected without writing to wire.
        let rpcCountBeforeStale = stack.bridge.recordedRPCs.count
        do {
            _ = try await browser.sendInput(
                surface: .browser,
                threadId: threadID,
                tabId: "tab-agent-1",
                event: .mouse(action: .up, x: 100, y: 200, button: .left, buttons: 0, clickCount: 1, modifiers: 0),
                session: gen + 99
            )
            XCTFail("Expected .disconnected for mismatched session generation")
        } catch let err as RemoteBrowserServiceError {
            XCTAssertEqual(err, .disconnected)
        }
        XCTAssertEqual(stack.bridge.recordedRPCs.count, rpcCountBeforeStale)

        let navState = try await browser.navigate(threadId: threadID, tabId: "tab-agent-1", url: "https://example.com")
        XCTAssertEqual(navState?.tabId, "tab-agent-2")

        let released = try await browser.releaseControl(surface: .browser, threadId: threadID, tabId: "tab-agent-1")
        XCTAssertEqual(released?.controller, .agent)

        try await browser.stopBrowserControl(surface: .browser, reason: "Emergency stop test")
        XCTAssertTrue(stack.bridge.recordedRPCs.contains(where: { $0.method == "stop_computer_use" }))
    }

    func testLiveDevicePreviewRelaySnapshotStreamInputAndHonestFailure() async throws {
        let stack = try await Self.makeBootstrappedLiveStack()
        defer { cleanup(stack.tempDir) }

        let deviceClient = try XCTUnwrap(stack.gated.makeLiveSurfaceClients().device)

        // Device live access reads `remoteLiveAccess.devices` from `settings` + `live_access/1`.
        stack.bridge.emitInboundFrame(
            environmentID: envID,
            socketID: stack.socketID,
            rawJSON: LiveGoatCoreClientProjections.encodeJSON([
                "type": "settings",
                "settings": ["remoteLiveAccess": ["devices": "view"]],
            ])
        )
        let access = await deviceClient.liveAccess()
        XCTAssertEqual(access, .supported(.view))

        // Pen HTTP 404 triggers canonical `device_settings` fallback.
        stack.bridge.penHttpFetchHandler = { req, _ in
            if req.path == "/api/device/shutdown" {
                return PenHttpBinaryResponse(status: 200, contentType: "application/json", data: Data("{}".utf8))
            }
            return PenHttpBinaryResponse(status: 404, contentType: "application/json", data: Data("{}".utf8))
        }
        let pngHeader = Data([0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 13, 0x49, 0x48, 0x44, 0x52, 0, 0, 0x01, 0x86, 0, 0, 0x03, 0x4C])
        let tid = threadID
        stack.bridge.rpcResponder = { method, paramsJSON in
            guard method == "device_settings",
                  let obj = LiveGoatCoreClientProjections.parseJSONObject(paramsJSON),
                  let inner = obj["request"] as? [String: Any],
                  let kind = inner["kind"] as? String else {
                return (true, "{}", nil)
            }
            switch kind {
            case "state":
                return (true, LiveGoatCoreClientProjections.encodeJSON([
                    "deviceSettings": [
                        "hosts": [["id": "local", "label": "Mac Studio"]],
                        "hostStatuses": ["local": ["status": "ready"]],
                        "devices": [[
                            "hostId": "local",
                            "id": "SIM-1",
                            "platform": "ios",
                            "name": "iPhone 17 Pro",
                            "version": "26.1",
                            "booted": true,
                            "physical": false,
                        ]],
                        "sessions": [[
                            "threadId": tid,
                            "hostId": "local",
                            "deviceId": "SIM-1",
                            "platform": "ios",
                            "openedAt": "2026-12-20T09:00:00Z",
                        ]],
                    ],
                ]), nil)
            case "phoneFrame":
                return (true, LiveGoatCoreClientProjections.encodeJSON([
                    "deviceSettings": [
                        "secureScreen": false,
                        "frame": [
                            "mimeType": "image/png",
                            "width": 390,
                            "height": 844,
                            "dataBase64": pngHeader.base64EncodedString(),
                        ],
                    ],
                ]), nil)
            case "phoneInput", "list":
                return (true, "{}", nil)
            default:
                return (false, nil, "Unsupported device_settings kind")
            }
        }

        let scopedThread = HostScopedThreadID.format(environmentID: envID, threadID: threadID)
        let snapshot = try await deviceClient.loadSnapshot(threadId: scopedThread)
        XCTAssertEqual(snapshot.devices.count, 1)
        XCTAssertEqual(ThreadDevicePreviews.previews(snapshot: snapshot, threadId: scopedThread).count, 1)

        let deviceKey = ThreadDevicePreviews.key(hostId: "local", deviceId: "SIM-1")
        let stream = try await deviceClient.openStream(deviceKey: deviceKey)
        var gotFrame = false
        for await event in stream {
            if case .frame(let f) = event {
                XCTAssertEqual(f.width, 390)
                XCTAssertEqual(f.height, 844)
                gotFrame = true
                break
            }
        }
        XCTAssertTrue(gotFrame)

        // Verify PhoneRelayInput uses exact schema values (`appSwitcher`, 0..10000 coords)
        // and unsupported rotate fails closed honestly.
        try await deviceClient.send(.tap(DeviceNormalizedPoint(x: 0.5, y: 0.25)), deviceKey: deviceKey)
        try await deviceClient.send(.button(.appSwitcher), deviceKey: deviceKey)
        do {
            try await deviceClient.send(.button(.rotate), deviceKey: deviceKey)
            XCTFail("Expected honest refusal for unsupported remote phone relay rotation")
        } catch let err as DevicePreviewError {
            XCTAssertTrue(err.localizedDescription.lowercased().contains("not supported"))
        }
        try await deviceClient.retryHost(hostId: "local")
        try await deviceClient.inspectTools()
        try await deviceClient.shutdown(deviceKey: deviceKey)

        let inputRPCs = stack.bridge.recordedRPCs.filter { $0.method == "device_settings" && $0.paramsJSON.contains("phoneInput") }
        XCTAssertEqual(inputRPCs.count, 2)
        XCTAssertTrue(inputRPCs[0].paramsJSON.contains("5000"))
        XCTAssertTrue(inputRPCs[1].paramsJSON.contains("appSwitcher"))

        // Verify PhoneRelayFrame `reason` (e.g. device_locked) surfaces honestly when `frame` is omitted.
        stack.bridge.rpcResponder = { method, _ in
            guard method == "device_settings" else { return (true, "{}", nil) }
            return (true, LiveGoatCoreClientProjections.encodeJSON([
                "deviceSettings": [
                    "secureScreen": true,
                    "reason": "device_locked",
                ],
            ]), nil)
        }
        let lockedStream = try await deviceClient.openStream(deviceKey: deviceKey)
        var sawLockedReason = false
        for await event in lockedStream {
            if case .status(.error(let message)) = event {
                sawLockedReason = message.contains("device_locked")
                break
            }
        }
        XCTAssertTrue(sawLockedReason, "Expected device_locked reason to surface on stream error")
    }

    func testLivePreviewSubscribingBeforePhoneHelloAttachesOnInitialConnectAndPreservesReason() async throws {
        let stack = try await Self.makeBootstrappedLiveStack()
        defer { cleanup(stack.tempDir) }

        // Clear livePreview state to simulate subscribing BEFORE phone_hello arrives on a fresh socket.
        stack.live.frames.livePreview.clearEnvironment(envID)
        let browser = try XCTUnwrap(stack.gated.makeLiveSurfaceClients().browser)
        let tid = threadID
        let task = Task<Void, Never> {
            for await _ in browser.frames(surface: .browser, threadId: tid, tabId: "tab-early") {
                if Task.isCancelled { break }
            }
        }
        defer { task.cancel() }

        let beforeCount = stack.bridge.rawFramesSent.filter { $0.text.contains("subscribe_preview_frames") }.count
        // Now emit phone_hello: the pre-hello subscriber MUST attach on generation 1.
        stack.bridge.emitInboundFrame(
            environmentID: envID,
            socketID: stack.socketID,
            rawJSON: LiveGoatCoreClientProjections.encodeJSON([
                "type": "phone_hello",
                "environmentId": envID,
                "label": "Mac Studio",
                "trustLevel": "owner",
                "hello": ["capabilities": ["browser_preview_frames", "live_view_control"]],
                "scopes": ["orchestration:read", "orchestration:operate"],
            ])
        )
        let attached = await waitUntilPolled("subscribe_preview_frames sent after initial phone_hello") {
            stack.bridge.rawFramesSent.filter { $0.text.contains("subscribe_preview_frames") }.count > beforeCount
        }
        XCTAssertTrue(attached)

        // Verify UniFFINativeClientBridge extracts structured `error.reason` synchronously before ingestRawFrame.
        let refusalFrame = LiveGoatCoreClientProjections.encodeJSON([
            "type": "command_result",
            "reqId": "req-test-refusal",
            "ok": false,
            "error": [
                "code": "permission_denied",
                "reason": "live_access_view_only",
                "message": "View only",
            ],
        ])
        let extracted = UniFFINativeClientBridge.extractRpcErrorDetail(from: refusalFrame)
        XCTAssertEqual(extracted?.requestID, "req-test-refusal")
        XCTAssertEqual(extracted?.reason, "live_access_view_only")
        XCTAssertEqual(extracted?.message, "View only")

        // Verify end-to-end async RPC rejection preserves `errorCode` reason through the drain loop
        // into RemoteBrowserServiceError.refused(reason:message:) with zero side-table race.
        stack.bridge.rpcStructuredResponder = { method, _ in
            guard method == "live_view_take_control" else {
                return (true, "{}", nil, nil)
            }
            return (false, nil, "live_access_view_only", "View only")
        }
        do {
            _ = try await browser.takeControl(surface: .browser, threadId: tid, tabId: "tab-early")
            XCTFail("Expected RemoteBrowserServiceError.refused")
        } catch let error as RemoteBrowserServiceError {
            XCTAssertEqual(error, .refused(reason: "live_access_view_only", message: "View only"))
        }
    }

    // MARK: - 2. Standalone `.note*` & `.threadInspectorFullscreen`

    func testLiveNotesFeedReadWriteConflictHonestDeleteAndStartWork() async throws {
        let stack = try await Self.makeBootstrappedLiveStack()
        defer { cleanup(stack.tempDir) }
        GoatNotesOutboxStore.shared.clearAll()

        // Seed a live project and an unrelated thread to verify writeNote NEVER hijacks a thread workspace.
        stack.bridge.emitInboundFrame(
            environmentID: envID,
            socketID: stack.socketID,
            rawJSON: LiveGoatCoreClientProjections.encodeJSON([
                "type": "projects",
                "projects": [[
                    "id": "proj-1",
                    "title": "goat",
                    "workspaceRoot": "/Users/dev/goat",
                ]],
            ])
        )
        stack.bridge.emitInboundFrame(
            environmentID: envID,
            socketID: stack.socketID,
            rawJSON: LiveGoatCoreClientProjections.encodeJSON([
                "type": "card_changed",
                "card": [
                    "id": "thr-unrelated-repo",
                    "title": "Unrelated repo work",
                    "projectId": "proj-1",
                    "status": "idle",
                    "kind": "user",
                    "updatedAt": "2026-12-20T09:00:00Z",
                ],
            ])
        )

        stack.bridge.rpcResponder = { method, _ in
            switch method {
            case "workspace_list_entries":
                return (true, LiveGoatCoreClientProjections.encodeJSON([
                    "workspaceListing": [
                        "entries": [
                            ["relativePath": "standup.md", "kind": "file"],
                            ["relativePath": "work/plan.md", "kind": "file"],
                            ["relativePath": "ignored.txt", "kind": "file"],
                        ],
                    ],
                ]), nil)
            case "workspace_read_file":
                return (true, LiveGoatCoreClientProjections.encodeJSON([
                    "workspaceFile": [
                        "contents": "# Initial\nHello",
                        "version": "v1",
                    ],
                ]), nil)
            case "start_thread":
                return (true, LiveGoatCoreClientProjections.encodeJSON([
                    "threadId": "thr-from-note-42",
                ]), nil)
            default:
                return (true, "{}", nil)
            }
        }

        XCTAssertFalse(stack.gated.canEditNotes, "Live host without dedicated notes-write RPC stays read-only")
        let feed = try await stack.gated.loadNotesFeed(environmentID: envID)
        XCTAssertEqual(feed.notes.map(\.path), ["standup.md", "work/plan.md"])
        XCTAssertFalse(feed.canEdit)

        let doc = try await stack.gated.readNote(environmentID: envID, path: "standup.md")
        XCTAssertEqual(doc.revision, "v1")
        XCTAssertEqual(doc.body, "# Initial\nHello")

        // Live writeNote MUST fail closed honestly and NEVER send workspace_write_file against an unrelated thread.
        do {
            _ = try await stack.gated.writeNote(
                environmentID: envID,
                path: "standup.md",
                body: "# Phone Edit\nOffline change",
                status: .doing,
                baseRevision: "v1"
            )
            XCTFail("Expected honest refusal for unsupported live standalone note write")
        } catch {
            XCTAssertTrue(error.localizedDescription.lowercased().contains("not supported"))
        }
        XCTAssertFalse(
            stack.bridge.recordedRPCs.contains(where: { $0.method == "workspace_write_file" }),
            "writeNote must NEVER dispatch workspace_write_file against an unrelated threadId"
        )

        // Conflict path + line diff verified cleanly on PreviewGoatCoreClient.
        let previewClient = PreviewGoatCoreClient()
        let conflictOutcome = try await previewClient.writeNote(
            environmentID: "studio",
            path: "standup.md",
            body: "# Phone Edit\nOffline change",
            status: .doing,
            baseRevision: "stale-rev"
        )
        guard case .conflict(let hubDoc) = conflictOutcome else {
            return XCTFail("Expected .conflict outcome on stale revision, got \(conflictOutcome)")
        }
        let diff = NoteConflictDiff.diff(phone: "# Phone Edit\nOffline change", hub: hubDoc.body)
        XCTAssertFalse(diff.wholeBlock)
        XCTAssertTrue(diff.phone.contains(where: { $0.kind == .added }))
        XCTAssertTrue(diff.hub.contains(where: { $0.kind == .removed }))

        // Delete must honestly refuse (zero fake success).
        do {
            try await stack.gated.deleteNote(environmentID: envID, path: "standup.md", baseRevision: "v1")
            XCTFail("Expected honest refusal for unsupported deleteNote")
        } catch {
            XCTAssertTrue(error.localizedDescription.lowercased().contains("not supported"))
        }

        // Start work targets & idempotent start_thread dispatch.
        let targets = try await stack.gated.loadNoteWorkTargets(environmentID: envID)
        XCTAssertEqual(targets.projectsByHost[envID]?.first?.id, "proj-1")
        let startedRef = try await stack.gated.startWorkFromNote(
            environmentID: envID,
            path: "standup.md",
            targetEnvironmentID: envID,
            projectID: "proj-1",
            modelID: nil,
            clientRequestID: "req-note-work-1"
        )
        XCTAssertEqual(startedRef, GoatThreadRef(environmentId: envID, threadId: "thr-from-note-42"))
    }

    @MainActor
    func testNoteScreensAndThreadInspectorFullscreenRenderInLightAndDark() {
        let workspace = WorkspaceViewModel(client: PreviewGoatCoreClient(), identity: .preview)
        GoatAppDestinations.register(into: workspace.navigator.registry, workspace: workspace)

        let noteRoute = GoatRoute.note(environmentId: "studio", path: "standup.md")
        let conflictRoute = GoatRoute.noteConflict(GoatRouteParams(["environmentId": "studio", "path": "standup.md"]))
        let startWorkRoute = GoatRoute.noteStartWork(GoatRouteParams(["environmentId": "studio", "path": "standup.md"]))
        let fullscreenRoute = GoatRoute.threadInspectorFullscreen(GoatThreadRef(environmentId: "studio", threadId: "thr-1"))

        for route in [noteRoute, conflictRoute, startWorkRoute, fullscreenRoute] {
            let view = workspace.navigator.registry.view(for: route)
            XCTAssertNotNil(view, "Expected registered view for \(route.name.rawValue)")
            for (palette, scheme) in [(GoatColorPalette.light, ColorScheme.light), (.dark, .dark)] {
                let renderer = ImageRenderer(
                    content: view
                        .environment(\.goatPalette, palette)
                        .environment(\.colorScheme, scheme)
                        .frame(width: 390, height: 760)
                )
                XCTAssertNotNil(renderer.cgImage, "Expected headless render for \(route.name.rawValue) in \(scheme)")
            }
        }

        // Dismiss fullscreen inspector cleanly.
        XCTAssertTrue(workspace.navigator.navigate(fullscreenRoute))
        XCTAssertEqual(workspace.navigator.presentations.last?.root, fullscreenRoute)
        workspace.navigator.dismissPresentation()
        XCTAssertTrue(workspace.navigator.presentations.isEmpty)
    }

    // MARK: - 3. Live Settings > Project Overview Parity

    func testLiveProjectOverviewSnapshotMutationsActionsAndGoatJson() async throws {
        let stack = try await Self.makeBootstrappedLiveStack()
        defer { cleanup(stack.tempDir) }

        XCTAssertTrue(stack.gated.canLoadProjectOverview)

        stack.bridge.emitInboundFrame(
            environmentID: envID,
            socketID: stack.socketID,
            rawJSON: LiveGoatCoreClientProjections.encodeJSON([
                "type": "projects",
                "projects": [[
                    "id": "proj-goat",
                    "title": "goat",
                    "workspaceRoot": "/Users/dev/goat",
                    "repositoryIdentity": ["canonicalKey": "repo:github.com/goat-si/goat"],
                    "scripts": [[
                        "id": "test",
                        "name": "Run tests",
                        "command": "pnpm test",
                    ]],
                ]],
            ])
        )
        stack.bridge.emitInboundFrame(
            environmentID: envID,
            socketID: stack.socketID,
            rawJSON: LiveGoatCoreClientProjections.encodeJSON([
                "type": "card_changed",
                "card": [
                    "id": "thr-proj-1",
                    "title": "Fix bug",
                    "projectId": "proj-goat",
                    "status": "idle",
                    "kind": "user",
                    "updatedAt": "2026-12-20T09:00:00Z",
                ],
            ])
        )

        let snap = try await stack.gated.loadProjectOverviewSnapshot()
        XCTAssertEqual(snap.groups.count, 1)
        XCTAssertEqual(snap.groups.first?.key, "repo:github.com/goat-si/goat")
        XCTAssertEqual(snap.groups.first?.members.first?.storedScripts.count, 1)
        XCTAssertEqual(snap.threads.filter { $0.projectID == "proj-goat" }.count, 1)
        XCTAssertNil(snap.olderSettledByEnvironment, "Live snapshot reports nil olderSettled so removal count stays honest (.unknown)")

        stack.bridge.rpcResponder = { method, paramsJSON in
            switch method {
            case "workspace_read_file":
                if paramsJSON.contains("missing-root") {
                    return (true, LiveGoatCoreClientProjections.encodeJSON([
                        "workspaceFile": [
                            "exists": false,
                            "contents": "",
                        ],
                    ]), nil)
                }
                return (true, LiveGoatCoreClientProjections.encodeJSON([
                    "workspaceFile": [
                        "exists": true,
                        "contents": #"{"setup":{"name":"Bootstrap","command":"pnpm install"}}"#,
                    ],
                ]), nil)
            default:
                return (true, "{}", nil)
            }
        }

        let goatFile = try await stack.gated.loadProjectOverviewActionsFile(
            environmentID: envID,
            workspaceRoot: "/Users/dev/goat"
        )
        XCTAssertEqual(goatFile.status, .valid)
        XCTAssertEqual(goatFile.setupScript?.command, "pnpm install")

        let missingGoatFile = try await stack.gated.loadProjectOverviewActionsFile(
            environmentID: envID,
            workspaceRoot: "/Users/dev/missing-root"
        )
        XCTAssertEqual(missingGoatFile.status, .missing)
        XCTAssertTrue(
            stack.bridge.recordedRPCs.contains(where: { $0.method == "workspace_read_file" && $0.paramsJSON.contains("\"allowMissing\":true") })
        )

        // Legacy host refusing missing goat.json with `reason: "deleted_on_disk"` must classify as `.missing`,
        // while `exists: true` with omitted `contents` (binary/oversized) classifies as `.unreadable`.
        stack.bridge.rpcStructuredResponder = { method, paramsJSON in
            guard method == "workspace_read_file" else { return (true, "{}", nil, nil) }
            if paramsJSON.contains("legacy-missing-root") {
                return (false, nil, "deleted_on_disk", "The file was deleted on disk.")
            }
            if paramsJSON.contains("binary-root") {
                return (true, LiveGoatCoreClientProjections.encodeJSON([
                    "workspaceFile": [
                        "exists": true,
                    ],
                ]), nil, nil)
            }
            return (true, "{}", nil, nil)
        }
        let legacyMissing = try await stack.gated.loadProjectOverviewActionsFile(
            environmentID: envID,
            workspaceRoot: "/Users/dev/legacy-missing-root"
        )
        XCTAssertEqual(legacyMissing.status, .missing)
        let unreadableFile = try await stack.gated.loadProjectOverviewActionsFile(
            environmentID: envID,
            workspaceRoot: "/Users/dev/binary-root"
        )
        XCTAssertEqual(unreadableFile.status, .unreadable)
        stack.bridge.rpcStructuredResponder = nil

        try await stack.gated.updateProjectOverviewMember(
            environmentID: envID,
            projectID: "proj-goat",
            update: SettingsProjectOverviewMemberUpdate(title: "GOAT Core", pinned: true)
        )
        try await stack.gated.updateProjectOverviewActions(
            environmentID: envID,
            projectID: "proj-goat",
            change: .turnOff
        )
        // Opt-out (`repositoryActionsEnabled: false`) must stick across snapshot reload as `.override([])`.
        let afterTurnOff = try await stack.gated.loadProjectOverviewSnapshot()
        XCTAssertEqual(afterTurnOff.groups.first?.members.first?.scriptOverride, .override([]))
        XCTAssertEqual(afterTurnOff.groups.first?.members.first?.hasCustomTitle, true)

        try await stack.gated.deleteProjectOverviewMember(
            environmentID: envID,
            projectID: "proj-goat",
            force: true
        )

        XCTAssertTrue(stack.bridge.recordedRPCs.contains(where: { $0.method == "update_project" && $0.paramsJSON.contains("GOAT Core") }))
        XCTAssertTrue(stack.bridge.recordedRPCs.contains(where: { $0.method == "update_project" && $0.paramsJSON.contains("repositoryActionsEnabled") }))
        XCTAssertTrue(stack.bridge.recordedRPCs.contains(where: { $0.method == "delete_project" && $0.paramsJSON.contains("proj-goat") }))
    }
}
