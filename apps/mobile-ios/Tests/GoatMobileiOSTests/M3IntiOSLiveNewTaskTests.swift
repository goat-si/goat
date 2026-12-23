import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// Regression tests for Pass 13 `L13-01` (live `GoatCoreNewTaskClient`, `GoatCoreNewTaskFleetClient`,
/// and `ProjectsManagerClient` wiring over canonical `goat2-contracts` wire schemas).
final class M3IntiOSLiveNewTaskTests: XCTestCase {
    private func makeConnectedLiveClient(
        envID: String = "env-mbp",
        nodeID: String = "node-mbp"
    ) async throws -> (LiveGoatCoreClient, FakeNativeClientBridge) {
        let bridge = FakeNativeClientBridge()
        let keychain = InMemoryKeychainBackend()
        let store = NativePairedMachineStore(backend: keychain, accessGroup: "test.group")
        store.savePairedMachines([
            PersistedPairedMachineRecord(
                environmentID: envID,
                nodeID: nodeID,
                displayName: "Demo Mac",
                remoteNoisePubB64: "bm9pc2VwdWI",
                relays: ["https://relay.example"],
                direct: ["100.64.0.1:443"],
                hostAddress: "100.64.0.1:443",
                routeKindRaw: "tailscale"
            ),
        ])
        let client = LiveGoatCoreClient(bridge: bridge, machineStore: store, enableNetworkMonitor: false)
        _ = try await client.loadWorkspaceSnapshot()
        // The connected event is handled on the drain queue; wait until it has sent the first subscriptions.
        await client.waitForDrainIdle()
        let socketID = bridge.openedSockets.last?.socketID ?? "pen-\(envID)-1"
        bridge.emitInboundFrame(
            environmentID: envID,
            socketID: socketID,
            rawJSON: #"{"type":"phone_hello","label":"Demo Mac"}"#
        )
        return (client, bridge)
    }

    private func decodeJSON(_ raw: String) -> [String: Any] {
        LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
    }

    func testLiveCatalogFramesParseRealWireSchemasForProjectsProvidersAndFleet() async throws {
        let (client, bridge) = try await makeConnectedLiveClient()
        let socketID = bridge.openedSockets.last?.socketID ?? "pen-env-mbp-1"

        XCTAssertTrue(
            bridge.subscribedTopics.contains(where: { $0.environmentID == "env-mbp" && $0.topic == "subscribe_providers" }),
            "Live host subscriptions must include subscribe_providers for New Thread model pickers"
        )

        // Real HostFrame::Projects (RFC 3339 pinnedAt / archivedAt, not booleans)
        bridge.emitInboundFrame(
            environmentID: "env-mbp",
            socketID: socketID,
            rawJSON: """
            {
              "type": "projects",
              "subId": "sub-projects",
              "projects": [
                {
                  "id": "proj-1",
                  "title": "goat-mobile-demo",
                  "workspaceRoot": "/Users/jun/goat-mobile-demo",
                  "pinnedAt": "2026-12-19T10:00:00Z",
                  "defaultModelSelection": { "instanceId": "claude-default", "model": "claude-opus-4-6" }
                },
                {
                  "id": "proj-2",
                  "title": "legacy-archived",
                  "workspaceRoot": "/Users/jun/legacy",
                  "archivedAt": "2026-12-18T09:00:00Z"
                }
              ]
            }
            """
        )

        // Real HostFrame::Providers (supportedRuntimeModes lives on capabilityManifest)
        bridge.emitInboundFrame(
            environmentID: "env-mbp",
            socketID: socketID,
            rawJSON: """
            {
              "type": "providers",
              "subId": "sub-providers",
              "providers": [
                {
                  "instanceId": "claude-default",
                  "driver": "claude",
                  "displayName": "Claude Code",
                  "enabled": true,
                  "showInteractionModeToggle": true,
                  "capabilityManifest": { "supportedRuntimeModes": ["approval-required", "full-access"] },
                  "probe": {
                    "models": [
                      { "slug": "claude-opus-4-6", "name": "Claude Opus 4.6", "isDefault": true, "capabilities": { "supportsReasoning": true } }
                    ]
                  }
                }
              ]
            }
            """
        )

        // Real HostFrame::Fleet (FleetSnapshot.machines -> FleetMachine { status: MachineStatus, penNodeId })
        bridge.emitInboundFrame(
            environmentID: "env-mbp",
            socketID: socketID,
            rawJSON: """
            {
              "type": "fleet",
              "subId": "sub-fleet",
              "snapshot": {
                "machines": [
                  {
                    "status": {
                      "machine": { "nodeId": "node-mbp", "name": "Demo Mac" },
                      "state": "online"
                    }
                  },
                  {
                    "status": {
                      "machine": { "nodeId": "node-hidden", "name": "Hidden Mac" },
                      "state": "online",
                      "hidden": true,
                      "link": { "phase": "connected" }
                    },
                    "penNodeId": "aaaaaaaaaaaaaaaaaaaaaaaaaa"
                  },
                  {
                    "status": {
                      "machine": { "nodeId": "node-disabled", "name": "Disabled Mac" },
                      "state": "online",
                      "enabled": false,
                      "link": { "phase": "connected" }
                    },
                    "penNodeId": "bbbbbbbbbbbbbbbbbbbbbbbbbb"
                  },
                  {
                    "status": {
                      "machine": { "nodeId": "node-studio", "name": "Mac Studio" },
                      "state": "online",
                      "enabled": true,
                      "link": { "phase": "connected" }
                    },
                    "penNodeId": "cccccccccccccccccccccccccc"
                  }
                ]
              }
            }
            """
        )

        let protocolClient: any GoatCoreClientProtocol = client
        let context = try await protocolClient.loadNewTaskContext()

        XCTAssertEqual(context.environments.map(\.id), ["env-mbp", "node-studio"])
        XCTAssertEqual(context.environments.last?.label, "Mac Studio")
        XCTAssertEqual(context.environments.last?.phase, .connected)
        XCTAssertEqual(context.projects.count, 2)
        XCTAssertTrue(context.projects[0].isPinned)
        XCTAssertFalse(context.projects[0].isArchived)
        XCTAssertFalse(context.projects[1].isPinned)
        XCTAssertTrue(context.projects[1].isArchived)

        let model = try XCTUnwrap(context.modelsByEnvironment["env-mbp"]?.models.first)
        XCTAssertEqual(model.id, "claude-opus-4-6")
        XCTAssertEqual(model.supportedRuntimeModes, [.approvalRequired, .fullAccess])

        let fleetTarget = client.fleetTarget(environmentId: "node-studio")
        XCTAssertEqual(fleetTarget?.transportEnvironmentId, "env-mbp")
        XCTAssertEqual(fleetTarget?.machineLabel, "Mac Studio")
    }

    func testBranchesSwitchAndFleetStartThreadSendClosedContractMachineRefAndUserKind() async throws {
        let (client, bridge) = try await makeConnectedLiveClient()
        let socketID = bridge.openedSockets.last?.socketID ?? "pen-env-mbp-1"
        bridge.emitInboundFrame(
            environmentID: "env-mbp",
            socketID: socketID,
            rawJSON: """
            {
              "type": "fleet",
              "subId": "sub-fleet",
              "snapshot": {
                "machines": [
                  {
                    "status": {
                      "machine": { "nodeId": "node-studio", "name": "Mac Studio" },
                      "state": "online",
                      "link": { "phase": "connected" }
                    },
                    "penNodeId": "cccccccccccccccccccccccccc"
                  }
                ]
              }
            }
            """
        )
        bridge.rpcResponder = { method, _ in
            switch method {
            case "list_refs":
                return (true, #"{"listRefs":{"refs":[{"name":"main","isRemote":false,"current":true,"isDefault":true}],"nextCursor":1,"isAtRepositoryRoot":true}}"#, nil)
            case "git_checkout_branch":
                return (true, #"{"gitCheckoutBranch":{"branch":"feat/new-task"}}"#, nil)
            case "start_thread":
                return (true, #"{"threadId":"thr-remote-99"}"#, nil)
            default:
                return (true, "{}", nil)
            }
        }

        let branches = try await client.loadNewTaskBranches(
            environmentId: "node-studio", cwd: "/Users/jun/repo", query: "ma", refKind: .local, cursor: 0, refresh: true
        )
        XCTAssertEqual(branches.refs.map(\.name), ["main"])
        let listParams = decodeJSON(try XCTUnwrap(bridge.recordedRPCs.first(where: { $0.method == "list_refs" })?.paramsJSON))
        XCTAssertEqual((listParams["machine"] as? [String: Any])?["nodeId"] as? String, "node-studio")
        XCTAssertEqual((listParams["machine"] as? [String: Any])?["name"] as? String, "Mac Studio")

        let switched = try await client.switchNewTaskBranch(environmentId: "node-studio", cwd: "/Users/jun/repo", refName: "feat/new-task")
        XCTAssertEqual(switched, "feat/new-task")
        let switchParams = decodeJSON(try XCTUnwrap(bridge.recordedRPCs.first(where: { $0.method == "git_checkout_branch" })?.paramsJSON))
        XCTAssertEqual((switchParams["machine"] as? [String: Any])?["name"] as? String, "Mac Studio")

        let started = try await client.startFleetThread(NewTaskFleetStartRequest(
            threadId: "thr-draft",
            commandId: "cmd-fleet-1",
            messageId: "msg-fleet-1",
            createdAt: Date(),
            environmentId: "node-studio",
            transportEnvironmentId: "env-mbp",
            machineLabel: "Mac Studio",
            projectId: "proj-1",
            cwd: "/Users/jun/repo",
            workspace: NewTaskWorkspaceSelection(mode: .worktree, branch: NewTaskBranchRef(name: "main"), startFromOrigin: true),
            configuration: ComposerConfiguration(modelID: "claude-opus-4-6", runtimeMode: .fullAccess, interactionMode: .build),
            text: "Ship on Studio",
            uploadedAttachments: []
        ))
        XCTAssertEqual(started, GoatThreadRef(environmentId: "node-studio", threadId: "thr-remote-99"))

        let startParams = decodeJSON(try XCTUnwrap(bridge.recordedRPCs.first(where: { $0.method == "start_thread" })?.paramsJSON))
        XCTAssertEqual(startParams["kind"] as? String, "user")
        XCTAssertEqual((startParams["machine"] as? [String: Any])?["nodeId"] as? String, "node-studio")
        XCTAssertEqual((startParams["machine"] as? [String: Any])?["name"] as? String, "Mac Studio")
        let strategy = startParams["workspaceStrategy"] as? [String: Any]
        XCTAssertEqual(strategy?["type"] as? String, "worktree")
        XCTAssertEqual(strategy?["baseRef"] as? String, "main")
        XCTAssertEqual(strategy?["startFromOrigin"] as? Bool, true)
    }

    func testAttachmentUploadUsesPenTunnelValidatesPathAndForwardsChatAttachmentInputOnEnqueue() async throws {
        let (client, bridge) = try await makeConnectedLiveClient()
        let tempFile = FileManager.default.temporaryDirectory.appendingPathComponent("l13-test-\(UUID().uuidString).png")
        let pngBytes = Data([0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A])
        try pngBytes.write(to: tempFile)
        defer { try? FileManager.default.removeItem(at: tempFile) }

        bridge.rpcResponder = { method, _ in
            switch method {
            case "create_attachment_upload_url":
                return (true, #"{"attachmentUpload":{"attachmentId":"att-host-7","relativeUrl":"/api/attachments/upload/tok_ABC-1.x","expiresAt":1900000000000}}"#, nil)
            case "start_thread":
                return (true, #"{"threadId":"thr-live-attach"}"#, nil)
            default:
                return (true, "{}", nil)
            }
        }
        // Real host POST /api/attachments/upload/{token} returns 200 OK with host-normalized ChatAttachment + BlobRef
        bridge.penHttpUploadHandler = { _ in
            PenHttpUploadResponse(
                status: 200,
                contentType: "application/json",
                body: #"{"type":"image","id":"att-host-7","name":"shot-normalized.png","mimeType":"image/png","sizeBytes":8,"blob":{"path":"blobs/att-host-7.png","sizeBytes":8}}"#
            )
        }

        let item = ComposerAttachmentItem(
            id: "local-1",
            fileName: "shot.png",
            mimeType: "image/png",
            sizeLabel: "8 B",
            localURI: tempFile.absoluteString // file:///... URI as written by DraftAttachmentFiles
        )
        let ref = try await client.enqueueNewThread(NewTaskEnqueueRequest(
            threadId: "thr-draft-1",
            commandId: "cmd-attach-1",
            messageId: "msg-attach-1",
            createdAt: Date(),
            environmentId: "env-mbp",
            projectId: "proj-1",
            cwd: "/Users/jun/repo",
            workspace: NewTaskWorkspaceSelection(mode: .worktree, branch: NewTaskBranchRef(name: "main"), worktreePath: "/Users/jun/repo-wt"),
            currentCheckoutBranch: nil,
            configuration: ComposerConfiguration(modelID: "default", runtimeMode: .approvalRequired, interactionMode: .build),
            text: "Inspect screenshot",
            attachments: [item]
        ))
        XCTAssertEqual(ref, GoatThreadRef(environmentId: "env-mbp", threadId: "thr-live-attach"))

        // Verify create_attachment_upload_url closed payload
        let uploadRPC = try XCTUnwrap(bridge.recordedRPCs.first(where: { $0.method == "create_attachment_upload_url" }))
        let attReq = decodeJSON(uploadRPC.paramsJSON)["attachment"] as? [String: Any]
        XCTAssertEqual(attReq?["type"] as? String, "image")
        XCTAssertEqual(attReq?["name"] as? String, "shot.png")
        XCTAssertEqual(attReq?["mimeType"] as? String, "image/png")
        XCTAssertEqual((attReq?["sizeBytes"] as? NSNumber)?.intValue, pngBytes.count)

        // Verify Pen HTTP tunnel upload (not raw URLSession)
        let penUpload = try XCTUnwrap(bridge.recordedPenHttpUploads.first)
        XCTAssertEqual(penUpload.method, "POST")
        XCTAssertEqual(penUpload.path, "/api/attachments/upload/tok_ABC-1.x")
        XCTAssertEqual(penUpload.sourcePath, tempFile.path)
        XCTAssertEqual(penUpload.headers["Content-Type"], "image/png")

        // Verify start_thread carries full host-normalized ChatAttachmentInput + typed BlobRef (path + sizeBytes)
        let startRPC = try XCTUnwrap(bridge.recordedRPCs.first(where: { $0.method == "start_thread" }))
        let startParams = decodeJSON(startRPC.paramsJSON)
        XCTAssertEqual(startParams["kind"] as? String, "user")
        XCTAssertEqual((startParams["workspaceStrategy"] as? [String: Any])?["type"] as? String, "existing_worktree")
        XCTAssertEqual((startParams["workspaceStrategy"] as? [String: Any])?["worktreePath"] as? String, "/Users/jun/repo-wt")
        let attachments = try XCTUnwrap(startParams["attachments"] as? [[String: Any]])
        XCTAssertEqual(attachments.count, 1)
        XCTAssertEqual(attachments[0]["type"] as? String, "image")
        XCTAssertEqual(attachments[0]["id"] as? String, "att-host-7")
        XCTAssertEqual(attachments[0]["name"] as? String, "shot-normalized.png")
        XCTAssertEqual(attachments[0]["mimeType"] as? String, "image/png")
        XCTAssertEqual((attachments[0]["sizeBytes"] as? NSNumber)?.intValue, pngBytes.count)
        let blob = try XCTUnwrap(attachments[0]["blob"] as? [String: Any])
        XCTAssertEqual(blob["path"] as? String, "blobs/att-host-7.png")
        XCTAssertEqual((blob["sizeBytes"] as? NSNumber)?.intValue, pngBytes.count)

        // Verify host-normalized mixed-case file MIME & partial blob omission (no broken blob without sizeBytes)
        let svgFile = FileManager.default.temporaryDirectory.appendingPathComponent("l13-icon-\(UUID().uuidString).svg")
        try Data("<svg/>".utf8).write(to: svgFile)
        defer { try? FileManager.default.removeItem(at: svgFile) }
        bridge.penHttpUploadHandler = { _ in
            PenHttpUploadResponse(
                status: 200,
                contentType: "application/json",
                body: #"{"type":"file","id":"att-svg-2","name":"icon.svg.txt","mimeType":"image/svg+xml","sizeBytes":6,"blob":{"path":"blobs/only-path"}}"#
            )
        }
        bridge.rpcResponder = { method, _ in
            if method == "create_attachment_upload_url" {
                return (true, #"{"attachmentUpload":{"attachmentId":"att-svg-2","relativeUrl":"/api/attachments/upload/tok_svg","expiresAt":1900000000000}}"#, nil)
            }
            return (true, #"{"threadId":"thr-svg"}"#, nil)
        }
        let uploadedSvg = try await client.uploadDraftAttachment(
            transportEnvironmentId: "env-mbp",
            attachment: ComposerAttachmentItem(id: "local-svg", fileName: "icon.svg", mimeType: "IMAGE/SVG+XML", sizeLabel: "6 B", localURI: svgFile.absoluteString),
            progress: { _ in }
        )
        XCTAssertEqual(uploadedSvg.fileName, "icon.svg.txt")
        XCTAssertEqual(uploadedSvg.mimeType, "image/svg+xml")
        let svgMeta = try XCTUnwrap(client.cachedUploadedAttachmentMetadata(environmentID: "env-mbp", uploadedAttachmentID: "att-svg-2"))
        XCTAssertEqual(svgMeta.type, "file")
        XCTAssertEqual(svgMeta.name, "icon.svg.txt")
        XCTAssertEqual(svgMeta.mimeType, "image/svg+xml")
        XCTAssertNil(svgMeta.blob, "Malformed blob missing sizeBytes must be omitted")
    }

    func testAttachmentUploadRejectsSSRFExternalAndTraversalURLs() async throws {
        let (client, bridge) = try await makeConnectedLiveClient()
        let tempFile = FileManager.default.temporaryDirectory.appendingPathComponent("l13-ssrf-\(UUID().uuidString).txt")
        try Data("secret".utf8).write(to: tempFile)
        defer { try? FileManager.default.removeItem(at: tempFile) }
        let item = ComposerAttachmentItem(
            id: "local-2", fileName: "notes.txt", mimeType: "text/plain", sizeLabel: "6 B", localURI: tempFile.absoluteString
        )

        for badURL in ["https://evil.example/upload", "/api/attachments/upload/..", "/api/attachments/upload/a/b"] {
            bridge.rpcResponder = { _, _ in
                (true, "{\"attachmentUpload\":{\"attachmentId\":\"att-bad\",\"relativeUrl\":\"\(badURL)\",\"expiresAt\":1900000000000}}", nil)
            }
            do {
                _ = try await client.uploadDraftAttachment(transportEnvironmentId: "env-mbp", attachment: item, progress: { _ in })
                XCTFail("Expected invalid upload URL '\(badURL)' to fail closed")
            } catch {
                XCTAssertTrue(bridge.recordedPenHttpUploads.isEmpty, "Must never upload bytes for rejected path '\(badURL)'")
            }
        }
    }

    func testEnqueueFailureLeavesNoPoisonedOutboxAndBlankEnvironmentIDIsRejected() async throws {
        let (client, bridge) = try await makeConnectedLiveClient()
        bridge.rpcResponder = { _, _ in (false, nil, "invalid_request") }

        let req = NewTaskEnqueueRequest(
            threadId: "thr-fail",
            commandId: "cmd-fail-1",
            messageId: "msg-fail-1",
            createdAt: Date(),
            environmentId: "env-mbp",
            projectId: "proj-1",
            cwd: "/repo",
            workspace: NewTaskWorkspaceSelection(),
            currentCheckoutBranch: nil,
            configuration: ComposerConfiguration(),
            text: "Will fail",
            attachments: []
        )
        do {
            _ = try await client.enqueueNewThread(req)
            XCTFail("Expected start_thread refusal to throw")
        } catch {
            // Expected
        }
        let status = try await client.newThreadEnqueueStatus(messageId: "msg-fail-1")
        XCTAssertNil(status, "Failed start_thread must not leave a poisoned outbox entry")
        XCTAssertTrue(bridge.outboxEntries.isEmpty)

        // Blank explicit environmentId must be rejected (no silent fallback to active machine)
        do {
            _ = try await client.openScratchLocation(environmentId: "   ")
            XCTFail("Expected blank environmentId to fail closed")
        } catch {
            // Expected
        }
    }

    func testProjectsManagerRPCsMatchContractsAndPreCutoverFleetTargetDoesNotBypassCutover() async throws {
        let (client, bridge) = try await makeConnectedLiveClient()
        bridge.rpcResponder = { method, _ in
            switch method {
            case "create_project":
                // Real flattened ProjectCreateResult
                return (true, #"{"projectCreated":{"id":"proj-new","title":"fresh-app","workspaceRoot":"/Users/jun/fresh-app","pinnedAt":"2026-12-19T12:00:00Z"}}"#, nil)
            case "forge_providers":
                return (true, #"{"forgeProviders":[{"kind":"github","label":"GitHub","status":"available","publishAuth":{"status":"authenticated","account":"jun"}}]}"#, nil)
            default:
                return (true, "{}", nil)
            }
        }

        let pm = try XCTUnwrap(client.projectsManagerClient)
        let created = try await pm.createNewProject(environmentID: "env-mbp", name: "fresh-app")
        XCTAssertEqual(created.projectID, "proj-new")
        let loaded = try await pm.loadProjects()
        XCTAssertEqual(loaded.first?.isPinned, true)

        // publish_repository names the signed-in account, not the owner, and rejects a missing owner
        try await pm.publishRepository(environmentID: "env-mbp", cwd: "/Users/jun/fresh-app", providerID: "github", repository: "goat-si/fresh-app")
        let pubParams = decodeJSON(try XCTUnwrap(bridge.recordedRPCs.first(where: { $0.method == "publish_repository" })?.paramsJSON))
        XCTAssertEqual(pubParams["expectedAccount"] as? String, "jun")
        do {
            try await pm.publishRepository(environmentID: "env-mbp", cwd: "/Users/jun/fresh-app", providerID: "github", repository: "fresh-app")
            XCTFail("Expected ownerless repository to fail client-side")
        } catch {
            // Expected
        }

        // The host's phone policy keeps cloning on desktop, so the phone refuses and sends nothing.
        do {
            _ = try await pm.startProjectClone(environmentID: "env-mbp", projectID: "p", title: "   ", remoteURL: "https://github.com/goat-si/x.git", destinationPath: "/tmp/x")
            XCTFail("Cloning from a phone must be refused")
        } catch {
            XCTAssertEqual(
                error as? GoatCoreError,
                .rpcFailure(message: "Cloning repositories is only available from GOAT on desktop or web.")
            )
        }
        XCTAssertFalse(bridge.recordedRPCs.contains { $0.method == "clone_project" })

        // delete_project passes force: true
        try await pm.remove(groupID: "env-mbp:proj-new")
        let delParams = decodeJSON(try XCTUnwrap(bridge.recordedRPCs.first(where: { $0.method == "delete_project" })?.paramsJSON))
        XCTAssertEqual(delParams["force"] as? Bool, true)

        // Cutover gate check: pre-cutover fleetTarget MUST NOT invoke bridgeFactory or open SQLite/Keychain
        final class Counter: @unchecked Sendable { var count = 0 }
        let counter = Counter()
        let bootstrap = GoatAppBootstrap(
            identity: .preview,
            protectedDataGate: ProtectedDataGate(provider: MutableProtectedDataProvider(initial: true)),
            taskRunner: NoOpBgTaskRunner(),
            keychainBackend: InMemoryKeychainForRealHub(),
            localCatalogMetadataProvider: SQLiteHotShellCatalogMetadataProvider(databasePath: "/nonexistent/l13.db"),
            cacheDirectoryOverride: FileManager.default.temporaryDirectory.appendingPathComponent("l13-cutover-\(UUID().uuidString)"),
            bridgeFactory: { _, _, _ in
                counter.count += 1
                return FakeNativeClientBridge()
            }
        )
        let gated = bootstrap.coreClient
        XCTAssertNil((gated as? any GoatCoreNewTaskFleetClient)?.fleetTarget(environmentId: "node-studio"))
        XCTAssertEqual(counter.count, 0, "Pre-cutover fleetTarget must not resolve LiveGoatCoreClient or open SQLite/Keychain")
    }
}
