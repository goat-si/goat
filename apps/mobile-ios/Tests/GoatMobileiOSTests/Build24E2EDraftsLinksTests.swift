import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// Build 24 lane L4: deep links, send, drafts and New Task (E2E-05, E2E-07, E2E-14, E2E-18, E2E-19, E2E-28, UX-04).
@MainActor
final class Build24E2EDraftsLinksTests: XCTestCase {
    private nonisolated static let active = "env-b24-active", owner = "env-b24-owner"
    private let directory = FileManager.default.temporaryDirectory
        .appendingPathComponent("b24-l4-\(UUID().uuidString)", isDirectory: true)

    override func setUpWithError() throws {
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
    }

    override func tearDownWithError() throws {
        let journal = originalJournal
        UploadingSendJournal.current.withLock { $0 = journal }
        try? FileManager.default.removeItem(at: directory)
    }

    private let originalJournal = UploadingSendJournal.shared

    /// What a new run of the app does: it reads what earlier runs left in the same folder.
    private func startJournal() {
        let folder = directory.appendingPathComponent("composer-drafts", isDirectory: true)
        UploadingSendJournal.current.withLock { $0 = UploadingSendJournal(directory: folder) }
    }

    private func savedUploads() -> [String] {
        ["uploading", "attachments"].flatMap {
            (try? FileManager.default.contentsOfDirectory(atPath: directory.appendingPathComponent("composer-drafts/\($0)").path)) ?? []
        }
    }

    // MARK: - Two connected machines

    private func machine(_ environmentID: String) -> PersistedPairedMachineRecord {
        PersistedPairedMachineRecord(
            environmentID: environmentID, nodeID: "node-\(environmentID)", displayName: environmentID,
            remoteNoisePubB64: Data(repeating: 0x42, count: 32).base64EncodedString(),
            relays: ["https://relay.example.test"], direct: [], hostAddress: "", routeKindRaw: "pen_relay"
        )
    }

    /// Two paired machines, both connected unless named otherwise. `active` is the one the app shows.
    private func makeClient(connected: [String] = [active, owner]) -> (client: LiveGoatCoreClient, bridge: FakeNativeClientBridge) {
        let bridge = FakeNativeClientBridge()
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        store.savePairedMachines([machine(Self.active), machine(Self.owner)])
        store.saveActiveMachineID(Self.active)
        bridge.openSocketHandler = { _, _, _ in nil }
        let client = LiveGoatCoreClient(bridge: bridge, machineStore: store, enableNetworkMonitor: false)
        client.lock.withLock {
            client.activeMachineID = Self.active
            for id in connected { client.socketIDByEnv[id] = "sock-\(id)"; client.connectionStatusByEnv[id] = .online }
        }
        bridge.rpcResponder = { method, _ in
            switch method {
            case "send_input": (true, #"{"inputId":"in-1"}"#, nil)
            case "read_page": (true, #"{"type":"page","hasMore":false,"lines":[]}"#, nil)
            case "fork_thread": (true, #"{"threadId":"thr-forked"}"#, nil)
            case "create_attachment_upload_url":
                (true, #"{"attachmentUpload":{"attachmentId":"att-1","relativeUrl":"/api/attachments/upload/tok_1","expiresAt":9999999999999}}"#, nil)
            default: (true, "{}", nil)
            }
        }
        return (client, bridge)
    }

    /// The thread screen of a deep link: a plain thread ID and the machine the link names.
    private func openFromLink(_ client: LiveGoatCoreClient, thread: String = "thr-link", store: ComposerDraftStore? = nil) async -> ThreadDetailViewModel {
        let vm = ThreadDetailViewModel(threadID: thread, machineID: Self.owner, client: client, draftStore: store)
        await vm.load()
        XCTAssertTrue(vm.isDetailLoaded, "\(vm.loadState)")
        return vm
    }

    private func machines(asked method: String, _ bridge: FakeNativeClientBridge) -> [String] {
        bridge.recordedRPCs.filter { $0.method == method }.map(\.environmentID)
    }

    func testSendFromADeepLinkGoesToTheThreadsOwnMachine() async {
        let (client, bridge) = makeClient()
        let vm = await openFromLink(client)
        vm.draftText = "Hello"
        let sent = await vm.sendDraft()
        XCTAssertTrue(sent, vm.sendErrorMessage ?? "")
        XCTAssertEqual(machines(asked: "send_input", bridge), [Self.owner])
    }

    func testStopFromADeepLinkGoesToTheThreadsOwnMachine() async {
        let (client, bridge) = makeClient()
        let vm = await openFromLink(client)
        await vm.stopActiveRun()
        XCTAssertEqual(machines(asked: "stop_thread", bridge), [Self.owner])
        XCTAssertNil(vm.sendErrorMessage)
    }

    func testAMessageWrittenOfflineFromADeepLinkWaitsForTheThreadsOwnMachine() async {
        let (client, bridge) = makeClient(connected: [Self.active])
        let vm = await openFromLink(client)
        XCTAssertTrue(vm.isMachineOffline)
        vm.draftText = "Later"
        let queued = await vm.sendDraft()
        XCTAssertTrue(queued, vm.sendErrorMessage ?? "")
        XCTAssertEqual(bridge.outboxEntries.map(\.environmentID), [Self.owner])
        XCTAssertTrue(machines(asked: "send_input", bridge).isEmpty)
    }

    // MARK: - Cold goat2://new

    private func makeFlow(_ client: any GoatCoreClientProtocol, handoff: IncomingShareAttachmentHandoff = IncomingShareAttachmentHandoff(directory: nil)) -> NewTaskFlowStore {
        NewTaskFlowStore(
            client: client,
            store: NewTaskDraftStore(fileURL: directory.appendingPathComponent("drafts/drafts.json"), scheduler: { _, work in work() }),
            shareHandoff: handoff
        )
    }

    private func connect(_ id: String, _ client: LiveGoatCoreClient) {
        client.lock.withLock { client.socketIDByEnv[id] = "sock-\(id)"; client.connectionStatusByEnv[id] = .online }
    }

    private func deliverProjects(_ projects: String, from id: String, to client: LiveGoatCoreClient) {
        client.frames.catalog.updateProjects(from: LiveGoatCoreClientProjections.parseJSONObject(#"{"projects":\#(projects)}"#) ?? [:], environmentID: id)
    }

    private static let goatProject = #"[{"id":"proj-goat","title":"goat","workspaceRoot":"/w/goat","repositoryIdentity":{"canonicalKey":"github.com/goat-si/goat"}}]"#

    func testAColdLinkWaitsForTheFirstDialAndTheProjectList() async {
        let (client, _) = makeClient(connected: [])
        let flow = makeFlow(client)
        var opened: [GoatRoute] = []
        flow.openRoute = { opened.append($0) }
        await flow.loadContext()
        flow.receivePromptLink(PromptLinksResolver.parseNewThreadLink(query: "prompt=Fix%20it&repo=goat-si/goat"))
        XCTAssertNil(flow.alert, "no machine was dialed yet")
        XCTAssertTrue(opened.isEmpty)

        connect(Self.active, client)
        client.lock.withLock { client.connectionStatusByEnv[Self.owner] = .offline }
        await flow.refreshContext()
        XCTAssertNil(flow.alert, "the machine answered, its projects did not arrive yet")
        XCTAssertTrue(opened.isEmpty)

        deliverProjects(Self.goatProject, from: Self.active, to: client)
        await flow.refreshContext()
        XCTAssertNil(flow.alert)
        guard case .thread(.draft(let draft))? = opened.last else { return XCTFail("expected a draft, got \(opened)") }
        XCTAssertEqual(draft.projectId, "proj-goat")
        XCTAssertEqual(draft.environmentId, Self.active)
        XCTAssertNil(flow.pendingPromptLink)
    }

    func testALinkDoesNotWaitForeverForAMachineThatSendsNoProjects() async {
        let (client, _) = makeClient(connected: [Self.active])
        let flow = makeFlow(client)
        flow.promptLinkWaitLimit = .milliseconds(200)
        flow.promptLinkWaitInterval = .milliseconds(20)
        await flow.loadContext()
        flow.receivePromptLink(PromptLinksResolver.parseNewThreadLink(query: "prompt=Hi&repo=goat-si/goat"))
        XCTAssertNil(flow.alert)
        guard await waitUntilPolled("the link opens with what is known", { flow.alert != nil }) else { return }
        XCTAssertEqual(flow.alert?.title, "You don't have goat-si/goat")
        XCTAssertNil(flow.pendingPromptLink)
    }

    // MARK: - Queued New Task

    private func queued(_ message: String, _ bridge: FakeNativeClientBridge) throws -> [String: Any] {
        let record = try XCTUnwrap(bridge.outboxEntries.first { $0.entryID == "new-thread-\(message)" })
        return try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(record.payloadJSON))
    }

    // MARK: - Review comments

    private func reviewComment(_ text: String) -> String {
        "<review_comment sectionId=\"s\" sectionTitle=\"t\" filePath=\"a.swift\" startIndex=\"0\" endIndex=\"0\" rangeLabel=\"L1\">\n\(text)\n```diff\n@@ -1 +1 @@\n+let a = 1\n```\n</review_comment>"
    }

    private func forgetLiveDraft(_ thread: String) {
        for id in [thread, "\(Self.owner)::\(thread)"] {
            ComposerDraftStore.live.setDraft("", attachments: [], for: ComposerDraftStore.key(environmentID: Self.owner, threadID: id))
        }
        ComposerDraftStore.live.flush()
    }

    func testAReviewCommentReachesTheOpenThreadsDraft() async throws {
        let (client, _) = makeClient()
        for scoped in [true, false] {
            let raw = "thr-review-\(UUID().uuidString)"
            defer { forgetLiveDraft(raw) }
            let vm = ThreadDetailViewModel(
                threadID: scoped ? "\(Self.owner)::\(raw)" : raw, machineID: Self.owner, client: client, draftStore: .live
            )
            vm.draftText = "Please look:"
            let comment = reviewComment("Rename this \(raw)")
            try await client.appendReviewCommentDraft(thread: GoatThreadRef(environmentId: Self.owner, threadId: raw), formattedComment: comment)
            guard await waitUntilPolled("the comment shows in the open draft (scoped \(scoped))", timeout: .seconds(2), {
                vm.draftText == "Please look:\n\n\(comment)"
            }) else { continue }
            vm.draftText += " thanks"
            let saved = ThreadReviewSavedComments.load(for: GoatThreadRef(environmentId: Self.owner, threadId: raw))
            XCTAssertEqual(saved.count, 1, "typing on keeps the comment (scoped \(scoped))")
        }
    }

    func testACommentAddedWhileTypingOrEditingAQueuedMessageIsKept() async throws {
        let (client, _) = makeClient()
        let raw = "thr-review-\(UUID().uuidString)", ref = GoatThreadRef(environmentId: Self.owner, threadId: raw)
        defer { forgetLiveDraft(raw) }
        let vm = ThreadDetailViewModel(threadID: raw, machineID: Self.owner, client: client, draftStore: .live)
        vm.draftText = "One"
        let first = reviewComment("First \(raw)"), second = reviewComment("Second \(raw)")
        // A key is pressed after the comment was written and before the open thread heard of it.
        ComposerDraftStore.live.setDraft("One\n\n\(first)", attachments: [], for: vm.draftKey, pruneUnlisted: false)
        ComposerDraftStore.live.postDraftChange(for: vm.draftKey)
        vm.draftText = "One two"
        guard await waitUntilPolled("the comment follows what was typed", { vm.draftText == "One two\n\n\(first)" }) else { return }

        vm.beginEditingQueuedMessage(OutboxMessageEntry(id: "outbox-1", threadID: raw, text: "Queued", attachments: [], createdAt: Date()))
        try await client.appendReviewCommentDraft(thread: ref, formattedComment: second)
        guard await waitUntilPolled("the comment waits with the draft", { vm.stashedDraftBeforeQueuedEdit?.contains(second) == true }) else { return }
        XCTAssertEqual(vm.draftText, "Queued", "the message being edited stays as it is")
        vm.cancelEditingQueuedMessage()
        XCTAssertEqual(vm.draftText, "One two\n\n\(first)\n\n\(second)")

        // The edit is changed and then given up: its text stays in the composer, and so do the comments.
        vm.beginEditingQueuedMessage(OutboxMessageEntry(id: "outbox-2", threadID: raw, text: "Queued", attachments: [], createdAt: Date()))
        vm.draftText = "Queued, changed"
        vm.cancelEditingQueuedMessage()
        XCTAssertEqual(vm.draftText, "Queued, changed\n\n\(first)\n\n\(second)")
    }

    /// /compact runs before the message: the saved draft holds the message until then, and only the comment comes back.
    func testACommentAddedWhileCompactingBringsOnlyItselfBack() async throws {
        let (client, _) = makeClient()
        let raw = "thr-review-\(UUID().uuidString)", ref = GoatThreadRef(environmentId: Self.owner, threadId: raw)
        defer { forgetLiveDraft(raw) }
        let vm = ThreadDetailViewModel(threadID: raw, machineID: Self.owner, client: client, draftStore: .live)
        let old = reviewComment("Old \(raw)"), new = reviewComment("New \(raw)")
        vm.draftText = "Ship it\n\n\(old)"
        vm.stagedAttachments = [try photo()]
        vm.clearDraft(keepingSavedCopy: true)
        XCTAssertEqual(ComposerDraftStore.live.draft(for: vm.draftKey)?.text, "Ship it\n\n\(old)", "a restart finds the message")
        try await client.appendReviewCommentDraft(thread: ref, formattedComment: new)
        guard await waitUntilPolled("the comment arrives", { !vm.draftText.isEmpty }) else { return }
        XCTAssertEqual(vm.draftText, new)
        XCTAssertTrue(vm.stagedAttachments.isEmpty)
        vm.releaseHeldDraft()
        XCTAssertEqual(ComposerDraftStore.live.draft(for: vm.draftKey)?.text, new)
    }

    func testDraftsSavedUnderAPlainThreadIDAreFoundAgain() throws {
        let file = directory.appendingPathComponent("composer-drafts/drafts.json")
        try FileManager.default.createDirectory(at: file.deletingLastPathComponent(), withIntermediateDirectories: true)
        try Data(#"""
        {"version":1,"drafts":{
          "env-1::thr-1":{"text":"plain, newer","attachments":[],"updatedAt":"2026-12-22T10:00:00Z"},
          "env-1::env-1::thr-1":{"text":"scoped, older","attachments":[],"updatedAt":"2026-12-22T09:00:00Z"},
          "env-1::thr-2":{"text":"only plain","attachments":[],"updatedAt":"2026-12-22T09:00:00Z"},
          "default::thr-3":{"text":"no machine","attachments":[],"updatedAt":"2026-12-22T09:00:00Z"}
        }}
        """#.utf8).write(to: file)
        let store = ComposerDraftStore(fileURL: file, scheduler: { _, work in work() })
        XCTAssertFalse(store.hydrationFailed)
        func text(_ environment: String?, _ thread: String) -> String? {
            store.draft(for: ComposerDraftStore.key(environmentID: environment, threadID: thread))?.text
        }
        XCTAssertEqual(text("env-1", "thr-1"), "plain, newer\n\nscoped, older", "nothing that was written is dropped")
        XCTAssertEqual(text("env-1", "env-1::thr-1"), text("env-1", "thr-1"), "one draft per thread")
        XCTAssertEqual(text("env-1", "thr-2"), "only plain")
        XCTAssertEqual(text(nil, "thr-3"), "no machine")
        XCTAssertTrue(ComposerDraftStore.key(environmentID: "env-1", threadID: "thr-1").hasPrefix("env-1::"))
    }

    // MARK: - Killed while uploading

    private func photo() throws -> ComposerAttachmentItem {
        let url = directory.appendingPathComponent("photo.png")
        try Data([0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x01]).write(to: url)
        return ComposerAttachmentItem(id: "photo-1", fileName: "photo.png", mimeType: "image/png", sizeLabel: "10 B", localURI: url.absoluteString)
    }

    func testAMessageSurvivesTheAppBeingKilledDuringItsUpload() async throws {
        let thread = "thr-kill-\(UUID().uuidString)"
        startJournal()
        let (client, bridge) = makeClient()
        let uploading = expectation(description: "upload started"), release = DispatchSemaphore(value: 0)
        bridge.penHttpUploadHandler = { _ in
            uploading.fulfill()
            _ = release.wait(timeout: .now() + 20)
            return PenHttpUploadResponse(status: 200, body: #"{"type":"image","id":"att-1","name":"photo.png","mimeType":"image/png","sizeBytes":10}"#)
        }
        let item = try photo()
        let send = Task.detached {
            try await client.dispatchMessage(
                threadID: "\(Self.owner)::\(thread)", text: "See this photo", attachments: [item], configuration: nil, dispatchMode: .steer
            )
        }
        await fulfillment(of: [uploading], timeout: 10)

        // The app starts again: a new client over the same storage, offline at first. The picked file is gone by then.
        try FileManager.default.removeItem(at: XCTUnwrap(URL(string: item.localURI)))
        startJournal()
        let (relaunched, after) = makeClient(connected: [])
        _ = try await relaunched.loadNewTaskContext()
        _ = try await relaunched.loadNewTaskContext()
        let kept = after.outboxEntries.filter { $0.scopeID == thread }
        XCTAssertEqual(kept.count, 1, "the message waits in the outbox")
        if let record = kept.first {
            XCTAssertEqual(record.environmentID, Self.owner)
            let payload = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(record.payloadJSON))
            XCTAssertEqual(payload["text"] as? String, "See this photo")
            let file = LiveGoatCoreClientProjections.decodeOutboxAttachments(payload["attachments"]).first
            XCTAssertEqual(file?.fileName, "photo.png")
            let url = try XCTUnwrap(file.flatMap { URL(string: $0.localURI) })
            XCTAssertEqual(try Data(contentsOf: url).count, 10, "the photo is kept too")
            XCTAssertFalse(record.clientRequestID.isEmpty)
            // The machine connects: the outbox uploads the kept copy and sends the message.
            after.penHttpUploadHandler = { _ in
                PenHttpUploadResponse(status: 200, body: #"{"type":"image","id":"att-1","name":"photo.png","mimeType":"image/png","sizeBytes":10}"#)
            }
            connect(Self.owner, relaunched)
            await relaunched.drainPendingOutbox(environmentID: Self.owner)
            let sent = after.recordedRPCs.filter { $0.method == "send_input" }
            XCTAssertEqual(sent.map(\.clientRequestID), [record.clientRequestID], "the request ID stays, so the host takes it once")
        }
        release.signal()
        _ = try? await send.value
    }

    func testASendThatEndsLeavesNothingBehind() async throws {
        startJournal()
        let (client, bridge) = makeClient()
        for status in [200, 500] {
            bridge.penHttpUploadHandler = { _ in
                PenHttpUploadResponse(status: status, body: #"{"type":"image","id":"att-1","name":"photo.png","mimeType":"image/png","sizeBytes":10}"#)
            }
            let sent = try? await client.dispatchMessage(
                threadID: "\(Self.owner)::thr", text: "See this", attachments: [photo()], configuration: nil, dispatchMode: .auto
            )
            XCTAssertEqual(sent != nil, status == 200)
            XCTAssertEqual(savedUploads(), [], "HTTP \(status)")
        }
        startJournal()
        let (relaunched, after) = makeClient(connected: [])
        _ = try await relaunched.loadNewTaskContext()
        XCTAssertTrue(after.outboxEntries.isEmpty, "a failed send went back to the composer, so it is not sent on its own")
    }

    func testAMessageForAMachineThatIsNotPairedWaits() throws {
        let folder = directory.appendingPathComponent("composer-drafts", isDirectory: true)
        try UploadingSendJournal(directory: folder).begin(
            entryID: "outbox-1", clientRequestID: "req-1", environmentID: "env-unpaired", scopeID: "thr", payload: ["text": "Hi"], attachments: [photo()]
        )
        startJournal()
        let (client, bridge) = makeClient(connected: [])
        client.recoverInterruptedUploads()
        XCTAssertTrue(bridge.outboxEntries.isEmpty)
        XCTAssertEqual(savedUploads(), ["outbox-1.json", "uploading-outbox-1"])
    }

    func testOnlyOldCopiesThatNothingNamesAreDeleted() throws {
        let folder = directory.appendingPathComponent("composer-drafts", isDirectory: true)
        let attachments = folder.appendingPathComponent("attachments", isDirectory: true)
        for name in ["uploading-old", "uploading-queued", "env%2D1"] {
            try FileManager.default.createDirectory(at: attachments.appendingPathComponent(name), withIntermediateDirectories: true)
        }
        let soon = Date().addingTimeInterval(60), later = Date().addingTimeInterval(8 * 24 * 60 * 60)
        let queued = ["{\"localURI\":\"file:///x/attachments/uploading-queued/0/a.png\"}"]
        UploadingSendJournal(directory: folder).sweep(now: soon) { queued }
        XCTAssertEqual(savedUploads().count, 3, "recent copies stay")
        UploadingSendJournal(directory: folder).sweep(now: later) { nil }
        XCTAssertEqual(savedUploads().count, 3, "nothing is deleted when the outbox could not be read")
        UploadingSendJournal(directory: folder).sweep(now: later) { queued }
        XCTAssertEqual(savedUploads().sorted(), ["env%2D1", "uploading-queued"])
    }
}
