import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// Regression tests for live thread composer configuration (`card.engine`, `availableModels`,
/// `optionDescriptors`, `change_thread`, New thread config retention) and `start_thread`
/// `titleSeed` derivation matching RN `packages/client-runtime/src/operations/threadTitle.ts`.
final class M3IntiOSComposerConfigAndTitleSeedTests: XCTestCase {

    private func makeConnectedLiveClient() async throws -> (LiveGoatCoreClient, FakeNativeClientBridge, String) {
        let bridge = FakeNativeClientBridge()
        let keychain = InMemoryKeychainForRealHub()
        let store = NativePairedMachineStore(backend: keychain, accessGroup: "test.composer.config")
        store.savePairedMachines([
            PersistedPairedMachineRecord(
                environmentID: "env-dev",
                nodeID: "env-dev",
                displayName: "Demo Mac",
                remoteNoisePubB64: "bm9pc2VwdWI",
                relays: ["wss://relay.goat.si"],
                direct: [],
                hostAddress: "wss://relay.goat.si",
                routeKindRaw: "pen_relay"
            ),
        ])

        let client = LiveGoatCoreClient(
            bridge: bridge,
            identity: .dev,
            machineStore: store,
            enableNetworkMonitor: false
        )
        _ = try await client.loadWorkspaceSnapshot()
        let socketID = try XCTUnwrap(bridge.openedSockets.first?.socketID)
        bridge.emitInboundFrame(
            environmentID: "env-dev",
            socketID: socketID,
            rawJSON: #"{"type":"phone_hello","protocolVersion":2,"hostLabel":"Demo Mac","scopes":["threads:read","threads:write","approvals:decide"]}"#
        )
        return (client, bridge, socketID)
    }

    private func emitProvidersFixture(bridge: FakeNativeClientBridge, socketID: String) {
        let providersFrame = """
        {
          "type": "providers",
          "providers": [
            {
              "instanceId": "replay",
              "driver": "replay",
              "displayName": "Replay",
              "enabled": true,
              "showInteractionModeToggle": false,
              "capabilityManifest": { "supportedRuntimeModes": ["full-access", "approval-required"] },
              "probe": {
                "models": [
                  {
                    "slug": "replay",
                    "name": "Replay (dev)",
                    "isDefault": true,
                    "capabilities": { "supportsReasoning": false }
                  }
                ]
              }
            },
            {
              "instanceId": "claude-main",
              "driver": "claudeAgent",
              "displayName": "Claude",
              "enabled": true,
              "showInteractionModeToggle": true,
              "capabilityManifest": { "supportedRuntimeModes": ["approval-required", "auto-accept-edits", "auto", "full-access"] },
              "probe": {
                "models": [
                  {
                    "slug": "claude-opus-4-6", "name": "Claude Opus 4.6", "isDefault": false,
                    "capabilities": {
                      "optionDescriptors": [
                        {
                          "id": "effort", "label": "Reasoning effort", "type": "select", "currentValue": "medium",
                          "options": [
                            { "id": "default", "label": "Default", "isDefault": true },
                            { "id": "low", "label": "Low" },
                            { "id": "medium", "label": "Medium" },
                            { "id": "high", "label": "High" }
                          ]
                        },
                        { "id": "fastMode", "label": "Fast mode", "type": "boolean", "currentValue": false }
                      ]
                    }
                  }
                ]
              }
            }
          ]
        }
        """
        bridge.emitInboundFrame(environmentID: "env-dev", socketID: socketID, rawJSON: providersFrame)
    }

    func testLoadThreadDetailProjectsCardEngineAndAvailableModelsWithOptionDescriptors() async throws {
        let (client, bridge, socketID) = try await makeConnectedLiveClient()
        emitProvidersFixture(bridge: bridge, socketID: socketID)

        let cardFrame = """
        {
          "type": "cards_changed",
          "cards": [
            {
              "id": "thr-1",
              "kind": "user",
              "title": "Existing thread",
              "status": "idle",
              "updatedAt": "2026-12-19T12:00:00Z",
              "interactionMode": "plan",
              "engine": {
                "providerInstanceId": "claude-main",
                "runtimeMode": "auto-accept-edits",
                "interactionMode": "default",
                "cwd": "/tmp/repo",
                "modelSelection": {
                  "instanceId": "claude-main",
                  "model": "claude-opus-4-6",
                  "options": [
                    { "id": "effort", "value": "medium" },
                    { "id": "fastMode", "value": true }
                  ]
                }
              }
            }
          ]
        }
        """
        bridge.emitInboundFrame(environmentID: "env-dev", socketID: socketID, rawJSON: cardFrame)

        bridge.rpcResponder = { method, _ in
            if method == "read_page" { return (true, #"{"lines":[],"hasMore":false,"nextBeforeSeq":null}"#, nil) }
            return (true, "{}", nil)
        }

        let detail = try await client.loadThreadDetail(threadID: "env-dev::thr-1")
        XCTAssertEqual(detail.availableModels.map(\.id), ["replay", "claude-opus-4-6"])
        let claude = try XCTUnwrap(detail.availableModels.first(where: { $0.id == "claude-opus-4-6" }))
        XCTAssertTrue(claude.supportsReasoningEffort)
        XCTAssertEqual(claude.optionDescriptors.map(\.id), ["effort", "fastMode"])
        let replay = try XCTUnwrap(detail.availableModels.first(where: { $0.id == "replay" }))
        XCTAssertFalse(replay.supportsReasoningEffort)

        XCTAssertEqual(detail.composerConfig.modelID, "claude-opus-4-6")
        XCTAssertEqual(detail.composerConfig.modelLabel, "Claude Opus 4.6")
        XCTAssertEqual(detail.activeModelLabel, "Claude Opus 4.6")
        XCTAssertEqual(detail.composerConfig.effort, .medium)
        XCTAssertEqual(detail.composerConfig.runtimeMode, .autoAcceptEdits)
        XCTAssertEqual(detail.composerConfig.interactionMode, .plan, "Top-level ThreadCard.interactionMode wins over engine.interactionMode")
        XCTAssertEqual(detail.composerConfig.optionSelections, [
            ProviderOptionSelection(id: "effort", value: .string("medium")),
            ProviderOptionSelection(id: "fastMode", value: .bool(true)),
        ])
    }

    func testNewThreadRecordsComposerConfigAndSendsTitleSeed() async throws {
        let (client, bridge, socketID) = try await makeConnectedLiveClient()
        emitProvidersFixture(bridge: bridge, socketID: socketID)

        bridge.rpcResponder = { method, _ in
            switch method {
            case "start_thread":
                return (true, #"{"threadId":"thr-new-1"}"#, nil)
            case "read_page":
                return (true, #"{"lines":[],"hasMore":false,"nextBeforeSeq":null}"#, nil)
            default:
                return (true, "{}", nil)
            }
        }

        let replayConfig = ComposerConfiguration(
            modelID: "replay",
            modelLabel: "replay",
            effort: .high,
            runtimeMode: .fullAccess,
            interactionMode: .build
        )
        let ref = try await client.enqueueNewThread(NewTaskEnqueueRequest(
            threadId: "local-draft-1",
            commandId: "cmd-1",
            messageId: "msg-1",
            createdAt: Date(),
            environmentId: "env-dev",
            projectId: "proj-1",
            cwd: "/tmp/repo",
            workspace: NewTaskWorkspaceSelection(mode: .local),
            currentCheckoutBranch: nil,
            configuration: replayConfig,
            text: "  Check [App.swift](src/App.swift)   please  ",
            attachments: []
        ))
        XCTAssertEqual(ref, GoatThreadRef(environmentId: "env-dev", threadId: "thr-new-1"))

        let startRPC = try XCTUnwrap(bridge.recordedRPCs.first(where: { $0.method == "start_thread" }))
        let startParams = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(startRPC.paramsJSON))
        XCTAssertEqual(startParams["title"] as? String, "Check App.swift please")
        XCTAssertNil(startParams["titleSeed"], "start_thread uses canonical wire field 'title', not 'titleSeed'")

        // Before host broadcasts card_changed, loadThreadDetail must already show Replay (dev), not "Default".
        let beforeCard = try await client.loadThreadDetail(threadID: "env-dev::thr-new-1")
        XCTAssertEqual(beforeCard.composerConfig.modelID, "replay")
        XCTAssertEqual(beforeCard.composerConfig.modelLabel, "Replay (dev)")
        XCTAssertEqual(beforeCard.activeModelLabel, "Replay (dev)")
        XCTAssertFalse(try XCTUnwrap(beforeCard.availableModels.first(where: { $0.id == "replay" })).supportsReasoningEffort)

        // Once host sends authoritative card_changed, loadThreadDetail adopts card.engine.
        bridge.emitInboundFrame(
            environmentID: "env-dev",
            socketID: socketID,
            rawJSON: """
            {
              "type": "card_changed",
              "card": {
                "id": "thr-new-1",
                "kind": "user",
                "title": "Check App.swift please",
                "status": "idle",
                "updatedAt": "2026-12-19T12:01:00Z",
                "engine": {
                  "providerInstanceId": "claude-main",
                  "runtimeMode": "approval-required",
                  "cwd": "/tmp/repo",
                  "modelSelection": { "instanceId": "claude-main", "model": "claude-opus-4-6", "options": [{"id":"reasoningEffort","value":"low"}] }
                }
              }
            }
            """
        )
        let afterCard = try await client.loadThreadDetail(threadID: "env-dev::thr-new-1")
        XCTAssertEqual(afterCard.composerConfig.modelID, "claude-opus-4-6")
        XCTAssertEqual(afterCard.composerConfig.modelLabel, "Claude Opus 4.6")
        XCTAssertEqual(afterCard.composerConfig.effort, .low)
        XCTAssertEqual(afterCard.composerConfig.runtimeMode, .approvalRequired)
    }

    func testUpdateComposerConfigurationDispatchesChangeThreadPropagatesErrorAndYieldsToNewerCard() async throws {
        let (client, bridge, socketID) = try await makeConnectedLiveClient()
        emitProvidersFixture(bridge: bridge, socketID: socketID)

        bridge.emitInboundFrame(
            environmentID: "env-dev",
            socketID: socketID,
            rawJSON: """
            {
              "type": "card_changed",
              "card": {
                "id": "thr-2",
                "kind": "user",
                "title": "Switch test",
                "status": "idle",
                "updatedAt": "2026-12-19T12:00:00Z",
                "engine": {
                  "providerInstanceId": "replay",
                  "runtimeMode": "full-access",
                  "cwd": "/tmp/repo",
                  "modelSelection": { "instanceId": "replay", "model": "replay" }
                }
              }
            }
            """
        )

        bridge.rpcResponder = { method, _ in
            if method == "read_page" { return (true, #"{"lines":[],"hasMore":false,"nextBeforeSeq":null}"#, nil) }
            if method == "change_thread" { return (true, #"{"ok":true}"#, nil) }
            return (true, "{}", nil)
        }

        // 1. Change only the runtime mode -> the unchanged model selection is left out of the write.
        let replayUpdate = ComposerConfiguration(
            modelID: "replay",
            modelLabel: "replay",
            effort: .high,
            runtimeMode: .approvalRequired,
            interactionMode: .build
        )
        let savedReplay = try await client.updateComposerConfiguration(threadID: "env-dev::thr-2", configuration: replayUpdate)
        XCTAssertEqual(savedReplay.modelLabel, "Replay (dev)")
        let replayRPC = try XCTUnwrap(bridge.recordedRPCs.last(where: { $0.method == "change_thread" }))
        let replayParams = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(replayRPC.paramsJSON))
        XCTAssertEqual(replayParams["threadId"] as? String, "thr-2")
        XCTAssertEqual(replayParams["runtimeMode"] as? String, "approval-required")
        XCTAssertEqual(replayParams["interactionMode"] as? String, "default")
        XCTAssertNil(replayParams["modelSelection"], "An unchanged model must not be written again")

        // 2. Update to Claude model with role:nil 'effort' descriptor -> uses descriptor ID 'effort', never invents unsupported 'max'.
        let claudeMax = ComposerConfiguration(
            modelID: "claude-opus-4-6",
            modelLabel: "claude-opus-4-6",
            effort: .max,
            runtimeMode: .auto,
            interactionMode: .plan
        )
        _ = try await client.updateComposerConfiguration(threadID: "env-dev::thr-2", configuration: claudeMax)
        let maxRPC = try XCTUnwrap(bridge.recordedRPCs.last(where: { $0.method == "change_thread" }))
        let maxSel = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(maxRPC.paramsJSON)?["modelSelection"] as? [String: Any])
        XCTAssertNil(maxSel["options"], "Unsupported choice 'max' must not be synthesized for low/medium/high descriptor")

        let claudeUpdate = ComposerConfiguration(
            modelID: "claude-opus-4-6",
            modelLabel: "claude-opus-4-6",
            effort: .high,
            runtimeMode: .auto,
            interactionMode: .plan
        )
        let savedClaude = try await client.updateComposerConfiguration(threadID: "env-dev::thr-2", configuration: claudeUpdate)
        XCTAssertEqual(savedClaude.modelLabel, "Claude Opus 4.6")
        let claudeRPC = try XCTUnwrap(bridge.recordedRPCs.last(where: { $0.method == "change_thread" }))
        let claudeParams = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(claudeRPC.paramsJSON))
        let claudeSel = try XCTUnwrap(claudeParams["modelSelection"] as? [String: Any])
        let claudeOpts = try XCTUnwrap(claudeSel["options"] as? [[String: Any]])
        XCTAssertEqual(claudeOpts.first?["id"] as? String, "effort")
        XCTAssertEqual(claudeOpts.first?["value"] as? String, "high")

        let detailBeforeHostBroadcast = try await client.loadThreadDetail(threadID: "env-dev::thr-2")
        XCTAssertEqual(detailBeforeHostBroadcast.composerConfig.modelID, "claude-opus-4-6")
        XCTAssertEqual(detailBeforeHostBroadcast.composerConfig.effort, .high)

        // 3. Host rejects next change_thread -> error propagates and stored config stays unchanged.
        bridge.rpcResponder = { method, _ in
            if method == "change_thread" { return (false, nil, "Model not allowed") }
            if method == "read_page" { return (true, #"{"lines":[],"hasMore":false,"nextBeforeSeq":null}"#, nil) }
            return (true, "{}", nil)
        }
        do {
            _ = try await client.updateComposerConfiguration(threadID: "env-dev::thr-2", configuration: replayUpdate)
            XCTFail("Expected change_thread failure to propagate")
        } catch {
            XCTAssertTrue(error.localizedDescription.contains("Model not allowed"))
        }
        let detailAfterRejected = try await client.loadThreadDetail(threadID: "env-dev::thr-2")
        XCTAssertEqual(detailAfterRejected.composerConfig.modelID, "claude-opus-4-6")

        // 4. Newer host card_changed supersedes local stored config.
        bridge.emitInboundFrame(
            environmentID: "env-dev",
            socketID: socketID,
            rawJSON: """
            {
              "type": "card_changed",
              "card": {
                "id": "thr-2",
                "kind": "user",
                "title": "Switch test",
                "status": "idle",
                "updatedAt": "2026-12-19T12:02:00Z",
                "engine": {
                  "providerInstanceId": "replay",
                  "runtimeMode": "auto-accept-edits",
                  "cwd": "/tmp/repo",
                  "modelSelection": { "instanceId": "replay", "model": "replay" }
                }
              }
            }
            """
        )
        let detailAfterHostUpdate = try await client.loadThreadDetail(threadID: "env-dev::thr-2")
        XCTAssertEqual(detailAfterHostUpdate.composerConfig.modelID, "replay")
        XCTAssertEqual(detailAfterHostUpdate.composerConfig.runtimeMode, .autoAcceptEdits)

        // 5. Host reverts back to original E1 -> cleared local override must NOT resurrect claude-opus-4-6.
        bridge.emitInboundFrame(
            environmentID: "env-dev",
            socketID: socketID,
            rawJSON: """
            {
              "type": "card_changed",
              "card": {
                "id": "thr-2", "kind": "user", "title": "Switch test", "status": "idle", "updatedAt": "2026-12-19T12:03:00Z",
                "engine": { "providerInstanceId": "replay", "runtimeMode": "full-access", "cwd": "/tmp/repo", "modelSelection": { "instanceId": "replay", "model": "replay" } }
              }
            }
            """
        )
        let detailAfterRevert = try await client.loadThreadDetail(threadID: "env-dev::thr-2")
        XCTAssertEqual(detailAfterRevert.composerConfig.modelID, "replay")
        XCTAssertEqual(detailAfterRevert.composerConfig.runtimeMode, .fullAccess)

        // 6. Switch to Claude and back to the non-reasoning Replay model -> must NOT inject bogus reasoningEffort option.
        bridge.rpcResponder = { method, _ in
            if method == "read_page" { return (true, #"{"lines":[],"hasMore":false,"nextBeforeSeq":null}"#, nil) }
            return (true, "{}", nil)
        }
        _ = try await client.updateComposerConfiguration(threadID: "env-dev::thr-2", configuration: claudeMax)
        _ = try await client.updateComposerConfiguration(threadID: "env-dev::thr-2", configuration: replayUpdate)
        let switchRPC = try XCTUnwrap(bridge.recordedRPCs.last(where: { $0.method == "change_thread" }))
        let switchParams = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(switchRPC.paramsJSON))
        let replaySel = try XCTUnwrap(switchParams["modelSelection"] as? [String: Any])
        XCTAssertEqual(replaySel["instanceId"] as? String, "replay")
        XCTAssertEqual(replaySel["model"] as? String, "replay")
        XCTAssertNil(replaySel["options"], "Non-reasoning model must not synthesize reasoningEffort option")
    }

    func testTitleSeedMatchesRNThreadTitleDerivationRules() async throws {
        // Plain prose + whitespace collapse + NFC normalization (e + combining acute -> é).
        XCTAssertEqual(
            LiveThreadTitleSeed.derive(text: "  Cafe\u{0301}   build\n  fix  ", attachments: []),
            "Caf\u{00E9} build fix"
        )
        // Truncation at 50 unicode scalars with trailing whitespace trimmed before "...".
        let longText = "This is a deliberately long thread title seed that exceeds fifty characters easily"
        XCTAssertEqual(
            LiveThreadTitleSeed.derive(text: longText, attachments: []),
            "This is a deliberately long thread title seed that..."
        )
        // Inline composer file links -> basename when label matches basename; external URLs preserved.
        XCTAssertEqual(
            LiveThreadTitleSeed.derive(text: "Fix [App.swift](apps/ios/App.swift) and [docs](https://example.com)", attachments: []),
            "Fix App.swift and [docs](https://example.com)"
        )
        // Context image references vs non-image context references.
        XCTAssertEqual(
            LiveThreadTitleSeed.derive(text: "![shot](goat-context://v1/image/img_1)", attachments: []),
            "Attached image"
        )
        XCTAssertEqual(
            LiveThreadTitleSeed.derive(text: "![a](goat-context://v1/image/img_1) ![b](goat-context://v1/image/img_2)", attachments: []),
            "Attached images"
        )
        XCTAssertEqual(
            LiveThreadTitleSeed.derive(text: "Review [PR #42](goat-context://v1/pull-request/pr_42)", attachments: []),
            "Review PR #42"
        )
        // Assistant citation matches TS assistantCitationsToPlainText (`text\nComment: comment`, or `text`).
        XCTAssertEqual(
            LiveThreadTitleSeed.derive(
                text: "[Assistant quote](goat-citation://v1/m1?comment=Check+this&text=Old+quote)",
                attachments: []
            ),
            "Old quote Comment: Check this"
        )
        XCTAssertEqual(
            LiveThreadTitleSeed.derive(
                text: "[Assistant quote](goat-citation://v1/m1?text=Only+quote)",
                attachments: []
            ),
            "Only quote"
        )
        // Attachment-only fallbacks.
        XCTAssertEqual(
            LiveThreadTitleSeed.derive(text: "   ", attachments: [.init(type: "image", name: "photo.png")]),
            "Attached image"
        )
        XCTAssertEqual(
            LiveThreadTitleSeed.derive(text: "", attachments: [
                .init(type: "image", name: "a.png"),
                .init(type: "image", name: "b.jpg"),
            ]),
            "Attached images"
        )
        XCTAssertEqual(
            LiveThreadTitleSeed.derive(text: "", attachments: [.init(type: "file", name: "  report.pdf  ")]),
            "File: report.pdf"
        )
        XCTAssertEqual(
            LiveThreadTitleSeed.derive(text: "   ", attachments: []),
            "New thread"
        )

        // End-to-end start_thread with image-only attachment sends titleSeed = "Attached image".
        let (client, bridge, _) = try await makeConnectedLiveClient()
        let tmpImg = FileManager.default.temporaryDirectory.appendingPathComponent("titleseed-\(UUID().uuidString).png")
        try Data([0x89, 0x50, 0x4E, 0x47]).write(to: tmpImg)
        defer { try? FileManager.default.removeItem(at: tmpImg) }

        bridge.rpcResponder = { method, _ in
            if method == "create_attachment_upload_url" {
                return (true, #"{"attachmentUpload":{"attachmentId":"att-1","relativeUrl":"/api/attachments/upload/tok-1","expiresAt":1900000000000}}"#, nil)
            }
            if method == "start_thread" { return (true, #"{"threadId":"thr-img-1"}"#, nil) }
            return (true, "{}", nil)
        }
        bridge.penHttpUploadHandler = { _ in
            PenHttpUploadResponse(
                status: 200,
                contentType: "application/json",
                body: #"{"type":"image","id":"att-1","name":"screenshot.png","mimeType":"image/png","sizeBytes":4,"blob":{"path":".goat/uploads/att-1.png","sizeBytes":4}}"#
            )
        }
        _ = try await client.enqueueNewThread(NewTaskEnqueueRequest(
            threadId: "local-img-1",
            commandId: "cmd-img-1",
            messageId: "msg-img-1",
            createdAt: Date(),
            environmentId: "env-dev",
            projectId: "proj-1",
            cwd: "/tmp/repo",
            workspace: NewTaskWorkspaceSelection(mode: .local),
            currentCheckoutBranch: nil,
            configuration: ComposerConfiguration(),
            text: "",
            attachments: [
                ComposerAttachmentItem(
                    id: "att-local-1",
                    fileName: "screenshot.png",
                    mimeType: "image/png",
                    sizeLabel: "4 B",
                    localURI: tmpImg.path
                ),
            ]
        ))
        let startRPC = try XCTUnwrap(bridge.recordedRPCs.first(where: { $0.method == "start_thread" }))
        let startParams = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(startRPC.paramsJSON))
        XCTAssertEqual(startParams["title"] as? String, "Attached image")
        XCTAssertNil(startParams["titleSeed"])
    }

    func testThreadPageFeedAndOutboxProjectMessageAttachmentsIncludingImageOnly() async throws {
        let (client, bridge, socketID) = try await makeConnectedLiveClient()
        bridge.emitInboundFrame(
            environmentID: "env-dev",
            socketID: socketID,
            rawJSON: """
            {
              "type": "card_changed",
              "card": { "id": "thr-att", "kind": "user", "title": "Attached image", "status": "idle", "updatedAt": "2026-12-19T12:00:00Z" }
            }
            """
        )

        let pageJSON = """
        {
          "lines": [
            {
              "seq": 1,
              "type": "item.completed",
              "createdAt": "2026-12-19T12:00:00Z",
              "item": {
                "id": "it-1",
                "type": "user_message",
                "messageId": "msg-img-only",
                "text": "",
                "attachments": [
                  {
                    "type": "image",
                    "id": "att-1",
                    "name": "screenshot.png",
                    "mimeType": "image/png",
                    "sizeBytes": 2048,
                    "source": { "_tag": "pasted-text" }
                  },
                  { "bad": "malformed-entry-skipped" },
                  {
                    "type": "file",
                    "id": "att-2",
                    "name": "report.pdf",
                    "mimeType": "application/pdf",
                    "sizeBytes": 4096
                  }
                ]
              }
            }
          ],
          "hasMore": false,
          "nextBeforeSeq": null
        }
        """
        bridge.rpcResponder = { method, _ in
            if method == "read_page" { return (true, pageJSON, nil) }
            return (true, "{}", nil)
        }
        bridge.outboxEntries = [
            NativeOutboxEntryRecord(
                entryID: "outbox-1",
                clientRequestID: "creq-1",
                environmentID: "env-dev",
                scopeID: "thr-att",
                kind: .threadMessage,
                payloadJSON: """
                {"threadId":"thr-att","text":"Queued with file","attachments":[{"type":"image","id":"att-q1","name":"queued.jpg","mimeType":"image/jpeg","sizeBytes":1024}]}
                """,
                status: "queued"
            ),
        ]

        let detail = try await client.loadThreadDetail(threadID: "env-dev::thr-att")
        XCTAssertEqual(detail.messages.count, 1, "Image-only user_message must not be dropped")
        XCTAssertEqual(detail.messages[0].id, "msg-img-only")
        XCTAssertEqual(detail.messages[0].attachments.map(\.id), ["att-1", "att-2"])
        XCTAssertEqual(detail.messages[0].attachments[0].kind, .image)
        XCTAssertEqual(detail.messages[0].attachments[0].source, .pastedText)
        XCTAssertEqual(detail.messages[0].attachments[1].kind, .file)

        let feedEntries = try XCTUnwrap(detail.feed?.entries)
        XCTAssertEqual(feedEntries.count, 1)
        if case .message(let feedMsg) = feedEntries[0] {
            XCTAssertEqual(feedMsg.item.attachments.map(\.id), ["att-1", "att-2"])
        } else {
            XCTFail("Expected feed message entry for image-only user_message")
        }

        XCTAssertEqual(detail.outboxEntries.count, 1)
        XCTAssertEqual(detail.outboxEntries[0].attachments.map(\.fileName), ["queued.jpg"])
        XCTAssertEqual(detail.outboxEntries[0].attachments.first?.mimeType, "image/jpeg")
    }
}
