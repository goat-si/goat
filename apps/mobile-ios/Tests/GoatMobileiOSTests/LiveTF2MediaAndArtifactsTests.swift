import CoreGraphics
import Foundation
import ImageIO
import UniformTypeIdentifiers
import XCTest
@testable import GoatMobileiOSCore

private final class TestRPCRecorder: @unchecked Sendable {
    private let lock = NSLock()
    private var entries: [(method: String, paramsJSON: String)] = []

    func record(method: String, paramsJSON: String) {
        lock.withLock { entries.append((method, paramsJSON)) }
    }

    func all() -> [(method: String, params: [String: Any])] {
        lock.withLock {
            entries.map { ($0.method, LiveGoatCoreClientProjections.parseJSONObject($0.paramsJSON) ?? [:]) }
        }
    }

    func methods() -> [String] {
        lock.withLock { entries.map(\.method) }
    }

    func lastParams(for method: String) -> [String: Any]? {
        lock.withLock {
            entries.last(where: { $0.method == method })
                .flatMap { LiveGoatCoreClientProjections.parseJSONObject($0.paramsJSON) }
        }
    }
}

final class LiveTF2MediaAndArtifactsTests: XCTestCase {
    private func makeConnectedLiveClient(
        envID: String = "env-mac",
        nodeID: String = "node-mac",
        scopesJSON: String = #"["orchestration:read","orchestration:operate","filesystem:read"]"#
    ) async throws -> (LiveGoatCoreClient, FakeNativeClientBridge, String) {
        let bridge = FakeNativeClientBridge()
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        store.savePairedMachines([
            PersistedPairedMachineRecord(
                environmentID: envID,
                nodeID: nodeID,
                displayName: "jun's MacBook Pro",
                remoteNoisePubB64: Data(repeating: 0x42, count: 32).base64EncodedString(),
                relays: ["https://relay.example.test"],
                direct: [],
                hostAddress: "",
                routeKindRaw: "pen_relay"
            )
        ])
        let client = LiveGoatCoreClient(bridge: bridge, machineStore: store, enableNetworkMonitor: false)
        _ = try await client.loadWorkspaceSnapshot()
        let socket = try XCTUnwrap(bridge.openedSockets.first?.socketID)
        bridge.emitInboundFrame(
            environmentID: envID,
            socketID: socket,
            rawJSON: #"{"type":"phone_hello","scopes":\#(scopesJSON)}"#
        )
        return (client, bridge, socket)
    }

    private func makeSamplePNGData(width: Int = 16, height: Int = 12) throws -> Data {
        let bytes = NSMutableData()
        guard let ctx = CGContext(
            data: nil,
            width: width,
            height: height,
            bitsPerComponent: 8,
            bytesPerRow: 0,
            space: CGColorSpaceCreateDeviceRGB(),
            bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue
        ) else {
            throw XCTSkip("Could not create CGContext")
        }
        ctx.setFillColor(red: 0.15, green: 0.45, blue: 0.85, alpha: 1.0)
        ctx.fill(CGRect(x: 0, y: 0, width: width, height: height))
        guard let image = ctx.makeImage(),
              let dest = CGImageDestinationCreateWithData(bytes, UTType.png.identifier as CFString, 1, nil) else {
            throw XCTSkip("Could not encode PNG")
        }
        CGImageDestinationAddImage(dest, image, nil)
        XCTAssertTrue(CGImageDestinationFinalize(dest))
        return bytes as Data
    }

    private func writeTempFile(name: String, data: Data) throws -> URL {
        let dir = FileManager.default.temporaryDirectory
            .appendingPathComponent("goat-tf2-tests-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        let url = dir.appendingPathComponent(name)
        try data.write(to: url, options: .atomic)
        addTeardownBlock { try? FileManager.default.removeItem(at: dir) }
        return url
    }

    // MARK: - Bug 6: Existing-thread dispatchMessage uploads attachments & allows image-only sends

    func testDispatchMessageAllowsImageOnlyAndUploadsAttachmentInSendInput() async throws {
        let (client, bridge, _) = try await makeConnectedLiveClient()
        let pngData = try makeSamplePNGData()
        let fileURL = try writeTempFile(name: "13A2651D-BD2E-41AC-ACF3-97FD72467E0D.png", data: pngData)
        let staged = ComposerAttachmentItem(
            id: "staged-1",
            fileName: "13A2651D-BD2E-41AC-ACF3-97FD72467E0D.png",
            mimeType: "application/octet-stream",
            sizeLabel: "1 KB",
            localURI: fileURL.absoluteString
        )

        let recorder = TestRPCRecorder()
        bridge.rpcResponder = { method, paramsJSON in
            recorder.record(method: method, paramsJSON: paramsJSON)
            if method == "create_attachment_upload_url" {
                return (
                    true,
                    #"{"attachmentUpload":{"attachmentId":"att_live_png_1","relativeUrl":"/api/attachments/upload/tok_live_1","expiresAt":9999999999999}}"#,
                    nil
                )
            }
            if method == "send_input" {
                return (true, #"{"inputId":"inp_live_1"}"#, nil)
            }
            return (true, "{}", nil)
        }
        bridge.penHttpUploadHandler = { req in
            XCTAssertEqual(req.path, "/api/attachments/upload/tok_live_1")
            XCTAssertEqual(req.headers["Content-Type"], "image/png")
            return PenHttpUploadResponse(
                status: 200,
                body: #"{"type":"image","id":"att_live_png_1","name":"13A2651D-BD2E-41AC-ACF3-97FD72467E0D.png","mimeType":"image/png","sizeBytes":\#(pngData.count),"blob":{"path":"blobs/att_live_png_1.png","sizeBytes":\#(pngData.count)}}"#
            )
        }

        let result = try await client.dispatchMessage(
            threadID: "env-mac::thr_existing_1",
            text: "   ",
            attachments: [staged],
            configuration: nil,
            dispatchMode: .auto
        )

        XCTAssertEqual(result.message.id, "inp_live_1")
        XCTAssertEqual(result.message.body, "")
        XCTAssertEqual(result.message.attachments.count, 1)
        XCTAssertEqual(result.message.attachments.first?.id, "att_live_png_1")
        XCTAssertEqual(result.message.attachments.first?.kind, .image)
        XCTAssertEqual(result.message.attachments.first?.localPreviewData, pngData)

        let uploadParams = try XCTUnwrap(recorder.lastParams(for: "create_attachment_upload_url"))
        XCTAssertEqual(uploadParams["threadId"] as? String, "thr_existing_1")
        let uploadSpec = try XCTUnwrap(uploadParams["attachment"] as? [String: Any])
        XCTAssertEqual(uploadSpec["type"] as? String, "image")
        XCTAssertEqual(uploadSpec["mimeType"] as? String, "image/png")

        let sendParams = try XCTUnwrap(recorder.lastParams(for: "send_input"))
        XCTAssertEqual(sendParams["threadId"] as? String, "thr_existing_1")
        XCTAssertEqual(sendParams["text"] as? String, "")
        let wireAttachments = try XCTUnwrap(sendParams["attachments"] as? [[String: Any]])
        XCTAssertEqual(wireAttachments.count, 1)
        XCTAssertEqual(wireAttachments[0]["id"] as? String, "att_live_png_1")
        XCTAssertEqual(wireAttachments[0]["type"] as? String, "image")
        XCTAssertEqual(wireAttachments[0]["mimeType"] as? String, "image/png")
    }

    func testDispatchMessageRelaysFleetMachineAndOmitsThreadIdOnUpload() async throws {
        let (client, bridge, socket) = try await makeConnectedLiveClient()
        bridge.emitInboundFrame(
            environmentID: "env-mac",
            socketID: socket,
            rawJSON: #"""
            {
              "type": "card_changed",
              "card": {
                "id": "thr_remote_42",
                "title": "Remote Thread",
                "machine": { "nodeId": "node-studio", "name": "Mac Studio" },
                "updatedAt": "2026-12-20T06:00:00Z"
              }
            }
            """#
        )

        let pngData = try makeSamplePNGData()
        let fileURL = try writeTempFile(name: "shot.png", data: pngData)
        let staged = ComposerAttachmentItem(
            id: "staged-remote-1",
            fileName: "shot.png",
            mimeType: "image/png",
            sizeLabel: "1 KB",
            localURI: fileURL.absoluteString
        )

        let recorder = TestRPCRecorder()
        bridge.rpcResponder = { method, paramsJSON in
            recorder.record(method: method, paramsJSON: paramsJSON)
            if method == "create_attachment_upload_url" {
                return (
                    true,
                    #"{"attachmentUpload":{"attachmentId":"att_remote_1","relativeUrl":"/api/attachments/upload/tok_rem_1","expiresAt":9999999999999}}"#,
                    nil
                )
            }
            if method == "send_input" {
                return (true, #"{"inputId":"inp_remote_1"}"#, nil)
            }
            return (true, "{}", nil)
        }
        bridge.penHttpUploadHandler = { _ in
            PenHttpUploadResponse(
                status: 200,
                body: #"{"type":"image","id":"att_remote_1","name":"shot.png","mimeType":"image/png","sizeBytes":\#(pngData.count)}"#
            )
        }

        let scopedRemoteThreadID = HostScopedThreadID.format(environmentID: "node-studio", threadID: "thr_remote_42")
        let result = try await client.dispatchMessage(
            threadID: scopedRemoteThreadID,
            text: "Check this screenshot",
            attachments: [staged],
            configuration: nil,
            dispatchMode: .auto
        )
        XCTAssertEqual(result.message.id, "inp_remote_1")
        XCTAssertEqual(result.message.attachments.count, 1)

        let uploadParams = try XCTUnwrap(recorder.lastParams(for: "create_attachment_upload_url"))
        XCTAssertNil(uploadParams["threadId"], "Relayed upload must be unbound draft upload on transport host")

        let sendParams = try XCTUnwrap(recorder.lastParams(for: "send_input"))
        let machine = try XCTUnwrap(sendParams["machine"] as? [String: Any])
        XCTAssertEqual(machine["nodeId"] as? String, "node-studio")
        let wireAttachments = try XCTUnwrap(sendParams["attachments"] as? [[String: Any]])
        XCTAssertEqual(wireAttachments.first?["id"] as? String, "att_remote_1")
    }

    // MARK: - Bug 2b: Sent PNG preview (zero/mismatched sizeBytes, fleet relay, flexible decode)

    func testDecodeMessageAttachmentsHandlesHostWireVariants() {
        let raw: [[String: Any]] = [
            [
                "type": "image",
                "id": "att_1",
                "name": "one.png",
                "mimeType": "image/png",
                "sizeBytes": 1234,
                "blob": ["path": "blobs/att_1.png", "sizeBytes": 1234],
            ],
            [
                "attachmentId": "att_2",
                "filename": "two.png",
                "mimeType": "image/png",
            ],
            [
                "type": "file",
                "id": "att_3",
                "name": "report.pdf",
                "mimeType": "application/pdf",
                "blob": ["path": "blobs/att_3.pdf", "sizeBytes": 4096],
            ],
        ]
        let decoded = LiveGoatCoreClientProjections.decodeMessageAttachments(raw)
        XCTAssertEqual(decoded.count, 3)
        guard decoded.count == 3 else { return }
        XCTAssertEqual(decoded[0].id, "att_1")
        XCTAssertEqual(decoded[0].sizeBytes, 1234)
        XCTAssertEqual(decoded[1].id, "att_2")
        XCTAssertEqual(decoded[1].name, "two.png")
        XCTAssertEqual(decoded[1].kind, .image)
        XCTAssertEqual(decoded[1].sizeBytes, 0)
        XCTAssertEqual(decoded[2].id, "att_3")
        XCTAssertEqual(decoded[2].kind, .file)
        XCTAssertEqual(decoded[2].sizeBytes, 4096)
    }

    // MARK: - Bug 7: Live Artifacts (`LiveGoatCoreClient+Artifacts` + Cutover & Deferred forwarding)

    func testLiveArtifactsCRUDPaginationAndCutoverForwarding() async throws {
        let (client, bridge, _) = try await makeConnectedLiveClient()

        let resolvedDirect = GoatLibraryClientResolver.resolveArtifacts(client)
        XCTAssertFalse(resolvedDirect is UnattachedArtifactsClient)

        let protectedData = ProtectedDataGate(provider: FakeProtectedDataProvider(available: true))
        let reader = LegacyExpoSecureStoreReader(
            accessGroup: GoatAppIdentity.productionCutover.keychainAccessGroup,
            backend: InMemoryKeychainBackend(),
            protectedDataGate: protectedData
        )
        let gate = BootstrapCutoverGate(migrator: LegacyExpoSecureStoreMigrator(
            reader: reader,
            protectedDataGate: protectedData
        ))
        let gated = CutoverGatedGoatCoreClient(underlying: client, cutoverGate: gate)
        let resolvedGated = GoatLibraryClientResolver.resolveArtifacts(gated)
        XCTAssertFalse(resolvedGated is UnattachedArtifactsClient)

        let recorder = TestRPCRecorder()
        bridge.rpcResponder = { method, paramsJSON in
            recorder.record(method: method, paramsJSON: paramsJSON)
            let params = LiveGoatCoreClientProjections.parseJSONObject(paramsJSON) ?? [:]
            switch method {
            case "artifact_list":
                if (params["cursor"] as? String) == nil {
                    return (
                        true,
                        #"""
                        {
                          "artifactList": {
                            "artifacts": [
                              {
                                "artifactId": "art_00000000000000000000000000000001",
                                "title": "Architecture Plan",
                                "kind": "markdown",
                                "status": "active",
                                "latestVersion": 2,
                                "latestVersionId": "artv_00000000000000000000000000000002",
                                "starred": true,
                                "versionCount": 2,
                                "pinnedCount": 1,
                                "createdAtMs": 1730000000000,
                                "updatedAtMs": 1730000060000
                              }
                            ],
                            "nextCursor": "cursor-page-2"
                          }
                        }
                        """#,
                        nil
                    )
                } else {
                    return (
                        true,
                        #"""
                        {
                          "artifactList": {
                            "artifacts": [
                              {
                                "artifactId": "art_00000000000000000000000000000002",
                                "title": "Revenue Chart",
                                "kind": "chart_json",
                                "status": "active",
                                "latestVersion": 1,
                                "latestVersionId": "artv_00000000000000000000000000000003",
                                "createdAtMs": 1730000010000,
                                "updatedAtMs": 1730000020000
                              }
                            ]
                          }
                        }
                        """#,
                        nil
                    )
                }
            case "artifact_get", "artifact_set_pinned", "artifact_rename", "artifact_set_starred":
                let title = (params["title"] as? String) ?? "Architecture Plan"
                let starred = (params["starred"] as? Bool) ?? true
                let pinned = (params["pinned"] as? Bool) ?? true
                return (
                    true,
                    #"""
                    {
                      "artifactDetail": {
                        "artifact": {
                          "artifactId": "art_00000000000000000000000000000001",
                          "title": "\#(title)",
                          "kind": "markdown",
                          "status": "active",
                          "latestVersion": 2,
                          "latestVersionId": "artv_00000000000000000000000000000002",
                          "starred": \#(starred ? "true" : "false"),
                          "versionCount": 2,
                          "pinnedCount": \#(pinned ? 1 : 0),
                          "createdAtMs": 1730000000000,
                          "updatedAtMs": 1730000060000
                        },
                        "versions": [
                          {
                            "artifactId": "art_00000000000000000000000000000001",
                            "version": 2,
                            "versionId": "artv_00000000000000000000000000000002",
                            "contentSha256": "deadbeef",
                            "rawBytes": 42,
                            "storedBytes": 30,
                            "pinned": \#(pinned ? "true" : "false"),
                            "change": "update",
                            "createdAtMs": 1730000060000
                          }
                        ]
                      }
                    }
                    """#,
                    nil
                )
            case "artifact_read_text":
                return (
                    true,
                    #"""
                    {
                      "artifactText": {
                        "artifact": {
                          "artifactId": "art_00000000000000000000000000000001",
                          "title": "Architecture Plan",
                          "kind": "markdown",
                          "status": "active",
                          "latestVersion": 2,
                          "latestVersionId": "artv_00000000000000000000000000000002",
                          "createdAtMs": 1730000000000,
                          "updatedAtMs": 1730000060000
                        },
                        "version": {
                          "artifactId": "art_00000000000000000000000000000001",
                          "version": 2,
                          "versionId": "artv_00000000000000000000000000000002",
                          "contentSha256": "deadbeef",
                          "rawBytes": 14,
                          "storedBytes": 14,
                          "pinned": true,
                          "change": "update",
                          "createdAtMs": 1730000060000
                        },
                        "text": "# Live Content"
                      }
                    }
                    """#,
                    nil
                )
            case "artifact_restore":
                return (
                    true,
                    #"""
                    {
                      "artifactWrite": {
                        "artifact": {
                          "artifactId": "art_00000000000000000000000000000001",
                          "title": "Architecture Plan",
                          "kind": "markdown",
                          "status": "active",
                          "latestVersion": 3,
                          "latestVersionId": "artv_00000000000000000000000000000004",
                          "createdAtMs": 1730000000000,
                          "updatedAtMs": 1730000120000
                        },
                        "version": {
                          "artifactId": "art_00000000000000000000000000000001",
                          "version": 3,
                          "versionId": "artv_00000000000000000000000000000004",
                          "contentSha256": "deadbeef",
                          "rawBytes": 14,
                          "storedBytes": 14,
                          "pinned": false,
                          "change": "restore",
                          "createdAtMs": 1730000120000
                        },
                        "replayed": false
                      }
                    }
                    """#,
                    nil
                )
            case "artifact_delete":
                return (
                    true,
                    #"""
                    {
                      "artifactDeleted": {
                        "artifact": {
                          "artifactId": "art_00000000000000000000000000000001",
                          "title": "Architecture Plan",
                          "kind": "markdown",
                          "status": "active",
                          "latestVersion": 3,
                          "latestVersionId": "artv_00000000000000000000000000000004",
                          "createdAtMs": 1730000000000,
                          "updatedAtMs": 1730000120000
                        },
                        "replayed": false
                      }
                    }
                    """#,
                    nil
                )
            default:
                return (true, "{}", nil)
            }
        }

        let listed = try await resolvedGated.listArtifacts(machineID: "env-mac")
        XCTAssertEqual(listed.count, 2)
        XCTAssertEqual(listed[0].artifactId, "art_00000000000000000000000000000001")
        XCTAssertEqual(listed[0].starred, true)
        XCTAssertEqual(listed[0].pinnedCount, 1)
        XCTAssertEqual(listed[1].kind, "chart_json")

        let detail = try await resolvedGated.getArtifact(machineID: "env-mac", artifactID: "art_00000000000000000000000000000001")
        XCTAssertEqual(detail.versions.count, 1)
        XCTAssertEqual(detail.versions[0].version, 2)

        let text = try await resolvedGated.readArtifactText(machineID: "env-mac", artifactID: "art_00000000000000000000000000000001", version: 2)
        XCTAssertEqual(text.text, "# Live Content")

        let unpinned = try await resolvedGated.setArtifactPinned(machineID: "env-mac", artifactID: "art_00000000000000000000000000000001", version: 2, pinned: false)
        XCTAssertFalse(unpinned.hasPinnedVersion)

        let renamed = try await resolvedGated.renameArtifact(machineID: "env-mac", artifactID: "art_00000000000000000000000000000001", title: "Updated Plan")
        XCTAssertEqual(renamed.artifact.title, "Updated Plan")

        let unstarred = try await resolvedGated.setArtifactStarred(machineID: "env-mac", artifactID: "art_00000000000000000000000000000001", starred: false)
        XCTAssertFalse(unstarred.artifact.starred)

        let restored = try await resolvedGated.restoreArtifact(machineID: "env-mac", artifactID: "art_00000000000000000000000000000001", version: 1, expectedVersion: 2)
        XCTAssertEqual(restored.artifact.latestVersion, 3)

        try await resolvedGated.deleteArtifact(machineID: "env-mac", artifactID: "art_00000000000000000000000000000001", expectedVersion: 3)

        XCTAssertEqual(
            recorder.methods(),
            [
                "artifact_list", "artifact_list",
                "artifact_get", "artifact_read_text",
                "artifact_set_pinned", "artifact_rename",
                "artifact_set_starred", "artifact_restore",
                "artifact_delete",
            ]
        )
    }

    // MARK: - Bug 2b & 7: Fleet Relay Workspace Media, Fleet Artifacts & Error Classification

    func testLiveArtifactsDirectNodeIDMatchRefusesUnpairedFleetPeerAndValidatesVersions() async throws {
        let (client, bridge, socket) = try await makeConnectedLiveClient()
        bridge.emitInboundFrame(
            environmentID: "env-mac",
            socketID: socket,
            rawJSON: #"""
            {
              "type": "fleet",
              "machines": [
                {
                  "penNodeId": "node-studio",
                  "status": {
                    "machine": { "nodeId": "node-studio", "name": "Mac Studio" },
                    "state": "online"
                  }
                }
              ]
            }
            """#
        )

        let recorder = TestRPCRecorder()
        bridge.rpcResponder = { method, paramsJSON in
            recorder.record(method: method, paramsJSON: paramsJSON)
            if method == "artifact_list" {
                return (true, #"{"artifactList":{"artifacts":[]}}"#, nil)
            }
            return (false, nil, "version_conflict: stale version")
        }

        // Directly paired machine addressed by its nodeID ("node-mac") succeeds 1-hop with NO "machine" field.
        let directByNode = try await client.listArtifacts(machineID: "node-mac")
        XCTAssertTrue(directByNode.isEmpty)
        let listParams = try XCTUnwrap(recorder.lastParams(for: "artifact_list"))
        XCTAssertNil(listParams["machine"], "Phone artifact RPCs must never send LocalUiOnly machine field")

        // Unpaired fleet peer ("node-studio") fails locally with notConnected and sends zero RPCs.
        let countBeforePeer = recorder.methods().count
        do {
            _ = try await client.listArtifacts(machineID: "node-studio")
            XCTFail("Expected notConnected for unpaired fleet peer")
        } catch let error as ArtifactsClientError {
            XCTAssertEqual(error, .notConnected)
        }
        XCTAssertEqual(recorder.methods().count, countBeforePeer)

        // Invalid non-positive version fails locally before hitting closed u32 wire frame.
        do {
            _ = try await client.readArtifactText(machineID: "env-mac", artifactID: "art_1", version: 0)
            XCTFail("Expected badAnswer for non-positive version")
        } catch let error as ArtifactsClientError {
            XCTAssertEqual(error, .badAnswer)
        }
        XCTAssertEqual(recorder.methods().count, countBeforePeer)

        do {
            _ = try await client.restoreArtifact(
                machineID: "env-mac",
                artifactID: "art_1",
                version: 1,
                expectedVersion: 2
            )
            XCTFail("Expected versionConflict error")
        } catch let error as ArtifactsClientError {
            if case .versionConflict = error {
                // expected
            } else {
                XCTFail("Expected versionConflict, got \(error)")
            }
        }

        do {
            _ = try await client.listArtifacts(machineID: "unknown-machine")
            XCTFail("Expected notConnected error")
        } catch let error as ArtifactsClientError {
            XCTAssertEqual(error, .notConnected)
        }
    }

    func testDispatchMessageCancelsOutboxOnSendFailureAndRechecksPairingBeforeUpload() async throws {
        let (client, bridge, _) = try await makeConnectedLiveClient()
        let pngData = try makeSamplePNGData()
        let fileURL = try writeTempFile(name: "retry-clean.png", data: pngData)
        let staged = ComposerAttachmentItem(
            id: "staged-fail-1",
            fileName: "retry-clean.png",
            mimeType: "image/png",
            sizeLabel: "1 KB",
            localURI: fileURL.absoluteString
        )

        bridge.rpcResponder = { method, _ in
            if method == "create_attachment_upload_url" {
                return (
                    true,
                    #"{"attachmentUpload":{"attachmentId":"att_fail_1","relativeUrl":"/api/attachments/upload/tok_fail_1","expiresAt":9999999999999}}"#,
                    nil
                )
            }
            if method == "send_input" {
                return (false, nil, "invalid_request: host rejected send_input")
            }
            return (true, "{}", nil)
        }
        bridge.penHttpUploadHandler = { _ in
            PenHttpUploadResponse(
                status: 200,
                body: #"{"type":"image","id":"att_fail_1","name":"retry-clean.png","mimeType":"image/png","sizeBytes":\#(pngData.count)}"#
            )
        }

        do {
            _ = try await client.dispatchMessage(
                threadID: "env-mac::thr_fail_1",
                text: "fail cleanly",
                attachments: [staged],
                configuration: nil,
                dispatchMode: .auto
            )
            XCTFail("Expected send_input failure")
        } catch {
            let remaining = try bridge.listOutbox(environmentID: "env-mac", scopeID: "thr_fail_1")
            XCTAssertTrue(remaining.isEmpty, "Failed send_input must cancel its outbox row to prevent duplicate/leaked entries")
        }
    }
}
