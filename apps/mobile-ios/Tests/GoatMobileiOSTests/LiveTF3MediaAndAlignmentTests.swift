import CoreGraphics
import Foundation
import ImageIO
import UniformTypeIdentifiers
import XCTest
@testable import GoatMobileiOSCore

final class LiveTF3MediaAndAlignmentTests: XCTestCase {
    private static let envID = "env-mbp-tf3"
    private static let threadID = "thr_tf3_main"

    // MARK: - Helpers

    private static func makeSamplePNGData() throws -> Data {
        let colorSpace = CGColorSpaceCreateDeviceRGB()
        guard let ctx = CGContext(
            data: nil,
            width: 8,
            height: 8,
            bitsPerComponent: 8,
            bytesPerRow: 0,
            space: colorSpace,
            bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue
        ) else {
            throw XCTSkip("Could not create CGContext")
        }
        ctx.setFillColor(red: 0.2, green: 0.5, blue: 0.85, alpha: 1.0)
        ctx.fill(CGRect(x: 0, y: 0, width: 8, height: 8))
        guard let cgImage = ctx.makeImage() else {
            throw XCTSkip("Could not create CGImage")
        }
        let mutable = NSMutableData()
        guard let dest = CGImageDestinationCreateWithData(mutable, UTType.png.identifier as CFString, 1, nil) else {
            throw XCTSkip("Could not create PNG destination")
        }
        CGImageDestinationAddImage(dest, cgImage, nil)
        XCTAssertTrue(CGImageDestinationFinalize(dest))
        return mutable as Data
    }

    private static func makeConnectedLiveClient(
        scopes: String = #"["orchestration:read","orchestration:operate","filesystem:read"]"#
    ) async throws -> (client: LiveGoatCoreClient, bridge: FakeNativeClientBridge, socket: String) {
        let bridge = FakeNativeClientBridge()
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        store.savePairedMachines([
            PersistedPairedMachineRecord(
                environmentID: Self.envID,
                nodeID: "node-mbp-tf3",
                displayName: "jun's MacBook Pro",
                remoteNoisePubB64: Data(repeating: 0x42, count: 32).base64EncodedString(),
                relays: ["https://relay.goat.invalid"],
                direct: [],
                hostAddress: "",
                routeKindRaw: "pen_relay"
            )
        ])
        let client = LiveGoatCoreClient(
            bridge: bridge,
            machineStore: store,
            enableNetworkMonitor: false
        )
        _ = try await client.loadWorkspaceSnapshot()
        let socket = try XCTUnwrap(bridge.openedSockets.first?.socketID)
        bridge.emitInboundFrame(
            environmentID: Self.envID,
            socketID: socket,
            rawJSON: #"{"type":"phone_hello","scopes":\#(scopes)}"#
        )
        await client.waitForDrainIdle()
        return (client, bridge, socket)
    }

    private static func makeDeferredAndGatedClients(
        bridge: FakeNativeClientBridge,
        scopes: String = #"["orchestration:read","orchestration:operate","filesystem:read"]"#
    ) async throws -> (
        bootstrap: GoatAppBootstrap,
        gated: CutoverGatedGoatCoreClient,
        deferred: DeferredLiveGoatCoreClient,
        tempDir: URL
    ) {
        let tempDir = FileManager.default.temporaryDirectory
            .appendingPathComponent("goat-tf3-bootstrap-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: tempDir, withIntermediateDirectories: true)

        let keychain = InMemoryKeychainForRealHub()
        let identity = GoatAppIdentity.dev
        let store = NativePairedMachineStore(backend: keychain, accessGroup: identity.keychainAccessGroup)
        store.savePairedMachines([
            PersistedPairedMachineRecord(
                environmentID: Self.envID,
                nodeID: "node-mbp-tf3",
                displayName: "jun's MacBook Pro",
                remoteNoisePubB64: Data(repeating: 0x42, count: 32).base64EncodedString(),
                relays: ["https://relay.goat.invalid"],
                direct: [],
                hostAddress: "",
                routeKindRaw: "pen_relay"
            )
        ])

        let gate = ProtectedDataGate(provider: FakeProtectedDataProvider(available: true))
        let bootstrap = GoatAppBootstrap(
            identity: identity,
            protectedDataGate: gate,
            taskRunner: NoopBackgroundTaskRunner(),
            keychainBackend: keychain,
            cacheDirectoryOverride: tempDir,
            bridgeFactory: { _, _, _ in bridge }
        )
        let gated = try XCTUnwrap(bootstrap.coreClient as? CutoverGatedGoatCoreClient)
        let deferred = try XCTUnwrap(gated.underlying as? DeferredLiveGoatCoreClient)
        return (bootstrap, gated, deferred, tempDir)
    }

    // MARK: - 1. Sent Attachment Wire Contract (`clientRequestId`) & Deferred Conformance

    func testCreateAssetUrlSendsRequiredClientRequestIDAndLoadsBytes() async throws {
        let (client, bridge, _) = try await Self.makeConnectedLiveClient()
        let pngData = try Self.makeSamplePNGData()
        let ref = GoatThreadRef(environmentId: Self.envID, threadId: Self.threadID)
        let attachment = ThreadMessageAttachment(
            id: "att_sent_photo_1",
            kind: .image,
            name: "IMG_4ED4.png",
            mimeType: "image/png",
            sizeBytes: pngData.count
        )

        bridge.rpcResponder = { method, _ in
            if method == GoatMcpAppWire.assetURLMethod {
                return (
                    true,
                    #"{"assetUrl":{"relativeUrl":"/api/assets/tok_abc123/IMG_4ED4.png","expiresAt":9999999999999}}"#,
                    nil
                )
            }
            return (true, "{}", nil)
        }
        bridge.penHttpFetchHandler = { req, _ in
            XCTAssertEqual(req.path, "/api/assets/tok_abc123/IMG_4ED4.png")
            return PenHttpBinaryResponse(status: 200, contentType: "image/png", data: pngData)
        }

        let loaded = try await client.loadSentAttachment(thread: ref, attachment: attachment)
        XCTAssertEqual(loaded, pngData)

        let assetRPC = try XCTUnwrap(bridge.recordedRPCs.last(where: { $0.method == GoatMcpAppWire.assetURLMethod }))
        let clientReqID = try XCTUnwrap(
            assetRPC.clientRequestID,
            "Rust closed_create_asset_url requires a non-empty clientRequestId on every create_asset_url frame"
        )
        XCTAssertFalse(clientReqID.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
    }

    func testDeferredAndCutoverGatedClientConformToSentAttachmentLoadingAndWorkspaceMedia() async throws {
        let bridge = FakeNativeClientBridge()
        let pngData = try Self.makeSamplePNGData()
        let (bootstrap, gated, deferred, tempDir) = try await Self.makeDeferredAndGatedClients(bridge: bridge)
        defer { try? FileManager.default.removeItem(at: tempDir) }

        let ref = GoatThreadRef(environmentId: Self.envID, threadId: Self.threadID)
        let attachment = ThreadMessageAttachment(
            id: "att_deferred_1",
            kind: .image,
            name: "photo.png",
            mimeType: "image/png",
            sizeBytes: pngData.count
        )

        // Direct protocol conformance must exist on DeferredLiveGoatCoreClient as well as CutoverGatedGoatCoreClient.
        XCTAssertTrue(deferred as Any is any SentAttachmentLoading, "DeferredLiveGoatCoreClient must conform to SentAttachmentLoading")

        // Pre-cutover fail-closed: neither SentAttachmentAccess nor canLoadWorkspaceMedia wakes SQLite.
        XCTAssertNil(SentAttachmentAccess.loader(gated, for: ref))
        XCTAssertNil(SentAttachmentAccess.loader(deferred, for: ref))
        XCTAssertFalse(gated.canLoadWorkspaceMedia)
        XCTAssertFalse(deferred.canLoadWorkspaceMedia)

        // Complete cutover and bring live socket online with phone_hello scopes.
        let cutoverState = await bootstrap.awaitCutoverMigration(waitForUnlock: false)
        XCTAssertTrue(cutoverState.allowsClientStartup)

        _ = try await gated.loadWorkspaceSnapshot()
        let socket = try XCTUnwrap(bridge.openedSockets.first?.socketID)
        bridge.emitInboundFrame(
            environmentID: Self.envID,
            socketID: socket,
            rawJSON: #"{"type":"phone_hello","scopes":["orchestration:read","orchestration:operate","filesystem:read"]}"#
        )

        XCTAssertTrue(gated.canLoadWorkspaceMedia)
        XCTAssertTrue(deferred.canLoadWorkspaceMedia)
        XCTAssertNotNil(SentAttachmentAccess.loader(gated, for: ref))
        XCTAssertNotNil(SentAttachmentAccess.loader(deferred, for: ref))

        bridge.rpcResponder = { method, _ in
            switch method {
            case GoatMcpAppWire.assetURLMethod:
                return (true, #"{"assetUrl":{"relativeUrl":"/api/assets/tok_def/photo.png","expiresAt":9999999999999}}"#, nil)
            case "workspace_asset_url":
                return (true, #"{"assetUrl":{"relativeUrl":"/api/assets/tok_ws/chart.png","expiresAt":9999999999999}}"#, nil)
            default:
                return (true, "{}", nil)
            }
        }
        bridge.penHttpFetchHandler = { _, _ in
            PenHttpBinaryResponse(status: 200, contentType: "image/png", data: pngData)
        }

        let viaGated = try await gated.loadSentAttachment(thread: ref, attachment: attachment)
        XCTAssertEqual(viaGated, pngData)

        let deferredLoader: any SentAttachmentLoading = deferred
        let viaDeferred = try await deferredLoader.loadSentAttachment(thread: ref, attachment: attachment)
        XCTAssertEqual(viaDeferred, pngData)

        let wsURL = try await gated.loadWorkspaceMedia(
            threadID: HostScopedThreadID.format(environmentID: Self.envID, threadID: Self.threadID),
            path: "/tmp/chart.png"
        )
        XCTAssertEqual(try Data(contentsOf: wsURL), pngData)
    }

    // MARK: - 2. Optimistic Local Preview Data Retained Across Server Refresh

    @MainActor
    func testOptimisticLocalPreviewPreservedAcrossServerPageRefresh() async throws {
        let (client, bridge, _) = try await Self.makeConnectedLiveClient()
        let pngData = try Self.makeSamplePNGData()
        let tempFile = FileManager.default.temporaryDirectory.appendingPathComponent("tf3-send-\(UUID().uuidString).png")
        try pngData.write(to: tempFile)
        defer { try? FileManager.default.removeItem(at: tempFile) }

        let staged = ComposerAttachmentItem(
            id: "local-1",
            fileName: "sent.png",
            mimeType: "image/png",
            sizeLabel: "1 KB",
            localURI: tempFile.absoluteString
        )

        let pageJSON = """
        {
          "type": "page",
          "threadId": "\(Self.threadID)",
          "hasMore": false,
          "lines": [
            {
              "v": 1, "seq": 10, "at": "2026-12-20T08:11:00Z",
              "type": "input.accepted",
              "inputId": "inp_sent_1",
              "from": { "kind": "user" },
              "text": "보낸 사진 확인해줘",
              "attachments": [
                { "type": "image", "id": "att_srv_1", "name": "sent.png", "mimeType": "image/png", "sizeBytes": \(pngData.count) }
              ]
            }
          ]
        }
        """

        bridge.rpcResponder = { method, _ in
            switch method {
            case "create_attachment_upload_url":
                return (true, #"{"attachmentUpload":{"attachmentId":"att_srv_1","relativeUrl":"/api/attachments/upload/tok_u1","expiresAt":9999999999999}}"#, nil)
            case "send_input":
                return (true, #"{"inputId":"inp_sent_1"}"#, nil)
            case "read_page":
                return (true, pageJSON, nil)
            default:
                return (true, "{}", nil)
            }
        }
        bridge.penHttpUploadHandler = { _ in
            PenHttpUploadResponse(
                status: 200,
                body: #"{"type":"image","id":"att_srv_1","name":"sent.png","mimeType":"image/png","sizeBytes":\#(pngData.count)}"#
            )
        }

        let scopedThread = HostScopedThreadID.format(environmentID: Self.envID, threadID: Self.threadID)
        let dispatched = try await client.dispatchMessage(
            threadID: scopedThread,
            text: "보낸 사진 확인해줘",
            attachments: [staged],
            configuration: nil,
            dispatchMode: .auto
        )
        XCTAssertEqual(dispatched.message.attachments.first?.localPreviewData, pngData)

        // Simulate server refresh returning the persisted log line (which never carries localPreviewData).
        let refreshed = try await client.loadThreadDetail(threadID: scopedThread, machineID: Self.envID)
        let refreshedAtt = try XCTUnwrap(refreshed.messages.first(where: { $0.id == "inp_sent_1" })?.attachments.first)
        XCTAssertEqual(
            refreshedAtt.localPreviewData,
            pngData,
            "Server page refresh must preserve cached localPreviewData so sent photos never flicker to Image unavailable"
        )
        if let feedMsg = refreshed.feed?.entries.compactMap({ entry -> ThreadFeedMessage? in
            if case .message(let m) = entry, m.id == "inp_sent_1" { return m }
            return nil
        }).first {
            XCTAssertEqual(feedMsg.item.attachments.first?.localPreviewData, pngData)
        }
    }

    // MARK: - 3. Assistant vs User Role, `user.notified`, Stale Truncated Bubble & Chronological Ordering

    func testUserNotifiedNeverRendersAsUserBubbleOrPinsOutOfOrderAtBottom() throws {
        // Exact reproduction of screenshots 4ED4309A & AFA31254:
        // - 5:08 PM: run-1 finishes with assistant_message + user.notified (e.g. truncated or summary text)
        // - 5:10 PM: run-2 assistant message
        // - 5:11 PM: user message
        // - 5:15 PM: run-3 assistant message
        let pageJSON = """
        {
          "type": "page",
          "threadId": "\(Self.threadID)",
          "hasMore": false,
          "lines": [
            { "v": 1, "seq": 1, "at": "2026-12-20T08:07:00Z", "type": "run.started", "runId": "run-1" },
            {
              "v": 1, "seq": 2, "at": "2026-12-20T08:08:00Z",
              "type": "item.completed", "runId": "run-1",
              "item": { "id": "asst-508", "type": "assistant_message", "text": "**iOS GOAT 2 Native** `1.0.0 (2)` **TestFlight 업로드 완료됐습니다.** 전체 본문입니다." }
            },
            {
              "v": 1, "seq": 3, "at": "2026-12-20T08:08:01Z",
              "type": "user.notified", "runId": "run-1", "kind": "result",
              "text": "**iOS GOAT 2 Native** `1.0.0 (2)` **TestFlight 업로드 완료됐습니다.**"
            },
            { "v": 1, "seq": 4, "at": "2026-12-20T08:08:02Z", "type": "run.finished", "runId": "run-1", "outcome": "completed" },
            { "v": 1, "seq": 5, "at": "2026-12-20T08:10:00Z", "type": "run.started", "runId": "run-2" },
            {
              "v": 1, "seq": 6, "at": "2026-12-20T08:10:10Z",
              "type": "item.completed", "runId": "run-2",
              "item": { "id": "asst-510", "type": "assistant_message", "text": "완료 대기 중입니다." }
            },
            { "v": 1, "seq": 7, "at": "2026-12-20T08:10:11Z", "type": "run.finished", "runId": "run-2", "outcome": "completed" },
            {
              "v": 1, "seq": 8, "at": "2026-12-20T08:11:00Z",
              "type": "input.accepted", "inputId": "inp-511",
              "from": { "kind": "user" },
              "text": "1. 아직 봇 너무 프로토타입급이야"
            },
            { "v": 1, "seq": 9, "at": "2026-12-20T08:15:00Z", "type": "run.started", "runId": "run-3" },
            {
              "v": 1, "seq": 10, "at": "2026-12-20T08:15:30Z",
              "type": "item.completed", "runId": "run-3",
              "item": { "id": "asst-515", "type": "assistant_message", "text": "위 4개 레인이 끝나는 대로 바로 통합하겠습니다." }
            },
            { "v": 1, "seq": 11, "at": "2026-12-20T08:15:31Z", "type": "run.finished", "runId": "run-3", "outcome": "completed" }
          ]
        }
        """

        let projected = LiveGoatCoreClientProjections.projectThreadPage(
            json: pageJSON,
            activeMarkdownOverride: "**iOS GOAT 2 Native** `1.0.0 (2)`"
        )
        XCTAssertFalse(projected.hasOpenRun)
        XCTAssertTrue(projected.sawRunLifecycle)

        // No user.notified or assistant message may ever be classified as .user!
        let userMessages = projected.messages.filter { $0.role == .user }
        XCTAssertEqual(userMessages.map(\.id), ["inp-511"], "Only genuine human inputs may have role == .user")

        // Feed projection + ThreadFeedSourceResolver.merge must keep strict chronological order!
        let feed = try XCTUnwrap(
            LiveGoatCoreClientFeedProjection.projectFeedSource(
                json: pageJSON,
                messages: projected.messages,
                isStreamingActive: false
            )
        )
        let resolved = ThreadFeedSourceResolver.resolve(
            feed: feed,
            messages: projected.messages,
            isStreamingActive: false
        )
        let messageRows = resolved.source.entries.compactMap { entry -> ThreadMessageItem? in
            if case .message(let m) = entry { return m.item }
            return nil
        }

        XCTAssertEqual(messageRows.last?.id, "asst-515", "Newest 5:15 PM assistant reply must stay last")
        XCTAssertEqual(messageRows.last?.role, .assistant)
        XCTAssertEqual(ThreadMessageSurfaceTier.tier(for: try XCTUnwrap(messageRows.last?.role)), .l1FlatCanvas)
        XCTAssertFalse(
            messageRows.contains(where: { $0.body.contains("TestFlight 업로드 완료됐습니다") && $0.role == .user }),
            "Assistant / user.notified content must NEVER render as a right-aligned .user bubble"
        )
    }

    func testStandaloneUserNotifiedNoticeAndSystemOrAgentInputsNeverRenderAsUserBubble() throws {
        let pageJSON = """
        {
          "type": "page",
          "threadId": "\(Self.threadID)",
          "hasMore": false,
          "lines": [
            {
              "v": 1, "seq": 1, "at": "2026-12-20T08:05:00Z",
              "type": "user.notified", "runId": null, "kind": "notice", "source": "watchdog",
              "text": "Worker has made no progress for 20 minutes."
            },
            {
              "v": 1, "seq": 2, "at": "2026-12-20T08:06:00Z",
              "type": "input.accepted", "inputId": "in-agent",
              "from": { "kind": "system" }, "createdBy": "agent", "senderThreadId": "thr_parent",
              "text": "[GOAT: the agent in GOAT thread sent this message]"
            },
            {
              "v": 1, "seq": 3, "at": "2026-12-20T08:06:05Z",
              "type": "item.completed", "runId": "run-a",
              "item": { "id": "in-agent", "messageId": "in-agent", "type": "user_message", "text": "[GOAT: the agent in GOAT thread sent this message]" }
            },
            {
              "v": 1, "seq": 4, "at": "2026-12-20T08:07:00Z",
              "type": "input.accepted", "inputId": "in-human",
              "from": { "kind": "user" }, "createdBy": "user",
              "text": "진짜 사람이 보낸 메시지"
            },
            {
              "v": 1, "seq": 5, "at": "2026-12-20T08:08:00Z",
              "type": "user.notified", "runId": "run-b", "kind": "result",
              "text": "Standalone bot result without matching assistant_message"
            }
          ]
        }
        """

        let projected = LiveGoatCoreClientProjections.projectThreadPage(
            json: pageJSON,
            activeMarkdownOverride: nil
        )
        let feed = try XCTUnwrap(
            LiveGoatCoreClientFeedProjection.projectFeedSource(
                json: pageJSON,
                messages: projected.messages,
                isStreamingActive: false
            )
        )
        let resolved = ThreadFeedSourceResolver.resolve(
            feed: feed,
            messages: projected.messages,
            isStreamingActive: false
        )
        let ordered = resolved.source.entries.compactMap { entry -> ThreadMessageItem? in
            if case .message(let m) = entry { return m.item }
            return nil
        }

        // Watchdog notice -> .system, agent-relayed input -> .system, human -> .user, standalone result -> .assistant
        XCTAssertEqual(ordered.map(\.role), [.system, .system, .user, .assistant])
        XCTAssertEqual(ordered[2].id, "in-human")
        XCTAssertEqual(ThreadMessageSurfaceTier.tier(for: ordered[0].role), .l1FlatCanvas)
        XCTAssertEqual(ThreadMessageSurfaceTier.tier(for: ordered[1].role), .l1FlatCanvas)
        XCTAssertEqual(ThreadMessageSurfaceTier.tier(for: ordered[2].role), .l2UserBubble)
        XCTAssertEqual(ThreadMessageSurfaceTier.tier(for: ordered[3].role), .l1FlatCanvas)
    }

    func testStaleTruncatedActiveMarkdownNeverPinsAfterCompletedAssistantMessage() {
        // Even if sawRunLifecycle is false (e.g. a page without run.started/run.finished),
        // a truncated prefix of an already-completed assistant message must not append as streaming-tail.
        let pageJSON = """
        {
          "type": "page",
          "threadId": "\(Self.threadID)",
          "hasMore": false,
          "lines": [
            {
              "v": 1, "seq": 10, "at": "2026-12-20T08:08:00Z",
              "type": "item.completed",
              "item": { "id": "asst-1", "type": "assistant_message", "text": "**iOS GOAT 2 Native** `1.0.0 (2)` TestFlight 업로드 완료됐습니다. 전체 내용." }
            }
          ]
        }
        """
        let projected = LiveGoatCoreClientProjections.projectThreadPage(
            json: pageJSON,
            activeMarkdownOverride: "**iOS GOAT 2 Native** `1.0.0 (2)`"
        )
        XCTAssertEqual(projected.messages.count, 1)
        XCTAssertEqual(projected.messages.first?.id, "asst-1")
        XCTAssertFalse(projected.messages.contains(where: { $0.id == "streaming-tail" }))
    }

    func testChronologicalSeqMergeAcrossOlderAndNewerPages() throws {
        let store = ThreadHistoryPageStore()
        let scoped = HostScopedThreadID.format(environmentID: Self.envID, threadID: Self.threadID)

        let latestPage = """
        {
          "type": "page", "threadId": "\(Self.threadID)", "hasMore": true,
          "lines": [
            { "v": 1, "seq": 12, "at": "2026-12-20T08:15:00Z", "type": "item.completed", "runId": "r2", "item": { "id": "a2", "type": "assistant_message", "text": "Second reply" } },
            { "v": 1, "seq": 11, "at": "2026-12-20T08:11:00Z", "type": "input.accepted", "inputId": "u2", "from": { "kind": "user" }, "text": "Second prompt" }
          ]
        }
        """
        _ = store.mergeLatestPage(scopedThreadID: scoped, rawThreadID: Self.threadID, pageJSON: latestPage)

        let olderPage = """
        {
          "type": "page", "threadId": "\(Self.threadID)", "hasMore": false,
          "lines": [
            { "v": 1, "seq": 5, "at": "2026-12-20T08:05:00Z", "type": "input.accepted", "inputId": "u1", "from": { "kind": "user" }, "text": "First prompt" },
            { "v": 1, "seq": 6, "at": "2026-12-20T08:06:00Z", "type": "item.completed", "runId": "r1", "item": { "id": "a1", "type": "assistant_message", "text": "First reply" } }
          ]
        }
        """
        let prepended = store.prependOlderPage(
            scopedThreadID: scoped,
            rawThreadID: Self.threadID,
            requestedBeforeSeq: 11,
            olderPageJSON: olderPage
        )
        let projected = LiveGoatCoreClientProjections.projectThreadPage(
            json: prepended.mergedPageJSON,
            activeMarkdownOverride: nil
        )
        XCTAssertEqual(projected.messages.map(\.id), ["u1", "a1", "u2", "a2"])
        XCTAssertEqual(projected.messages.map(\.role), [.user, .assistant, .user, .assistant])
    }

    // MARK: - 4. Photo Picker Reopening With 1+ Staged Photos

    @MainActor
    func testPhotoPickerAllowsRepeatedMultiPhotoSelectionAcrossStagedCounts() {
        // 0 staged -> present with max 100
        XCTAssertEqual(ComposerAttachmentMenuModel.photoLibraryPresentation(staged: 0), .present(maxSelectionCount: 100))
        XCTAssertEqual(ComposerAttachmentPickers.photosPickerSelectionLimit(staged: 0), 100)

        // After attaching 1 photo -> still presentable with 99 remaining slots
        XCTAssertEqual(ComposerAttachmentMenuModel.photoLibraryPresentation(staged: 1), .present(maxSelectionCount: 99))
        XCTAssertEqual(ComposerAttachmentPickers.photosPickerSelectionLimit(staged: 1), 99)

        // After attaching 2 photos -> still presentable with 98 remaining slots
        XCTAssertEqual(ComposerAttachmentMenuModel.photoLibraryPresentation(staged: 2), .present(maxSelectionCount: 98))
        XCTAssertEqual(ComposerAttachmentPickers.photosPickerSelectionLimit(staged: 2), 98)

        // At limit (100) -> alert, never silent no-op
        if case .atLimit(let alert) = ComposerAttachmentMenuModel.photoLibraryPresentation(staged: 100) {
            XCTAssertFalse(alert.message.isEmpty)
        } else {
            XCTFail("Expected .atLimit at 100 staged attachments")
        }
    }

    // MARK: - 5. Live Thread Updates (Reconnect Resubscribe, Card Change Wake, Working/Thinking Clears)

    @MainActor
    func testLiveRunFinishedClearsWorkingThinkingAndUpdatesAfterReconnectOrCardChanged() async throws {
        let (client, bridge, socket1) = try await Self.makeConnectedLiveClient()
        let scopedThread = HostScopedThreadID.format(environmentID: Self.envID, threadID: Self.threadID)

        // Focus thread surface (as ThreadScreenFocusEffects does when ThreadDetailView is open).
        client.focusThreadSurface(threadID: scopedThread, machineID: Self.envID)

        let runningPage = """
        {
          "type": "page", "threadId": "\(Self.threadID)", "hasMore": false,
          "lines": [
            { "v": 1, "seq": 1, "at": "2026-12-20T08:18:00Z", "type": "input.accepted", "inputId": "u-518", "from": { "kind": "user" }, "text": "업데이트 안되는거" },
            { "v": 1, "seq": 2, "at": "2026-12-20T08:18:01Z", "type": "run.started", "runId": "run-live" }
          ]
        }
        """
        let finishedPage = """
        {
          "type": "page", "threadId": "\(Self.threadID)", "hasMore": false,
          "lines": [
            { "v": 1, "seq": 1, "at": "2026-12-20T08:18:00Z", "type": "input.accepted", "inputId": "u-518", "from": { "kind": "user" }, "text": "업데이트 안되는거" },
            { "v": 1, "seq": 2, "at": "2026-12-20T08:18:01Z", "type": "run.started", "runId": "run-live" },
            { "v": 1, "seq": 3, "at": "2026-12-20T08:19:00Z", "type": "item.completed", "runId": "run-live", "item": { "id": "asst-live", "type": "assistant_message", "text": "실시간 업데이트 완료!" } },
            { "v": 1, "seq": 4, "at": "2026-12-20T08:19:01Z", "type": "run.finished", "runId": "run-live", "outcome": "completed" }
          ]
        }
        """

        final class PageSwitch: @unchecked Sendable {
            private let lock = NSLock()
            private var finished = false
            func markFinished() { lock.withLock { finished = true } }
            var isFinished: Bool { lock.withLock { finished } }
        }
        let pageSwitch = PageSwitch()
        bridge.rpcResponder = { method, _ in
            if method == "read_page" {
                return (true, pageSwitch.isFinished ? finishedPage : runningPage, nil)
            }
            return (true, "{}", nil)
        }

        let vm = ThreadDetailViewModel(threadID: scopedThread, machineID: Self.envID, client: client)
        await vm.load()
        XCTAssertTrue(vm.isStreamingActive)
        XCTAssertEqual(vm.runState.phase, .running)

        // Count .goatLiveThreadDidChange notifications for our thread.
        final class Counter: @unchecked Sendable {
            private let lock = NSLock()
            private var value = 0
            func inc() { lock.withLock { value += 1 } }
            var count: Int { lock.withLock { value } }
        }
        let notifications = Counter()
        let observer = NotificationCenter.default.addObserver(
            forName: .goatLiveThreadDidChange,
            object: nil,
            queue: nil
        ) { notif in
            if let raw = notif.userInfo?["rawThreadId"] as? String, raw == Self.threadID {
                notifications.inc()
            }
        }
        defer { NotificationCenter.default.removeObserver(observer) }

        // 1. Simulate socket drop & reconnect (e.g. backgrounding iPhone): focused thread MUST re-subscribe!
        let beforeSubCount = bridge.subscribedTopics.filter { $0.topic == "subscribe_thread" }.count
        XCTAssertGreaterThanOrEqual(beforeSubCount, 1)

        bridge.triggerWake(with: NativeChangeBatch(
            changes: [.socketStateChanged(environmentID: Self.envID, socketID: socket1, state: "closed", detail: "network-drop")],
            hasMore: false
        ))
        await client.waitForDrainIdle()

        client.handleSceneDidBecomeActive()
        await client.waitForDrainIdle()
        // Bounded poll until reconnect dispatches a new socket on drainQueue
        let reconnectDeadline = Date().addingTimeInterval(2.0)
        while bridge.openedSockets.last?.socketID == socket1 && Date() < reconnectDeadline {
            await Task.yield()
        }
        let socket2 = try XCTUnwrap(bridge.openedSockets.last?.socketID)
        XCTAssertNotEqual(socket2, socket1)
        bridge.emitInboundFrame(
            environmentID: Self.envID,
            socketID: socket2,
            rawJSON: #"{"type":"phone_hello","scopes":["orchestration:read","orchestration:operate","filesystem:read"]}"#
        )
        await client.waitForDrainIdle()

        let afterSubCount = bridge.subscribedTopics.filter { $0.topic == "subscribe_thread" }.count
        XCTAssertGreaterThan(
            afterSubCount,
            beforeSubCount,
            "Reconnecting while a thread is focused MUST automatically re-send subscribe_thread"
        )

        // 2. Simulate card_changed moving thread to idle with higher appliedSeq (even without thread_event):
        //    MUST also notify .goatLiveThreadDidChange so open ThreadDetailView refreshes!
        let notifBeforeCard = notifications.count
        pageSwitch.markFinished()
        bridge.emitInboundFrame(
            environmentID: Self.envID,
            socketID: socket2,
            rawJSON: """
            {
              "type": "card_changed",
              "card": {
                "id": "\(Self.threadID)",
                "title": "근데 디자인...",
                "status": "idle",
                "appliedSeq": 4,
                "updatedAt": "2026-12-20T08:19:01Z"
              }
            }
            """
        )
        XCTAssertGreaterThan(
            notifications.count,
            notifBeforeCard,
            "card_changed advancing appliedSeq/status must post .goatLiveThreadDidChange for open thread"
        )

        // 3. Apply silent refresh (as live notification observer does) -> Working/Thinking clears, reply renders!
        await vm.refreshSilently(afterSave: false)
        XCTAssertFalse(vm.isStreamingActive, "Working/streaming must clear immediately after run.finished")
        XCTAssertEqual(vm.runState.phase, .idle, "Stop button must switch back to Send when run finishes")
        XCTAssertEqual(vm.messages.map(\.id), ["u-518", "asst-live"])
        XCTAssertEqual(vm.messages.last?.role, .assistant)
        XCTAssertEqual(vm.messages.last?.body, "실시간 업데이트 완료!")

        if case .loaded(let detail) = vm.loadState {
            let resolved = ThreadFeedSourceResolver.resolve(
                feed: detail.feed,
                messages: detail.messages,
                isStreamingActive: detail.isStreamingActive
            )
            let rows = vm.feedState.rows(for: resolved)
            XCTAssertFalse(rows.contains(where: { row in
                if case .thinking = row { return true }
                if case .runFold(let fold) = row { return fold.isWorking }
                return false
            }), "Working/Thinking rows must clear once run.finished arrives")
        } else {
            XCTFail("Expected .loaded state")
        }
    }

    // MARK: - 6. 120Hz Scroll Performance & 10+ Consecutive Scroll-Up Crash Guards

    func testCoarseScrollStateSuppressesPerFrame120HzUpdatesDuringScroll() {
        let base = ThreadFeedCoarseScrollState.from(
            ThreadFeedScrollMetrics.measure(
                offsetY: 100,
                containerHeight: 800,
                contentHeight: 5_000,
                insetTop: 0,
                insetBottom: 54
            )
        )
        XCTAssertEqual(base.topFadeBucket, 2)
        // Simulate 50 consecutive 120Hz scroll frames in the middle of the feed: coarse state must stay identical!
        for frame in 1...50 {
            let offsetY = CGFloat(100 + frame * 12) + 0.33
            let next = ThreadFeedCoarseScrollState.from(
                ThreadFeedScrollMetrics.measure(
                    offsetY: offsetY,
                    containerHeight: 800,
                    contentHeight: 5_000,
                    insetTop: 0,
                    insetBottom: 54
                )
            )
            XCTAssertEqual(next, base, "Mid-feed 120Hz scroll frame \(frame) must NOT mutate coarse scroll state")
        }
        // Only crossing the 0...14pt top boundary changes topFadeBucket.
        let atTop = ThreadFeedCoarseScrollState.from(
            ThreadFeedScrollMetrics.measure(
                offsetY: 0,
                containerHeight: 800,
                contentHeight: 5_000,
                insetTop: 0,
                insetBottom: 54
            )
        )
        XCTAssertEqual(atTop.topFadeBucket, 0)
        XCTAssertTrue(atTop.nearTop)
    }

    @MainActor
    func testScrollUpTwelveConsecutiveOlderPagePrependsBoundedUniqueIDsAndCooldownGuard() throws {
        // 1. Single-flight + cooldown guard on ThreadFeedScrollTracker
        let tracker = ThreadFeedScrollTracker()
        let t0 = Date(timeIntervalSince1970: 1_000)
        XCTAssertTrue(tracker.canStartOlderHistoryLoad(now: t0))
        XCTAssertTrue(tracker.beginOlderHistoryLoad())
        XCTAssertFalse(tracker.beginOlderHistoryLoad(), "Concurrent re-entrant load must be rejected")
        XCTAssertFalse(tracker.canStartOlderHistoryLoad(now: t0))
        tracker.finishOlderHistoryLoad(now: t0)
        XCTAssertFalse(
            tracker.canStartOlderHistoryLoad(now: t0.addingTimeInterval(0.1)),
            "Cooldown must prevent rapid back-to-back pagination loops"
        )
        XCTAssertTrue(
            tracker.canStartOlderHistoryLoad(now: t0.addingTimeInterval(0.4)),
            "Load must be permitted once cooldown elapses"
        )

        // 2. Simulate 12 consecutive older-page prepends (100 lines each = 1,200 lines > 800 cap)
        let store = ThreadHistoryPageStore()
        let scoped = HostScopedThreadID.format(environmentID: Self.envID, threadID: Self.threadID)
        func makePageJSON(startSeq: Int, count: Int, hasMore: Bool) -> String {
            let lines = (startSeq..<(startSeq + count)).map { seq -> String in
                if seq % 2 == 1 {
                    return #"{"v":1,"seq":\#(seq),"at":"2026-12-20T08:00:00Z","type":"input.accepted","inputId":"u-\#(seq)","from":{"kind":"user"},"text":"Prompt \#(seq)"}"#
                } else {
                    return #"{"v":1,"seq":\#(seq),"at":"2026-12-20T08:00:01Z","type":"item.completed","runId":"run-\#(seq)","item":{"id":"a-\#(seq)","type":"assistant_message","text":"Reply \#(seq)"}}"#
                }
            }.joined(separator: ",")
            return #"{"type":"page","threadId":"\#(Self.threadID)","hasMore":\#(hasMore),"lines":[\#(lines)]}"#
        }

        // Seed latest tail page: seqs 1201..1300
        let latest = store.mergeLatestPage(
            scopedThreadID: scoped,
            rawThreadID: Self.threadID,
            pageJSON: makePageJSON(startSeq: 1201, count: 100, hasMore: true)
        )
        XCTAssertTrue(latest.hasMoreHistory)
        var oldestSeq = try XCTUnwrap(latest.oldestSeq)
        var lastMergedJSON = latest.mergedPageJSON
        var reachedCap = false

        for pageIndex in 0..<12 {
            let start = Int(oldestSeq) - 100
            guard start >= 1 else { break }
            let result = store.prependOlderPage(
                scopedThreadID: scoped,
                rawThreadID: Self.threadID,
                requestedBeforeSeq: oldestSeq,
                olderPageJSON: makePageJSON(startSeq: start, count: 100, hasMore: start > 1)
            )
            lastMergedJSON = result.mergedPageJSON
            let meta = ThreadHistoryPageMerger.extractPageMeta(from: lastMergedJSON)
            XCTAssertLessThanOrEqual(
                meta.lines.count,
                ThreadHistoryPageMerger.maxCachedLinesPerThread,
                "Page \(pageIndex) must stay bounded within maxCachedLinesPerThread to prevent Jetsam OOM"
            )
            // Verify strict ascending seq with zero duplicates
            let seqs = meta.lines.compactMap { LiveGoatCoreClientProjections.uint64Value($0["seq"]) }
            XCTAssertEqual(seqs, seqs.sorted())
            XCTAssertEqual(seqs.count, Set(seqs).count)
            if !result.hasMoreHistory {
                reachedCap = true
                break
            }
            oldestSeq = try XCTUnwrap(result.oldestSeq)
        }
        XCTAssertTrue(reachedCap, "Pagination must cleanly terminate at memory cap without spinning")

        // Verify projected feed rows have 100% unique IDs
        let projected = LiveGoatCoreClientProjections.projectThreadPage(json: lastMergedJSON, activeMarkdownOverride: nil)
        let feed = try XCTUnwrap(
            LiveGoatCoreClientFeedProjection.projectFeedSource(
                json: lastMergedJSON,
                messages: projected.messages,
                isStreamingActive: false
            )
        )
        let feedState = ThreadFeedState()
        let rows = feedState.rows(for: ThreadFeedSourceResolver.resolve(feed: feed, messages: projected.messages, isStreamingActive: false))
        XCTAssertEqual(rows.count, Set(rows.map(\.id)).count, "ForEach(rows) must never receive duplicate row IDs")

        // Explicit duplicate row ID guard
        let dupMsg = ThreadMessageItem(id: "dup-1", role: .assistant, authorLabel: "GOAT", body: "v1", timestampLabel: "", isStreaming: false)
        let dupRow = ThreadFeedRow.message(ThreadFeedMessageRow(
            message: ThreadFeedMessage(item: dupMsg, runID: nil, createdAt: Date()),
            showsAssistantMeta: false
        ))
        let deduped = ThreadFeedState.deduplicatedRows([dupRow, dupRow])
        XCTAssertEqual(deduped.count, 1)
    }

    func testInlineMarkdownAttributedStringCacheHitsAcrossRepeatedRenders() {
        ThreadInlineMarkdownRenderer.resetAttributedCacheForTesting()
        let light = GoatColorPalette.resolved(theme: .stock, for: .light)
        let dark = GoatColorPalette.resolved(theme: .stock, for: .dark)
        let sample = "**GOAT 2** `1.0.0 (3)` with [link](https://example.com) and _emphasis_"

        _ = ThreadInlineMarkdownRenderer.attributedString(for: sample, palette: light)
        let afterFirst = ThreadInlineMarkdownRenderer.attributedCacheStats()
        XCTAssertEqual(afterFirst.misses, 1)
        XCTAssertEqual(afterFirst.hits, 0)

        for _ in 0..<10 {
            _ = ThreadInlineMarkdownRenderer.attributedString(for: sample, palette: light)
        }
        let afterRepeated = ThreadInlineMarkdownRenderer.attributedCacheStats()
        XCTAssertEqual(afterRepeated.misses, 1, "Repeated scroll renders must hit AttributedString LRU cache")
        XCTAssertEqual(afterRepeated.hits, 10)

        // Theme switch (light -> dark) must miss cleanly and cache separately
        _ = ThreadInlineMarkdownRenderer.attributedString(for: sample, palette: dark)
        let afterDark = ThreadInlineMarkdownRenderer.attributedCacheStats()
        XCTAssertEqual(afterDark.misses, 2)
        XCTAssertEqual(afterDark.count, 2)
    }

    @MainActor
    func testThreadDetailViewModelMatchesLiveNotificationAndCoalescesRefresh() async throws {
        let (client, bridge, _) = try await Self.makeConnectedLiveClient()
        let scoped = HostScopedThreadID.format(environmentID: Self.envID, threadID: Self.threadID)
        final class CallCounter: @unchecked Sendable {
            private let lock = NSLock()
            var count = 0
            func inc() { lock.withLock { count += 1 } }
        }
        let rpcCount = CallCounter()
        bridge.rpcResponder = { method, _ in
            if method == "read_page" {
                rpcCount.inc()
                return (true, #"{"type":"page","threadId":"thr_tf3_main","hasMore":false,"lines":[]}"#, nil)
            }
            return (true, "{}", nil)
        }

        let vm = ThreadDetailViewModel(threadID: scoped, machineID: Self.envID, client: client)
        await vm.load()
        let initialCount = rpcCount.count

        XCTAssertTrue(vm.matchesLiveThreadNotification([
            "threadId": scoped,
            "rawThreadId": Self.threadID,
            "environmentId": Self.envID,
        ]))
        XCTAssertFalse(vm.matchesLiveThreadNotification([
            "threadId": "other-env::\(Self.threadID)",
            "rawThreadId": Self.threadID,
            "environmentId": "other-env",
        ]))

        // Rapid burst of 5 live notifications must coalesce cleanly instead of firing 5 RPCs.
        for _ in 0..<5 {
            vm.requestLiveRefresh(debounceMs: 30)
        }
        await vm.waitForLiveRefreshIdle()
        XCTAssertEqual(rpcCount.count, initialCount + 1, "Burst of live notifications must coalesce into 1 read_page")

        // Non-final visibleThreadDelta notification must append inline WITHOUT firing a read_page RPC,
        // and duplicate observers (GoatAppRootView + ThreadScreenFocusEffects) with the same revision must deduplicate.
        let beforeDeltaRPCs = rpcCount.count
        let deltaInfo: [AnyHashable: Any] = [
            "threadId": scoped,
            "rawThreadId": Self.threadID,
            "environmentId": Self.envID,
            "deltaItemId": "msg-stream-1",
            "deltaOffsetUtf16": UInt64(0),
            "deltaText": "Hello ",
            "deltaIsFinal": false,
            "deltaRevision": UInt64(42),
        ]
        vm.handleLiveThreadNotification(deltaInfo)
        vm.handleLiveThreadNotification(deltaInfo) // duplicate revision ignored
        await vm.waitForLiveRefreshIdle()
        XCTAssertEqual(rpcCount.count, beforeDeltaRPCs, "Non-final streaming delta must not trigger read_page RPC storm")
        XCTAssertEqual(vm.streamingTailMessageID, "streaming-tail", "Live delta must unify on streaming-tail ID to avoid mid-stream bubble splits")
        XCTAssertEqual(vm.streamingTailText, "Hello ", "Duplicate revision must not double-append delta text")

        // Overlapping / reconnect resync delta at offset 0 must replace cleanly (never "Hello Hello world")
        vm.handleLiveThreadNotification([
            "threadId": scoped,
            "rawThreadId": Self.threadID,
            "environmentId": Self.envID,
            "deltaItemId": "msg-stream-1",
            "deltaOffsetUtf16": UInt64(0),
            "deltaText": "Hello 🔥 ",
            "deltaIsFinal": false,
            "deltaRevision": UInt64(43),
        ])
        XCTAssertEqual(vm.streamingTailText, "Hello 🔥 ")

        // Partial overlap at UTF-16 offset 6 (before emoji) splices cleanly without corrupting surrogate pairs
        vm.handleLiveThreadNotification([
            "threadId": scoped,
            "rawThreadId": Self.threadID,
            "environmentId": Self.envID,
            "deltaItemId": "msg-stream-1",
            "deltaOffsetUtf16": UInt64(6),
            "deltaText": "world",
            "deltaIsFinal": false,
            "deltaRevision": UInt64(44),
        ])
        XCTAssertEqual(vm.streamingTailText, "Hello world")
        XCTAssertEqual(vm.messages.filter { $0.role == .assistant }.count, 1, "Mid-stream updates must keep exactly one assistant bubble")

        // Final delta finalizes the streaming tail and schedules one authoritative read_page refresh.
        vm.handleLiveThreadNotification([
            "threadId": scoped,
            "rawThreadId": Self.threadID,
            "environmentId": Self.envID,
            "deltaItemId": "msg-stream-1",
            "deltaOffsetUtf16": UInt64(11),
            "deltaText": "!",
            "deltaIsFinal": true,
            "deltaRevision": UInt64(45),
        ])
        await vm.waitForLiveRefreshIdle()
        XCTAssertEqual(rpcCount.count, beforeDeltaRPCs + 1, "Final streaming delta must trigger authoritative read_page")
        XCTAssertNil(vm.streamingTailMessageID, "Final streaming delta must clear streaming tail")
    }

    func testActiveMarkdownScopeIsolatesThreadsAndClearsOnRunFinishedAndItemCompleted() {
        let envA = "env-a"
        let thrA = "thr-a"
        let thrB = "thr-b"

        // 1. text_append sets active scope to (envA, thrA)
        let s1 = UniFFINativeClientBridge.resolveActiveMarkdownScopeTransition(
            current: nil,
            environmentID: envA,
            rawJSON: #"{"type":"text_append","threadId":"thr-a","itemId":"m1","text":"partial"}"#
        )
        XCTAssertEqual(s1, .init(environmentID: envA, threadID: thrA))

        // 2. run.finished for a DIFFERENT thread does NOT clear (envA, thrA)
        let s2 = UniFFINativeClientBridge.resolveActiveMarkdownScopeTransition(
            current: s1,
            environmentID: envA,
            rawJSON: #"{"type":"thread_event","threadId":"thr-b","line":{"type":"run.finished","runId":"r1"}}"#
        )
        XCTAssertEqual(s2, .init(environmentID: envA, threadID: thrA))
        XCTAssertNotEqual(s2?.threadID, thrB)

        // 3. item.completed(assistant_message) for (envA, thrA) clears active scope
        let s3 = UniFFINativeClientBridge.resolveActiveMarkdownScopeTransition(
            current: s2,
            environmentID: envA,
            rawJSON: #"{"type":"thread_event","threadId":"thr-a","line":{"type":"item.completed","item":{"type":"assistant_message","text":"done"}}}"#
        )
        XCTAssertNil(s3)

        // 4. run.finished for (envA, thrA) also clears active scope
        let s4 = UniFFINativeClientBridge.resolveActiveMarkdownScopeTransition(
            current: s1,
            environmentID: envA,
            rawJSON: #"{"type":"thread_event","threadId":"thr-a","line":{"type":"run.finished","runId":"r1","outcome":"completed"}}"#
        )
        XCTAssertNil(s4)

        // 5. Non-assistant streamKind (`reasoning`, `command_output`) must never claim activeMarkdownScope
        //    and must be flagged by resolveNonAssistantStreamUpdate so VisibleThreadDelta filters them out.
        let reasoningScope = UniFFINativeClientBridge.resolveActiveMarkdownScopeTransition(
            current: nil,
            environmentID: envA,
            rawJSON: #"{"type":"text_append","threadId":"thr-a","itemId":"r-1","streamKind":"reasoning","text":"thinking..."}"#
        )
        XCTAssertNil(reasoningScope, "reasoning streamKind must not claim activeMarkdownScope")
        let reasoningFilter = UniFFINativeClientBridge.resolveNonAssistantStreamUpdate(
            environmentID: envA,
            rawJSON: #"{"type":"text_append","threadId":"thr-a","itemId":"r-1","streamKind":"reasoning","text":"thinking..."}"#
        )
        XCTAssertEqual(reasoningFilter.insertKey, "\(envA)::\(thrA)::r-1")

        let assistantFilter = UniFFINativeClientBridge.resolveNonAssistantStreamUpdate(
            environmentID: envA,
            rawJSON: #"{"type":"text_append","threadId":"thr-a","itemId":"m-1","streamKind":"assistant_text","text":"hi"}"#
        )
        XCTAssertNil(assistantFilter.insertKey)
        XCTAssertEqual(assistantFilter.removeKey, "\(envA)::\(thrA)::m-1")

        // Raw `text_append` in LiveGoatCoreClientFrames must NOT emit onThreadChanged (prevents 100ms read_page storm).
        final class AtomicCounter: @unchecked Sendable {
            private let lock = NSLock()
            var value = 0
            func inc() { lock.withLock { value += 1 } }
        }
        let frames = LiveGoatCoreClientFrames()
        let frameThreadChanges = AtomicCounter()
        frames.onThreadChanged = { _, _ in frameThreadChanges.inc() }
        frames.handleInboundFrame(
            environmentID: envA,
            socketID: "sock-1",
            rawJSON: #"{"type":"text_append","threadId":"thr-a","itemId":"m-1","offset":0,"text":"token"}"#,
            machineNameLookup: { $0 }
        )
        XCTAssertEqual(frameThreadChanges.value, 0, "Raw text_append must not fire structural onThreadChanged read_page refresh")

        // 6. Markdown preserves bold weight on links & inline code without leaking raw `**`
        let spans = InlineMarkdownParser.parse("[**bold link**](https://example.com), **[outer bold](https://example.org)**, and **이번 `1.0.0`**")
        XCTAssertTrue(spans.contains(.boldLink(label: "bold link", urlString: "https://example.com")))
        XCTAssertTrue(spans.contains(.boldLink(label: "outer bold", urlString: "https://example.org")))
        XCTAssertTrue(spans.contains(.bold("이번 ")))
        XCTAssertTrue(spans.contains(.inlineCode("1.0.0")))
    }

    @MainActor
    func testFindRevealTrackerHandlesRepeatedSameRowAndDeceleratingReveals() {
        let tracker = ThreadFeedScrollTracker()
        tracker.userScrolling = true
        XCTAssertTrue(tracker.consumeFindReveal(1), "First find reveal must be consumed even while scrolling/decelerating")
        XCTAssertFalse(tracker.consumeFindReveal(1), "Duplicate consumption of same reveal count must be suppressed")
        XCTAssertTrue(tracker.consumeFindReveal(2), "Re-revealing same scrolledRowID with incremented findReveals must scroll again")
    }

    @MainActor
    func testReconnectResubscribesFleetRelayedRemoteFocusedThreadWithMachineRef() async throws {
        let (client, bridge, socket1) = try await Self.makeConnectedLiveClient()
        bridge.rpcResponder = { _, _ in (true, "{}", nil) }
        let peerNodeID = "peer-mac-studio"
        let remoteThreadID = "thr_remote_42"

        // Seed fleet-relayed card (`HostFrame::CardChanged` puts `id` and `machine` inside `card`)
        bridge.emitInboundFrame(
            environmentID: Self.envID,
            socketID: socket1,
            rawJSON: """
            {
              "type": "card_changed",
              "card": {
                "id": "\(remoteThreadID)",
                "machine": { "nodeId": "\(peerNodeID)", "name": "Mac Studio" },
                "title": "Remote Thread",
                "status": "running",
                "updatedAt": "2026-12-20T08:15:00Z"
              }
            }
            """
        )
        await client.waitForDrainIdle()

        // Focus the fleet-relayed remote thread (stores peerNodeID in focusedThreadSurface)
        client.focusThreadSurface(
            threadID: HostScopedThreadID.format(environmentID: peerNodeID, threadID: remoteThreadID),
            machineID: peerNodeID
        )
        let remoteSubCountBeforeReconnect = bridge.subscribedTopics.filter {
            $0.environmentID == Self.envID
                && $0.topic == "subscribe_thread"
                && ($0.paramsJSON?.contains(remoteThreadID) == true)
                && ($0.paramsJSON?.contains(peerNodeID) == true)
        }.count

        // Drop hub socket and reconnect
        bridge.triggerWake(with: NativeChangeBatch(
            changes: [.socketStateChanged(environmentID: Self.envID, socketID: socket1, state: "closed", detail: "network-drop")],
            hasMore: false
        ))
        await client.waitForDrainIdle()

        client.handleSceneDidBecomeActive()
        await client.waitForDrainIdle()
        let reconnectDeadline = Date().addingTimeInterval(2.0)
        while bridge.openedSockets.last?.socketID == socket1 && Date() < reconnectDeadline {
            await Task.yield()
        }
        let socket2 = try XCTUnwrap(bridge.openedSockets.last?.socketID)
        XCTAssertNotEqual(socket2, socket1)

        bridge.emitInboundFrame(
            environmentID: Self.envID,
            socketID: socket2,
            rawJSON: #"{"type":"phone_hello","scopes":["orchestration:read","orchestration:operate","filesystem:read"]}"#
        )
        await client.waitForDrainIdle()

        let remoteSubCountAfterReconnect = bridge.subscribedTopics.filter {
            $0.environmentID == Self.envID
                && $0.topic == "subscribe_thread"
                && ($0.paramsJSON?.contains(remoteThreadID) == true)
                && ($0.paramsJSON?.contains(peerNodeID) == true)
        }.count
        XCTAssertGreaterThan(
            remoteSubCountAfterReconnect,
            remoteSubCountBeforeReconnect,
            "Reconnecting hub socket MUST re-subscribe focused fleet-relayed remote thread with machine.nodeId"
        )
    }
}

private final class NoopBackgroundTaskRunner: SuspensionBackgroundTaskRunner, @unchecked Sendable {
    func begin(name: String, expiration: @escaping @Sendable () -> Void) -> Int? { 1 }
    func end(_ taskID: Int) {}
}
