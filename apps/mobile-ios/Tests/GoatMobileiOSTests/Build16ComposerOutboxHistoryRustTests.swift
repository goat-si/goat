import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// Build 16 Wave B5 focused verification suite covering:
/// 1. Composer triggers (`composerExtractTrigger`, `composerReplaceTriggerToken`) & iOS attachment path rebasing (`composerRebaseIosAttachmentPath`)
/// 2. HistorySearch & NewTask draft normalization / send gate (`ConversationFindHandle`)
/// 3. Outbox retry, edit-session lifecycle, retry deadline & draft store consolidation (`ComposerOutboxHandle`)
final class Build16ComposerOutboxHistoryRustTests: XCTestCase {
    private static let hostEnvID = "11111111-2222-3333-4444-555555555555"
    private static let penNodeID = "pennode26charbase32ident01"

    private var tempDir: URL!

    override func setUpWithError() throws {
        tempDir = FileManager.default.temporaryDirectory
            .appendingPathComponent("b16-waveb5-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: tempDir, withIntermediateDirectories: true)
    }

    override func tearDownWithError() throws {
        if let tempDir {
            try? FileManager.default.removeItem(at: tempDir)
        }
    }

    private func makeLiveClient(
        bridge: any NativeClientBridgeProtocol = FakeNativeClientBridge(),
        connected: Bool = true
    ) -> LiveGoatCoreClient {
        let store = NativePairedMachineStore(
            backend: InMemoryKeychainBackend(),
            accessGroup: "test.b16.waveb5.\(UUID().uuidString)"
        )
        store.savePairedMachines([
            PersistedPairedMachineRecord(
                environmentID: Self.hostEnvID,
                nodeID: Self.penNodeID,
                displayName: "Studio Mac",
                remoteNoisePubB64: "bm9pc2VwdWI=",
                relays: ["https://relay.example"],
                direct: [],
                hostAddress: "studio.local",
                routeKindRaw: "penRelay"
            ),
        ])
        let client = LiveGoatCoreClient(
            bridge: bridge,
            machineStore: store,
            enableNetworkMonitor: false
        )
        if connected {
            client.lock.withLock {
                client.socketIDByEnv[Self.hostEnvID] = "sock-b5"
                client.connectionStatusByEnv[Self.hostEnvID] = .online
            }
        }
        return client
    }

    // MARK: - Deliverable 1: Triggers & Attachment Path Rebasing

    func testDeliverable1TriggerExtractionAndTokenReplacementSwallowsTrailingSpace() throws {
        let mention = try XCTUnwrap(goatBotExtractTrigger(text: "hello @mac", cursorUTF16: 10))
        XCTAssertEqual(mention.kind, .path)
        XCTAssertEqual(mention.query, "mac")
        XCTAssertEqual(mention.rangeStart, 6)
        XCTAssertEqual(mention.rangeEnd, 10)

        let replaced = goatBotReplaceTriggerToken(
            text: "hello @mac world",
            start: mention.rangeStart,
            end: mention.rangeEnd,
            insertion: "@mac-studio",
            appendSpace: true,
            swallowTrailingSpace: true
        )
        XCTAssertEqual(replaced.text, "hello @mac-studio world")
        XCTAssertEqual(replaced.cursorUTF16, 18)

        let slash = try XCTUnwrap(goatBotExtractTrigger(text: "/cl", cursorUTF16: 3))
        XCTAssertEqual(slash.kind, .slashCommand)
        XCTAssertEqual(slash.query, "cl")
        XCTAssertNil(goatBotExtractTrigger(text: "email test@example.com", cursorUTF16: 22))
        XCTAssertNil(goatBotExtractTrigger(text: "`@mac`", cursorUTF16: 5))
    }

    func testDeliverable1RebaseIosAttachmentPathRotatesContainerUUIDAndRejectsTraversal() throws {
        let oldUUID = "11111111-1111-1111-1111-111111111111"
        let newUUID = "22222222-2222-2222-2222-222222222222"
        let fileUUID = "33333333-3333-3333-3333-333333333333"
        let oldURI = "file:///var/mobile/Containers/Data/Application/\(oldUUID)/Documents/t3-composer-attachments/\(fileUUID)-shot.png"
        let newDocsURI = "file:///var/mobile/Containers/Data/Application/\(newUUID)/Documents"

        let rebased = try ComposerDraftStore.rebaseAttachmentPathOrThrow(oldURI, currentDocumentsURI: newDocsURI)
        XCTAssertEqual(
            rebased,
            "file:///var/mobile/Containers/Data/Application/\(newUUID)/Documents/t3-composer-attachments/\(fileUUID)-shot.png"
        )

        // Non-UUID filename must not rebase across differing container UUIDs.
        let nonUUIDURI = "file:///var/mobile/Containers/Data/Application/\(oldUUID)/Documents/t3-composer-attachments/plain.png"
        XCTAssertThrowsError(
            try ComposerDraftStore.rebaseAttachmentPathOrThrow(nonUUIDURI, currentDocumentsURI: newDocsURI)
        )

        // Path traversal must be rejected.
        let traversalURI = "file:///var/mobile/Containers/Data/Application/\(newUUID)/Documents/t3-composer-attachments/../secrets.txt"
        XCTAssertThrowsError(
            try ComposerDraftStore.rebaseAttachmentPathOrThrow(traversalURI, currentDocumentsURI: newDocsURI)
        )

        // Non-throwing helper preserves non-container durable paths untouched.
        let appSupportURI = "file:///tmp/composer-drafts/attachments/k/id/note.txt"
        XCTAssertEqual(
            ComposerDraftStore.rebaseAttachmentPath(appSupportURI, currentDocumentsURI: newDocsURI),
            appSupportURI
        )
    }

    // MARK: - Deliverable 2: ConversationFindHandle (HistorySearch, FindInThread, NewTask Normalizer & Send Gate)

    func testDeliverable2HistorySearchGenerationFencingAndFindInThreadApplyOutcome() throws {
        let engine = LiveConversationFindEngine()

        // 1. Query < 2 UTF-16 units produces shouldDispatch = false.
        let tooShort = try engine.beginHistorySearch(
            reqID: "req-0",
            clientRequestID: "cid-0",
            query: "a",
            scope: .all,
            threadID: nil,
            limit: 30,
            offset: nil,
            includeArchived: nil,
            excludeSideChats: nil,
            hosts: nil,
            immediate: true
        )
        XCTAssertFalse(tooShort.shouldDispatch)
        XCTAssertNil(tooShort.paramsJSON)

        // 2. Generation fencing ignores stale gen1 response once gen2 starts.
        let t1 = try engine.beginHistorySearch(
            reqID: "req-1",
            clientRequestID: "cid-1",
            query: "alpha",
            scope: .all,
            threadID: nil,
            limit: 30,
            offset: nil,
            includeArchived: false,
            excludeSideChats: true,
            hosts: nil,
            immediate: false
        )
        XCTAssertTrue(t1.shouldDispatch)
        let t2 = try engine.beginHistorySearch(
            reqID: "req-2",
            clientRequestID: "cid-2",
            query: "beta",
            scope: .all,
            threadID: nil,
            limit: 30,
            offset: nil,
            includeArchived: false,
            excludeSideChats: true,
            hosts: nil,
            immediate: true
        )
        XCTAssertGreaterThan(t2.generation, t1.generation)

        let hostJSON = """
        {
          "searchThreads": {
            "matches": [
              {
                "threadId": "thr-1",
                "title": "Beta rollout",
                "snippet": "beta hit",
                "source": "user",
                "kind": "user",
                "status": "waiting",
                "updatedAt": "2026-12-20T12:34:56.789Z",
                "archived": false
              },
              {
                "threadId": "thr-worker",
                "title": "Subagent",
                "snippet": "beta worker",
                "source": "assistant",
                "kind": "worker",
                "status": "running",
                "updatedAt": "2026-12-20T12:00:00Z",
                "archived": false
              }
            ],
            "total": 2,
            "hasMore": false,
            "truncated": false,
            "indexComplete": true
          }
        }
        """

        let stale = try engine.applyHistorySearchResponse(
            generation: t1.generation,
            rawHostJSON: hostJSON,
            filter: .init(ownedAgentsOnly: true, includeArchived: false)
        )
        if case .staleIgnored(let expected, let received) = stale {
            XCTAssertEqual(expected, t2.generation)
            XCTAssertEqual(received, t1.generation)
        } else {
            XCTFail("Expected staleIgnored for gen1, got \(stale)")
        }

        let applied = try engine.applyHistorySearchResponse(
            generation: t2.generation,
            rawHostJSON: hostJSON,
            filter: .init(ownedAgentsOnly: true, includeArchived: false)
        )
        if case .applied(_, let result) = applied {
            XCTAssertEqual(result.hits.count, 1)
            XCTAssertEqual(result.hits.first?.rawThreadId, "thr-1")
            XCTAssertEqual(result.hits.first?.statusRaw, "waiting")
            XCTAssertEqual(result.hits.first?.isOwnedAgent, true)
            XCTAssertNotNil(result.hits.first?.updatedAtMs)
        } else {
            XCTFail("Expected applied for gen2, got \(applied)")
        }

        // 3. Error/cancel applies cleanly on active generation.
        let t3 = try engine.beginHistorySearch(
            reqID: "req-3",
            clientRequestID: "cid-3",
            query: "gamma",
            scope: .all,
            threadID: nil,
            limit: 30,
            offset: nil,
            includeArchived: nil,
            excludeSideChats: nil,
            hosts: nil,
            immediate: true
        )
        let errOutcome = engine.applyHistorySearchError(generation: t3.generation, message: "cancelled", cancelled: true)
        if case .failedApplied(let gen, let cancelled, _) = errOutcome {
            XCTAssertEqual(gen, t3.generation)
            XCTAssertTrue(cancelled)
        } else {
            XCTFail("Expected failedApplied, got \(errOutcome)")
        }

        // 4. FindInThread generation fencing & remote thread ID decoding.
        let ft = try engine.beginFindInThread(
            reqID: "ft-1",
            threadID: "goat2-remote:node-remote-1:thr-99",
            query: "deploy",
            machine: .init(nodeID: "node-remote-1", name: "Mac Mini"),
            includeInherited: true
        )
        XCTAssertTrue(ft.shouldDispatch)
        let ftParams = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(ft.paramsJSON))
        XCTAssertEqual(ftParams["threadId"] as? String, "thr-99")
        XCTAssertEqual((ftParams["machine"] as? [String: Any])?["nodeId"] as? String, "node-remote-1")

        let ftApply = try engine.applyFindInThreadResponse(
            generation: ft.generation,
            rawHostJSON: #"{"threadFindMatches":{"threadId":"thr-99","matches":[{"entryId":"m1","occurrence":0,"seq":9}],"total":1,"truncated":false,"incomplete":false,"scannedThroughSeq":9}}"#
        )
        if case .applied(_, let found) = ftApply {
            XCTAssertEqual(found.threadId, "thr-99")
            XCTAssertEqual(found.matches.count, 1)
            XCTAssertEqual(found.matches.first?.entryId, "m1")
        } else {
            XCTFail("Expected findInThread applied, got \(ftApply)")
        }

        let ftErrTicket = try engine.beginFindInThread(
            reqID: "ft-2",
            threadID: "thr-99",
            query: "deploy",
            machine: nil,
            includeInherited: true
        )
        let ftErr = engine.applyFindInThreadError(generation: ftErrTicket.generation, message: "offline", cancelled: false)
        if case .failedApplied(let gen, let cancelled, let msg) = ftErr {
            XCTAssertEqual(gen, ftErrTicket.generation)
            XCTAssertFalse(cancelled)
            XCTAssertEqual(msg, "offline")
        } else {
            XCTFail("Expected findInThread failedApplied, got \(ftErr)")
        }
    }

    func testDeliverable2NewTaskDraftNormalizationAndSendGate() {
        let normalized = LiveGoatCoreClient.normalizeNewTaskDraft(
            NewTaskDraftNormalizationRequest(
                draftID: "draft-1",
                text: "  Ship Wave B5  ",
                attachmentIDs: ["att-1"],
                revision: 2,
                pendingSubmission: NewTaskPendingSubmission(
                    threadId: "t1",
                    commandId: "c1",
                    messageId: "m1",
                    createdAt: Date(timeIntervalSince1970: 100),
                    revision: 2,
                    submittedText: "  Ship Wave B5  ",
                    submittedAttachmentIDs: ["att-1"]
                )
            )
        )
        XCTAssertEqual(normalized.trimmedText, "Ship Wave B5")
        XCTAssertTrue(normalized.hasContent)
        XCTAssertTrue(normalized.submissionUnchanged)

        let blockedWorktree = LiveGoatCoreClient.resolveNewTaskSendGate(
            NewTaskSendGateRequest(
                draftID: "draft-1",
                hasProject: true,
                text: "Ship Wave B5",
                attachmentCount: 0,
                failedAttachmentCount: 0,
                pendingFleetAttachmentCount: 0,
                isFleetDraft: false,
                isCloneBlocking: false,
                isSubmitting: false,
                isVoiceRecording: false,
                isCheckingOut: false,
                hydrationFailed: false,
                isEnvironmentConnected: true,
                canOperate: true,
                workspaceMode: .worktree,
                branch: nil,
                isGitRepository: true,
                hasEffectiveSelection: true,
                unavailableReason: nil
            )
        )
        XCTAssertFalse(blockedWorktree.allowed)
        XCTAssertEqual(blockedWorktree.blockReason, "Choose a base branch before creating a worktree.")

        let allowed = LiveGoatCoreClient.resolveNewTaskSendGate(
            NewTaskSendGateRequest(
                draftID: "draft-1",
                hasProject: true,
                text: "Ship Wave B5",
                attachmentCount: 0,
                failedAttachmentCount: 0,
                pendingFleetAttachmentCount: 0,
                isFleetDraft: false,
                isCloneBlocking: false,
                isSubmitting: false,
                isVoiceRecording: false,
                isCheckingOut: false,
                hydrationFailed: false,
                isEnvironmentConnected: true,
                canOperate: true,
                workspaceMode: .local,
                branch: "goat2",
                isGitRepository: true,
                hasEffectiveSelection: true,
                unavailableReason: nil
            )
        )
        XCTAssertTrue(allowed.allowed)
        XCTAssertNil(allowed.blockReason)
    }

    // MARK: - Deliverable 3: Outbox Handle Consolidation & ComposerDraftStore Rebasing

    func testDeliverable3ComposerDraftStoreConsolidationRebaseAndFlush() throws {
        let oldUUID = "11111111-1111-1111-1111-111111111111"
        let newUUID = "22222222-2222-2222-2222-222222222222"
        let fileUUID = "44444444-4444-4444-4444-444444444444"
        let oldURI = "file:///var/mobile/Containers/Data/Application/\(oldUUID)/Documents/t3-composer-attachments/\(fileUUID)-clip.txt"
        let newDocsURI = "file:///var/mobile/Containers/Data/Application/\(newUUID)/Documents"

        let draftsFile = tempDir.appendingPathComponent("composer-drafts/drafts.json")
        let store = ComposerDraftStore(fileURL: draftsFile, scheduler: { _, work in work() })
        let key = ComposerDraftStore.key(environmentID: Self.hostEnvID, threadID: "thr-rebase")
        let item = ComposerAttachmentItem(
            id: "att-1",
            fileName: "\(fileUUID)-clip.txt",
            mimeType: "text/plain",
            sizeLabel: "4 B",
            localURI: oldURI
        )
        store.setDraft("keep draft", attachments: [item], for: key)

        let rebasedDraft = store.rebaseDraftAttachments(for: key, currentDocumentsURI: newDocsURI)
        XCTAssertEqual(
            rebasedDraft?.attachments.first?.localURI,
            "file:///var/mobile/Containers/Data/Application/\(newUUID)/Documents/t3-composer-attachments/\(fileUUID)-clip.txt"
        )
    }

    func testDeliverable3OutboxHandleMethodsFailClosedWithoutNativeCoreAndSupportFallbackReplace() throws {
        let bridge = FakeNativeClientBridge()
        let client = makeLiveClient(bridge: bridge, connected: true)

        // Without GoatClientCore linked (macOS SPM), pure handle-backed operations surface coreBindingNotAttached
        // cleanly, while replaceFailedOutboxMessage works via bridge fallback and nextOutboxRetryDeadlineMs returns nil.
        XCTAssertNil(try client.nextOutboxRetryDeadlineMs(environmentID: Self.hostEnvID))
        XCTAssertEqual(try client.rebaseOutboxAttachments(currentDocumentsURI: "file:///var/mobile/Documents"), 0)

        XCTAssertThrowsError(
            try client.validateComposerDraftForSend(environmentID: Self.hostEnvID, scopeID: "thr-1")
        )
        XCTAssertThrowsError(
            try client.beginEditingQueuedOutboxMessage(
                environmentID: Self.hostEnvID,
                scopeID: "thr-1",
                entryID: "outbox-1",
                initialText: "edited"
            )
        )
        XCTAssertThrowsError(
            try client.commitEditingQueuedOutboxMessage(
                environmentID: Self.hostEnvID,
                scopeID: "thr-1",
                editSessionID: 1,
                preserveModelSelection: true
            )
        )
        XCTAssertThrowsError(
            try client.cancelEditingQueuedOutboxMessage(
                environmentID: Self.hostEnvID,
                scopeID: "thr-1",
                editSessionID: 1
            )
        )
        XCTAssertThrowsError(
            try client.rebasePersistedDraftAttachments(
                environmentID: Self.hostEnvID,
                scopeID: "thr-1",
                currentDocumentsURI: "file:///var/mobile/Documents"
            )
        )

        // Seed a failed entry and verify replaceFailedOutboxMessage replaces it cleanly.
        bridge.outboxEntries = [
            NativeOutboxEntryRecord(
                entryID: "outbox-fail-1",
                clientRequestID: "old-req-1",
                environmentID: Self.hostEnvID,
                scopeID: "thr-1",
                kind: .threadMessage,
                payloadJSON: #"{"threadId":"thr-1","text":"old"}"#,
                status: "failed_permanent",
                lastError: "rejected",
                createdAtMs: 100
            )
        ]
        let replaced = try client.replaceFailedOutboxMessage(
            entryID: "outbox-fail-1",
            newClientRequestID: "new-req-2",
            newPayloadJSON: #"{"threadId":"thr-1","text":"fixed"}"#,
            newAttachmentPaths: []
        )
        XCTAssertEqual(replaced.clientRequestID, "new-req-2")
        XCTAssertEqual(replaced.status, "queued")

        // Replacing a non-failed queued entry must fail closed (C-Gate R1 P2-6).
        XCTAssertThrowsError(
            try client.replaceFailedOutboxMessage(
                entryID: "outbox-fail-1",
                newClientRequestID: "new-req-3",
                newPayloadJSON: #"{"threadId":"thr-1","text":"again"}"#,
                newAttachmentPaths: []
            )
        )
    }

    func testCGateR1FixesTrimmingStaleOutboxCacheNegativeCursorAndPosixRebase() async throws {
        let bridge = FakeNativeClientBridge()
        let client = makeLiveClient(bridge: bridge, connected: true)

        // P1-1: Whitespace-only environment ID fails closed; whitespace-only waitReason is nil; padded known reason matches.
        XCTAssertThrowsError(try client.requireExplicitEnvironmentID("   \n\t "))
        let blankErr = NativeOutboxEntryRecord(
            entryID: "e1", clientRequestID: "c1", environmentID: Self.hostEnvID, scopeID: "t1",
            kind: .threadMessage, payloadJSON: "{}", status: "queued", lastError: "   "
        )
        XCTAssertNil(blankErr.waitReason)
        let paddedErr = NativeOutboxEntryRecord(
            entryID: "e2", clientRequestID: "c2", environmentID: Self.hostEnvID, scopeID: "t1",
            kind: .threadMessage, payloadJSON: "{}", status: "failed",
            lastError: "  Attachment upload failed. Retry to send this message.  "
        )
        XCTAssertEqual(paddedErr.waitReason, .uploadRetryExhausted)

        // P1-2: replaceFailedOutboxMessage refreshes outboxScopeByEntryID so retryOutboxMessage uses NEW clientRequestID & payload.
        let scoped = HostScopedThreadID.format(environmentID: Self.hostEnvID, threadID: "thr-replace")
        // Queued offline, because a message queued while connected is sent at once and could land after the retry below.
        let socketID = client.lock.withLock { client.socketIDByEnv.removeValue(forKey: Self.hostEnvID) }
        XCTAssertNotNil(socketID)
        let queued = try await client.queueOutboxMessage(threadID: scoped, text: "stale text", attachments: [])
        bridge.outboxEntries = bridge.outboxEntries.map { rec in
            guard rec.entryID == queued.id else { return rec }
            return NativeOutboxEntryRecord(
                entryID: rec.entryID, clientRequestID: rec.clientRequestID, environmentID: rec.environmentID,
                scopeID: rec.scopeID, kind: rec.kind, payloadJSON: rec.payloadJSON,
                status: "failed_permanent", lastError: "rejected", createdAtMs: rec.createdAtMs
            )
        }
        _ = try client.replaceFailedOutboxMessage(
            entryID: queued.id,
            newClientRequestID: "cid-replaced-99",
            newPayloadJSON: #"{"threadId":"thr-replace","text":"fresh text","mode":"followup"}"#,
            newAttachmentPaths: []
        )
        bridge.rpcResponder = { method, _ in
            method == "send_input" ? (true, #"{"inputId":"inp-fresh-99"}"#, nil) : (true, "{}", nil)
        }
        client.lock.withLock { client.socketIDByEnv[Self.hostEnvID] = socketID }
        let retried = try await client.retryOutboxMessage(entryID: queued.id)
        XCTAssertEqual(retried.body, "fresh text")
        let sendRPC = try XCTUnwrap(bridge.recordedRPCs.last(where: { $0.method == "send_input" }))
        XCTAssertEqual(sendRPC.clientRequestID, "cid-replaced-99")
        XCTAssertEqual(LiveGoatCoreClientProjections.parseJSONObject(sendRPC.paramsJSON)?["text"] as? String, "fresh text")

        // P1-3: Negative cursor is omitted rather than forwarded as offset: -1; padded non-negative cursor parses cleanly.
        bridge.rpcResponder = { _, _ in
            (true, #"{"searchThreads":{"matches":[],"total":0,"hasMore":false}}"#, nil)
        }
        _ = await client.searchThreadsViaServerOutcome(query: ThreadSearchQuery(query: "hello", cursor: "-1"))
        let negParams = try XCTUnwrap(
            LiveGoatCoreClientProjections.parseJSONObject(bridge.recordedRPCs.last(where: { $0.method == "search_threads" })?.paramsJSON)
        )
        XCTAssertNil(negParams["offset"])
        _ = await client.searchThreadsViaServerOutcome(query: ThreadSearchQuery(query: "hello", cursor: " 12 "))
        let posParams = try XCTUnwrap(
            LiveGoatCoreClientProjections.parseJSONObject(bridge.recordedRPCs.last(where: { $0.method == "search_threads" })?.paramsJSON)
        )
        XCTAssertEqual(posParams["offset"] as? Int, 12)

        // P3-8: Plain POSIX currentDocumentsURI keeps leading `/`, and file: URI percent-encodes spaces.
        let fileUUID = "55555555-5555-5555-5555-555555555555"
        let oldUUID = "11111111-1111-1111-1111-111111111111"
        let newUUID = "22222222-2222-2222-2222-222222222222"
        let posixRebased = try ComposerDraftStore.rebaseAttachmentPathOrThrow(
            "/var/mobile/Containers/Data/Application/\(oldUUID)/Documents/t3-composer-attachments/\(fileUUID)-clip.txt",
            currentDocumentsURI: "/var/mobile/Containers/Data/Application/\(newUUID)/Documents/"
        )
        XCTAssertEqual(
            posixRebased,
            "/var/mobile/Containers/Data/Application/\(newUUID)/Documents/t3-composer-attachments/\(fileUUID)-clip.txt"
        )
        let spacedFileURI = try ComposerDraftStore.rebaseAttachmentPathOrThrow(
            "file:///var/mobile/Containers/Data/Application/\(oldUUID)/Documents/t3-composer-attachments/\(fileUUID)-my%20clip.txt",
            currentDocumentsURI: "file:///var/mobile/Containers/Data/Application/\(newUUID)/Documents"
        )
        XCTAssertEqual(
            spacedFileURI,
            "file:///var/mobile/Containers/Data/Application/\(newUUID)/Documents/t3-composer-attachments/\(fileUUID)-my%20clip.txt"
        )
    }
}
