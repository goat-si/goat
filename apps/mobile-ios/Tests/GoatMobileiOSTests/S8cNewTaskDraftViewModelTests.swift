import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// Deterministic tests for `NewTaskDraftViewModel` and fleet start (`GoatCoreNewTaskFleetClient`).
/// Mirrors RN `NewTaskDraftScreen.tsx` (including #6520 fleet attachment upload + start).
@MainActor
final class S8cNewTaskDraftViewModelTests: XCTestCase {
    private let directory = FileManager.default.temporaryDirectory.appendingPathComponent("s8c-draft-vm-\(UUID().uuidString)")

    override func setUpWithError() throws {
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
    }

    override func tearDownWithError() throws {
        try? FileManager.default.removeItem(at: directory)
    }

    private func assertSendNil(_ vm: NewTaskDraftViewModel, _ message: String = "", file: StaticString = #filePath, line: UInt = #line) async {
        let ref = await vm.send()
        XCTAssertNil(ref, message, file: file, line: line)
    }

    private func makeStore() -> NewTaskDraftStore {
        NewTaskDraftStore(fileURL: directory.appendingPathComponent("new-task-drafts/drafts.json"), scheduler: { _, work in work() })
    }

    private func makeAttachment(id: String = "att-1", name: String = "shot.png") throws -> ComposerAttachmentItem {
        let fileURL = directory.appendingPathComponent("\(id)-\(name)")
        try Data("png-bytes".utf8).write(to: fileURL)
        return ComposerAttachmentItem(id: id, fileName: name, mimeType: "image/png", sizeLabel: "9 B", localURI: fileURL.absoluteString)
    }

    private func makeFleetProject() -> NewTaskProjectOption {
        NewTaskProjectOption(id: "proj-fleet", environmentId: "cc-linux-01", title: "fleet-app", workspaceRoot: "/srv/fleet-app", repositoryIdentity: "goat-si/fleet-app")
    }

    private func makeFixture(
        client: PreviewGoatCoreClient = PreviewGoatCoreClient(),
        draftId: String = "draft-1",
        environmentId: String? = "mac-studio",
        projectId: String? = "proj-goat",
        isCloningHandoff: Bool = false,
        ids: [String] = []
    ) async -> (NewTaskDraftViewModel, NewTaskFlowStore, PreviewGoatCoreClient, OpenedRefBox) {
        let store = makeStore()
        if environmentId != nil || projectId != nil {
            store.update(draftId) { $0.environmentId = environmentId; $0.projectId = projectId }
        }
        let flow = NewTaskFlowStore(client: client, store: store)
        await flow.loadContext()
        let opened = OpenedRefBox()
        let idBox = SequentialIDBox(ids)
        let vm = NewTaskDraftViewModel(draftId: draftId, flow: flow, onOpenThread: { opened.refs.append($0) }, isCloningHandoff: isCloningHandoff, makeID: { idBox.next() })
        return (vm, flow, client, opened)
    }

    // MARK: - Guard order, visible reasons, and alerts

    func testGuardOrderSilentReasonsAndLiveScopeChecks() async {
        let client = PreviewGoatCoreClient()
        let (vm, flow, _, opened) = await makeFixture(client: client)

        // Empty draft is silently blocked.
        XCTAssertFalse(vm.canSend)
        XCTAssertNil(vm.sendBlockReason)
        await assertSendNil(vm)
        XCTAssertNil(vm.alert)
        XCTAssertTrue(client.enqueuedNewThreadMessageIDs.isEmpty)

        // Worktree without base branch shows RN visible reason and blocks silently.
        vm.text = "Ship it"
        vm.workspace = NewTaskWorkspaceSelection(mode: .worktree, branch: nil)
        XCTAssertEqual(vm.sendBlockReason, "Choose a base branch before creating a worktree.")
        XCTAssertFalse(vm.canSend)
        await assertSendNil(vm)
        XCTAssertNil(vm.alert)

        // Clone pending takes precedence over worktree without branch.
        var ctx = client.newTaskContext
        ctx.projects[0].cloneState = .cloning
        client.newTaskContext = ctx
        await flow.loadContext()
        XCTAssertEqual(vm.sendBlockReason, "Wait for the project clone to finish.")
        XCTAssertFalse(vm.canSend)
        await assertSendNil(vm)
        XCTAssertNil(vm.alert)

        // Unblock clone and pick a branch.
        ctx.projects[0].cloneState = .none
        client.newTaskContext = ctx
        await flow.loadContext()
        vm.workspace = NewTaskWorkspaceSelection(mode: .worktree, branch: NewTaskBranchRef(name: "main"))
        XCTAssertNil(vm.sendBlockReason)
        XCTAssertTrue(vm.canSend)

        // Live voice-recording lock blocks silently.
        vm.isVoiceRecording = true
        XCTAssertFalse(vm.canSend)
        await assertSendNil(vm)
        XCTAssertNil(vm.alert)
        vm.isVoiceRecording = false

        // Live operate scope revocation right before send blocks silently while connected.
        ctx.environments[0].canOperate = false
        client.newTaskContext = ctx
        await flow.loadContext()
        XCTAssertFalse(vm.canSend)
        await assertSendNil(vm)
        XCTAssertNil(vm.alert)

        // Disconnected machine ignores operate scope (can queue to offline outbox).
        ctx.environments[0].phase = .offline
        client.newTaskContext = ctx
        await flow.loadContext()
        XCTAssertTrue(vm.canSend)
        XCTAssertTrue(opened.refs.isEmpty)
    }

    func testCloningHandoffBlocksBeforeProjectArrivesThenUnblocks() async {
        let client = PreviewGoatCoreClient()
        let (vm, flow, _, _) = await makeFixture(client: client, draftId: "clone-draft", environmentId: "mac-studio", projectId: "proj-new-clone", isCloningHandoff: true)
        vm.text = "Ready once cloned"
        XCTAssertEqual(vm.sendBlockReason, "Wait for the project clone to finish.")
        XCTAssertFalse(vm.canSend)
        await assertSendNil(vm)
        XCTAssertNil(vm.alert)

        var ctx = client.newTaskContext
        ctx.projects.append(NewTaskProjectOption(id: "proj-new-clone", environmentId: "mac-studio", title: "new-clone", workspaceRoot: "/tmp/new-clone", cloneState: .none))
        client.newTaskContext = ctx
        await flow.loadContext()
        XCTAssertNil(vm.sendBlockReason)
        XCTAssertTrue(vm.canSend)
    }

    func testNoModelGuardAndAlertGuardsOrder() async throws {
        let client = PreviewGoatCoreClient()
        var ctx = client.newTaskContext
        ctx.modelsByEnvironment["mac-studio"] = NewTaskEnvironmentModels(models: [])
        ctx.maxAttachments = 2
        client.newTaskContext = ctx

        let (vm, flow, _, _) = await makeFixture(client: client)
        vm.text = "Hello"

        // No model available -> silent return.
        XCTAssertNil(vm.configuration)
        XCTAssertFalse(vm.canSend)
        await assertSendNil(vm)
        XCTAssertNil(vm.alert)

        // Restore catalog models, then pin an unavailable model AND exceed attachment limit:
        // unavailable model alert must run BEFORE too-many-attachments alert (RN handleStart order).
        ctx.modelsByEnvironment["mac-studio"] = NewTaskEnvironmentModels(models: PreviewGoatCoreFixtures.sampleModels)
        client.newTaskContext = ctx
        await flow.loadContext()

        vm.configuration = ComposerConfiguration(modelID: "disabled-model", modelLabel: "Disabled Model")
        vm.attachments = [try makeAttachment(id: "a1"), try makeAttachment(id: "a2"), try makeAttachment(id: "a3")]
        await assertSendNil(vm)
        XCTAssertEqual(vm.alert?.title, "Model turned off for this project")
        XCTAssertEqual(vm.alert?.message, "Turn it back on from web or desktop, or choose another model.")

        // Antigravity unavailable model uses RN's Antigravity title/detail.
        vm.configuration = ComposerConfiguration(modelID: "antigravity:neon", modelLabel: "Antigravity Neon")
        await assertSendNil(vm)
        XCTAssertEqual(vm.alert?.title, "Antigravity model unavailable")
        XCTAssertEqual(vm.alert?.message, "Set up Antigravity on web or desktop, or choose another model.")

        // Valid model with 3 attachments (> max 2) hits Too many attachments alert.
        vm.configuration = ComposerConfiguration(modelID: "claude-opus-4-6", modelLabel: "Claude Opus 4.6")
        await assertSendNil(vm)
        XCTAssertEqual(vm.alert?.title, "Too many attachments")
        XCTAssertEqual(vm.alert?.message, "Remove attachments until there are at most 2.")
        XCTAssertTrue(client.enqueuedNewThreadMessageIDs.isEmpty)
    }

    // MARK: - Normal send path, pause/submitting state, failure, and retry idempotency

    func testNormalSendEnqueuesClearsDraftAndOpensThread() async throws {
        let backing = PreviewGoatCoreClient()
        let gate = PausableEnqueueClient(backing: backing)
        let store = makeStore()
        store.update("draft-ok") { record in
            record.environmentId = "mac-studio"
            record.projectId = "proj-goat"
            record.text = "Build native draft"
        }
        let flow = NewTaskFlowStore(client: gate, store: store)
        await flow.loadContext()
        let opened = OpenedRefBox()
        let ids = SequentialIDBox(["thr-1", "cmd-1", "msg-1"])
        let vm = NewTaskDraftViewModel(
            draftId: "draft-ok",
            flow: flow,
            onOpenThread: { opened.refs.append($0) },
            makeID: { ids.next() }
        )

        let sendTask = Task { @MainActor in await vm.send() }
        await gate.waitUntilEnqueuing()

        // While enqueue is in flight: submitting reason shown, pending submission persisted, concurrent send ignored.
        XCTAssertTrue(vm.isSubmitting)
        XCTAssertEqual(vm.sendBlockReason, "Starting the thread…")
        XCTAssertFalse(vm.canSend)
        XCTAssertEqual(store.record("draft-ok")?.pendingSubmission?.messageId, "msg-1")
        await assertSendNil(vm, "concurrent send is ignored while submitting")

        gate.resumeSuccess()
        let ref = await sendTask.value

        XCTAssertEqual(ref, GoatThreadRef(environmentId: "mac-studio", threadId: "thr-1"))
        XCTAssertEqual(opened.refs, [GoatThreadRef(environmentId: "mac-studio", threadId: "thr-1")])
        XCTAssertNil(store.record("draft-ok"), "draft is cleared after enqueue succeeds")
        XCTAssertEqual(store.lastThreadProject, NewTaskProjectRef(environmentId: "mac-studio", projectId: "proj-goat"))
        XCTAssertEqual(store.stickyConfiguration?.configuration.modelID, "claude-opus-4-6")
        XCTAssertFalse(vm.isSubmitting)
        XCTAssertEqual(backing.enqueuedNewThreadMessageIDs, ["msg-1"])
    }

    func testNormalSendFailureKeepsDraftShowsAlertAndRetryReusesMessageId() async {
        let client = PreviewGoatCoreClient()
        let (vm, flow, _, opened) = await makeFixture(
            client: client,
            ids: ["thr-1", "cmd-1", "msg-1", "thr-2", "cmd-2", "msg-2"]
        )
        vm.text = "Retry me"

        // Failure with error message.
        client.forcedError = .rpcFailure(message: "Outbox disk full")
        await assertSendNil(vm)
        XCTAssertEqual(vm.alert?.title, "Could not queue task")
        XCTAssertEqual(vm.alert?.message, "Outbox disk full")
        XCTAssertEqual(flow.store.record("draft-1")?.text, "Retry me")
        XCTAssertEqual(flow.store.record("draft-1")?.pendingSubmission?.messageId, "msg-1")
        XCTAssertTrue(opened.refs.isEmpty)

        // Failure with blank error falls back to RN copy.
        client.forcedError = .rpcFailure(message: "   ")
        await assertSendNil(vm)
        XCTAssertEqual(vm.alert?.title, "Could not queue task")
        XCTAssertEqual(vm.alert?.message, "The task could not be saved to the outbox.")

        // Retry succeeds and reuses the exact same messageId/commandId/threadId.
        client.forcedError = nil
        let ref = await vm.send()
        XCTAssertEqual(ref, GoatThreadRef(environmentId: "mac-studio", threadId: "thr-1"))
        XCTAssertEqual(client.enqueuedNewThreadMessageIDs, ["msg-1"])
        XCTAssertEqual(client.enqueuedNewThreadRequest(messageId: "msg-1")?.commandId, "cmd-1")
        XCTAssertNil(flow.store.record("draft-1"))
        XCTAssertEqual(opened.refs, [GoatThreadRef(environmentId: "mac-studio", threadId: "thr-1")])
    }

    // MARK: - Model precedence

    func testModelPrecedenceDraftThenProjectDefaultThenStickyThenCatalog() async {
        let client = PreviewGoatCoreClient()
        var ctx = client.newTaskContext
        ctx.projects[0].defaultModelID = "gemini-4-neon"
        client.newTaskContext = ctx

        let (vm, flow, _, _) = await makeFixture(client: client)
        flow.store.setStickyConfiguration(NewTaskStoredConfiguration(ComposerConfiguration(
            modelID: "gpt-6-3-astra",
            modelLabel: "GPT-6.3 Astra",
            optionSelections: [.init(id: "persistenceMode", value: .bool(true))]
        )))

        // 1. Project default beats sticky when draft has no configuration.
        XCTAssertEqual(vm.configuration?.modelID, "gemini-4-neon")
        XCTAssertEqual(vm.configuration?.modelLabel, "Gemini 4 Neon")

        // 2. Without project default, sticky beats catalog default (and strips persistenceMode).
        ctx.projects[0].defaultModelID = nil
        client.newTaskContext = ctx
        await flow.loadContext()
        XCTAssertEqual(vm.configuration?.modelID, "gpt-6-3-astra")
        XCTAssertFalse(vm.configuration?.optionSelections.contains { $0.id == "persistenceMode" } ?? true)

        // 3. Explicit draft configuration beats both project default and sticky.
        ctx.projects[0].defaultModelID = "gemini-4-neon"
        client.newTaskContext = ctx
        await flow.loadContext()
        vm.configuration = ComposerConfiguration(modelID: "claude-opus-4-6", modelLabel: "Claude Opus 4.6")
        XCTAssertEqual(vm.configuration?.modelID, "claude-opus-4-6")

        // 4. Clearing draft + project default + sticky falls back to catalog first/default.
        vm.configuration = nil
        ctx.projects[0].defaultModelID = nil
        client.newTaskContext = ctx
        await flow.loadContext()
        flow.store.setStickyConfiguration(nil)
        XCTAssertEqual(vm.configuration?.modelID, "claude-opus-4-6")
    }

    func testASignedOutProvidersModelIsNotPreselected() async throws {
        let client = PreviewGoatCoreClient()
        var ctx = client.newTaskContext
        let (vm, flow, _, _) = await makeFixture(client: client)
        let ready = ComposerModelOption(id: "ready", displayName: "Ready", providerLabel: "P", providerInstanceID: "codex")
        let out = ComposerModelOption(id: "out", displayName: "Out", providerLabel: "P", providerInstanceID: "claude", isUnavailable: true)
        let environment = try XCTUnwrap(ctx.modelsByEnvironment.keys.first { $0 == "mac-studio" })
        ctx.modelsByEnvironment[environment]?.models = [ready, out]
        ctx.modelsByEnvironment[environment]?.traits = [:]
        ctx.projects[0].defaultModelID = "out"
        client.newTaskContext = ctx
        await flow.loadContext()
        XCTAssertEqual(vm.configuration?.modelID, "ready", "project default")

        ctx.projects[0].defaultModelID = nil
        client.newTaskContext = ctx
        await flow.loadContext()
        flow.store.setStickyConfiguration(NewTaskStoredConfiguration(ComposerConfiguration(
            modelID: "out", modelLabel: "Out"
        )))
        XCTAssertEqual(vm.configuration?.modelID, "ready", "last used")
    }

    // MARK: - Fleet (RN #6520)

    func testFleetAttachmentUploadStatesProgressRetryAndBlockReason() async throws {
        let client = PreviewGoatCoreClient()
        var ctx = client.newTaskContext
        ctx.projects.append(makeFleetProject())
        client.newTaskContext = ctx

        let gate = PausableFleetUploadGate()
        client.fleetUploadHandler = { transportId, attachment, progress in
            try await gate.upload(transportId: transportId, attachment: attachment, progress: progress)
        }

        let (vm, _, _, _) = await makeFixture(client: client, draftId: "fleet-1", environmentId: "cc-linux-01", projectId: "proj-fleet")
        XCTAssertEqual(vm.fleetTarget?.machineLabel, "cc-linux-01")
        XCTAssertEqual(vm.fleetTarget?.transportEnvironmentId, "mac-studio")

        let attachment = try makeAttachment(id: "img-1")
        vm.text = "Look at this"
        vm.addAttachment(attachment)

        // Upload starts immediately on add and blocks send while running.
        await gate.waitForAttempt(count: 1)
        XCTAssertEqual(vm.uploadState(for: "img-1"), .uploading(progress: 0))
        XCTAssertFalse(vm.canSend)
        XCTAssertEqual(vm.sendBlockReason, "Uploading attachments…")
        await assertSendNil(vm)
        XCTAssertNil(vm.alert, "no legacy 'Attachments can't go to cc-linux-01 yet' alert")

        // Progress updates reflect on the VM.
        gate.reportProgress(0.6)
        await waitUntil { vm.uploadState(for: "img-1") == .uploading(progress: 0.6) }
        XCTAssertEqual(vm.uploadState(for: "img-1"), .uploading(progress: 0.6))

        // Failure transitions to .failed and shows RN block reason.
        gate.fail(with: GoatCoreError.rpcFailure(message: "Upload timed out"))
        await waitUntil { vm.uploadState(for: "img-1") == .failed("Upload timed out") }
        XCTAssertFalse(vm.canSend)
        XCTAssertEqual(vm.sendBlockReason, "Retry or remove the failed attachment")
        await assertSendNil(vm)
        XCTAssertNil(vm.alert)

        // Retry restarts upload and unblocks send on completion.
        vm.retry(attachmentId: "img-1")
        await gate.waitForAttempt(count: 2)
        XCTAssertEqual(vm.uploadState(for: "img-1"), .uploading(progress: 0))
        XCTAssertFalse(vm.canSend)

        let uploaded = NewTaskUploadedAttachment(id: "img-1", uploadedAttachmentId: "att-up-1", transportEnvironmentId: "mac-studio", fileName: "shot.png", mimeType: "image/png")
        gate.succeed(with: uploaded)
        await waitUntil { vm.uploadState(for: "img-1") == .uploaded(uploaded) }
        XCTAssertNil(vm.sendBlockReason)
        XCTAssertTrue(vm.canSend)
        XCTAssertEqual(client.recordedFleetUploadRequests.count, 2)
        XCTAssertEqual(client.recordedFleetUploadRequests.first?.transportEnvironmentId, "mac-studio")
    }

    func testFleetAttachmentOnlyStartAndRefusedVsUnknownOutcomeCommandIdRotation() async throws {
        let client = PreviewGoatCoreClient()
        var ctx = client.newTaskContext
        ctx.projects.append(makeFleetProject())
        client.newTaskContext = ctx

        let outcomes = FleetStartScriptedResults([
            .failure(NewTaskFleetStartError.refused("Update cc-linux-01 to start a thread with attachments.")),
            .failure(NewTaskFleetStartError.unknownOutcome("   ")),
            .success(GoatThreadRef(environmentId: "mac-studio", threadId: "goat2-remote:cc-linux-01:t-final")),
        ])
        client.fleetStartHandler = { request in try outcomes.next(for: request) }

        let (vm, flow, _, opened) = await makeFixture(
            client: client,
            draftId: "fleet-2",
            environmentId: "cc-linux-01",
            projectId: "proj-fleet",
            ids: ["thr-1", "cmd-1", "msg-1", "thr-2", "cmd-2", "msg-2", "thr-3", "cmd-3", "msg-3"]
        )

        // Empty text + uploaded attachment is allowed on fleet!
        vm.addAttachment(try makeAttachment(id: "img-only"))
        await waitUntil {
            if case .uploaded = vm.uploadState(for: "img-only") { return true }
            return false
        }
        XCTAssertEqual(vm.text, "")
        XCTAssertTrue(vm.canSend)

        // 1. Definite refusal: alert with machine + error message, draft kept, commandId rotates.
        await assertSendNil(vm)
        XCTAssertEqual(vm.alert?.title, "Could not start the thread on cc-linux-01")
        XCTAssertEqual(vm.alert?.message, "Update cc-linux-01 to start a thread with attachments.")
        XCTAssertNotNil(flow.store.record("fleet-2"))
        XCTAssertTrue(opened.refs.isEmpty)
        let firstCommandId = try XCTUnwrap(client.recordedFleetStartRequests.first?.commandId)
        XCTAssertEqual(client.recordedFleetStartRequests.first?.uploadedAttachments.count, 1)

        // 2. Next attempt uses rotated commandId; unknownOutcome keeps it and shows fallback message.
        await assertSendNil(vm)
        XCTAssertEqual(vm.alert?.title, "Could not start the thread on cc-linux-01")
        XCTAssertEqual(vm.alert?.message, "cc-linux-01 did not answer. Try again.")
        XCTAssertNotNil(flow.store.record("fleet-2"))
        let secondCommandId = try XCTUnwrap(client.recordedFleetStartRequests.last?.commandId)
        XCTAssertNotEqual(secondCommandId, firstCommandId, "refused must rotate commandId")

        // 3. Retry after unknownOutcome reuses secondCommandId and succeeds.
        let ref = await vm.send()
        let thirdCommandId = try XCTUnwrap(client.recordedFleetStartRequests.last?.commandId)
        XCTAssertEqual(thirdCommandId, secondCommandId, "unknownOutcome must preserve commandId")
        XCTAssertEqual(ref, GoatThreadRef(environmentId: "mac-studio", threadId: "goat2-remote:cc-linux-01:t-final"))
        XCTAssertEqual(opened.refs, [GoatThreadRef(environmentId: "mac-studio", threadId: "goat2-remote:cc-linux-01:t-final")])
        XCTAssertNil(flow.store.record("fleet-2"), "fleet draft is cleared on success")
        XCTAssertEqual(flow.store.lastThreadProject, NewTaskProjectRef(environmentId: "cc-linux-01", projectId: "proj-fleet"))
    }

    private func waitUntil(maxYields: Int = 50, _ condition: @MainActor () -> Bool) async {
        await waitUntilPolled("draft condition", condition)
    }
}

// MARK: - Deterministic Test Doubles

@MainActor
private final class OpenedRefBox { var refs: [GoatThreadRef] = [] }

private final class SequentialIDBox: @unchecked Sendable {
    private let lock = NSLock()
    private var values: [String]
    private var counter = 0
    init(_ values: [String]) { self.values = values }
    func next() -> String {
        lock.withLock {
            if !values.isEmpty { return values.removeFirst() }
            counter += 1; return "seq-\(counter)"
        }
    }
}

private final class FleetStartScriptedResults: @unchecked Sendable {
    private let lock = NSLock()
    private var queue: [Result<GoatThreadRef, any Error>]
    init(_ queue: [Result<GoatThreadRef, any Error>]) { self.queue = queue }
    func next(for _: NewTaskFleetStartRequest) throws -> GoatThreadRef {
        try lock.withLock { queue.removeFirst() }.get()
    }
}

private final class PausableFleetUploadGate: @unchecked Sendable {
    private let lock = NSLock()
    private var attemptCount = 0
    private var attemptWaiters: [(Int, CheckedContinuation<Void, Never>)] = []
    private var activeProgress: (@Sendable (Double) -> Void)?
    private var activeContinuation: CheckedContinuation<NewTaskUploadedAttachment, any Error>?

    func upload(transportId _: String, attachment _: ComposerAttachmentItem, progress: @escaping @Sendable (Double) -> Void) async throws -> NewTaskUploadedAttachment {
        try await withCheckedThrowingContinuation { continuation in
            let ready: [CheckedContinuation<Void, Never>] = lock.withLock {
                attemptCount += 1; activeProgress = progress; activeContinuation = continuation
                let matched = attemptWaiters.filter { $0.0 <= attemptCount }.map(\.1)
                attemptWaiters.removeAll { $0.0 <= attemptCount }
                return matched
            }
            for waiter in ready { waiter.resume() }
        }
    }

    func waitForAttempt(count target: Int) async {
        await withCheckedContinuation { continuation in
            let ready = lock.withLock { () -> Bool in
                if attemptCount >= target { return true }
                attemptWaiters.append((target, continuation)); return false
            }
            if ready { continuation.resume() }
        }
    }

    func reportProgress(_ fraction: Double) { lock.withLock { activeProgress }?(fraction) }
    func succeed(with uploaded: NewTaskUploadedAttachment) {
        lock.withLock { defer { activeContinuation = nil; activeProgress = nil }; return activeContinuation }?.resume(returning: uploaded)
    }
    func fail(with error: any Error) {
        lock.withLock { defer { activeContinuation = nil; activeProgress = nil }; return activeContinuation }?.resume(throwing: error)
    }
}

private final class PausableEnqueueClient: GoatCoreClientProtocol, @unchecked Sendable {
    private let backing: PreviewGoatCoreClient
    private let lock = NSLock()
    private var pendingRequest: NewTaskEnqueueRequest?
    private var continuation: CheckedContinuation<GoatThreadRef, any Error>?
    private var waiters: [CheckedContinuation<Void, Never>] = []
    private var entered = false

    init(backing: PreviewGoatCoreClient) { self.backing = backing }

    func waitUntilEnqueuing() async {
        await withCheckedContinuation { cont in
            let ready = lock.withLock { () -> Bool in if entered { return true }; waiters.append(cont); return false }
            if ready { cont.resume() }
        }
    }

    func resumeSuccess() {
        let (req, cont) = lock.withLock { () -> (NewTaskEnqueueRequest?, CheckedContinuation<GoatThreadRef, any Error>?) in
            defer { pendingRequest = nil; continuation = nil }; return (pendingRequest, continuation)
        }
        guard let req, let cont else { return }
        Task { do { cont.resume(returning: try await backing.enqueueNewThread(req)) } catch { cont.resume(throwing: error) } }
    }

    func enqueueNewThread(_ request: NewTaskEnqueueRequest) async throws -> GoatThreadRef {
        try await withCheckedThrowingContinuation { cont in
            let list = lock.withLock { () -> [CheckedContinuation<Void, Never>] in
                pendingRequest = request; continuation = cont; entered = true
                defer { waiters.removeAll() }; return waiters
            }
            for w in list { w.resume() }
        }
    }

    func loadNewTaskContext() async throws -> NewTaskContextSnapshot { try await backing.loadNewTaskContext() }
    func openScratchLocation(environmentId: String) async throws -> NewTaskStartLocation { try await backing.openScratchLocation(environmentId: environmentId) }
    func loadNewTaskBranches(environmentId: String, cwd: String, query: String, refKind: NewTaskRefKind, cursor: Int?, refresh: Bool) async throws -> NewTaskBranchPage { try await backing.loadNewTaskBranches(environmentId: environmentId, cwd: cwd, query: query, refKind: refKind, cursor: cursor, refresh: refresh) }
    func switchNewTaskBranch(environmentId: String, cwd: String, refName: String) async throws -> String? { try await backing.switchNewTaskBranch(environmentId: environmentId, cwd: cwd, refName: refName) }
    func newThreadEnqueueStatus(messageId: String) async throws -> GoatThreadRef? { try await backing.newThreadEnqueueStatus(messageId: messageId) }
    var projectsManagerClient: (any ProjectsManagerClient)? { backing.projectsManagerClient }
    private func unimplemented(_ name: String) -> GoatCoreError { .coreBindingNotAttached(operation: name) }
    func loadWorkspaceSnapshot() async throws -> WorkspaceSnapshot { throw unimplemented(#function) }
    func selectMachine(id: String) async throws -> WorkspaceSnapshot { throw unimplemented(#function) }
    func reconnectMachine(id: String) async throws -> MachineSummary { throw unimplemented(#function) }
    func removeMachine(id: String) async throws -> WorkspaceSnapshot { throw unimplemented(#function) }
    func pairMachine(input: PairingMethodInput) async throws -> MachineSummary { throw unimplemented(#function) }
    func launchBotPrompt(botID: String, prompt: String, modelID: String?) async throws -> ThreadSummary { throw unimplemented(#function) }
    func searchThreads(query: ThreadSearchQuery) async throws -> ThreadPageResult { throw unimplemented(#function) }
    func setThreadPinned(threadID: String, isPinned: Bool) async throws -> ThreadSummary { throw unimplemented(#function) }
    func setThreadArchived(threadID: String, isArchived: Bool) async throws -> ThreadSummary { throw unimplemented(#function) }
    func resolveDecision(decisionID: String, action: InboxDecisionAction) async throws { throw unimplemented(#function) }
    func answerDecision(decisionID: String, answer: String) async throws { throw unimplemented(#function) }
    func loadThreadDetail(threadID: String, machineID: String?) async throws -> ThreadDetailSnapshot { throw unimplemented(#function) }
    func sendMessage(threadID: String, text: String, attachments: [ComposerAttachmentItem], configuration: ComposerConfiguration?) async throws -> ThreadMessageItem { throw unimplemented(#function) }
    func stopThreadRun(threadID: String) async throws -> ThreadDetailSnapshot { throw unimplemented(#function) }
    func updateComposerConfiguration(threadID: String, configuration: ComposerConfiguration) async throws -> ComposerConfiguration { throw unimplemented(#function) }
    func queueOutboxMessage(threadID: String, text: String, attachments: [ComposerAttachmentItem]) async throws -> OutboxMessageEntry { throw unimplemented(#function) }
    func retryOutboxMessage(entryID: String) async throws -> ThreadMessageItem { throw unimplemented(#function) }
    func cancelOutboxMessage(entryID: String) async throws { throw unimplemented(#function) }
    func loadLibrarySettings(identity: GoatAppIdentity) async throws -> LibrarySettingsSnapshot { throw unimplemented(#function) }
    func updateNotificationPrivacy(_ mode: NotificationPrivacyMode) async throws -> NotificationPrivacyMode { throw unimplemented(#function) }
    func updateAppearancePreference(_ preference: AppearancePreference) async throws -> AppearancePreference { throw unimplemented(#function) }
    func clearVolatileCache() async throws -> StorageCacheBreakdown { throw unimplemented(#function) }
    func loadDiffSnapshot(threadID: String?, scope: DiffScope) async throws -> DiffSnapshot { throw unimplemented(#function) }
    func loadDiffFile(threadID: String?, scope: DiffScope, path: String) async throws -> DiffFileDetail { throw unimplemented(#function) }
    func toggleDiffFileReviewed(threadID: String?, scope: DiffScope, path: String) async throws -> Bool { throw unimplemented(#function) }
    func loadDiffReviewComments(threadID: String?, path: String) async throws -> [PrReviewCommentItem] { throw unimplemented(#function) }
    func loadFilesSnapshot(threadID: String?, dirPath: String) async throws -> FilesSnapshot { throw unimplemented(#function) }
    func setDirectoryExpanded(threadID: String?, dirPath: String, expanded: Bool) async throws -> FilesSnapshot { throw unimplemented(#function) }
    func loadFilePreview(threadID: String?, path: String, startLine: Int, endLine: Int) async throws -> FilePreviewResult { throw unimplemented(#function) }
    func searchFiles(threadID: String?, query: String, limit: Int) async throws -> [FileSearchMatchItem] { throw unimplemented(#function) }
    func invalidateFilePath(threadID: String?, path: String) async throws -> FilesSnapshot { throw unimplemented(#function) }
    func loadTerminalSnapshot(threadID: String?) async throws -> TerminalSnapshot { throw unimplemented(#function) }
    func selectTerminalSession(sessionID: String) async throws -> TerminalSnapshot { throw unimplemented(#function) }
    func createTerminalSession(threadID: String?, cwd: String?, title: String?) async throws -> TerminalSessionItem { throw unimplemented(#function) }
    func sendTerminalInput(sessionID: String, input: String) async throws -> TerminalSessionItem { throw unimplemented(#function) }
    func clearTerminalScrollback(sessionID: String) async throws -> TerminalSessionItem { throw unimplemented(#function) }
    func reconnectTerminalSession(sessionID: String) async throws -> TerminalSessionItem { throw unimplemented(#function) }
    func closeTerminalSession(sessionID: String) async throws -> TerminalSnapshot { throw unimplemented(#function) }
    func loadPullRequests(filter: PrFilter) async throws -> PrSnapshot { throw unimplemented(#function) }
    func loadPullRequestDetail(prID: String) async throws -> PrDetailItem { throw unimplemented(#function) }
    func setPullRequestWatched(prID: String, watched: Bool) async throws -> PrSummaryItem { throw unimplemented(#function) }
    func performPullRequestAction(prID: String, action: PrActionKind) async throws -> PrDetailItem { throw unimplemented(#function) }
}
