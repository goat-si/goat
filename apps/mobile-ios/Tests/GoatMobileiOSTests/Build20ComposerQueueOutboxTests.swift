import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// Build 20 iOS-20A regression suite:
/// S1-P0-1, S1-P0-3, S2-P0-2, S1-P1-1, S1-P1-2, S1-P1-6, S2-P1-7, S2-P2-1.
final class Build20ComposerQueueOutboxTests: XCTestCase {

    // MARK: - S1-P0-1: Composer snap-back & approveProposedPlan configWriteChain fence

    @MainActor
    func testS1_P0_1_StaleZeroRequestedAtSnapshotDoesNotSnapBackAfterConfigWriteAndApprovePlanUsesResendClient() async throws {
        let initialConfig = ComposerConfiguration(
            modelID: "gpt-6.1-sol",
            modelLabel: "GPT 6.1 Sol",
            providerInstanceID: "codex-primary",
            effort: .high,
            runtimeMode: .fullAccess,
            interactionMode: .plan
        )
        let plan = ThreadProposedPlanCard(
            planID: "plan-b20-1",
            markdown: "1. Ship fix\n2. Verify",
            status: .pending
        )
        let planMessage = ThreadMessageItem(
            id: "msg-plan-1",
            role: .assistant,
            authorLabel: "Assistant",
            body: "Here is the plan.",
            timestampLabel: "Now",
            isStreaming: false,
            proposedPlan: plan
        )
        let stalePlanDetail = Self.makeThreadDetail(
            threadID: "env-hub::thr-b20-p01",
            machineID: "env-hub",
            messages: [planMessage],
            composerConfig: initialConfig
        )
        let spy = Build20SpyCoreClient(detail: stalePlanDetail)
        let vm = ThreadDetailViewModel(
            threadID: "env-hub::thr-b20-p01",
            machineID: "env-hub",
            client: spy
        )
        await vm.load()
        XCTAssertEqual(vm.composerConfig.interactionMode, .plan)

        // Approve proposed plan must switch Plan -> Build through updateComposerConfiguration (scoped machineID + fence).
        let approved = await vm.approveProposedPlan(plan)
        XCTAssertTrue(approved)
        XCTAssertEqual(vm.composerConfig.interactionMode, .build)
        XCTAssertEqual(
            spy.scopedConfigUpdateCount,
            1,
            "approveProposedPlan must route Plan->Build through ThreadDetailViewModel.updateComposerConfiguration (scoped client + configWriteChain)"
        )
        XCTAssertEqual(spy.unscopedConfigUpdateCount, 0)

        // A stale snapshot with requestedAt == 0 arriving after a confirmed config write must NOT snap back to .plan.
        vm.applyLoadedDetail(stalePlanDetail, requestedAt: 0)
        XCTAssertEqual(
            vm.composerConfig.interactionMode,
            .build,
            "Stale requestedAt=0 detail snapshot must not snap composerConfig back to .plan after a confirmed write"
        )
    }

    @MainActor
    func testS1_P0_1_ConfigWriteBeforeInitialLoadDoesNotSuppressInitialLoadAdoption() async {
        let serverConfig = ComposerConfiguration(
            modelID: "claude-opus-4-6",
            modelLabel: "Claude Opus 4.6",
            providerInstanceID: "claude-work",
            effort: .high,
            runtimeMode: .approvalRequired,
            interactionMode: .build
        )
        let detail = Self.makeThreadDetail(
            threadID: "env-hub::thr-pre-load",
            machineID: "env-hub",
            messages: [],
            composerConfig: serverConfig
        )
        let spy = Build20SpyCoreClient(detail: detail)
        let vm = ThreadDetailViewModel(threadID: "env-hub::thr-pre-load", machineID: "env-hub", client: spy)
        // Write before initial load() bumps snapshotRequestCounter past 0 -> 1, so initial load gets requestedAt = 2 (> 1).
        await vm.updateComposerConfiguration(ComposerConfiguration(modelID: "gpt-6.1-sol", modelLabel: "GPT 6.1 Sol"))
        spy.detail = detail // simulate server having authoritative serverConfig on subsequent load()
        await vm.load()
        XCTAssertEqual(vm.composerConfig.modelID, "claude-opus-4-6")
    }

    @MainActor
    func testS1_P0_1_ApproveProposedPlanFailureSurfacesAlertAndKeepsPlanMode() async throws {
        let initialConfig = ComposerConfiguration(
            modelID: "gpt-6.1-sol",
            modelLabel: "GPT 6.1 Sol",
            providerInstanceID: "codex-primary",
            effort: .high,
            runtimeMode: .fullAccess,
            interactionMode: .plan
        )
        let plan = ThreadProposedPlanCard(planID: "plan-b20-fail", markdown: "1. Do X", status: .pending)
        let msg = ThreadMessageItem(
            id: "msg-plan-fail", role: .assistant, authorLabel: "Assistant",
            body: "Plan", timestampLabel: "Now", isStreaming: false, proposedPlan: plan
        )
        let detail = Self.makeThreadDetail(
            threadID: "env-hub::thr-b20-p01-fail",
            machineID: "env-hub",
            messages: [msg],
            composerConfig: initialConfig
        )
        let spy = Build20SpyCoreClient(detail: detail)
        spy.configUpdateError = GoatCoreError.rpcFailure(message: "Switch blocked by pending resend")
        let vm = ThreadDetailViewModel(threadID: "env-hub::thr-b20-p01-fail", machineID: "env-hub", client: spy)
        await vm.load()

        let approved = await vm.approveProposedPlan(plan)
        XCTAssertFalse(approved)
        XCTAssertEqual(vm.composerConfig.interactionMode, .plan)
        XCTAssertNil(vm.sendErrorMessage)
        XCTAssertEqual(vm.sessionActionAlert?.title, "Could not switch out of Plan mode")
        XCTAssertEqual(vm.sessionActionAlert?.message, "Switch blocked by pending resend")
    }

    // MARK: - S1-P0-3: Host-queued cancel_queued & edit_queued without local SQLite hit

    func testS1_P0_3_CancelHostQueuedInputSucceedsWithoutLocalOutboxHitAndPropagatesErrors() async throws {
        let (client, bridge, _) = try await Build19ModelSwitchResendTests.makeConnectedLiveClient()
        // Notice: NO entry in local SQLite outbox! Host-queued input came from desktop or was already delivered.
        bridge.rpcResponder = { method, paramsJSON in
            if method == "cancel_queued" {
                let obj = LiveGoatCoreClientProjections.parseJSONObject(paramsJSON)
                if (obj?["inputId"] as? String) == "in_host_reject" {
                    return (false, nil, "Queued input already started running")
                }
                return (true, #"{"ok":true}"#, nil)
            }
            return (true, "{}", nil)
        }

        // Direct host cancel succeeds without requiring a local SQLite outbox hit.
        try await client.cancelHostQueuedInput(
            threadID: "env-hub::thr-q1",
            machineID: "env-hub",
            inputID: "in_host_ok"
        )
        let okRPC = try XCTUnwrap(bridge.recordedRPCs.last(where: { $0.method == "cancel_queued" }))
        let okParams = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(okRPC.paramsJSON))
        XCTAssertEqual(okParams["threadId"] as? String, "thr-q1")
        XCTAssertEqual(okParams["inputId"] as? String, "in_host_ok")

        // Host rejection MUST propagate instead of being swallowed.
        do {
            try await client.cancelHostQueuedInput(
                threadID: "env-hub::thr-q1",
                machineID: "env-hub",
                inputID: "in_host_reject"
            )
            XCTFail("cancelHostQueuedInput must propagate host cancel_queued errors")
        } catch {
            XCTAssertTrue(error.localizedDescription.contains("already started running"))
        }

        // cancelOutboxMessage for a non-outbox host input MUST also propagate cancel_queued errors.
        let entryID = "in_host_queue_42"
        _ = try bridge.enqueueOutbox(
            entryID: entryID,
            clientRequestID: "req-host-42",
            environmentID: "env-hub",
            scopeID: "thr-q1",
            kind: .threadMessage,
            payloadJSON: #"{"threadId":"thr-q1","text":"queued host input"}"#,
            attachmentPaths: []
        )
        bridge.rpcResponder = { method, _ in
            if method == "cancel_queued" {
                return (false, nil, "Queued input already started running")
            }
            return (true, "{}", nil)
        }

        do {
            try await client.cancelOutboxMessage(entryID: entryID)
            XCTFail("cancelOutboxMessage must propagate cancel_queued RPC failure instead of swallowing via try?")
        } catch {
            XCTAssertTrue(error.localizedDescription.contains("already started running"))
        }
    }

    @MainActor
    func testS1_P0_3_HostQueuedEditSurvivesLiveRefreshAndCancelPropagatesInViewModel() async throws {
        let q1 = ThreadQueuedInputSummary(inputID: "in_host_1", text: "Original queued prompt")
        let q2 = ThreadQueuedInputSummary(inputID: "in_host_2", text: "Second queued prompt")
        let detail = Self.makeThreadDetail(
            threadID: "env-hub::thr-host-q",
            machineID: "env-hub",
            messages: [],
            hostQueuedInputs: [q1, q2],
            hostQueueRevision: 4
        )
        let spy = Build20SpyCoreClient(detail: detail)
        let vm = ThreadDetailViewModel(threadID: "env-hub::thr-host-q", machineID: "env-hub", client: spy)
        await vm.load()

        // Start editing host-queued input; live refresh must NOT wipe editingQueuedEntry!
        vm.beginEditingHostQueuedInput(q1)
        XCTAssertEqual(vm.editingQueuedEntry?.id, "in_host_1")
        XCTAssertEqual(vm.draftText, "Original queued prompt")

        vm.applyLoadedDetail(detail, requestedAt: 10)
        XCTAssertEqual(vm.editingQueuedEntry?.id, "in_host_1", "Live refresh must preserve editingQueuedEntry for host-queued inputs")

        let genBeforeSave = vm.silentRefreshGeneration
        vm.draftText = "Updated queued prompt"
        let saved = await vm.saveEditedQueuedMessage()
        XCTAssertTrue(saved)
        XCTAssertGreaterThan(vm.silentRefreshGeneration, genBeforeSave)
        XCTAssertEqual(vm.hostQueuedInputs.first?.text, "Updated queued prompt")

        // Failed host cancel keeps item and surfaces alert.
        spy.hostCancelError = GoatCoreError.rpcFailure(message: "Input already dispatched")
        let failedCancel = await vm.cancelHostQueuedInput(id: "in_host_2")
        XCTAssertFalse(failedCancel)
        XCTAssertEqual(vm.hostQueuedInputs.count, 2)
        XCTAssertEqual(vm.sessionActionAlert?.message, "Input already dispatched")

        // Successful host cancel removes item and bumps silentRefreshGeneration.
        spy.hostCancelError = nil
        let genBeforeCancel = vm.silentRefreshGeneration
        let succeededCancel = await vm.cancelHostQueuedInput(id: "in_host_2")
        XCTAssertTrue(succeededCancel)
        XCTAssertEqual(spy.cancelledHostInputIDs, ["in_host_2"])
        XCTAssertEqual(vm.hostQueuedInputs.map(\.inputID), ["in_host_1"])
        XCTAssertGreaterThan(vm.silentRefreshGeneration, genBeforeCancel)

        // Feed row helper exposes cancel action for host-queued entries.
        let hostQueuedEntry = OutboxMessageEntry(id: "in_host_1", threadID: vm.threadID, text: "Updated queued prompt")
        let hostMsg = ThreadMessageItem(
            id: "queued-in_host_1", role: .user, authorLabel: "You",
            body: "Updated queued prompt", timestampLabel: "Pending",
            isStreaming: false, localTime: .queued(hostQueuedEntry)
        )
        XCTAssertNotNil(ThreadFeedRowView.resolveCancelQueuedAction(for: hostMsg, viewModel: vm))
    }

    // MARK: - S2-P0-2: Permanent RPC drain failures record outbox failure instead of deadlocking

    func testS2_P0_2_DrainPermanentAndTransientRpcFailuresRecordOutboxFailureAndUnblockOtherThreads() async throws {
        let baseBridge = FakeNativeClientBridge()
        let recordingBridge = Build20FailureRecordingBridge(inner: baseBridge)
        let keychain = InMemoryKeychainForRealHub()
        let store = NativePairedMachineStore(backend: keychain, accessGroup: "test.b20.outbox.\(UUID().uuidString)")
        store.savePairedMachines([
            PersistedPairedMachineRecord(
                environmentID: "env-hub",
                nodeID: "env-hub",
                displayName: "Hub Mac",
                remoteNoisePubB64: "bm9pc2VwdWI",
                relays: ["wss://relay.goat.si"],
                direct: [],
                hostAddress: "wss://relay.goat.si",
                routeKindRaw: "pen_relay"
            ),
        ])
        let client = LiveGoatCoreClient(bridge: recordingBridge, identity: .dev, machineStore: store, enableNetworkMonitor: false)
        _ = try await client.loadWorkspaceSnapshot()
        let socketID = try XCTUnwrap(baseBridge.openedSockets.first?.socketID)
        // Mark initial socket already drained so phone_hello does not spawn a competing detached drain task.
        client.lock.withLock { client.lastDrainedSocketIDByEnv["env-hub"] = socketID }
        baseBridge.emitInboundFrame(
            environmentID: "env-hub",
            socketID: socketID,
            rawJSON: #"{"type":"phone_hello","protocolVersion":2,"hostLabel":"Hub Mac","scopes":["threads:read","threads:write"]}"#
        )

        // Enqueue 3 outbox items across 3 threads: one permanent failure, one transient failure, one success.
        _ = try recordingBridge.enqueueOutbox(
            entryID: "outbox-perm",
            clientRequestID: "cid-perm",
            environmentID: "env-hub",
            scopeID: "thr-archived",
            kind: .threadMessage,
            payloadJSON: #"{"threadId":"thr-archived","text":"fails permanently","mode":"followup"}"#,
            attachmentPaths: []
        )
        _ = try recordingBridge.enqueueOutbox(
            entryID: "outbox-trans",
            clientRequestID: "cid-trans",
            environmentID: "env-hub",
            scopeID: "thr-busy",
            kind: .threadMessage,
            payloadJSON: #"{"threadId":"thr-busy","text":"fails transiently","mode":"followup"}"#,
            attachmentPaths: []
        )
        _ = try recordingBridge.enqueueOutbox(
            entryID: "outbox-ok",
            clientRequestID: "cid-ok",
            environmentID: "env-hub",
            scopeID: "thr-healthy",
            kind: .threadMessage,
            payloadJSON: #"{"threadId":"thr-healthy","text":"delivers cleanly","mode":"followup"}"#,
            attachmentPaths: []
        )

        baseBridge.rpcResponder = { method, paramsJSON in
            guard method == "send_input" else { return (true, "{}", nil) }
            let tid = LiveGoatCoreClientProjections.parseJSONObject(paramsJSON)?["threadId"] as? String
            switch tid {
            case "thr-archived":
                return (false, nil, "Thread is archived and read-only")
            case "thr-busy":
                return (false, nil, "Request timed out; please try again")
            case "thr-healthy":
                return (true, #"{"inputId":"in_delivered_1"}"#, nil)
            default:
                return (true, "{}", nil)
            }
        }

        await client.drainPendingOutbox(environmentID: "env-hub")

        // Permanent failure recorded as permanent = true and transitioned to failed_permanent (not stuck in queued!).
        let permRecord = try XCTUnwrap(recordingBridge.recordedFailures.first(where: { $0.entryID == "outbox-perm" }))
        XCTAssertTrue(permRecord.permanent, "Permanent RPC rejection must record permanent=true")
        XCTAssertTrue(permRecord.error.contains("archived"))
        let storedPerm = try XCTUnwrap(try recordingBridge.listOutbox(environmentID: "env-hub", scopeID: "thr-archived").first)
        XCTAssertEqual(storedPerm.status, "failed_permanent")
        XCTAssertEqual(storedPerm.lastError, permRecord.error)

        // Transient timeout recorded as permanent = false (retry_scheduled).
        let transRecord = try XCTUnwrap(recordingBridge.recordedFailures.first(where: { $0.entryID == "outbox-trans" }))
        XCTAssertFalse(transRecord.permanent, "Transient timeout must record permanent=false")
        let storedTrans = try XCTUnwrap(try recordingBridge.listOutbox(environmentID: "env-hub", scopeID: "thr-busy").first)
        XCTAssertEqual(storedTrans.status, "retry_scheduled")

        // Healthy thread still drained and delivered without being deadlocked.
        let healthyRemaining = try recordingBridge.listOutbox(environmentID: "env-hub", scopeID: "thr-healthy")
        XCTAssertTrue(healthyRemaining.isEmpty, "Healthy thread outbox entry must drain even when another thread fails")
    }

    /// Build 34: the host can have a message whose answer did not come in time. A refusal stays one.
    func testATimedOutSendFromTheOutboxIsNotCalledFailed() async throws {
        let recordingBridge = Build20FailureRecordingBridge(inner: FakeNativeClientBridge())
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub(), accessGroup: "test.b34.outbox.\(UUID().uuidString)")
        store.savePairedMachines([
            PersistedPairedMachineRecord(
                environmentID: "env-hub", nodeID: "env-hub", displayName: "Hub Mac", remoteNoisePubB64: "bm9pc2VwdWI",
                relays: ["wss://relay.goat.si"], direct: [], hostAddress: "wss://relay.goat.si", routeKindRaw: "pen_relay"
            ),
        ])
        let client = LiveGoatCoreClient(bridge: recordingBridge, identity: .dev, machineStore: store, enableNetworkMonitor: false)
        _ = try await client.loadWorkspaceSnapshot()
        let socketID = try XCTUnwrap(recordingBridge.inner.openedSockets.first?.socketID)
        client.lock.withLock { client.lastDrainedSocketIDByEnv["env-hub"] = socketID }
        recordingBridge.inner.emitInboundFrame(
            environmentID: "env-hub", socketID: socketID,
            rawJSON: #"{"type":"phone_hello","protocolVersion":2,"hostLabel":"Hub Mac","scopes":["threads:read","threads:write"]}"#
        )
        for name in ["late", "refused"] {
            _ = try recordingBridge.enqueueOutbox(
                entryID: "outbox-\(name)", clientRequestID: "cid-\(name)", environmentID: "env-hub", scopeID: "thr-\(name)", kind: .threadMessage,
                payloadJSON: #"{"threadId":"thr-\#(name)","text":"Hi","mode":"followup"}"#, attachmentPaths: []
            )
        }
        recordingBridge.inner.rpcResponder = { method, params in
            guard method == "send_input" else { return (true, "{}", nil) }
            return (false, nil, params.contains("thr-late") ? "RPC 'send_input' timed out after 15000ms." : "Thread is archived and read-only")
        }
        // A drain that runs already makes this one return at once, so ask until both were tried.
        let deadline = ContinuousClock.now.advanced(by: .seconds(10))
        while recordingBridge.recordedFailures.count < 2, ContinuousClock.now < deadline {
            await client.drainPendingOutbox(environmentID: "env-hub")
            await Task.yield()
        }
        let late = try XCTUnwrap(try recordingBridge.listOutbox(environmentID: "env-hub", scopeID: "thr-late").first)
        XCTAssertEqual(late.waitReason, .deliveryUncertain)
        XCTAssertEqual(late.status, "retry_scheduled", "it goes out again under the same request ID")
        let refused = try XCTUnwrap(try recordingBridge.listOutbox(environmentID: "env-hub", scopeID: "thr-refused").first)
        XCTAssertNotEqual(refused.waitReason, .deliveryUncertain)
        XCTAssertEqual(refused.status, "failed_permanent")
    }

    func testS2_P0_2_NativeDispatchHonorsBackoffReconcilesStaleInFlightAndRequeuesAbortedBatch() async throws {
        // 1. Transient HTTP 429/5xx & disconnect classification.
        XCTAssertFalse(LiveGoatCoreClient.isPermanentOutboxDrainError(GoatCoreError.rpcFailure(message: "Attachment upload failed (HTTP 429).")))
        XCTAssertFalse(LiveGoatCoreClient.isPermanentOutboxDrainError(GoatCoreError.rpcFailure(message: "Attachment upload failed (HTTP 503).")))
        XCTAssertFalse(LiveGoatCoreClient.isPermanentOutboxDrainError(GoatCoreError.rpcFailure(message: "Peer connection reset by remote")))
        XCTAssertTrue(LiveGoatCoreClient.isPermanentOutboxDrainError(GoatCoreError.rpcFailure(message: "Attachment upload failed (HTTP 400).")))
        XCTAssertTrue(LiveGoatCoreClient.isPermanentOutboxDrainError(GoatCoreError.rpcFailure(message: "Thread is archived")))

        let baseBridge = FakeNativeClientBridge()
        let nativeBridge = Build20NativeDispatchBridge(inner: baseBridge)
        let keychain = InMemoryKeychainForRealHub()
        let store = NativePairedMachineStore(backend: keychain, accessGroup: "test.b20.native.\(UUID().uuidString)")
        store.savePairedMachines([
            PersistedPairedMachineRecord(
                environmentID: "env-hub",
                nodeID: "env-hub",
                displayName: "Hub Mac",
                remoteNoisePubB64: "bm9pc2VwdWI",
                relays: ["wss://relay.goat.si"],
                direct: [],
                hostAddress: "wss://relay.goat.si",
                routeKindRaw: "pen_relay"
            ),
        ])
        let client = LiveGoatCoreClient(bridge: nativeBridge, identity: .dev, machineStore: store, enableNetworkMonitor: false)
        _ = try await client.loadWorkspaceSnapshot()
        let socketID = try XCTUnwrap(baseBridge.openedSockets.first?.socketID)
        client.lock.withLock { client.lastDrainedSocketIDByEnv["env-hub"] = socketID }
        baseBridge.emitInboundFrame(
            environmentID: "env-hub",
            socketID: socketID,
            rawJSON: #"{"type":"phone_hello","protocolVersion":2,"hostLabel":"Hub Mac","scopes":["threads:read","threads:write"]}"#
        )

        // 2. When Rust takeReadyOutboxEntries returns empty (future backoff / edit lock), drain MUST NOT fall back to raw listOutbox!
        _ = try nativeBridge.enqueueOutbox(
            entryID: "outbox-backoff",
            clientRequestID: "cid-backoff",
            environmentID: "env-hub",
            scopeID: "thr-backoff",
            kind: .threadMessage,
            payloadJSON: #"{"threadId":"thr-backoff","text":"backed off","mode":"followup"}"#,
            attachmentPaths: []
        )
        nativeBridge.nextReadyBatch = []
        await client.drainPendingOutbox(environmentID: "env-hub")
        XCTAssertTrue(
            baseBridge.recordedRPCs.filter({ $0.method == "send_input" }).isEmpty,
            "Native dispatch must NEVER bypass Rust backoff via raw listOutbox fallback"
        )

        // 3. When only stale in_flight entries exist, drain still invokes takeReadyOutboxEntries to reconcile them.
        baseBridge.outboxEntries = [
            NativeOutboxEntryRecord(
                entryID: "outbox-stale-inflight",
                clientRequestID: "cid-stale",
                environmentID: "env-hub",
                scopeID: "thr-stale",
                kind: .threadMessage,
                payloadJSON: #"{"threadId":"thr-stale","text":"stale inflight","mode":"followup"}"#,
                status: "in_flight"
            ),
        ]
        let staleBatchItem = baseBridge.outboxEntries[0]
        let secondBatchItem = NativeOutboxEntryRecord(
            entryID: "outbox-batch-2",
            clientRequestID: "cid-batch-2",
            environmentID: "env-hub",
            scopeID: "thr-batch-2",
            kind: .threadMessage,
            payloadJSON: #"{"threadId":"thr-batch-2","text":"second in batch","mode":"followup"}"#,
            status: "in_flight"
        )
        nativeBridge.nextReadyBatch = [staleBatchItem, secondBatchItem]
        // Simulate environment offline mid-batch on first item: BOTH first & untouched second item must be requeued!
        baseBridge.rpcResponder = { _, _ in (true, "{}", nil) }
        nativeBridge.disconnectAfterTake = { [weak client] in
            // Drop socket right after batch is taken so first entry hits disconnected guard and requeues all entries.
            client?.lock.withLock { _ = client?.socketIDByEnv.removeValue(forKey: "env-hub") }
        }
        await client.drainPendingOutbox(environmentID: "env-hub")
        XCTAssertEqual(nativeBridge.takeReadyCallCount, 2, "Drain must call takeReadyOutboxEntries even when listOutbox only has in_flight")
        XCTAssertEqual(
            Set(nativeBridge.requeuedEntryIDs),
            Set(["outbox-stale-inflight", "outbox-batch-2"]),
            "Aborted native batch must requeue every un-acked InFlight entry"
        )
    }

    // MARK: - S1-P1-1: Legacy effort slider updates optionSelections without snap-back

    func testS1_P1_1_LegacyEffortSliderUpdatesOptionSelectionsAndWirePayload() {
        let legacyModel = ComposerModelOption(
            id: "legacy-reasoner",
            displayName: "Legacy Reasoner",
            providerLabel: "Codex",
            providerInstanceID: "codex-primary",
            supportsReasoningEffort: true,
            optionDescriptors: []
        )
        let config = ComposerConfiguration(
            modelID: "legacy-reasoner",
            modelLabel: "Legacy Reasoner",
            providerInstanceID: "codex-primary",
            effort: .high,
            runtimeMode: .fullAccess,
            interactionMode: .build,
            optionSelections: [ProviderOptionSelection(id: "reasoningEffort", value: .string("high"))]
        )
        var picker = ComposerPickerState(models: [legacyModel], config: config)
        picker.setEffort(.low)

        XCTAssertEqual(picker.config.effort, .low)
        XCTAssertEqual(
            picker.config.optionSelections,
            [ProviderOptionSelection(id: "reasoningEffort", value: .string("low"))]
        )

        let resolved = LiveThreadEngineConfig.resolveModelSelection(
            for: picker.config,
            priorEngine: nil,
            availableModels: [legacyModel],
            catalogFallbackInstanceID: nil
        )
        XCTAssertEqual(
            resolved.sanitizedConfig.effort,
            .low,
            "Legacy effort slider change to .low must not snap back to .high due to stale optionSelections"
        )
        let reasoningWire = resolved.wireOptions.first(where: { ($0["id"] as? String) == "reasoningEffort" })
        XCTAssertEqual(reasoningWire?["value"] as? String, "low")

        // Also test index-based slider commit.
        picker.setEffort(index: 1) // Medium
        XCTAssertEqual(picker.config.effort, .medium)
        XCTAssertEqual(
            picker.config.optionSelections,
            [ProviderOptionSelection(id: "reasoningEffort", value: .string("medium"))]
        )

        // Codex xhigh / Extra High alias matching in ComposerPickerState.
        let codexDescriptor = ProviderOptionDescriptor.select(
            id: "reasoningEffort",
            label: "Effort",
            description: nil,
            options: [
                ProviderOptionChoice(id: "low", label: "Low"),
                ProviderOptionChoice(id: "medium", label: "Medium", isDefault: true),
                ProviderOptionChoice(id: "high", label: "High"),
                ProviderOptionChoice(id: "xhigh", label: "Extra High"),
            ],
            currentValue: "medium",
            promptInjectedValues: [],
            role: .reasoning
        )
        let codexModel = ComposerModelOption(
            id: "gpt-6.1-terra",
            displayName: "GPT 6.1 Terra",
            providerLabel: "Codex",
            providerInstanceID: "codex-primary",
            supportsReasoningEffort: true,
            optionDescriptors: [codexDescriptor]
        )
        var codexPicker = ComposerPickerState(
            models: [codexModel, legacyModel],
            config: ComposerConfiguration(modelID: "gpt-6.1-terra", modelLabel: "GPT 6.1 Terra", providerInstanceID: "codex-primary", effort: .medium)
        )
        codexPicker.setEffort(.max)
        XCTAssertEqual(codexPicker.config.effort, .max)
        XCTAssertEqual(codexPicker.config.optionSelections, [ProviderOptionSelection(id: "reasoningEffort", value: .string("xhigh"))])

        // Switching from descriptor model to legacy model syncs legacy reasoning selection.
        codexPicker.selectModel(id: "legacy-reasoner", providerInstanceID: "codex-primary")
        XCTAssertEqual(codexPicker.config.optionSelections, [ProviderOptionSelection(id: "reasoningEffort", value: .string("max"))])

        // Direct mutation of effort on a legacy model (optionDescriptors: []) with stale optionSelections syncs to new effort.
        let directLegacyMutation = ComposerConfiguration(
            modelID: "legacy-reasoner",
            modelLabel: "Legacy Reasoner",
            providerInstanceID: "codex-primary",
            effort: .low,
            optionSelections: [ProviderOptionSelection(id: "reasoningEffort", value: .string("high"))]
        )
        let resolvedDirectLegacy = LiveThreadEngineConfig.resolveModelSelection(
            for: directLegacyMutation,
            priorEngine: nil,
            availableModels: [legacyModel],
            catalogFallbackInstanceID: nil
        )
        XCTAssertEqual(resolvedDirectLegacy.sanitizedConfig.effort, .low)
        XCTAssertEqual(
            resolvedDirectLegacy.resolvedOptions,
            [ProviderOptionSelection(id: "reasoningEffort", value: .string("low"))]
        )
    }

    // MARK: - S1-P1-2: updateComposerConfiguration omits unchanged modelSelection + catalog drops mismatched preferred

    func testS1_P1_2_CatalogDropsMismatchedPreferredAndUnchangedModelSelectionIsOmitted() async throws {
        let (client, bridge, socketID) = try await Build19ModelSwitchResendTests.makeConnectedLiveClient()
        bridge.emitInboundFrame(
            environmentID: "env-hub",
            socketID: socketID,
            rawJSON: """
            {
              "type": "providers",
              "providers": [
                {
                  "instanceId": "codex-primary",
                  "driver": "codex",
                  "displayName": "Codex",
                  "enabled": true,
                  "probe": {
                    "models": [
                      {
                        "slug": "gpt-6.1-sol",
                        "name": "GPT 6.1 Sol",
                        "capabilities": {
                          "supportsReasoning": true,
                          "optionDescriptors": [
                            { "id": "reasoningEffort", "label": "Effort", "type": "select", "role": "reasoning", "options": [{"id":"low","label":"Low"},{"id":"high","label":"High"}] }
                          ]
                        }
                      }
                    ]
                  }
                },
                {
                  "instanceId": "claude-work",
                  "driver": "claudeAgent",
                  "displayName": "Claude",
                  "enabled": true,
                  "probe": { "models": [{ "slug": "claude-opus-4-6", "name": "Claude Opus 4.6" }] }
                }
              ]
            }
            """
        )

        // Catalog knows claude-opus-4-6 belongs to claude-work, so mismatched preferred "codex-primary" must NOT win.
        XCTAssertEqual(
            client.frames.catalog.providerInstanceID(
                forModelID: "claude-opus-4-6",
                preferredInstanceID: "codex-primary",
                environmentID: "env-hub"
            ),
            "claude-work"
        )
        // Uncataloged model still preserves explicit preferredInstanceID.
        XCTAssertEqual(
            client.frames.catalog.providerInstanceID(
                forModelID: "custom-uncataloged-model",
                preferredInstanceID: "antigravity-personal",
                environmentID: "env-hub"
            ),
            "antigravity-personal"
        )

        // Thread already runs codex-primary / gpt-6.1-sol (default high effort, empty options) in plan mode.
        bridge.emitInboundFrame(
            environmentID: "env-hub",
            socketID: socketID,
            rawJSON: """
            {
              "type": "card_changed",
              "card": {
                "id": "thr-mode-only",
                "kind": "user",
                "title": "Mode Toggle",
                "status": "idle",
                "interactionMode": "plan",
                "updatedAt": "2026-12-22T02:00:00Z",
                "engine": {
                  "providerInstanceId": "codex-primary",
                  "runtimeMode": "full-access",
                  "cwd": "/tmp/repo",
                  "modelSelection": { "instanceId": "codex-primary", "model": "gpt-6.1-sol" }
                }
              }
            }
            """
        )
        bridge.rpcResponder = { method, _ in
            if method == "change_thread" { return (true, #"{"ok":true}"#, nil) }
            return (true, "{}", nil)
        }

        // Only interactionMode changes (plan -> build): must NOT bundle unchanged modelSelection even on reasoning model!
        let modeOnly = ComposerConfiguration(
            modelID: "gpt-6.1-sol",
            modelLabel: "GPT 6.1 Sol",
            providerInstanceID: "codex-primary",
            effort: .high,
            runtimeMode: .fullAccess,
            interactionMode: .build
        )
        _ = try await client.updateComposerConfiguration(threadID: "env-hub::thr-mode-only", configuration: modeOnly)
        let modeRPC = try XCTUnwrap(bridge.recordedRPCs.last(where: { $0.method == "change_thread" }))
        let modeParams = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(modeRPC.paramsJSON))
        XCTAssertNil(modeParams["modelSelection"], "Mode-only update must omit unchanged modelSelection")
        XCTAssertEqual(modeParams["interactionMode"] as? String, "default")

        // Changing reasoning effort DOES bundle modelSelection with updated options.
        let effortChange = ComposerConfiguration(
            modelID: "gpt-6.1-sol",
            modelLabel: "GPT 6.1 Sol",
            providerInstanceID: "codex-primary",
            effort: .low,
            runtimeMode: .fullAccess,
            interactionMode: .build,
            optionSelections: [ProviderOptionSelection(id: "reasoningEffort", value: .string("low"))]
        )
        _ = try await client.updateComposerConfiguration(threadID: "env-hub::thr-mode-only", configuration: effortChange)
        let effortRPC = try XCTUnwrap(bridge.recordedRPCs.last(where: { $0.method == "change_thread" }))
        let effortParams = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(effortRPC.paramsJSON))
        XCTAssertNotNil(effortParams["modelSelection"], "Effort/option change must include modelSelection")

        // Rapid A -> B -> A before card_changed(B) arrives MUST still send modelSelection when reverting to A!
        let toClaude = ComposerConfiguration(
            modelID: "claude-opus-4-6",
            modelLabel: "Claude Opus 4.6",
            providerInstanceID: "claude-work",
            effort: .high,
            runtimeMode: .fullAccess,
            interactionMode: .build
        )
        _ = try await client.updateComposerConfiguration(threadID: "env-hub::thr-mode-only", configuration: toClaude)
        _ = try await client.updateComposerConfiguration(threadID: "env-hub::thr-mode-only", configuration: modeOnly)
        let revertRPC = try XCTUnwrap(bridge.recordedRPCs.last(where: { $0.method == "change_thread" }))
        let revertParams = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(revertRPC.paramsJSON))
        XCTAssertNotNil(
            revertParams["modelSelection"],
            "Rapid A->B->A switch before card_changed(B) must still send modelSelection to revert host back to A"
        )

        // Default-medium model with empty prior options switching explicitly to High MUST send modelSelection!
        bridge.emitInboundFrame(
            environmentID: "env-hub",
            socketID: socketID,
            rawJSON: """
            {
              "type": "providers",
              "providers": [
                {
                  "instanceId": "codex-primary",
                  "driver": "codex",
                  "displayName": "Codex",
                  "enabled": true,
                  "probe": {
                    "models": [
                      {
                        "slug": "gpt-med-default",
                        "name": "GPT Med Default",
                        "capabilities": {
                          "supportsReasoning": true,
                          "optionDescriptors": [
                            { "id": "reasoningEffort", "label": "Effort", "type": "select", "role": "reasoning", "currentValue": "medium", "options": [{"id":"medium","label":"Medium","isDefault":true},{"id":"high","label":"High"}] }
                          ]
                        }
                      }
                    ]
                  }
                }
              ]
            }
            """
        )
        bridge.emitInboundFrame(
            environmentID: "env-hub",
            socketID: socketID,
            rawJSON: """
            {
              "type": "card_changed",
              "card": {
                "id": "thr-med-default",
                "kind": "user",
                "title": "Med Default",
                "status": "idle",
                "updatedAt": "2026-12-22T02:00:00Z",
                "engine": {
                  "providerInstanceId": "codex-primary",
                  "runtimeMode": "full-access",
                  "cwd": "/tmp/repo",
                  "modelSelection": { "instanceId": "codex-primary", "model": "gpt-med-default" }
                }
              }
            }
            """
        )
        let explicitHigh = ComposerConfiguration(
            modelID: "gpt-med-default",
            modelLabel: "GPT Med Default",
            providerInstanceID: "codex-primary",
            effort: .high,
            runtimeMode: .fullAccess,
            interactionMode: .build
        )
        _ = try await client.updateComposerConfiguration(threadID: "env-hub::thr-med-default", configuration: explicitHigh)
        let highRPC = try XCTUnwrap(bridge.recordedRPCs.last(where: { $0.method == "change_thread" }))
        let highParams = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(highRPC.paramsJSON))
        XCTAssertNotNil(
            highParams["modelSelection"],
            "Explicit High on a medium-default model with empty prior options must include modelSelection"
        )
    }

    // MARK: - S1-P1-6: Queue reorder/edit silentRefreshGeneration, detailWithFeed queue/hold preservation, EN/KO clearSession blockers

    @MainActor
    func testS1_P1_6_QueueReorderPreservesGenerationAndDetailWithFeedPreservesQueueHoldFields() async throws {
        let q1 = ThreadQueuedInputSummary(inputID: "in-1", text: "First")
        let q2 = ThreadQueuedInputSummary(inputID: "in-2", text: "Second")
        let resend = ThreadResendRequestCard(requestID: "req-resend-1", summary: "Unconfirmed message", heldInputs: [q1])
        let previewBytes = Data([0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A])
        let userAttWithPreview = ThreadMessageAttachment(
            id: "att-1", kind: .image, name: "shot.png", mimeType: "image/png",
            sizeBytes: previewBytes.count, localPreviewData: previewBytes
        )
        let userAttWithoutPreview = ThreadMessageAttachment(
            id: "att-1", kind: .image, name: "shot.png", mimeType: "image/png",
            sizeBytes: previewBytes.count, localPreviewData: nil
        )
        let msgWithPreview = ThreadMessageItem(
            id: "m-1", role: .user, authorLabel: "You", body: "Look",
            timestampLabel: "Now", isStreaming: false, attachments: [userAttWithPreview]
        )
        let msgWithoutPreview = ThreadMessageItem(
            id: "m-1", role: .user, authorLabel: "You", body: "Look",
            timestampLabel: "Now", isStreaming: false, attachments: [userAttWithoutPreview]
        )
        let feedWithoutPreview = ThreadFeedSource(
            entries: [.message(ThreadFeedMessage(item: msgWithoutPreview, runID: nil, createdAt: Date()))],
            latestRun: nil
        )

        let initialDetail = Self.makeThreadDetail(
            threadID: "env-hub::thr-q-gen",
            machineID: "env-hub",
            messages: [msgWithPreview],
            hostQueuedInputs: [q1, q2],
            hostQueueRevision: 7,
            heldNativeTurnID: "turn-codex-9",
            openResendRequests: [resend]
        )
        let spy = Build20SpyCoreClient(detail: initialDetail)
        let vm = ThreadDetailViewModel(threadID: "env-hub::thr-q-gen", machineID: "env-hub", client: spy)
        await vm.load()

        let genBeforeReorder = vm.silentRefreshGeneration
        let reordered = await vm.moveQueuedMessageDown(id: "in-1")
        XCTAssertTrue(reordered)
        XCTAssertGreaterThan(vm.silentRefreshGeneration, genBeforeReorder)

        // Hydrating local image previews onto feed (`hydratedFeed != detail.feed`) must preserve queue/hold/resend fields.
        let refreshedWithFeed = Self.makeThreadDetail(
            threadID: "env-hub::thr-q-gen",
            machineID: "env-hub",
            messages: [msgWithoutPreview],
            feed: feedWithoutPreview,
            hostQueuedInputs: [q2, q1],
            hostQueueRevision: 8,
            heldNativeTurnID: "turn-codex-9",
            openResendRequests: [resend]
        )
        vm.applyLoadedDetail(refreshedWithFeed, requestedAt: 100)
        if case .loaded(let snap) = vm.loadState {
            XCTAssertEqual(snap.hostQueuedInputs, [q2, q1])
            XCTAssertEqual(snap.hostQueueRevision, 8)
            XCTAssertEqual(snap.heldNativeTurnID, "turn-codex-9")
            XCTAssertEqual(snap.openResendRequests, [resend])
        } else {
            XCTFail("Expected loaded state")
        }
    }

    @MainActor
    func testS1_P1_6_ClearSessionPreflightBlockersShowLocalizedEnAndKoAlerts() async {
        let en = Locale(identifier: "en_US")
        let ko = Locale(identifier: "ko_KR")

        let forkErr = GoatCoreError.rpcFailure(message: "The thread is being forked; retry clearing the session once the fork is made.")
        let forkEn = ClearSessionBlockerPresentation.classify(error: forkErr, locale: en)
        let forkKo = ClearSessionBlockerPresentation.classify(error: forkErr, locale: ko)
        XCTAssertEqual(forkEn.kind, .forking)
        XCTAssertEqual(forkKo.kind, .forking)
        XCTAssertTrue(forkEn.alert.message.localizedCaseInsensitiveContains("fork"))
        XCTAssertTrue(forkKo.alert.message.contains("분기"))

        let resendErr = GoatCoreError.rpcFailure(message: "Resend or drop the unconfirmed message before clearing the session.")
        let resendEn = ClearSessionBlockerPresentation.classify(error: resendErr, locale: en)
        let resendKo = ClearSessionBlockerPresentation.classify(error: resendErr, locale: ko)
        XCTAssertEqual(resendEn.kind, .resendHold)
        XCTAssertEqual(resendKo.kind, .resendHold)
        XCTAssertTrue(resendEn.alert.title.localizedCaseInsensitiveContains("unconfirmed"))
        XCTAssertTrue(resendKo.alert.title.contains("확인되지 않은 메시지"))

        let steerErr = GoatCoreError.rpcFailure(message: "A steer is currently in flight; retry clearing the session once it settles.")
        let steerEn = ClearSessionBlockerPresentation.classify(error: steerErr, locale: en)
        let steerKo = ClearSessionBlockerPresentation.classify(error: steerErr, locale: ko)
        XCTAssertEqual(steerEn.kind, .steerInFlight)
        XCTAssertEqual(steerKo.kind, .steerInFlight)
        XCTAssertTrue(steerEn.alert.message.localizedCaseInsensitiveContains("steering"))
        XCTAssertTrue(steerKo.alert.message.contains("방향 전환"))

        // Verify ViewModel surfaces the classified alert on clearSession() failure.
        let detail = Self.makeThreadDetail(threadID: "env-hub::thr-clear", machineID: "env-hub", messages: [])
        let spy = Build20SpyCoreClient(detail: detail)
        spy.clearSessionError = resendErr
        let vm = ThreadDetailViewModel(threadID: "env-hub::thr-clear", machineID: "env-hub", client: spy)
        await vm.load()
        let cleared = await vm.clearSession()
        XCTAssertFalse(cleared)
        XCTAssertNotNil(vm.sessionActionAlert)
        XCTAssertFalse(vm.sessionActionAlert?.message.isEmpty ?? true)
    }

    // MARK: - S2-P1-7: Attachment 10 MiB / 50 MiB / 80 MiB / 100-count staging guards

    @MainActor
    func testS2_P1_7_AttachmentStagingEnforces10MiBImage50MiBFile80MiBTotalAnd100CountGuards() throws {
        let tempDir = FileManager.default.temporaryDirectory
            .appendingPathComponent("b20-attach-\(UUID().uuidString)", isDirectory: true)
        let stageDir = tempDir.appendingPathComponent("stage", isDirectory: true)
        try FileManager.default.createDirectory(at: tempDir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: tempDir) }

        func makeSparseFile(name: String, bytes: UInt64) throws -> URL {
            let url = tempDir.appendingPathComponent(name)
            FileManager.default.createFile(atPath: url.path, contents: nil)
            let handle = try FileHandle(forWritingTo: url)
            try handle.truncate(atOffset: bytes)
            try handle.close()
            return url
        }

        let detail = Self.makeThreadDetail(threadID: "env-hub::thr-att", machineID: "env-hub", messages: [])
        let spy = Build20SpyCoreClient(detail: detail)
        let vm = ThreadDetailViewModel(threadID: "env-hub::thr-att", machineID: "env-hub", client: spy)

        // 1. >10 MiB image rejected before copy.
        let hugeImage = try makeSparseFile(name: "huge.png", bytes: 11 * 1024 * 1024)
        vm.stageImportedFileURLs([hugeImage], stagingDirectory: stageDir)
        XCTAssertTrue(vm.stagedAttachments.isEmpty)
        XCTAssertTrue(vm.sendErrorMessage?.contains("10 MB") == true)
        XCTAssertTrue(((try? FileManager.default.contentsOfDirectory(atPath: stageDir.path)) ?? []).isEmpty)

        // 2. >50 MiB generic file rejected before copy.
        let hugeArchive = try makeSparseFile(name: "dump.bin", bytes: 51 * 1024 * 1024)
        vm.stageImportedFileURLs([hugeArchive], stagingDirectory: stageDir)
        XCTAssertTrue(vm.stagedAttachments.isEmpty)
        XCTAssertTrue(vm.sendErrorMessage?.contains("50 MB") == true)
        XCTAssertTrue(((try? FileManager.default.contentsOfDirectory(atPath: stageDir.path)) ?? []).isEmpty)

        // 3. Cumulative >80 MiB images (8 x 10 MiB accepted, 9th 1 MiB image rejected).
        var imageURLs: [URL] = []
        for idx in 1...8 {
            imageURLs.append(try makeSparseFile(name: "img-\(idx).png", bytes: 10 * 1024 * 1024))
        }
        let ninthImage = try makeSparseFile(name: "img-9.png", bytes: 1 * 1024 * 1024)
        vm.stageImportedFileURLs(imageURLs + [ninthImage], stagingDirectory: stageDir)
        XCTAssertEqual(vm.stagedAttachments.count, 8, "First 80 MiB of images should stage; 9th exceeding 80 MiB must be rejected")
        XCTAssertTrue(vm.sendErrorMessage?.contains("80 MB") == true)

        // 4. 100-count guard rejects 101st attachment.
        let vm100 = ThreadDetailViewModel(threadID: "env-hub::thr-att-100", machineID: "env-hub", client: spy)
        for idx in 1...100 {
            vm100.addStagedAttachment(ComposerAttachmentItem(
                id: "att-pre-\(idx)", fileName: "f-\(idx).txt", mimeType: "text/plain",
                sizeLabel: "1 KB", localURI: "file:///tmp/f-\(idx).txt"
            ))
        }
        XCTAssertEqual(vm100.stagedAttachments.count, 100)
        let extraFile = try makeSparseFile(name: "overflow.txt", bytes: 64)
        let stageDir100 = tempDir.appendingPathComponent("stage100", isDirectory: true)
        vm100.stageImportedFileURLs([extraFile], stagingDirectory: stageDir100)
        XCTAssertEqual(vm100.stagedAttachments.count, 100)
        XCTAssertTrue(vm100.sendErrorMessage?.contains("100") == true)
        XCTAssertTrue(((try? FileManager.default.contentsOfDirectory(atPath: stageDir100.path)) ?? []).isEmpty)

        // 5. Bare POSIX path byte resolution & non-finite / huge sizeLabel safety.
        let posixItem = ComposerAttachmentItem(
            id: "att-posix", fileName: "huge.png", mimeType: "image/png",
            sizeLabel: "1 KB", localURI: hugeImage.path
        )
        XCTAssertEqual(ThreadDetailViewModel.attachmentByteSize(for: posixItem), 11 * 1024 * 1024)
        let hugeLabelItem = ComposerAttachmentItem(
            id: "att-inf", fileName: "x.bin", mimeType: "application/octet-stream",
            sizeLabel: "1e309 GB", localURI: ""
        )
        XCTAssertEqual(ThreadDetailViewModel.attachmentByteSize(for: hugeLabelItem), 0)
        let nanLabelItem = ComposerAttachmentItem(
            id: "att-nan", fileName: "y.bin", mimeType: "application/octet-stream",
            sizeLabel: "NaN MB", localURI: ""
        )
        XCTAssertEqual(ThreadDetailViewModel.attachmentByteSize(for: nanLabelItem), 0)

        // 6. Send-time guard blocks restored/external oversized attachments in sendDraft.
        let vmSendGuard = ThreadDetailViewModel(threadID: "env-hub::thr-att-send", machineID: "env-hub", client: spy)
        vmSendGuard.applyLoadedDetail(detail, requestedAt: 1)
        vmSendGuard.stagedAttachments = [posixItem]
        let sendBlocked = vmSendGuard.validateStagedAttachmentsForSend(vmSendGuard.stagedAttachments)
        XCTAssertNotNil(sendBlocked)
        XCTAssertTrue(sendBlocked?.contains("10 MB") == true)
    }

    @MainActor
    func testP2_1_SaveEditedQueuedMessageScopesUnscopedThreadIDWithMachineID() async throws {
        let q1 = ThreadQueuedInputSummary(inputID: "in_remote_1", text: "Old text")
        let detail = Self.makeThreadDetail(
            threadID: "thr-unscoped",
            machineID: "env-secondary",
            messages: [],
            hostQueuedInputs: [q1]
        )
        let spy = Build20SpyCoreClient(detail: detail)
        let vm = ThreadDetailViewModel(threadID: "thr-unscoped", machineID: "env-secondary", client: spy)
        await vm.load()
        vm.beginEditingHostQueuedInput(q1)
        vm.draftText = "New text"
        let saved = await vm.saveEditedQueuedMessage()
        XCTAssertTrue(saved)
        XCTAssertEqual(spy.lastEditedQueuedThreadID, "env-secondary::thr-unscoped")
    }

    // MARK: - S2-P2-1: Local outbox `editPending` merges text + attachments, preserves files, rolls back on cancel error

    @MainActor
    func testS2_P2_1_EditPendingOutboxMergesTextAndAttachmentsAndRollsBackOnFailure() async throws {
        let tempDir = FileManager.default.temporaryDirectory
            .appendingPathComponent("b20-editpending-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: tempDir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: tempDir) }

        let stagedFile = tempDir.appendingPathComponent("note.txt")
        try Data("hello".utf8).write(to: stagedFile)
        let outboxAtt = ComposerAttachmentItem(
            id: "att-outbox-1", fileName: "note.txt", mimeType: "text/plain",
            sizeLabel: "5 B", localURI: stagedFile.absoluteString
        )
        let pendingEntry = OutboxMessageEntry(
            id: "outbox-edit-1",
            threadID: "env-hub::thr-editpending",
            text: "Queued body",
            attachments: [outboxAtt],
            status: .failed("Thread offline")
        )
        let detail = Self.makeThreadDetail(
            threadID: "env-hub::thr-editpending",
            machineID: "env-hub",
            messages: [],
            outboxEntries: [pendingEntry]
        )
        let spy = Build20SpyCoreClient(detail: detail)
        let vm = ThreadDetailViewModel(threadID: "env-hub::thr-editpending", machineID: "env-hub", client: spy)
        await vm.load()
        vm.draftText = "Existing draft"

        // Failure on cancelOutboxMessage must roll back draftText and stagedAttachments and keep outbox entry.
        spy.cancelOutboxError = GoatCoreError.rpcFailure(message: "Outbox locked")
        let failedEdit = await vm.editPendingOutboxEntry(id: "outbox-edit-1")
        XCTAssertFalse(failedEdit)
        XCTAssertEqual(vm.draftText, "Existing draft")
        XCTAssertTrue(vm.stagedAttachments.isEmpty)
        XCTAssertEqual(vm.outboxEntries.count, 1)
        XCTAssertEqual(vm.sendErrorMessage, "Outbox locked")

        // Success merges text + attachments, cancels outbox, preserves staged file on disk, and requests composer focus.
        spy.cancelOutboxError = nil
        let focusBefore = vm.composerFocusSequence
        let succeededEdit = await vm.editPendingOutboxEntry(id: "outbox-edit-1")
        XCTAssertTrue(succeededEdit)
        XCTAssertEqual(vm.draftText, "Existing draft\n\nQueued body")
        XCTAssertEqual(vm.stagedAttachments, [outboxAtt])
        XCTAssertTrue(vm.outboxEntries.isEmpty)
        XCTAssertEqual(spy.cancelledOutboxIDs, ["outbox-edit-1"])
        XCTAssertGreaterThan(vm.composerFocusSequence, focusBefore)
        XCTAssertNotNil(vm.composerFocusRequest)
        XCTAssertTrue(
            FileManager.default.fileExists(atPath: stagedFile.path),
            "editPendingOutboxEntry must preserve attachment file on disk because it moved back into stagedAttachments"
        )
    }

    // MARK: - Board Seq 920 P0: Offline / Uncached Thread Detail (Working blank screen + Settled false empty)

    @MainActor
    func testSeq920_P0_OfflineUncachedWorkingAndSettledThreadsNeverShowBlankOrFalseEmptyAndAutoReloadOnReconnect() async throws {
        let en = Locale(identifier: "en_US")
        let ko = Locale(identifier: "ko_KR")

        let workingOffline = ThreadDetailSnapshot(
            summary: ThreadSummary(
                id: "env-hub::thr-offline-working",
                title: "Working thread",
                projectName: "goat",
                machineName: "mac-studio",
                previewText: "",
                runState: .running,
                unreadCount: 0,
                isPinned: false,
                isArchived: false,
                machineID: "env-hub",
                projectID: "proj-1",
                updatedAt: Date()
            ),
            messages: [],
            activeModelLabel: "Default",
            composerConfig: ComposerConfiguration(),
            availableModels: [],
            autocompleteItems: [],
            outboxEntries: [],
            isStreamingActive: true,
            isMachineOffline: true,
            feed: ThreadFeedSource(entries: [], latestRun: nil)
        )
        // What the thread screen shows for a thread, as ThreadDetailView reads it.
        func screenBody(_ detail: ThreadDetailSnapshot, _ locale: Locale) async -> ThreadOpenPresentation.Body {
            let screen = ThreadDetailViewModel(threadID: detail.summary.id, machineID: "env-hub", client: Build20SpyCoreClient(detail: detail))
            await screen.load()
            return screen.openPresentation(locale: locale).body
        }
        func failure(_ body: ThreadOpenPresentation.Body) throws -> ThreadOpenPresentation.Failure {
            guard case .failure(let failure) = body else { struct Unexpected: Error { let body: ThreadOpenPresentation.Body }; throw Unexpected(body: body) }
            return failure
        }
        let workingEn = try failure(await screenBody(workingOffline, en))
        XCTAssertEqual(workingEn.title, "Couldn't load messages")
        XCTAssertEqual(workingEn.message, "No saved messages on this device. They load when mac-studio is back online.")
        let workingKo = try failure(await screenBody(workingOffline, ko))
        XCTAssertEqual(workingKo.title, "메시지를 불러오지 못했습니다")
        XCTAssertEqual(workingKo.message, "이 기기에 저장된 메시지가 없습니다. mac-studio에 다시 연결되면 불러옵니다.")

        let settledOffline = ThreadDetailSnapshot(
            summary: ThreadSummary(
                id: "env-hub::thr-offline-settled",
                title: "Settled thread",
                projectName: "goat",
                machineName: "mac-studio",
                previewText: "",
                runState: .idle,
                unreadCount: 0,
                isPinned: false,
                isArchived: false,
                machineID: "env-hub",
                projectID: "proj-1",
                updatedAt: Date()
            ),
            messages: [],
            activeModelLabel: "Default",
            composerConfig: ComposerConfiguration(),
            availableModels: [],
            autocompleteItems: [],
            outboxEntries: [],
            isStreamingActive: false,
            isMachineOffline: true,
            feed: ThreadFeedSource(entries: [], latestRun: nil)
        )
        let settledEn = try failure(await screenBody(settledOffline, en))
        XCTAssertEqual(settledEn, workingEn)

        // Cached messages while offline MUST still render the cached feed (nil placeholder).
        let cachedMsg = ThreadMessageItem(
            id: "msg-cached-1", role: .assistant, authorLabel: "Assistant",
            body: "Cached reply", timestampLabel: "1m ago", isStreaming: false
        )
        let cachedOffline = ThreadDetailSnapshot(
            summary: settledOffline.summary,
            messages: [cachedMsg],
            activeModelLabel: "Default",
            composerConfig: ComposerConfiguration(),
            availableModels: [],
            autocompleteItems: [],
            outboxEntries: [],
            isStreamingActive: false,
            isMachineOffline: true,
            feed: nil
        )
        let cachedBody = await screenBody(cachedOffline, en)
        XCTAssertEqual(cachedBody, .messages)

        // Auto-reload when connection recovers (`.goatLiveWorkspaceDidChange` -> `handleLiveWorkspaceDidChangeNotification`).
        let spy = Build20SpyCoreClient(detail: workingOffline)
        let vm = ThreadDetailViewModel(threadID: "env-hub::thr-offline-working", machineID: "env-hub", client: spy)
        await vm.load()
        XCTAssertTrue(vm.isMachineOffline)
        XCTAssertTrue(vm.messages.isEmpty)

        // Simulate host coming back online with populated conversation.
        let recoveredOnline = Self.makeThreadDetail(
            threadID: "env-hub::thr-offline-working",
            machineID: "env-hub",
            messages: [cachedMsg]
        )
        spy.detail = recoveredOnline
        vm.handleLiveWorkspaceDidChangeNotification()
        await vm.waitForLiveRefreshIdle()
        XCTAssertFalse(vm.isMachineOffline)
        XCTAssertEqual(vm.messages.map(\.id), ["msg-cached-1"])
    }

    // MARK: - Helpers

    private static func makeThreadDetail(
        threadID: String,
        machineID: String,
        messages: [ThreadMessageItem],
        composerConfig: ComposerConfiguration = ComposerConfiguration(),
        outboxEntries: [OutboxMessageEntry] = [],
        feed: ThreadFeedSource? = nil,
        hostQueuedInputs: [ThreadQueuedInputSummary] = [],
        hostQueueRevision: UInt64? = nil,
        heldNativeTurnID: String? = nil,
        openResendRequests: [ThreadResendRequestCard] = []
    ) -> ThreadDetailSnapshot {
        let summary = ThreadSummary(
            id: threadID,
            title: "Build 20 Test Thread",
            projectName: "goat",
            machineName: "Hub Mac",
            previewText: "",
            runState: .idle,
            unreadCount: 0,
            isPinned: false,
            isArchived: false,
            machineID: machineID,
            projectID: "proj-1",
            updatedAt: Date()
        )
        return ThreadDetailSnapshot(
            summary: summary,
            messages: messages,
            activeModelLabel: composerConfig.modelLabel,
            composerConfig: composerConfig,
            availableModels: [],
            autocompleteItems: [],
            outboxEntries: outboxEntries,
            isStreamingActive: false,
            isMachineOffline: false,
            feed: feed,
            hostQueuedInputs: hostQueuedInputs,
            hostQueueRevision: hostQueueRevision,
            heldNativeTurnID: heldNativeTurnID,
            openResendRequests: openResendRequests
        )
    }
}

private final class Build20FailureRecordingBridge: NativeClientBridgeProtocol, NativeOutboxFailureRecordingBridge, @unchecked Sendable {
    struct RecordedFailure: Equatable {
        let entryID: String
        let clientRequestID: String
        let environmentID: String
        let socketGeneration: UInt64
        let error: String
        let permanent: Bool
    }

    let inner: FakeNativeClientBridge
    private let lock = NSLock()
    private var _recordedFailures: [RecordedFailure] = []
    var recordedFailures: [RecordedFailure] { lock.withLock { _recordedFailures } }

    init(inner: FakeNativeClientBridge) {
        self.inner = inner
    }

    func recordOutboxFailure(
        entryID: String,
        clientRequestID: String,
        environmentID: String,
        socketGeneration: UInt64,
        error: String,
        permanent: Bool
    ) throws {
        lock.withLock {
            _recordedFailures.append(RecordedFailure(
                entryID: entryID,
                clientRequestID: clientRequestID,
                environmentID: environmentID,
                socketGeneration: socketGeneration,
                error: error,
                permanent: permanent
            ))
        }
        inner.outboxEntries = inner.outboxEntries.map { rec in
            guard rec.entryID == entryID else { return rec }
            return NativeOutboxEntryRecord(
                entryID: rec.entryID,
                clientRequestID: rec.clientRequestID,
                environmentID: rec.environmentID,
                scopeID: rec.scopeID,
                kind: rec.kind,
                payloadJSON: rec.payloadJSON,
                status: permanent ? "failed_permanent" : "retry_scheduled",
                lastError: error,
                createdAtMs: rec.createdAtMs,
                attachmentPathCount: rec.attachmentPathCount
            )
        }
    }

    func subscribeWake(_ onWake: @escaping @Sendable () -> Void) throws -> UInt64 { try inner.subscribeWake(onWake) }
    func unsubscribeWake(token: UInt64) { inner.unsubscribeWake(token: token) }
    func drainChanges(maxItems: UInt32) -> NativeChangeBatch { inner.drainChanges(maxItems: maxItems) }
    func setActiveSurface(_ surface: NativeClientSurface) { inner.setActiveSurface(surface) }
    func metricsSnapshot() -> FfiBoundaryMetricsSnapshot { inner.metricsSnapshot() }
    func canonicalMethodName(_ method: String) -> String { inner.canonicalMethodName(method) }
    func openManagedSocket(environmentID: String, request: PenOpenSocketRequest) throws { try inner.openManagedSocket(environmentID: environmentID, request: request) }
    func closeManagedSocket(socketID: String, reason: String) { inner.closeManagedSocket(socketID: socketID, reason: reason) }
    func sendRawText(socketID: String, text: String) throws { try inner.sendRawText(socketID: socketID, text: text) }
    func sendRpcRequest(socketID: String, environmentID: String, method: String, paramsJSON: String, clientRequestID: String?, timeoutMs: UInt64?) throws -> String {
        try inner.sendRpcRequest(socketID: socketID, environmentID: environmentID, method: method, paramsJSON: paramsJSON, clientRequestID: clientRequestID, timeoutMs: timeoutMs)
    }
    func subscribeTopic(socketID: String, environmentID: String, topic: String, paramsJSON: String?, cursor: String?) throws {
        try inner.subscribeTopic(socketID: socketID, environmentID: environmentID, topic: topic, paramsJSON: paramsJSON, cursor: cursor)
    }
    func newPhoneIdentity() throws -> PenPhoneIdentityRecord { try inner.newPhoneIdentity() }
    func phoneIdentity(fromNoiseKeyB64 noiseKeyB64: String) throws -> PenPhoneIdentityRecord { try inner.phoneIdentity(fromNoiseKeyB64: noiseKeyB64) }
    func pairOpen(request: PenPairingDialRequest) throws -> PenPairingOpenedRecord { try inner.pairOpen(request: request) }
    func pairHttp(handleID: String, method: String, path: String, bodyText: String?, timeoutMs: UInt32) throws -> PenPairingHttpResponse {
        try inner.pairHttp(handleID: handleID, method: method, path: path, bodyText: bodyText, timeoutMs: timeoutMs)
    }
    func pairClose(handleID: String) { inner.pairClose(handleID: handleID) }
    func queryShellCards(environmentID: String?, limit: UInt32) throws -> [NativeShellCardRecord] { try inner.queryShellCards(environmentID: environmentID, limit: limit) }
    func listActivityItems(environmentID: String?) throws -> [NativeActivityItemRecord] { try inner.listActivityItems(environmentID: environmentID) }
    func activeMarkdownSnapshot(environmentID: String, threadID: String) -> String? { inner.activeMarkdownSnapshot(environmentID: environmentID, threadID: threadID) }
    func enqueueOutbox(entryID: String, clientRequestID: String, environmentID: String, scopeID: String, kind: NativeOutboxKind, payloadJSON: String, attachmentPaths: [String]) throws -> NativeOutboxEntryRecord {
        try inner.enqueueOutbox(entryID: entryID, clientRequestID: clientRequestID, environmentID: environmentID, scopeID: scopeID, kind: kind, payloadJSON: payloadJSON, attachmentPaths: attachmentPaths)
    }
    func listOutbox(environmentID: String, scopeID: String) throws -> [NativeOutboxEntryRecord] { try inner.listOutbox(environmentID: environmentID, scopeID: scopeID) }
    func ackOutboxDelivered(clientRequestID: String) throws { try inner.ackOutboxDelivered(clientRequestID: clientRequestID) }
    func cancelOutbox(entryID: String) throws -> Bool { try inner.cancelOutbox(entryID: entryID) }
    func retryOutbox(entryID: String) throws -> Bool { try inner.retryOutbox(entryID: entryID) }
    func pauseWrites() -> NativeLifecycleReport { inner.pauseWrites() }
    func quiesceAndClose(generation: UInt64, deadlineMs: UInt32) throws -> NativeQuiesceReport { try inner.quiesceAndClose(generation: generation, deadlineMs: deadlineMs) }
    func willEnterForeground() -> NativeLifecycleReport { inner.willEnterForeground() }
    func didBecomeActive() -> NativeLifecycleReport { inner.didBecomeActive() }
    func trimMemory() -> NativeTrimReport { inner.trimMemory() }
    func setInboundFrameHandler(_ handler: (@Sendable (String, String, String) -> Void)?) { inner.setInboundFrameHandler(handler) }
    func setSocketCloseDetailHandler(_ handler: (@Sendable (String, String, UInt16, String, String?) -> Void)?) { inner.setSocketCloseDetailHandler(handler) }
}

private final class Build20NativeDispatchBridge: NativeClientBridgeProtocol, NativeOutboxFailureRecordingBridge, @unchecked Sendable {
    let inner: FakeNativeClientBridge
    private let lock = NSLock()
    var usesNativeOutboxDispatch: Bool { true }
    var nextReadyBatch: [NativeOutboxEntryRecord] = []
    var disconnectAfterTake: (@Sendable () -> Void)?
    private var _takeReadyCallCount = 0
    private var _requeuedEntryIDs: [String] = []
    var takeReadyCallCount: Int { lock.withLock { _takeReadyCallCount } }
    var requeuedEntryIDs: [String] { lock.withLock { _requeuedEntryIDs } }

    init(inner: FakeNativeClientBridge) {
        self.inner = inner
    }

    func takeReadyOutboxEntries(environmentID: String, maxEntries: UInt32) throws -> (generation: UInt64, entries: [NativeOutboxEntryRecord])? {
        let (batch, hook) = lock.withLock { () -> ([NativeOutboxEntryRecord], (@Sendable () -> Void)?) in
            _takeReadyCallCount += 1
            let out = nextReadyBatch
            nextReadyBatch = []
            let h = disconnectAfterTake
            disconnectAfterTake = nil
            return (out, h)
        }
        hook?()
        return (generation: 7, entries: batch)
    }

    func recordOutboxFailure(entryID: String, clientRequestID: String, environmentID: String, socketGeneration: UInt64, error: String, permanent: Bool) throws {}

    func requeueAbortedOutboxEntry(entryID: String, clientRequestID: String, environmentID: String, socketGeneration: UInt64, reason: String) throws {
        lock.withLock { _requeuedEntryIDs.append(entryID) }
    }

    func subscribeWake(_ onWake: @escaping @Sendable () -> Void) throws -> UInt64 { try inner.subscribeWake(onWake) }
    func unsubscribeWake(token: UInt64) { inner.unsubscribeWake(token: token) }
    func drainChanges(maxItems: UInt32) -> NativeChangeBatch { inner.drainChanges(maxItems: maxItems) }
    func setActiveSurface(_ surface: NativeClientSurface) { inner.setActiveSurface(surface) }
    func metricsSnapshot() -> FfiBoundaryMetricsSnapshot { inner.metricsSnapshot() }
    func canonicalMethodName(_ method: String) -> String { inner.canonicalMethodName(method) }
    func openManagedSocket(environmentID: String, request: PenOpenSocketRequest) throws { try inner.openManagedSocket(environmentID: environmentID, request: request) }
    func closeManagedSocket(socketID: String, reason: String) { inner.closeManagedSocket(socketID: socketID, reason: reason) }
    func sendRawText(socketID: String, text: String) throws { try inner.sendRawText(socketID: socketID, text: text) }
    func sendRpcRequest(socketID: String, environmentID: String, method: String, paramsJSON: String, clientRequestID: String?, timeoutMs: UInt64?) throws -> String {
        try inner.sendRpcRequest(socketID: socketID, environmentID: environmentID, method: method, paramsJSON: paramsJSON, clientRequestID: clientRequestID, timeoutMs: timeoutMs)
    }
    func subscribeTopic(socketID: String, environmentID: String, topic: String, paramsJSON: String?, cursor: String?) throws {
        try inner.subscribeTopic(socketID: socketID, environmentID: environmentID, topic: topic, paramsJSON: paramsJSON, cursor: cursor)
    }
    func newPhoneIdentity() throws -> PenPhoneIdentityRecord { try inner.newPhoneIdentity() }
    func phoneIdentity(fromNoiseKeyB64 noiseKeyB64: String) throws -> PenPhoneIdentityRecord { try inner.phoneIdentity(fromNoiseKeyB64: noiseKeyB64) }
    func pairOpen(request: PenPairingDialRequest) throws -> PenPairingOpenedRecord { try inner.pairOpen(request: request) }
    func pairHttp(handleID: String, method: String, path: String, bodyText: String?, timeoutMs: UInt32) throws -> PenPairingHttpResponse {
        try inner.pairHttp(handleID: handleID, method: method, path: path, bodyText: bodyText, timeoutMs: timeoutMs)
    }
    func pairClose(handleID: String) { inner.pairClose(handleID: handleID) }
    func queryShellCards(environmentID: String?, limit: UInt32) throws -> [NativeShellCardRecord] { try inner.queryShellCards(environmentID: environmentID, limit: limit) }
    func listActivityItems(environmentID: String?) throws -> [NativeActivityItemRecord] { try inner.listActivityItems(environmentID: environmentID) }
    func activeMarkdownSnapshot(environmentID: String, threadID: String) -> String? { inner.activeMarkdownSnapshot(environmentID: environmentID, threadID: threadID) }
    func enqueueOutbox(entryID: String, clientRequestID: String, environmentID: String, scopeID: String, kind: NativeOutboxKind, payloadJSON: String, attachmentPaths: [String]) throws -> NativeOutboxEntryRecord {
        try inner.enqueueOutbox(entryID: entryID, clientRequestID: clientRequestID, environmentID: environmentID, scopeID: scopeID, kind: kind, payloadJSON: payloadJSON, attachmentPaths: attachmentPaths)
    }
    func listOutbox(environmentID: String, scopeID: String) throws -> [NativeOutboxEntryRecord] { try inner.listOutbox(environmentID: environmentID, scopeID: scopeID) }
    func ackOutboxDelivered(clientRequestID: String) throws { try inner.ackOutboxDelivered(clientRequestID: clientRequestID) }
    func cancelOutbox(entryID: String) throws -> Bool { try inner.cancelOutbox(entryID: entryID) }
    func retryOutbox(entryID: String) throws -> Bool { try inner.retryOutbox(entryID: entryID) }
    func pauseWrites() -> NativeLifecycleReport { inner.pauseWrites() }
    func quiesceAndClose(generation: UInt64, deadlineMs: UInt32) throws -> NativeQuiesceReport { try inner.quiesceAndClose(generation: generation, deadlineMs: deadlineMs) }
    func willEnterForeground() -> NativeLifecycleReport { inner.willEnterForeground() }
    func didBecomeActive() -> NativeLifecycleReport { inner.didBecomeActive() }
    func trimMemory() -> NativeTrimReport { inner.trimMemory() }
    func setInboundFrameHandler(_ handler: (@Sendable (String, String, String) -> Void)?) { inner.setInboundFrameHandler(handler) }
    func setSocketCloseDetailHandler(_ handler: (@Sendable (String, String, UInt16, String, String?) -> Void)?) { inner.setSocketCloseDetailHandler(handler) }
}

private final class Build20SpyCoreClient: GoatCoreClientForwarding, ThreadDetailResendActionsClient, GoatThreadOpsControlClientProtocol, ThreadSessionActionsClient, ThreadHostQueueCancelClient, @unchecked Sendable {
    let base = PreviewGoatCoreClient()
    var readyForwardingTarget: (any GoatCoreClientProtocol)? { base }
    func forwardingTarget(operation: String) async throws -> any GoatCoreClientProtocol { base }

    private let lock = NSLock()
    var detail: ThreadDetailSnapshot
    var scopedConfigUpdateCount = 0
    var unscopedConfigUpdateCount = 0
    var configUpdateError: (any Error)?
    var hostCancelError: (any Error)?
    var cancelOutboxError: (any Error)?
    var clearSessionError: (any Error)?
    var cancelledHostInputIDs: [String] = []
    var cancelledOutboxIDs: [String] = []
    var lastEditedQueuedThreadID: String?
    var supportsThreadSessionActions: Bool { true }

    init(detail: ThreadDetailSnapshot) {
        self.detail = detail
    }

    func loadThreadDetail(threadID: String, machineID: String?) async throws -> ThreadDetailSnapshot {
        lock.withLock { detail }
    }

    func sendMessage(threadID: String, text: String, attachments: [ComposerAttachmentItem], configuration: ComposerConfiguration?) async throws -> ThreadMessageItem {
        ThreadMessageItem(id: "sent-\(UUID().uuidString)", role: .user, authorLabel: "You", body: text, timestampLabel: "Now", isStreaming: false)
    }

    func dispatchMessage(threadID: String, text: String, attachments: [ComposerAttachmentItem], configuration: ComposerConfiguration?, dispatchMode: ComposerDispatchMode) async throws -> ComposerDispatchResult {
        let msg = ThreadMessageItem(id: "sent-\(UUID().uuidString)", role: .user, authorLabel: "You", body: text, timestampLabel: "Now", isStreaming: false)
        return ComposerDispatchResult(message: msg, runState: .idle)
    }

    func cancelOutboxMessage(entryID: String) async throws {
        try lock.withLock {
            if let err = cancelOutboxError { throw err }
            cancelledOutboxIDs.append(entryID)
        }
    }

    func cancelHostQueuedInput(threadID: String, machineID: String?, inputID: String) async throws {
        try lock.withLock {
            if let err = hostCancelError { throw err }
            cancelledHostInputIDs.append(inputID)
        }
    }

    func updateComposerConfiguration(threadID: String, configuration: ComposerConfiguration) async throws -> ComposerConfiguration {
        try lock.withLock {
            unscopedConfigUpdateCount += 1
            if let err = configUpdateError { throw err }
            detail = detail.replacing(
                messages: detail.messages,
                activeModelLabel: configuration.modelLabel,
                composerConfig: configuration,
                outboxEntries: detail.outboxEntries,
                isStreamingActive: detail.isStreamingActive,
                runState: detail.runState
            )
            return configuration
        }
    }

    func updateThreadComposerConfiguration(threadID: String, machineID: String?, configuration: ComposerConfiguration) async throws -> ComposerConfiguration {
        try lock.withLock {
            scopedConfigUpdateCount += 1
            if let err = configUpdateError { throw err }
            detail = detail.replacing(
                messages: detail.messages,
                activeModelLabel: configuration.modelLabel,
                composerConfig: configuration,
                outboxEntries: detail.outboxEntries,
                isStreamingActive: detail.isStreamingActive,
                runState: detail.runState
            )
            return configuration
        }
    }

    func resolveThreadResendRequest(threadID: String, machineID: String?, requestID: String, outcome: ThreadResendOutcome) async throws {}
    func resolveThreadApprovalRequest(threadID: String, machineID: String?, requestID: String, action: InboxDecisionAction) async throws {}
    func answerThreadQuestionRequest(threadID: String, machineID: String?, requestID: String, answers: [String: ThreadUserInputAnswer]) async throws {}
    func dismissThreadQuestionRequest(threadID: String, machineID: String?, requestID: String) async throws {}

    func reorderQueuedMessages(threadID: String, inputIDs: [String], expectedQueueRevision: UInt64?) async throws -> ThreadQueueStateSnapshot {
        let ordered = ThreadQueueControlLogic.applyingOrder(inputIDs, to: lock.withLock { detail.hostQueuedInputs })
        return ThreadQueueStateSnapshot(threadID: threadID, queueRevision: (expectedQueueRevision ?? 0) + 1, held: false, queuedInputs: ordered)
    }

    func promoteQueuedToSteer(threadID: String, inputID: String) async throws -> ThreadPromoteToSteerResult {
        ThreadPromoteToSteerResult(threadID: threadID, inputID: inputID, accepted: true)
    }

    func stopHeldTurn(threadID: String, nativeTurnID: String) async throws -> ThreadStopHeldTurnOutcome {
        .stopped
    }

    func revertThreadCheckpoint(threadID: String, turn: Int?, restoreFiles: Bool, undo: Bool?) async throws -> ThreadCheckpointRevertResult {
        ThreadCheckpointRevertResult(threadID: threadID, revertedToTurn: turn, restoredFiles: restoreFiles, restoredCommit: nil, undoAvailable: true)
    }

    func approveWorktreeScript(threadID: String, expectedRunID: String, expectedDigest: String) async throws -> ThreadApproveWorktreeScriptResult {
        throw GoatCoreError.coreBindingNotAttached(operation: "approveWorktreeScript")
    }

    func resyncThreadItem(environmentID: String?, subID: String, itemID: String) async throws {}

    func retryThread(threadID: String, skipSetup: Bool?, expectedRunID: String?) async throws -> ThreadRetryResult {
        throw GoatCoreError.coreBindingNotAttached(operation: "retryThread")
    }

    func controlThreadGoal(threadID: String, action: ThreadGoalControlAction) async throws -> ThreadGoalControlResult {
        throw GoatCoreError.coreBindingNotAttached(operation: "controlThreadGoal")
    }

    func controlThreadPersistence(threadID: String, action: ThreadPersistenceControlAction, expectedRunID: String) async throws -> ThreadPersistenceControlResult {
        throw GoatCoreError.coreBindingNotAttached(operation: "controlThreadPersistence")
    }

    func mergeBackThread(threadID: String, targetThreadID: String, runID: String?) async throws -> ThreadMergeBackResult {
        throw GoatCoreError.coreBindingNotAttached(operation: "mergeBackThread")
    }

    func restoreThreadWorkspace(threadID: String, mode: ThreadWorkspaceRestoreMode) async throws -> ThreadWorkspaceRestoreResult {
        throw GoatCoreError.coreBindingNotAttached(operation: "restoreThreadWorkspace")
    }

    func changeThreadWorkspace(
        threadID: String,
        strategy: ThreadWorkspaceStrategy,
        expectedWorktreePath: ThreadWorkspaceExpectation,
        expectedBranch: ThreadWorkspaceExpectation
    ) async throws -> ThreadWorkspaceChangeResult {
        throw GoatCoreError.coreBindingNotAttached(operation: "changeThreadWorkspace")
    }

    func forkThread(threadID: String, runID: String?, title: String?) async throws -> ThreadSummary {
        lock.withLock { detail.summary }
    }

    func clearThreadSession(threadID: String) async throws -> ThreadDetailSnapshot {
        try lock.withLock {
            if let err = clearSessionError { throw err }
            return detail
        }
    }

    func editQueuedMessage(threadID: String, entryID: String, newText: String) async throws -> OutboxMessageEntry {
        lock.withLock { lastEditedQueuedThreadID = threadID }
        return OutboxMessageEntry(id: entryID, threadID: threadID, text: newText, status: .queued)
    }
}
