import Foundation
import SwiftUI
import WebKit
import XCTest
@testable import GoatMobileiOSCore

final class LiveBlindSpot3MediaPreviewConnTests: XCTestCase {
    private static let hubEnvID = "11111111-2222-4333-8444-555555555555"
    private static let hubPenNodeID = "pennodehub0000000000000001"
    private static let peerNodeID = "aaaaaaaa-bbbb-4ccc-8ddd-eeeeeeeeeeee"

    private static func encode(_ obj: [String: Any]) -> String {
        let data = (try? JSONSerialization.data(withJSONObject: obj, options: [])) ?? Data()
        return String(decoding: data, as: UTF8.self)
    }

    private static func decode(_ text: String) -> [String: Any] {
        LiveGoatCoreClientProjections.parseJSONObject(text) ?? [:]
    }

    private static func makeConnectedHubClient(
        scopes: [String] = ["settings:write", "orchestration:operate", "orchestration:read", "account:manage"]
    ) async throws -> (client: LiveGoatCoreClient, bridge: FakeNativeClientBridge, socketID: String) {
        let bridge = FakeNativeClientBridge()
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        store.savePairedMachines([
            PersistedPairedMachineRecord(
                environmentID: Self.hubEnvID,
                nodeID: Self.hubPenNodeID,
                displayName: "Hub Mac",
                remoteNoisePubB64: Data(repeating: 0x42, count: 32).base64EncodedString(),
                relays: ["wss://relay.example.invalid"],
                direct: ["100.64.0.10:47021"],
                hostAddress: "100.64.0.10:47021",
                routeKindRaw: "tailscale_direct"
            ),
        ])
        let client = LiveGoatCoreClient(
            bridge: bridge,
            machineStore: store,
            enableNetworkMonitor: false
        )
        _ = try await client.loadWorkspaceSnapshot()
        client.drainQueue.sync {}
        let socketID = try XCTUnwrap(bridge.openedSockets.first?.socketID)
        bridge.emitInboundFrame(
            environmentID: Self.hubEnvID,
            socketID: socketID,
            rawJSON: Self.encode([
                "type": "phone_hello",
                "environmentId": Self.hubEnvID,
                "label": "Hub Mac",
                "phoneId": "phone-owner-1",
                "trustLevel": "owner",
                "scopes": scopes,
                "canManageAccount": true,
                "hello": ["capabilities": ["host_memory", "bot_model_policy/1"]],
            ])
        )
        bridge.emitInboundFrame(
            environmentID: Self.hubEnvID,
            socketID: socketID,
            rawJSON: Self.encode([
                "type": "host_status",
                "subId": "hs-1",
                "thisMachine": ["nodeId": Self.hubEnvID, "name": "Hub Mac"],
                "account": ["canManage": true],
            ])
        )
        client.drainQueue.sync {}
        return (client, bridge, socketID)
    }

    // MARK: - 1. P0-13: LivePreview POST uses penHttpRequest (preserves bodyText) & never falls back to LocalUiOnly device_settings

    func testP013LivePreviewPostsUsePenHttpRequestAndNeverFallbackToLocalUiOnlyDeviceSettings() async throws {
        let (client, bridge, _) = try await Self.makeConnectedHubClient()

        bridge.penHttpFetchHandler = { req, _ in
            XCTFail("JSON/POST device endpoint must not call penHttpFetchData (drops bodyText): \(req.method) \(req.path)")
            return PenHttpBinaryResponse(status: 500, contentType: "application/json", data: Data())
        }
        bridge.penHttpRequestHandler = { req in
            switch (req.method, req.path) {
            case ("GET", "/api/device/state"):
                return PenHttpUploadResponse(status: 200, contentType: "application/json", body: Self.encode([
                    "hosts": [["id": "local", "label": "Hub Mac"]],
                    "hostStatuses": ["local": ["status": "ready"]],
                    "devices": [
                        [
                            "hostId": "local",
                            "id": "PHYS-IOS-1",
                            "platform": "ios",
                            "name": "Lab iPhone",
                            "version": "18.3",
                            "booted": true,
                            "physical": true,
                        ],
                        [
                            "hostId": "local",
                            "id": "SIM-1",
                            "platform": "ios",
                            "name": "iPhone Sim",
                            "version": "18.3",
                            "booted": true,
                            "physical": false,
                        ],
                    ],
                    "sessions": [],
                ]))
            case ("POST", "/api/device/physical-ios/PHYS-IOS-1/act"),
                 ("POST", "/api/device/action"),
                 ("POST", "/api/device/shutdown"),
                 ("POST", "/api/device/list"):
                return PenHttpUploadResponse(status: 200, contentType: "application/json", body: "{}")
            default:
                return PenHttpUploadResponse(status: 404, contentType: "application/json", body: "{}")
            }
        }

        let snap = try await client.devicePreviewLoadSnapshot(environmentID: Self.hubEnvID, threadID: "thr-1")
        XCTAssertEqual(snap.devices.count, 2)

        let physKey = ThreadDevicePreviews.key(hostId: "local", deviceId: "PHYS-IOS-1")
        let simKey = ThreadDevicePreviews.key(hostId: "local", deviceId: "SIM-1")

        try await client.devicePreviewSend(
            environmentID: Self.hubEnvID,
            command: .tap(DeviceNormalizedPoint(x: 0.5, y: 0.5)),
            deviceKey: physKey
        )
        try await client.devicePreviewSend(
            environmentID: Self.hubEnvID,
            command: .button(.rotate),
            deviceKey: simKey
        )
        try await client.devicePreviewShutdown(environmentID: Self.hubEnvID, deviceKey: simKey)
        try await client.devicePreviewRetryHost(environmentID: Self.hubEnvID, hostID: "local")
        try await client.devicePreviewInspectTools(environmentID: Self.hubEnvID)

        let postPaths = bridge.recordedPenHttpRequests.filter { $0.method == "POST" }.map(\.path)
        XCTAssertEqual(postPaths, [
            "/api/device/physical-ios/PHYS-IOS-1/act",
            "/api/device/action",
            "/api/device/shutdown",
            "/api/device/list",
            "/api/device/list",
        ])
        for req in bridge.recordedPenHttpRequests where req.method == "POST" {
            let body = try XCTUnwrap(req.bodyText, "POST \(req.path) must carry JSON bodyText")
            XCTAssertFalse(body.isEmpty, "POST \(req.path) bodyText must not be empty")
        }
        XCTAssertTrue(bridge.recordedPenHttpFetches.isEmpty, "Device JSON/POST requests must use penHttpRequest, never penHttpFetchData")
        XCTAssertTrue(bridge.recordedRPCs.filter { $0.method == "device_settings" }.isEmpty)

        // When device HTTP routes return 404 on paired phone, never fall back to LocalUiOnly `device_settings`.
        bridge.penHttpRequestHandler = { _ in
            PenHttpUploadResponse(status: 404, contentType: "application/json", body: "{}")
        }
        bridge.penHttpFetchHandler = { _, _ in
            PenHttpBinaryResponse(status: 404, contentType: "application/json", data: Data())
        }
        do {
            _ = try await client.devicePreviewLoadSnapshot(environmentID: Self.hubEnvID, threadID: "thr-1")
            XCTFail("Expected 404 device state to fail closed without device_settings fallback")
        } catch let error as DevicePreviewError {
            XCTAssertTrue(error.localizedDescription.lowercased().contains("paired phone"))
        }
        do {
            try await client.devicePreviewRetryHost(environmentID: Self.hubEnvID, hostID: "local")
            XCTFail("Expected 404 retry host to fail closed without device_settings fallback")
        } catch is DevicePreviewError {}
        do {
            try await client.devicePreviewInspectTools(environmentID: Self.hubEnvID)
            XCTFail("Expected 404 inspect tools to fail closed without device_settings fallback")
        } catch is DevicePreviewError {}
        do {
            try await client.devicePreviewSend(
                environmentID: Self.hubEnvID,
                command: .tap(DeviceNormalizedPoint(x: 0.4, y: 0.6)),
                deviceKey: simKey
            )
            XCTFail("Expected simulator relay input on paired phone to fail closed without device_settings")
        } catch is DevicePreviewError {}

        XCTAssertTrue(
            bridge.recordedRPCs.filter { $0.method == "device_settings" }.isEmpty,
            "Paired phones must never send PhoneFramePolicy::LocalUiOnly device_settings RPCs"
        )
    }

    // MARK: - 2. P0-14 & P2-04: Media Studio timeout <= 120_000, canonical MIME extension, FileAssetState.revised file:// guard

    func testP014AndP204MediaStudioTimeoutAndFileExtensionsAndFileAssetStateGuard() async throws {
        let (client, bridge, _) = try await Self.makeConnectedHubClient()

        bridge.penHttpRequestHandler = { _ in
            PenHttpUploadResponse(status: 200, contentType: "application/json", body: #"{"libraryItemId":"item-1"}"#)
        }

        _ = try await client.generateMedia(
            environmentId: Self.hubEnvID,
            request: .generateImage(MediaGenerateImageArgs(prompt: "Sunset", model: "nano-banana"))
        )
        _ = try await client.generateMedia(
            environmentId: Self.hubEnvID,
            request: .editImage(MediaEditImageArgs(prompt: "Add stars", model: "nano-banana", referenceImages: ["/tmp/a.png"]))
        )
        _ = try await client.generateMedia(
            environmentId: Self.hubEnvID,
            request: .generateVideo(MediaGenerateVideoArgs(prompt: "Ocean waves", model: "veo-3"))
        )

        XCTAssertEqual(bridge.recordedPenHttpRequests.count, 3)
        for req in bridge.recordedPenHttpRequests {
            XCTAssertGreaterThan(req.timeoutMs, 0)
            XCTAssertLessThanOrEqual(
                req.timeoutMs,
                120_000,
                "Media Studio timeoutMs (\(req.timeoutMs)) must not exceed Rust MAX_HTTP_TIMEOUT_MS (120_000)"
            )
        }

        let cases: [(path: String, contentType: String, expectedExt: String)] = [
            ("/api/media-gen/file/0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef", "video/mp4", "mp4"),
            ("/api/media-gen/file/abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123456789", "video/webm; codecs=vp9", "webm"),
            ("/api/media-gen/file/1111222233334444555566667777888899990000aaaabbbbccccddddeeeeffff?thumb=1", "image/png", "png"),
            ("/api/media-gen/file/fedcba9876543210fedcba9876543210fedcba9876543210fedcba9876543210", "image/jpeg", "jpg"),
        ]
        for testCase in cases {
            bridge.penHttpFetchHandler = { _, _ in
                PenHttpBinaryResponse(status: 200, contentType: testCase.contentType, data: Data([0x00, 0x01, 0x02, 0x03]))
            }
            let downloaded = try await client.downloadMediaFile(
                environmentId: Self.hubEnvID,
                path: testCase.path,
                fileName: nil,
                mimeType: nil
            )
            defer { try? FileManager.default.removeItem(at: downloaded.localFileURL) }
            XCTAssertEqual(
                downloaded.localFileURL.pathExtension.lowercased(),
                testCase.expectedExt,
                "Expected .\(testCase.expectedExt) for \(testCase.contentType), got \(downloaded.localFileURL.lastPathComponent)"
            )
            XCTAssertFalse(downloaded.localFileURL.lastPathComponent.contains("?"), "Query string must not leak into filename")
        }

        let localFileURL = FileManager.default.temporaryDirectory
            .appendingPathComponent("goat-workspace-assets")
            .appendingPathComponent("preview.html")
        XCTAssertEqual(
            FileAssetState.revised(localFileURL, revision: 3).absoluteString,
            localFileURL.absoluteString,
            "FileAssetState.revised must not append ?revision=N to file:// URLs"
        )
    }

    // MARK: - 3. P0-17: FileWebPreview & FileNavigationPolicy allow sandboxed single-file file:// temp downloads

    @MainActor
    func testP017FileWebPreviewAndPolicyAllowSandboxedTempFileWhileBlockingTraversalAndLeaks() throws {
        let dir = FileManager.default.temporaryDirectory
            .appendingPathComponent("goat-workspace-assets", isDirectory: true)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        let docURL = dir.appendingPathComponent("bs3-doc-\(UUID().uuidString).html")
        let siblingURL = dir.appendingPathComponent("bs3-sibling-\(UUID().uuidString).html")
        let escapeSymlinkURL = dir.appendingPathComponent("bs3-escape-\(UUID().uuidString).html")
        try Data("<html><body><h1>Preview</h1></body></html>".utf8).write(to: docURL)
        try Data("<html><body>Secret sibling</body></html>".utf8).write(to: siblingURL)
        try? FileManager.default.removeItem(at: escapeSymlinkURL)
        try FileManager.default.createSymbolicLink(at: escapeSymlinkURL, withDestinationURL: URL(fileURLWithPath: "/etc/hosts"))
        defer {
            try? FileManager.default.removeItem(at: docURL)
            try? FileManager.default.removeItem(at: siblingURL)
            try? FileManager.default.removeItem(at: escapeSymlinkURL)
        }

        // Same sandboxed temp file & same-document anchor are allowed.
        XCTAssertEqual(
            FileNavigationPolicy.evaluate(docURL.absoluteString, initial: docURL.absoluteString, isTopFrame: true),
            .allow
        )
        XCTAssertEqual(
            FileNavigationPolicy.evaluate(docURL.absoluteString + "#heading-1", initial: docURL.absoluteString, isTopFrame: true),
            .allow
        )

        // Sibling file, traversal, symlink escape, outside file, and external HTTPS leak are all blocked.
        XCTAssertEqual(
            FileNavigationPolicy.evaluate(siblingURL.absoluteString, initial: docURL.absoluteString, isTopFrame: true),
            .block
        )
        XCTAssertEqual(
            FileNavigationPolicy.evaluate(escapeSymlinkURL.absoluteString, initial: escapeSymlinkURL.absoluteString, isTopFrame: true),
            .block
        )
        XCTAssertEqual(
            FileNavigationPolicy.evaluate("file:///etc/passwd", initial: docURL.absoluteString, isTopFrame: true),
            .block
        )
        XCTAssertEqual(
            FileNavigationPolicy.evaluate(
                dir.absoluteString + "../etc/passwd",
                initial: docURL.absoluteString,
                isTopFrame: true
            ),
            .block
        )
        XCTAssertEqual(
            FileNavigationPolicy.evaluate(
                dir.absoluteString + "doc%00.html",
                initial: dir.absoluteString + "doc%00.html",
                isTopFrame: true
            ),
            .block
        )
        XCTAssertEqual(
            FileNavigationPolicy.evaluate(
                dir.absoluteString + "sub%2fdoc.html",
                initial: dir.absoluteString + "sub%2fdoc.html",
                isTopFrame: true
            ),
            .block
        )
        XCTAssertEqual(
            FileNavigationPolicy.evaluate(
                dir.absoluteString + "sub%5cdoc.html",
                initial: dir.absoluteString + "sub%5cdoc.html",
                isTopFrame: true
            ),
            .block
        )
        XCTAssertEqual(
            FileNavigationPolicy.evaluate("https://evil.example/leak", initial: docURL.absoluteString, isTopFrame: true),
            .block
        )
        XCTAssertEqual(
            FileNavigationPolicy.evaluate("https://host.example/api/assets/doc.html", initial: "file:///tmp/doc.html", isTopFrame: true),
            .block
        )

        // FileWebView loads sandboxed temp file cleanly without setting "The preview URL is unavailable.".
        var loadError: String?
        let errorBinding = Binding<String?>(get: { loadError }, set: { loadError = $0 })
        let validView = FileWebView(
            url: docURL,
            fixtureHTML: nil,
            progress: .constant(0),
            error: errorBinding,
            linkedPDF: .constant(nil),
            openURL: OpenURLAction { _ in .handled }
        )
        _ = validView.makeWebView(coordinator: validView.makeCoordinator())
        XCTAssertNil(loadError, "Sandboxed temp file:// download must load via loadFileURL without error")

        // Non-sandboxed /etc/hosts file:// URL is rejected.
        var outsideError: String?
        let outsideBinding = Binding<String?>(get: { outsideError }, set: { outsideError = $0 })
        let outsideView = FileWebView(
            url: URL(fileURLWithPath: "/etc/hosts"),
            fixtureHTML: nil,
            progress: .constant(0),
            error: outsideBinding,
            linkedPDF: .constant(nil),
            openURL: OpenURLAction { _ in .handled }
        )
        _ = outsideView.makeWebView(coordinator: outsideView.makeCoordinator())
        XCTAssertEqual(outsideError, "The preview URL is unavailable.")
    }

    // MARK: - 4. P1-01: Fleet-Relayed Media Studio ?machine=<nodeId>

    func testP101FleetRelayedMediaStudioRoutesViaHubWithMachineQueryAndBlocksUnproxiedMutations() async throws {
        let (client, bridge, socketID) = try await Self.makeConnectedHubClient()

        bridge.emitInboundFrame(
            environmentID: Self.hubEnvID,
            socketID: socketID,
            rawJSON: Self.encode([
                "type": "fleet",
                "subId": "fleet-1",
                "snapshot": [
                    "machines": [[
                        "penNodeId": "pennodepeer000000000000002",
                        "status": [
                            "machine": [
                                "nodeId": Self.peerNodeID,
                                "name": "GPU Box",
                            ],
                            "link": [
                                "state": "connected",
                            ],
                        ],
                    ]],
                ],
            ])
        )
        client.drainQueue.sync {}

        bridge.penHttpRequestHandler = { req in
            switch req.method {
            case "GET" where req.path.hasPrefix("/api/media-gen/capabilities"):
                return PenHttpUploadResponse(status: 200, contentType: "application/json", body: #"{"models":[],"providers":[]}"#)
            case "GET" where req.path.hasPrefix("/api/media-gen/library"):
                return PenHttpUploadResponse(status: 200, contentType: "application/json", body: #"{"items":[],"total":0}"#)
            case "POST" where req.path.hasPrefix("/api/media-gen/generate-image"):
                return PenHttpUploadResponse(status: 200, contentType: "application/json", body: #"{"libraryItemId":"remote-1"}"#)
            default:
                return PenHttpUploadResponse(status: 200, contentType: "application/json", body: "{}")
            }
        }
        bridge.penHttpFetchHandler = { _, _ in
            PenHttpBinaryResponse(status: 200, contentType: "image/png", data: Data([0x89, 0x50, 0x4E, 0x47]))
        }

        _ = try await client.fetchMediaCapabilities(environmentId: Self.peerNodeID)
        _ = try await client.fetchMediaLibrary(
            environmentId: Self.peerNodeID,
            query: MediaLibraryQuery(filter: .images, limit: 20)
        )
        _ = try await client.generateMedia(
            environmentId: Self.peerNodeID,
            request: .generateImage(MediaGenerateImageArgs(prompt: "Remote goat", model: "nano-banana"))
        )
        let downloaded = try await client.downloadMediaFile(
            environmentId: Self.peerNodeID,
            path: "/api/media-gen/file/abc123?thumb=1",
            fileName: nil,
            mimeType: nil
        )
        defer { try? FileManager.default.removeItem(at: downloaded.localFileURL) }

        XCTAssertTrue(bridge.recordedPenHttpRequests.allSatisfy { $0.nodeID == Self.hubPenNodeID })
        let paths = bridge.recordedPenHttpRequests.map(\.path)
        XCTAssertEqual(paths, [
            "/api/media-gen/capabilities?machine=\(Self.peerNodeID)",
            "/api/media-gen/library?limit=20&kind=image&machine=\(Self.peerNodeID)",
            "/api/media-gen/generate-image?machine=\(Self.peerNodeID)",
        ])
        XCTAssertEqual(
            bridge.recordedPenHttpFetches.last?.path,
            "/api/media-gen/file/abc123?thumb=1&machine=\(Self.peerNodeID)"
        )
        XCTAssertEqual(bridge.recordedPenHttpFetches.last?.nodeID, Self.hubPenNodeID)

        // Direct-only Media Studio mutations must fail closed on a fleet-relayed peer rather than mutating the Hub.
        let countBefore = bridge.recordedPenHttpRequests.count
        do {
            _ = try await client.saveMediaProviderKey(environmentId: Self.peerNodeID, provider: "openai", apiKey: "sk-test")
            XCTFail("Unproxied provider key write must fail closed for fleet-relayed peer")
        } catch {}
        XCTAssertEqual(bridge.recordedPenHttpRequests.count, countBefore)
    }

    // MARK: - 5. P0-21, P1-19, P2-06: Account 403/message, Connectors external_action/scope, GoatMcpAppWire empty runID

    @MainActor
    func testP021AccountServiceSurfacesServerMessageAndClarifiesRemoteSelfLockoutBlocked() async throws {
        let (client, bridge, _) = try await Self.makeConnectedHubClient()
        let service = LiveSettingsAccountService(client)

        bridge.penHttpRequestHandler = { req in
            switch req.path {
            case "/api/account/status":
                return PenHttpUploadResponse(
                    status: 200,
                    contentType: "application/json",
                    body: #"{"authenticated":true,"account":{"accountId":"acct-1","displayName":"Member"}}"#
                )
            case "/api/account/logout", "/api/account/unbind":
                return PenHttpUploadResponse(
                    status: 403,
                    contentType: "application/json",
                    body: #"{"error":"REMOTE_SELF_LOCKOUT_BLOCKED","message":"A remote caller cannot log out, unbind, or switch the account on this machine."}"#
                )
            case "/api/account/web-sessions/revoke":
                return PenHttpUploadResponse(
                    status: 400,
                    contentType: "application/json",
                    body: #"{"error":{"code":"invalid_request","message":"Session ID is required."}}"#
                )
            default:
                return PenHttpUploadResponse(status: 500, contentType: "application/json", body: #"{"message":"Upstream relay unavailable."}"#)
            }
        }

        _ = try await service.loadStatus(machineID: Self.hubEnvID)

        do {
            _ = try await service.logout(machineID: Self.hubEnvID)
            XCTFail("Expected 403 logout refusal")
        } catch {
            let msg = error.localizedDescription.lowercased()
            XCTAssertFalse(msg.contains("account request failed (403)"), "Must not discard 403 body: \(msg)")
            XCTAssertTrue(msg.contains("desktop") || msg.contains("self-lockout") || msg.contains("remote"), "Expected clear desktop lockout guidance, got: \(msg)")
        }

        do {
            _ = try await service.unbind(machineID: Self.hubEnvID)
            XCTFail("Expected 403 unbind refusal")
        } catch {
            let msg = error.localizedDescription.lowercased()
            XCTAssertFalse(msg.contains("account request failed (403)"), "Must not discard 403 body: \(msg)")
            XCTAssertTrue(msg.contains("desktop") || msg.contains("self-lockout") || msg.contains("remote"), "Expected clear desktop lockout guidance, got: \(msg)")
        }

        do {
            _ = try await service.revokeWebSession(machineID: Self.hubEnvID, sessionID: "bad")
            XCTFail("Expected 400 error")
        } catch {
            XCTAssertEqual(error.localizedDescription, "Session ID is required.")
        }
    }

    func testP119ConnectorsParsesExternalActionApprovalsAndSendsScope() async throws {
        let (client, bridge, _) = try await Self.makeConnectedHubClient()

        bridge.penHttpRequestHandler = { req in
            switch (req.method, req.path) {
            case ("GET", "/api/connectors/snapshot"):
                return PenHttpUploadResponse(
                    status: 200,
                    contentType: "application/json",
                    body: Self.encode([
                        "machineId": Self.hubEnvID,
                        "isLocal": true,
                        "connectors": [],
                        "channels": [],
                        "standingGrants": [],
                        "pendingApprovals": [[
                            "kind": "external_action",
                            "approvalId": "ap-ext-1",
                            "approvalHash": "ah-ext-1",
                            "requestId": "req-1",
                            "connectorId": "linear",
                            "accountId": "acct-linear",
                            "toolName": "create_issue",
                            "actionClass": "write",
                            "recipientOrTarget": "ENG-42",
                            "argumentsPreview": #"{"title":"Fix wire bug"}"#,
                            "effectivePayloadHash": "ph-1",
                            "policyVersion": 1,
                            "botId": "goat",
                            "allowedScopes": ["once", "standing_grant_exact"],
                            "reason": "needs_approval",
                            "origin": ["threadId": "thr-1", "botName": "GOAT", "role": "main", "depth": 0],
                            "expiresAtMs": 1_800_000_000_000,
                        ]],
                    ])
                )
            case ("GET", "/api/connectors/bots"):
                return PenHttpUploadResponse(status: 200, contentType: "application/json", body: #"{"bots":[]}"#)
            default:
                return PenHttpUploadResponse(status: 200, contentType: "application/json", body: #"{"ok":true}"#)
            }
        }

        let snap = try await client.loadBotSettingsConnectors()
        guard case let .detailed(_, _, _, approvals, _, _) = snap else {
            return XCTFail("Expected .detailed snapshot, got \(snap)")
        }
        XCTAssertEqual(approvals.count, 1, "external_action approval must not be dropped in default: return nil")
        let approval = try XCTUnwrap(approvals.first)
        XCTAssertEqual(approval.id, "ap-ext-1")
        XCTAssertEqual(approval.connectorID, "linear")
        if case let .externalAction(action) = approval.details {
            XCTAssertEqual(action.accountID, "acct-linear")
            XCTAssertEqual(action.target, "ENG-42")
            XCTAssertEqual(action.toolName, "create_issue")
            XCTAssertTrue(action.argumentsPreview.contains("Fix wire bug"))
        } else {
            XCTFail("Expected external_action approval to populate viewable details")
        }

        _ = try await client.performSettingsConnectorAction(.decideApproval(id: "ap-ext-1", hash: "ah-ext-1", approve: true))
        let decideReq = try XCTUnwrap(bridge.recordedPenHttpRequests.last(where: { $0.path == "/api/connectors/approvals/approve" }))
        let decideBody = Self.decode(decideReq.bodyText ?? "")
        XCTAssertEqual(decideBody["approvalId"] as? String, "ap-ext-1")
        XCTAssertEqual(decideBody["approvalHash"] as? String, "ah-ext-1")
        XCTAssertEqual(decideBody["approve"] as? Bool, true)
        XCTAssertEqual(decideBody["scope"] as? String, "once")

        // Explicit standing_grant_exact scope on approve, and deny clamps scope to "once".
        try await client.decideBotSettingsConnectorApproval(
            id: "ap-ext-1",
            hash: "ah-ext-1",
            approve: true,
            scope: .standingGrantExact
        )
        let standingReq = try XCTUnwrap(bridge.recordedPenHttpRequests.last(where: { $0.path == "/api/connectors/approvals/approve" }))
        XCTAssertEqual(Self.decode(standingReq.bodyText ?? "")["scope"] as? String, "standing_grant_exact")

        try await client.decideBotSettingsConnectorApproval(
            id: "ap-ext-1",
            hash: "ah-ext-1",
            approve: false,
            scope: .alwaysForThisBotReadOnly
        )
        let denyReq = try XCTUnwrap(bridge.recordedPenHttpRequests.last(where: { $0.path == "/api/connectors/approvals/approve" }))
        let denyBody = Self.decode(denyReq.bodyText ?? "")
        XCTAssertEqual(denyBody["approve"] as? Bool, false)
        XCTAssertEqual(denyBody["scope"] as? String, "once")
    }

    func testP206GoatMcpAppWireOmitsEmptyOrWhitespaceRunID() {
        let empty = GoatMcpAppWire.turnItemParams(threadID: "thr-1", itemID: "item-1", runID: "")
        XCTAssertNil(empty["runId"], "Empty runID must be omitted so Rust optional_client_run_id does not reject it")

        let whitespace = GoatMcpAppWire.turnItemParams(threadID: "thr-1", itemID: "item-1", runID: "   \n")
        XCTAssertNil(whitespace["runId"], "Whitespace-only runID must be omitted")

        let valid = GoatMcpAppWire.turnItemParams(threadID: "thr-1", itemID: "item-1", runID: "run-42")
        XCTAssertEqual(valid["runId"] as? String, "run-42")
    }
}
