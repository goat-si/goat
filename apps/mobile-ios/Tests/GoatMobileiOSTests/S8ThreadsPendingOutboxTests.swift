import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// Review R2 behavior tests for pending new-thread creations:
/// 1. Outbox-backed `NewTaskPendingCreation` rows survive draft cleanup and coexist with drafts.
/// 2. Production state resolution drives sending-hidden, Sends on reconnect + Delete, Upload failed + Retry,
///    and Delete losing the race to a send directly from real outbox entry status and wait reason.
/// 3. Event-driven refresh reacts to outbox changes, workspace notifications, and draft live-state changes
///    even when a creation is currently hidden (zero visible row IDs).
@MainActor
final class S8ThreadsPendingOutboxTests: XCTestCase {
    private let directory = FileManager.default.temporaryDirectory
        .appendingPathComponent("s8-pending-outbox-\(UUID().uuidString)")

    override func tearDownWithError() throws {
        try? FileManager.default.removeItem(at: directory)
    }

    private var fileURL: URL { directory.appendingPathComponent("drafts.json") }

    private func makeStore() -> NewTaskDraftStore {
        NewTaskDraftStore(fileURL: fileURL, scheduler: { _, work in work() })
    }

    private func makeOfflinePreviewClient(environmentId: String = "macbookpro2") -> PreviewGoatCoreClient {
        let client = PreviewGoatCoreClient()
        var ctx = client.newTaskContext
        for i in ctx.environments.indices where ctx.environments[i].id == environmentId {
            ctx.environments[i].phase = .offline
            ctx.environments[i].canOperate = false
        }
        client.newTaskContext = ctx
        return client
    }

    private func setEnvironmentOnline(_ online: Bool, environmentId: String, on client: PreviewGoatCoreClient) {
        var ctx = client.newTaskContext
        for i in ctx.environments.indices where ctx.environments[i].id == environmentId {
            ctx.environments[i].phase = online ? .connected : .offline
            ctx.environments[i].canOperate = online
        }
        client.newTaskContext = ctx
    }

    private func waitUntil(
        timeout: TimeInterval = 2.0,
        _ condition: @MainActor () -> Bool
    ) async {
        let deadline = Date(timeIntervalSinceNow: timeout)
        while !condition(), Date() < deadline {
            await withCheckedContinuation { continuation in
                DispatchQueue.main.asyncAfter(deadline: .now() + 0.01) {
                    continuation.resume()
                }
            }
        }
    }

    private func makeCutoverGate(unlocked: Bool) -> BootstrapCutoverGate {
        let provider = FakeProtectedDataProvider(available: unlocked)
        let protectedData = ProtectedDataGate(provider: provider)
        let reader = LegacyExpoSecureStoreReader(
            accessGroup: GoatAppIdentity.productionCutover.keychainAccessGroup,
            backend: InMemoryKeychainBackend(),
            protectedDataGate: protectedData
        )
        return BootstrapCutoverGate(
            migrator: LegacyExpoSecureStoreMigrator(reader: reader, protectedDataGate: protectedData)
        )
    }

    // MARK: - P1 Item 1: Outbox-backed creations survive draft cleanup and coexist with drafts

    func testOfflineSendClearsDraftYetOutboxRowAppearsOpensDeletesAndCoexistsWithDrafts() async throws {
        let client = makeOfflinePreviewClient(environmentId: "macbookpro2")
        let store = makeStore()
        let flow = NewTaskFlowStore(client: client, store: store)
        await flow.loadContext()

        let draftId = flow.activate(GoatThreadDraft(
            requestId: "req-offline-1",
            environmentId: "macbookpro2",
            projectId: "proj-goat-mbp"
        ))
        let ids = IDSequence(["thr-off-1", "cmd-off-1", "msg-off-1"])
        let vm = NewTaskDraftViewModel(
            draftId: draftId,
            flow: flow,
            onOpenThread: { _ in },
            makeID: { ids.next() }
        )
        vm.text = "Queue offline creation"
        store.update(draftId) {
            $0.workspace = NewTaskWorkspaceSelection(mode: .local, branch: NewTaskBranchRef(name: "main", current: true, isDefault: true))
        }
        vm.syncFromStore()

        let sentRef = await vm.send()
        XCTAssertEqual(sentRef, GoatThreadRef(environmentId: "macbookpro2", threadId: "thr-off-1"))
        XCTAssertNil(store.record(draftId), "normal offline send clears the unchanged draft")

        let pendingEntries = try await client.pendingNewThreadCreations()
        XCTAssertEqual(pendingEntries.count, 1)
        let entry = try XCTUnwrap(pendingEntries.first)
        XCTAssertEqual(entry.messageId, "msg-off-1")
        XCTAssertEqual(entry.outboxEntryID, NewTaskPendingDrafts.outboxEntryID(forMessageId: "msg-off-1"))
        XCTAssertEqual(entry.threadRef, GoatThreadRef(environmentId: "macbookpro2", threadId: "thr-off-1"))
        XCTAssertEqual(entry.environmentId, "macbookpro2")
        XCTAssertEqual(entry.projectId, "proj-goat-mbp")
        XCTAssertEqual(entry.cwd, "/Users/jun/src/goat")
        XCTAssertEqual(entry.branch, "main")
        XCTAssertEqual(entry.text, "Queue offline creation")
        XCTAssertEqual(entry.attachmentCount, 0)
        XCTAssertEqual(entry.status, .queued)
        XCTAssertEqual(entry.waitReason, .offline)

        // Add a separate local draft to prove drafts and outbox creations coexist as independent rows.
        store.update("d-local") {
            $0.environmentId = "mac-studio"
            $0.projectId = "proj-goat"
            $0.text = "Separate local draft"
        }

        var openedRoutes: [GoatRoute] = []
        let list = NewTaskPendingDraftList(
            store: store,
            client: client,
            projectTitle: { env, proj in flow.context?.project(environmentId: env, projectId: proj)?.title },
            project: { env, proj in flow.context?.project(environmentId: env, projectId: proj) },
            environmentGate: { env in
                guard let opt = client.newTaskContext.environment(env) else { return (false, false) }
                return (opt.isConnected, opt.canOperate)
            },
            open: { openedRoutes.append($0) }
        )
        await list.refreshSubmissionStates()

        XCTAssertEqual(list.drafts.count, 2, "both the local draft and outbox creation must appear")
        XCTAssertEqual(list.drafts.map(\.statusLabel), ["Draft", "Sends on reconnect"])

        let pendingRow = try XCTUnwrap(list.drafts.last)
        XCTAssertTrue(pendingRow.isPendingCreation)
        XCTAssertTrue(pendingRow.canDelete)
        XCTAssertFalse(pendingRow.canDiscard)
        XCTAssertEqual(pendingRow.title, "Queue offline creation")
        XCTAssertEqual(pendingRow.branch, "main")
        XCTAssertEqual(list.projectTitle(for: pendingRow), "goat")

        list.open(pendingRow)
        XCTAssertEqual(openedRoutes.last, .thread(.existing(GoatThreadRef(environmentId: "macbookpro2", threadId: "thr-off-1"))))

        let deleteError = await list.deletePendingTask(pendingRow)
        XCTAssertNil(deleteError)
        XCTAssertEqual(client.cancelledPendingCreationEntryIDs, [entry.outboxEntryID])
        let remaining = try await client.pendingNewThreadCreations()
        XCTAssertTrue(remaining.isEmpty)
        XCTAssertEqual(list.drafts.map(\.draftId), ["d-local"], "deleting the creation leaves the draft untouched")
    }

    // MARK: - P1 Item 2: Real outbox status/waitReason states, Retry, and Delete-vs-Send race

    func testRealOutboxStatusDrivesSendingHiddenSendsOnReconnectAndUploadFailedRetry() async throws {
        let client = makeOfflinePreviewClient(environmentId: "macbookpro2")
        let store = makeStore()
        let flow = NewTaskFlowStore(client: client, store: store)
        await flow.loadContext()

        let draftId = flow.activate(GoatThreadDraft(
            requestId: "req-states-1",
            environmentId: "macbookpro2",
            projectId: "proj-goat-mbp"
        ))
        let ids = IDSequence(["thr-st-1", "cmd-st-1", "msg-st-1"])
        let vm = NewTaskDraftViewModel(draftId: draftId, flow: flow, onOpenThread: { _ in }, makeID: { ids.next() })
        vm.text = "Upload screenshots"
        _ = await vm.send()
        XCTAssertNil(store.record(draftId))

        let list = NewTaskPendingDraftList(
            store: store,
            client: client,
            projectTitle: { env, proj in flow.context?.project(environmentId: env, projectId: proj)?.title },
            environmentGate: { env in
                guard let opt = client.newTaskContext.environment(env) else { return (false, false) }
                return (opt.isConnected, opt.canOperate)
            },
            open: { _ in }
        )
        await list.refreshSubmissionStates()

        let entryID = NewTaskPendingDrafts.outboxEntryID(forMessageId: "msg-st-1")
        XCTAssertEqual(list.drafts.map(\.statusLabel), ["Sends on reconnect"])

        // 1. Sending -> hidden
        client.setPendingNewThreadCreationState(entryID: entryID, status: .sending, waitReason: nil)
        await list.refreshSubmissionStates()
        XCTAssertTrue(list.drafts.isEmpty, "creation must be hidden while sending")

        // 2. Upload failed -> Upload failed with Retry + Delete
        client.setPendingNewThreadCreationState(
            entryID: entryID,
            status: .failed("Attachment upload failed"),
            waitReason: .uploadRetryExhausted
        )
        await list.refreshSubmissionStates()
        let failedRow = try XCTUnwrap(list.drafts.first)
        XCTAssertEqual(failedRow.statusLabel, "Upload failed")
        XCTAssertTrue(failedRow.canRetryUpload)
        XCTAssertTrue(failedRow.canDelete)

        // 3. Reconnect and Retry -> calls real retryOutboxMessage, delivers thread, removes from Unsent
        setEnvironmentOnline(true, environmentId: "macbookpro2", on: client)
        let retryError = await list.retryUpload(failedRow)
        XCTAssertNil(retryError)
        XCTAssertEqual(client.retriedPendingCreationEntryIDs, [entryID])
        let afterRetry = try await client.pendingNewThreadCreations()
        XCTAssertTrue(afterRetry.isEmpty)
        XCTAssertTrue(list.drafts.isEmpty)
        let threads = try await client.loadWorkspaceSnapshot().threads
        XCTAssertTrue(threads.contains { $0.id == "thr-st-1" }, "retrying must deliver the new thread")
    }

    func testDeleteLosingRaceToSendSurfacesErrorAndSyncsList() async throws {
        let client = makeOfflinePreviewClient(environmentId: "macbookpro2")
        let store = makeStore()
        let flow = NewTaskFlowStore(client: client, store: store)
        await flow.loadContext()

        let list = NewTaskPendingDraftList(
            store: store,
            client: client,
            environmentGate: { env in
                guard let opt = client.newTaskContext.environment(env) else { return (false, false) }
                return (opt.isConnected, opt.canOperate)
            },
            open: { _ in }
        )

        // Case A: Send transitions entry to in-flight `.sending` before Delete runs.
        let d1 = flow.activate(GoatThreadDraft(requestId: "race-1", environmentId: "macbookpro2", projectId: "proj-goat-mbp"))
        let ids1 = IDSequence(["thr-r1", "cmd-r1", "msg-r1"])
        let vm1 = NewTaskDraftViewModel(draftId: d1, flow: flow, onOpenThread: { _ in }, makeID: { ids1.next() })
        vm1.text = "Race in flight"
        _ = await vm1.send()
        await list.refreshSubmissionStates()
        let row1 = try XCTUnwrap(list.drafts.first)
        let entry1 = NewTaskPendingDrafts.outboxEntryID(forMessageId: "msg-r1")

        client.setPendingNewThreadCreationState(entryID: entry1, status: .sending, waitReason: nil)
        let sendingRaceError = await list.deletePendingTask(row1)
        XCTAssertNotNil(sendingRaceError, "delete losing race to in-flight send must report an error")
        XCTAssertTrue(list.drafts.isEmpty, "list must sync and hide the now-sending entry")

        // Case B: Send delivers the thread before Delete runs.
        let d2 = flow.activate(GoatThreadDraft(requestId: "race-2", environmentId: "macbookpro2", projectId: "proj-goat-mbp"))
        let ids2 = IDSequence(["thr-r2", "cmd-r2", "msg-r2"])
        let vm2 = NewTaskDraftViewModel(draftId: d2, flow: flow, onOpenThread: { _ in }, makeID: { ids2.next() })
        vm2.text = "Race delivered"
        _ = await vm2.send()
        await list.refreshSubmissionStates()
        let row2 = try XCTUnwrap(list.drafts.first)
        let entry2 = NewTaskPendingDrafts.outboxEntryID(forMessageId: "msg-r2")

        client.deliverPendingNewThreadCreation(entryID: entry2)
        let deliveredRaceError = await list.deletePendingTask(row2)
        XCTAssertNotNil(deliveredRaceError, "delete losing race to completed delivery must report an error")
        XCTAssertTrue(list.drafts.isEmpty, "list must sync and remove the already-delivered entry")
    }

    // MARK: - P2 Item 3: Event-driven refresh from outbox, workspace, and draft live-state changes

    func testHiddenSendingCreationReappearsAutomaticallyWhenOutboxFailsWithoutManualRefresh() async throws {
        let client = makeOfflinePreviewClient(environmentId: "macbookpro2")
        let store = makeStore()
        let flow = NewTaskFlowStore(client: client, store: store)
        await flow.loadContext()

        let draftId = flow.activate(GoatThreadDraft(
            requestId: "req-auto-1",
            environmentId: "macbookpro2",
            projectId: "proj-goat-mbp"
        ))
        let ids = IDSequence(["thr-a1", "cmd-a1", "msg-a1"])
        let vm = NewTaskDraftViewModel(draftId: draftId, flow: flow, onOpenThread: { _ in }, makeID: { ids.next() })
        vm.text = "Auto reappear on fail"
        _ = await vm.send()

        let list = NewTaskPendingDraftList(
            store: store,
            client: client,
            environmentGate: { env in
                guard let opt = client.newTaskContext.environment(env) else { return (false, false) }
                return (opt.isConnected, opt.canOperate)
            },
            open: { _ in }
        )
        let entryID = NewTaskPendingDrafts.outboxEntryID(forMessageId: "msg-a1")
        client.setPendingNewThreadCreationState(entryID: entryID, status: .sending, waitReason: nil)
        await list.refreshSubmissionStates()
        XCTAssertTrue(list.drafts.isEmpty, "precondition: hidden while sending, zero visible row IDs")

        // Transition outbox entry to failed without manually calling refreshSubmissionStates().
        client.setPendingNewThreadCreationState(
            entryID: entryID,
            status: .failed("Upload timed out"),
            waitReason: .uploadRetryExhausted
        )
        await waitUntil { list.drafts.first?.statusLabel == "Upload failed" }
        XCTAssertEqual(list.drafts.map(\.statusLabel), ["Upload failed"])
        XCTAssertEqual(list.drafts.first?.canRetryUpload, true)
    }

    func testWorkspaceChangeNotificationRefreshesPendingCreationsWhenMachineGoesOffline() async throws {
        let client = makeOfflinePreviewClient(environmentId: "macbookpro2")
        let store = makeStore()
        let flow = NewTaskFlowStore(client: client, store: store)
        await flow.loadContext()

        let draftId = flow.activate(GoatThreadDraft(
            requestId: "req-ws-1",
            environmentId: "macbookpro2",
            projectId: "proj-goat-mbp"
        ))
        let ids = IDSequence(["thr-w1", "cmd-w1", "msg-w1"])
        let vm = NewTaskDraftViewModel(draftId: draftId, flow: flow, onOpenThread: { _ in }, makeID: { ids.next() })
        vm.text = "Workspace notify task"
        _ = await vm.send()

        let entryID = NewTaskPendingDrafts.outboxEntryID(forMessageId: "msg-w1")
        // Queued with no wait reason while machine is temporarily connected -> hidden while sending.
        setEnvironmentOnline(true, environmentId: "macbookpro2", on: client)
        client.setPendingNewThreadCreationState(entryID: entryID, status: .queued, waitReason: nil)

        let list = NewTaskPendingDraftList(
            store: store,
            client: client,
            environmentGate: { env in
                guard let opt = client.newTaskContext.environment(env) else { return (false, false) }
                return (opt.isConnected, opt.canOperate)
            },
            open: { _ in }
        )
        await list.refreshSubmissionStates()
        XCTAssertTrue(list.drafts.isEmpty)

        // Machine disconnects and workspace notification fires without manual refresh.
        setEnvironmentOnline(false, environmentId: "macbookpro2", on: client)
        NotificationCenter.default.post(name: .goatLiveWorkspaceDidChange, object: nil)
        await waitUntil { list.drafts.first?.statusLabel == "Sends on reconnect" }
        XCTAssertEqual(list.drafts.map(\.statusLabel), ["Sends on reconnect"])
    }

    func testFleetUploadFailureUpdatesPendingListAutomaticallyWithoutStoreWrite() async throws {
        let client = PreviewGoatCoreClient()
        var ctx = client.newTaskContext
        for i in ctx.environments.indices where ctx.environments[i].id == "cc-linux-01" {
            ctx.environments[i].phase = .connected
            ctx.environments[i].canOperate = true
        }
        ctx.projects.append(NewTaskProjectOption(
            id: "proj-fleet", environmentId: "cc-linux-01", title: "fleet-repo",
            workspaceRoot: "/srv/fleet-repo"
        ))
        client.newTaskContext = ctx
        client.fleetUploadHandler = { _, _, _ in
            throw GoatCoreError.rpcFailure(message: "HTTP 500")
        }

        let navigator = GoatNavigator(registry: GoatDestinationRegistry())
        let suite = "S8ThreadsPendingOutboxTests.fleet.\(UUID().uuidString)"
        addTeardownBlock { UserDefaults.standard.removePersistentDomain(forName: suite) }
        let defaults = UserDefaults(suiteName: suite)!
        let workspace = WorkspaceViewModel(
            client: client, identity: .preview, navigator: navigator, fleetUI: FleetUIStore(defaults: defaults)
        )
        await workspace.refresh()

        let store = makeStore()
        let flow = NewTaskDestinations.register(
            into: navigator.registry, workspace: workspace, store: store,
            preferences: SettingsPreferences(storage: MemoryPreferenceStorage()),
            listPreferences: { ThreadListPreferencesStore(defaults: defaults) }
        )
        await flow.loadContext()
        let pendingList = try XCTUnwrap(workspace.pendingNewTaskDrafts)

        let draftRoute = GoatThreadDraft(requestId: "fleet-auto", environmentId: "cc-linux-01", projectId: "proj-fleet")
        let draftId = flow.activate(draftRoute)
        let models = NewTaskDraftModelCache(flow: flow)
        let draftVM = models.model(for: draftRoute)
        // Re-registering isn't needed if we attach through a standalone list wired to the same cache.
        let trackedList = NewTaskPendingDraftList(
            store: store,
            client: client,
            draftLiveState: { id in models.liveState(for: id) },
            retryDraftUpload: { id in models.retryFailedUploads(for: id) },
            open: { _ in }
        )
        _ = pendingList

        draftVM.text = "Fleet photo"
        XCTAssertEqual(trackedList.drafts.map(\.statusLabel), ["Draft"])

        // Adding an attachment starts async fleet upload, which fails asynchronously after the store write.
        let attachment = ComposerAttachmentItem(
            id: "att-fail-1", fileName: "shot.png", mimeType: "image/png", sizeLabel: "10 KB", localURI: "file:///tmp/shot.png"
        )
        store.update(draftId) {
            $0.attachments = [ComposerDraftRecord.Attachment(attachment)]
        }
        draftVM.syncFromStore()

        // Without calling refreshSubmissionStates(), trackedList must observe liveStateDidChangeNotification.
        await waitUntil { trackedList.drafts.first?.statusLabel == "Upload failed" }
        let row = try XCTUnwrap(trackedList.drafts.first)
        XCTAssertEqual(row.statusLabel, "Upload failed")
        XCTAssertTrue(row.canRetryUpload)
        XCTAssertTrue(row.canDiscard)
    }

    // MARK: - Protocol default and cutover forwarding

    func testPendingNewThreadCreationsDefaultThrowsAndCutoverForwards() async throws {
        let unconfigured = UnconfiguredGoatCoreClient()
        do {
            _ = try await unconfigured.pendingNewThreadCreations()
            XCTFail("UnconfiguredGoatCoreClient must throw coreBindingNotAttached")
        } catch GoatCoreError.coreBindingNotAttached {
            // expected
        }

        let liveBridge = FakeNativeClientBridge()
        let liveClient = LiveGoatCoreClient(
            bridge: liveBridge,
            machineStore: NativePairedMachineStore(backend: InMemoryKeychainBackend(), accessGroup: "test.pending"),
            enableNetworkMonitor: false
        )
        XCTAssertTrue(liveClient.servesPendingNewThreadCreations)
        liveClient.lock.withLock { liveClient.machineOrder = ["paired"] }
        for id in ["first", "second"] {
            _ = try liveBridge.enqueueOutbox(
                entryID: "new-thread-\(id)", clientRequestID: "cmd-\(id)", environmentID: "paired",
                scopeID: id, kind: .threadMessage, payloadJSON: #"{"kind":"user","text":"Queued","projectId":"p"}"#,
                attachmentPaths: []
            )
        }
        let liveRows = try await liveClient.pendingNewThreadCreations()
        XCTAssertEqual(Set(liveRows.map(\.threadRef.threadId)), ["first", "second"])

        let preview = makeOfflinePreviewClient(environmentId: "macbookpro2")
        let req = NewTaskEnqueueRequest(
            threadId: "thr-cut-1", commandId: "cmd-cut-1", messageId: "msg-cut-1",
            createdAt: Date(timeIntervalSince1970: 500),
            environmentId: "macbookpro2", projectId: "proj-goat-mbp", cwd: "/Users/jun/src/goat",
            workspace: NewTaskWorkspaceSelection(), currentCheckoutBranch: "main",
            configuration: ComposerConfiguration(), text: "Cutover check", attachments: []
        )
        _ = try await preview.enqueueNewThread(req)

        let gated = CutoverGatedGoatCoreClient(underlying: preview, cutoverGate: makeCutoverGate(unlocked: true))
        let forwarded = try await gated.pendingNewThreadCreations()
        XCTAssertEqual(forwarded.map(\.messageId), ["msg-cut-1"])

        let lockedGated = CutoverGatedGoatCoreClient(underlying: preview, cutoverGate: makeCutoverGate(unlocked: false))
        XCTAssertFalse(lockedGated.servesPendingNewThreadCreations)
        do {
            _ = try await lockedGated.pendingNewThreadCreations()
            XCTFail("Locked cutover gate must block pendingNewThreadCreations")
        } catch {
            XCTAssertTrue(error.localizedDescription.contains("Unlock your iPhone"))
        }
    }
}

private final class IDSequence: @unchecked Sendable {
    private let lock = NSLock()
    private var values: [String]

    init(_ values: [String]) { self.values = values }

    func next() -> String {
        lock.withLock { values.isEmpty ? UUID().uuidString.lowercased() : values.removeFirst() }
    }
}
