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

    func testOtherActionsFromADeepLinkGoToTheThreadsOwnMachine() async {
        let (client, bridge) = makeClient()
        let vm = await openFromLink(client)
        await vm.resumeThread()
        _ = await vm.forkThread()
        _ = await vm.reorderQueuedMessages(inputIDs: ["in-1", "in-2"])
        await vm.perform(.retryProvider)
        for method in ["resume_queue", "fork_thread", "reorder_queued", "retry_thread"] {
            XCTAssertEqual(machines(asked: method, bridge), [Self.owner], method)
        }
        XCTAssertFalse(bridge.recordedRPCs.contains { $0.environmentID == Self.active }, "nothing may reach the machine on screen")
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

    func testAnOfflineMachineDoesNotHoldALink() async {
        let (client, _) = makeClient(connected: [Self.active])
        client.lock.withLock { client.connectionStatusByEnv[Self.owner] = .offline }
        deliverProjects("[]", from: Self.active, to: client)
        let flow = makeFlow(client)
        await flow.loadContext()
        flow.receivePromptLink(PromptLinksResolver.parseNewThreadLink(query: "prompt=Hi&repo=goat-si/goat"))
        XCTAssertEqual(flow.alert?.title, "You don't have goat-si/goat")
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

    func testALinkOpensOnItsOwnOnceTheProjectsArrive() async {
        let (client, _) = makeClient(connected: [Self.active])
        let flow = makeFlow(client)
        flow.promptLinkWaitInterval = .milliseconds(20)
        var opened: [GoatRoute] = []
        flow.openRoute = { opened.append($0) }
        await flow.loadContext()
        flow.receivePromptLink(PromptLinksResolver.parseNewThreadLink(query: "prompt=Hi&repo=goat-si/goat"))
        deliverProjects(Self.goatProject, from: Self.active, to: client)
        guard await waitUntilPolled("the draft opens", { !opened.isEmpty }) else { return }
        XCTAssertNil(flow.alert)
    }

    // MARK: - Start from remote

    func testStartFromRemoteIsSentWhetherItIsOnOrOff() async throws {
        let (client, bridge) = makeClient(connected: [])
        for isOn in [true, false] {
            var request = newTask("Go", message: "remote-\(isOn)")
            request.workspace = NewTaskWorkspaceSelection(mode: .worktree, branch: NewTaskBranchRef(name: "main"), startFromOrigin: isOn)
            _ = try await client.enqueueNewThread(request)
            let strategy = try XCTUnwrap(try queued("remote-\(isOn)", bridge)["workspaceStrategy"] as? [String: Any])
            XCTAssertEqual(strategy["startFromOrigin"] as? Bool, isOn, "the host reads a missing value as on")
            XCTAssertEqual(strategy["baseRef"] as? String, "main")
        }
    }

    func testANewWorktreeTakesTheMachinesOwnSetting() async {
        let flow = makeFlow(PreviewGoatCoreClient())
        await flow.loadContext()
        let model = NewTaskDraftModelCache(flow: flow).model(for: GoatThreadDraft(
            requestId: "remote", environmentId: "mac-studio", projectId: "proj-goat", defaultMachine: false, extras: [:]
        ))
        let cache = ServerControlsConfirmedCache.shared, before = cache.get("mac-studio")
        defer { if let before { cache.set(before, for: "mac-studio") } else { cache.clear("mac-studio") } }
        cache.clear("mac-studio")
        model.toggleWorkspaceMode()
        XCTAssertEqual(model.workspace.mode, .worktree)
        XCTAssertTrue(model.workspace.startFromOrigin, "on unless the machine says otherwise")
        model.toggleWorkspaceMode()
        cache.set(ServerControlsSettings(newWorktreesStartFromOrigin: false), for: "mac-studio")
        model.toggleWorkspaceMode()
        XCTAssertFalse(model.workspace.startFromOrigin)
    }

    // MARK: - Queued New Task

    private nonisolated static let app = "[Safari](goat-context://v1/app/com.apple.Safari)"

    private func newTask(_ text: String, message: String) -> NewTaskEnqueueRequest {
        NewTaskEnqueueRequest(
            threadId: "thr-\(message)", commandId: "cmd-\(message)", messageId: message, createdAt: Date(),
            environmentId: Self.owner, projectId: "proj-1", cwd: nil, workspace: NewTaskWorkspaceSelection(mode: .local),
            currentCheckoutBranch: nil, configuration: ComposerConfiguration(modelID: "default"), text: text, attachments: []
        )
    }

    private func queued(_ message: String, _ bridge: FakeNativeClientBridge) throws -> [String: Any] {
        let record = try XCTUnwrap(bridge.outboxEntries.first { $0.entryID == "new-thread-\(message)" })
        return try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(record.payloadJSON))
    }

    func testEditingAQueuedNewTaskNamesItAfterTheNewText() async throws {
        let (client, bridge) = makeClient(connected: [])
        _ = try await client.enqueueNewThread(newTask("Fix the login page", message: "edited"))
        _ = try await client.enqueueNewThread(newTask("Write release notes in \(Self.app)", message: "direct"))
        XCTAssertEqual(try queued("edited", bridge)["title"] as? String, "Fix the login page")
        _ = try await client.editQueuedMessage(
            threadID: "\(Self.owner)::thr-edited", entryID: "new-thread-edited", newText: "Write release notes in \(Self.app)"
        )
        let edited = try queued("edited", bridge), direct = try queued("direct", bridge)
        XCTAssertEqual(edited["text"] as? String, direct["text"] as? String)
        XCTAssertEqual(edited["title"] as? String, "Write release notes in Safari")
        XCTAssertEqual(edited["title"] as? String, direct["title"] as? String)
    }

    func testAnAppInANewTaskReadsAsAMention() {
        let sent = ComposerContextWireSerializer.prepareForSend(text: "Open \(Self.app) now")
        XCTAssertEqual(sent.contextRecords.count, 1)
        XCTAssertFalse(sent.text.contains("ref="), sent.text)
        let threadLink = "[Safari](goat-context://v1/capability/\(ComposerContextSerializer.appContextID(forAppID: "com.apple.Safari") ?? ""))"
        XCTAssertEqual(sent.text, ComposerContextSerializer.prepareForSend(text: "Open \(threadLink) now").text, "both composers write an app the same way")
        XCTAssertEqual(ThreadUserMessageText.draft(sent.text), "Open \(threadLink) now", "an edit gets the reference back")
        XCTAssertEqual(ComposerContextWireSerializer.prepareForSend(text: "Open \(threadLink) now"), sent)
        XCTAssertEqual(sent.contextRecords.first?["appBundleId"] as? String, "com.apple.Safari")
        XCTAssertEqual(ThreadUserMessageText.display(sent.text), "Open @Safari now")
        XCTAssertEqual(ThreadUserMessageText.plain(sent.text), "Open @Safari now")
        XCTAssertEqual(PreviewGoatCoreClient.unsentThreadTitle(text: sent.text, attachmentCount: 0), "Open @Safari now")

        // Messages an earlier build already sent.
        let stored = "Open [App: Safari; ref=app_com_apple_Safari] now"
        XCTAssertEqual(ThreadUserMessageText.display(stored), "Open @Safari now")
        XCTAssertEqual(ThreadUserMessageText.plain(stored), "Open @Safari now")
        for code in ["Write `[App: Safari; ref=app_x]` here", "```\n[@Safari](app:com.apple.Safari)\n```"] {
            XCTAssertEqual(ThreadUserMessageText.display(code), code, "code stays as written")
        }
    }

    func testEditingAQueuedNewTaskKeepsItsApp() async throws {
        let (client, bridge) = makeClient(connected: [])
        _ = try await client.enqueueNewThread(newTask("Open \(Self.app)", message: "app"))
        let text = try XCTUnwrap(try queued("app", bridge)["text"] as? String)
        let entry = OutboxMessageEntry(id: "new-thread-app", threadID: "\(Self.owner)::thr-app", text: text, attachments: [], createdAt: Date())
        let vm = ThreadDetailViewModel(threadID: entry.threadID, machineID: Self.owner, client: client)
        vm.beginEditingQueuedMessage(entry)
        XCTAssertEqual(vm.composerText, "Open @Safari")
        vm.composerText = "Open @Safari again"
        let saved = await vm.saveEditedQueuedMessage()
        XCTAssertTrue(saved, vm.sendErrorMessage ?? "")
        let records = try XCTUnwrap(try queued("app", bridge)["contextRecords"] as? [[String: Any]])
        XCTAssertEqual(records.compactMap { $0["appBundleId"] as? String }, ["com.apple.Safari"])
        XCTAssertEqual(try queued("app", bridge)["title"] as? String, "Open Safari again")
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

    // MARK: - Shared files

    private func shareInbox(_ manifest: String) throws -> IncomingShareInboxViewModel {
        let inbox = directory.appendingPathComponent("inbox", isDirectory: true), owned = directory.appendingPathComponent("owned", isDirectory: true)
        try FileManager.default.createDirectory(at: inbox, withIntermediateDirectories: true)
        try Data(manifest.utf8).write(to: inbox.appendingPathComponent("h1.json"))
        return IncomingShareInboxViewModel(
            store: FileIncomingShareStore(directoryURL: directory.appendingPathComponent("store")),
            nativeSource: AppGroupIncomingShareNativeSource(inboxDirectoryURL: inbox),
            fileReader: LocalIncomingShareFileReader(ownedDirectories: [inbox, owned], attachmentsDirectoryURL: owned)
        )
    }

    func testFilesTheShareSheetLeftOutAreNamedInTheDraft() async throws {
        let inbox = try shareInbox(
            #"{"version":1,"id":"h1","createdAtMs":1,"text":"Look","attachments":[],"omitted":{"overCount":3,"overSize":1,"unreadable":0}}"#
        )
        await inbox.refresh(ingestNative: true)
        let share = try XCTUnwrap(inbox.drafts.first)
        XCTAssertEqual(share.warnings.count, 2, "\(share.warnings)")
        let handoff = IncomingShareAttachmentHandoff(directory: nil)
        let flow = makeFlow(PreviewGoatCoreClient(), handoff: handoff)
        await flow.loadContext()
        let model = NewTaskDraftModelCache(flow: flow).model(for: IncomingShareDraftRouter.makeThreadDraft(from: share, handoff: handoff))
        await flow.finishAttaching(draftId: model.draftId)
        let notice = try XCTUnwrap(flow.draftNotices[model.draftId])
        XCTAssertTrue(notice.contains("3 files"), notice)
        XCTAssertTrue(notice.contains("10"), notice)
        XCTAssertTrue(notice.contains("25 MB"), notice)
        XCTAssertEqual(model.text, "Look")
    }

    func testAShareWithNothingLeftSaysWhy() async throws {
        let inbox = try shareInbox(#"{"version":1,"id":"h1","createdAtMs":1,"attachments":[],"omitted":{"overCount":0,"overSize":2,"unreadable":0}}"#)
        await inbox.refresh(ingestNative: true)
        XCTAssertTrue(inbox.drafts.isEmpty)
        XCTAssertTrue(inbox.importError?.contains("25 MB") == true, inbox.importError ?? "no error")
    }

    /// The extension is its own target, so its source is checked against the envelope the app reads.
    func testTheShareSheetCountsWhatItLeavesOutAndAsksFirst() throws {
        let root = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
        let source = try String(contentsOf: root.appendingPathComponent("Extensions/Share/GoatShareViewController.swift"), encoding: .utf8)
        XCTAssertFalse(source.contains("attachments.count < ShareExtensionConstants.maxAttachments else { break }"))
        for part in ["omitted.overCount += 1", "omitted.overSize += 1", "omitted.unreadable += 1", "var omitted: ShareOmittedFiles?"] {
            XCTAssertTrue(source.contains(part), part)
        }
        let confirm = try XCTUnwrap(source.range(of: "await confirmLeavingOut(")), write = try XCTUnwrap(source.range(of: "let envelope = ShareEnvelope("))
        XCTAssertLessThan(confirm.lowerBound, write.lowerBound, "the person decides before anything is handed over")
        let names = Mirror(reflecting: ShareExtensionOmittedFiles()).children.compactMap(\.label)
        for name in names { XCTAssertTrue(source.contains("var \(name) = 0"), name) }
        XCTAssertEqual(ShareExtensionOmittedFiles(overCount: 1, overSize: 2).notices(isKorean: true).count, 2)
    }

    func testAFileOverTheAppsOwnLimitIsNamedInTheDraft() async throws {
        let handoff = IncomingShareAttachmentHandoff(directory: nil)
        let share = IncomingShareDraft(id: "share-big", createdAtMs: 1, text: "Look", warnings: ["'big.png' exceeds the 10 MB attachment limit."])
        let flow = makeFlow(PreviewGoatCoreClient(), handoff: handoff)
        await flow.loadContext()
        let model = NewTaskDraftModelCache(flow: flow).model(for: IncomingShareDraftRouter.makeThreadDraft(from: share, handoff: handoff))
        await flow.finishAttaching(draftId: model.draftId)
        XCTAssertEqual(flow.draftNotices[model.draftId], "'big.png' exceeds the 10 MB attachment limit.")
    }
}
