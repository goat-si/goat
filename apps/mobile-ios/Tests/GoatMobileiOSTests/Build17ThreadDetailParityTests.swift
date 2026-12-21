import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// Build 17 Wave-1 Lane B2 red-first parity tests covering:
/// 1. P0 S2-13: In-thread SecretRequestCard, HumanHandoffCard, and UsageLimitRecoveryCard
/// 2. P0 S2-14: Actionable ProposedPlanCard detection, title/markdown stripping, approve/revise/save
/// 3. P0 S2-09: PR #6872 `delete_attachment_upload` on removal + fleet-draft immediate send
/// 4. P1 S2-10: Wiring existing queue/revert RPCs (`reorderQueuedMessages`, `promoteQueuedToSteer`,
///    `stopHeldTurn`, `revertThreadCheckpoint`) into Thread Detail UI & ViewModel.
@MainActor
final class Build17ThreadDetailParityTests: XCTestCase {
    private let tempDir = FileManager.default.temporaryDirectory
        .appendingPathComponent("b17-thread-detail-parity-\(UUID().uuidString)")

    override func setUpWithError() throws {
        try FileManager.default.createDirectory(at: tempDir, withIntermediateDirectories: true)
    }

    override func tearDownWithError() throws {
        try? FileManager.default.removeItem(at: tempDir)
    }

    // MARK: - S2-13: SecretRequest, HumanHandoff, UsageLimitRecovery projection & actions

    func testThreadPageProjectsPendingSecretHandoffAndUsageLimitCardsAndSettlesOnResolve() throws {
        let openJSON = """
        {
          "lines": [
            { "seq": 1, "type": "user_message", "id": "u-1", "text": "Deploy release", "at": "2026-12-21T10:00:00.000Z" },
            {
              "seq": 2,
              "type": "request.opened",
              "requestId": "req-secret-1",
              "kind": "secret",
              "summary": "NPM_TOKEN",
              "context": "Needed to publish the package",
              "item": {
                "id": "it-sec-1",
                "type": "secret_request",
                "requestKind": "login",
                "label": "NPM Registry",
                "reason": "Authenticate registry publish",
                "placeholder": "Token"
              },
              "at": "2026-12-21T10:00:01.000Z"
            },
            {
              "seq": 3,
              "type": "request.opened",
              "requestId": "req-handoff-1",
              "kind": "handoff",
              "summary": "Complete SSO login in browser",
              "context": "Approve the SSO challenge in your browser tab",
              "handoff": {
                "handoffId": "req-handoff-1",
                "kind": "browser",
                "state": "pending",
                "title": "Complete SSO login",
                "reason": "Approve the SSO challenge in your browser tab",
                "target": { "kind": "browser" },
                "canCancel": true
              },
              "at": "2026-12-21T10:00:02.000Z"
            },
            {
              "seq": 4,
              "type": "request.opened",
              "requestId": "req-usage-1",
              "runId": "run-limit-1",
              "kind": "usage_limit",
              "summary": "You hit the 5-hour usage cap.",
              "resetAt": "2026-12-21T15:00:00.000Z",
              "at": "2026-12-21T10:00:03.000Z"
            }
          ]
        }
        """

        let projected = LiveGoatCoreClientProjections.projectThreadPage(json: openJSON, activeMarkdownOverride: nil)
        let secrets = ThreadPendingRequests.secretRequests(in: projected.messages)
        let handoffs = ThreadPendingRequests.humanHandoffs(in: projected.messages)
        let recoveries = ThreadPendingRequests.usageLimitRecoveries(in: projected.messages)

        XCTAssertEqual(secrets.count, 1)
        XCTAssertEqual(secrets.first?.decisionID, "req-secret-1")
        XCTAssertEqual(secrets.first?.requestKind, .login)
        XCTAssertEqual(secrets.first?.label, "NPM Registry")

        XCTAssertEqual(handoffs.count, 1)
        XCTAssertEqual(handoffs.first?.decisionID, "req-handoff-1")
        XCTAssertEqual(handoffs.first?.title, "Complete SSO login")
        XCTAssertEqual(handoffs.first?.target, .browser)

        XCTAssertEqual(recoveries.count, 1)
        XCTAssertEqual(recoveries.first?.requestID, "req-usage-1")
        XCTAssertEqual(recoveries.first?.runID, "run-limit-1")
        XCTAssertEqual(recoveries.first?.resetAt, "2026-12-21T15:00:00.000Z")

        let resolvedJSON = """
        {
          "lines": [
            { "seq": 1, "type": "user_message", "id": "u-1", "text": "Deploy release", "at": "2026-12-21T10:00:00.000Z" },
            { "seq": 2, "type": "request.opened", "requestId": "req-secret-1", "kind": "secret", "summary": "NPM_TOKEN", "at": "2026-12-21T10:00:01.000Z" },
            { "seq": 3, "type": "request.resolved", "requestId": "req-secret-1", "outcome": "saved", "at": "2026-12-21T10:00:02.000Z" },
            { "seq": 4, "type": "request.opened", "requestId": "req-handoff-1", "kind": "handoff", "summary": "Complete SSO login", "at": "2026-12-21T10:00:03.000Z" },
            { "seq": 5, "type": "request.resolved", "requestId": "req-handoff-1", "outcome": "accept", "at": "2026-12-21T10:00:04.000Z" },
            { "seq": 6, "type": "request.opened", "requestId": "req-usage-1", "runId": "run-limit-1", "kind": "usage_limit", "summary": "429", "at": "2026-12-21T10:00:05.000Z" },
            { "seq": 7, "type": "request.resolved", "requestId": "req-usage-1", "outcome": "cancel", "at": "2026-12-21T10:00:06.000Z" }
          ]
        }
        """
        let settled = LiveGoatCoreClientProjections.projectThreadPage(json: resolvedJSON, activeMarkdownOverride: nil)
        XCTAssertTrue(ThreadPendingRequests.secretRequests(in: settled.messages).isEmpty)
        XCTAssertTrue(ThreadPendingRequests.humanHandoffs(in: settled.messages).isEmpty)
        XCTAssertTrue(ThreadPendingRequests.usageLimitRecoveries(in: settled.messages).isEmpty)
    }

    func testInThreadSecretHandoffAndUsageLimitRecoveryActionsInvokeExpectedRPCs() async throws {
        let client = Build17ParitySpyClient()
        let detail = makeLoadedDetail(messages: [
            ThreadMessageItem(
                id: "m-1", role: .assistant, authorLabel: "GOAT", body: "Need input", timestampLabel: "", isStreaming: false,
                secretRequest: ThreadSecretRequestCard(
                    decisionID: "sec-1", label: "API Key", reason: "Call upstream", requestKind: .value
                ),
                humanHandoff: ThreadHumanHandoffCard(
                    decisionID: "ho-1", title: "Sign in", reason: "Complete 2FA", target: .browser, canCancel: true
                ),
                usageLimitRecovery: ThreadUsageLimitRecoveryCard(
                    requestID: "ul-1", runID: "run-9", summary: "Quota hit", resetAt: nil, resetUnknown: true
                )
            ),
        ])
        client.detailSnapshot = detail

        let vm = ThreadDetailViewModel(threadID: "thr-b17", machineID: "mac-studio", client: client)
        await vm.load()

        // 1. Secret request submission
        let savedSecret = await vm.submitSecretRequest(
            decisionID: "sec-1",
            submission: InboxSecretSubmission(value: "sk-live-secret")
        )
        XCTAssertTrue(savedSecret)
        XCTAssertEqual(client.answeredSecrets.count, 1)
        XCTAssertEqual(client.answeredSecrets.first?.decisionID, "sec-1")
        XCTAssertEqual(client.answeredSecrets.first?.submission.value, "sk-live-secret")

        // 2. Human handoff review + completion
        let reviewed = await vm.respondToHumanHandoff(decisionID: "ho-1", action: .review)
        XCTAssertTrue(reviewed)
        XCTAssertEqual(client.handoffResponses.last?.decisionID, "ho-1")
        XCTAssertEqual(client.handoffResponses.last?.response, .review)

        let completed = await vm.respondToHumanHandoff(decisionID: "ho-1", action: .complete)
        XCTAssertTrue(completed)
        XCTAssertEqual(client.completedHandoffIDs, ["ho-1"])

        // 3. Usage limit recovery: switch model, retry, dismiss
        vm.openModelPickerForUsageLimitRecovery()
        XCTAssertTrue(vm.isModelPickerPresented)

        let retried = await vm.retryUsageLimit(requestID: "ul-1", runID: "run-9")
        XCTAssertTrue(retried)
        XCTAssertEqual(client.retriedRuns.last?.expectedRunID, "run-9")

        let dismissed = await vm.dismissUsageLimit(requestID: "ul-1")
        XCTAssertTrue(dismissed)
        XCTAssertEqual(client.dismissedUsageLimitIDs, ["ul-1"])
    }

    // MARK: - S2-14: Actionable ProposedPlanCard

    func testProposedPlanDetectionStrippingAndActions() async throws {
        let planMD = """
        # Release Rollout Plan

        ## Summary

        1. Run verification suite
        2. Ship to TestFlight
        """
        XCTAssertEqual(ThreadProposedPlanText.title(from: planMD), "Release Rollout Plan")
        XCTAssertEqual(
            ThreadProposedPlanText.stripDisplayedMarkdown(planMD),
            "1. Run verification suite\n2. Ship to TestFlight"
        )

        let pageJSON = """
        {
          "lines": [
            { "seq": 1, "type": "run.started", "runId": "run-plan-1", "at": "2026-12-21T10:00:00.000Z" },
            { "seq": 2, "type": "user_message", "id": "u-1", "text": "Plan the release", "at": "2026-12-21T10:00:00.000Z" },
            {
              "seq": 3,
              "type": "item.completed",
              "runId": "run-plan-1",
              "item": {
                "id": "plan-1",
                "type": "proposed_plan",
                "markdown": "# Release Rollout Plan\\n\\n1. Run verification suite"
              },
              "at": "2026-12-21T10:00:05.000Z"
            },
            { "seq": 4, "type": "run.finished", "runId": "run-plan-1", "outcome": "completed", "at": "2026-12-21T10:00:06.000Z" }
          ]
        }
        """
        let projected = LiveGoatCoreClientProjections.projectThreadPage(json: pageJSON, activeMarkdownOverride: nil)
        let planMessage = try XCTUnwrap(projected.messages.first(where: { $0.proposedPlan != nil }))
        XCTAssertEqual(planMessage.proposedPlan?.planID, "plan-1")
        XCTAssertEqual(planMessage.proposedPlan?.title, "Release Rollout Plan")
        XCTAssertTrue(
            ThreadProposedPlanDetector.hasActionableProposedPlan(
                in: projected.messages,
                isRunSettled: !projected.hasOpenRun
            )
        )

        // Verify RustThreadSessionBridge records real actionable plan state (not hardcoded false).
        let bridge = RustThreadSessionBridge()
        bridge.setActionableProposedPlan(true, environmentID: "mac-studio", threadID: "thr-b17")
        XCTAssertTrue(bridge.hasActionableProposedPlan(environmentID: "mac-studio", threadID: "thr-b17"))

        // Verify Approve/Proceed, Revise/Reject, and Save to workspace actions on ThreadDetailViewModel.
        let client = Build17ParitySpyClient()
        var detail = makeLoadedDetail(messages: projected.messages)
        detail = ThreadDetailSnapshot(
            summary: detail.summary,
            messages: projected.messages,
            activeModelLabel: detail.activeModelLabel,
            composerConfig: ComposerConfiguration(interactionMode: .plan),
            availableModels: detail.availableModels,
            workspaceRoot: "/repo/goat"
        )
        client.detailSnapshot = detail

        let vm = ThreadDetailViewModel(threadID: "thr-b17", machineID: "mac-studio", client: client)
        await vm.load()
        XCTAssertTrue(vm.hasActionableProposedPlan)

        let savedPath = await vm.saveProposedPlanToWorkspace(planMessage.proposedPlan!, relativePath: "docs/plan.md")
        XCTAssertEqual(savedPath, "docs/plan.md")
        XCTAssertEqual(client.writtenWorkspaceFiles.last?.relativePath, "docs/plan.md")

        let revised = await vm.rejectOrReviseProposedPlan(planMessage.proposedPlan!, feedback: "Add rollback step")
        XCTAssertTrue(revised)
        XCTAssertTrue(client.sentMessages.last?.text.contains("Add rollback step") == true)

        let approved = await vm.approveProposedPlan(planMessage.proposedPlan!)
        XCTAssertTrue(approved)
        XCTAssertEqual(vm.composerConfig.interactionMode, .build)
        XCTAssertFalse(vm.hasActionableProposedPlan)
    }

    // MARK: - S2-09: PR #6872 delete_attachment_upload & fleet-draft immediate send

    func testFleetDraftNeverDefersDeliveryAndDeletesUploadedAttachmentOnRemoval() async throws {
        // 1. PR #6872 #6591: fleet machine New Task draft never defers delivery.
        XCTAssertFalse(
            ComposerSendPresentation.deliveryDeferred(
                phase: .connected,
                queueCount: 0,
                attachmentUploading: true,
                isDraft: true,
                isRemoteMachineTarget: true
            )
        )
        XCTAssertFalse(
            ComposerSendPresentation.deliveryDeferred(
                phase: .offline,
                queueCount: 0,
                attachmentUploading: false,
                isDraft: true,
                isRemoteMachineTarget: true
            )
        )
        // Local New Task draft still defers while offline or uploading.
        XCTAssertTrue(
            ComposerSendPresentation.deliveryDeferred(
                phase: .offline,
                queueCount: 0,
                attachmentUploading: false,
                isDraft: true,
                isRemoteMachineTarget: false
            )
        )
        XCTAssertTrue(
            ComposerSendPresentation.deliveryDeferred(
                phase: .connected,
                queueCount: 0,
                attachmentUploading: true,
                isDraft: true,
                isRemoteMachineTarget: false
            )
        )

        // 2. PR #6872 #6592: removing an uploaded attachment on a fleet draft fires delete_attachment_upload.
        let fleetClient = Build17FleetSpyClient()
        let store = NewTaskDraftStore(
            fileURL: tempDir.appendingPathComponent("drafts.json"),
            scheduler: { _, work in work() }
        )
        store.update("draft-fleet-1") {
            $0.environmentId = "cc-linux-01"
            $0.projectId = "proj-fleet"
        }
        let flow = NewTaskFlowStore(client: fleetClient, store: store)
        await flow.loadContext()

        let vm = NewTaskDraftViewModel(draftId: "draft-fleet-1", flow: flow, onOpenThread: { _ in })
        let fileURL = tempDir.appendingPathComponent("shot.png")
        try Data("png".utf8).write(to: fileURL)
        let att = ComposerAttachmentItem(
            id: "local-att-1", fileName: "shot.png", mimeType: "image/png", sizeLabel: "3 B", localURI: fileURL.absoluteString
        )
        vm.addAttachment(att)

        // Wait for eager fleet upload task via Task.yield() (zero fixed sleep).
        await waitUntil {
            if case .uploaded = vm.uploadState(for: "local-att-1") { return true }
            return false
        }
        guard case .uploaded(let uploaded) = vm.uploadState(for: "local-att-1") else {
            return XCTFail("Expected fleet attachment to upload")
        }
        XCTAssertFalse(vm.isDeliveryDeferred, "Fleet New Task draft must send immediately, never defer to outbox")

        vm.removeAttachment(id: "local-att-1")
        await waitUntil { !fleetClient.deletedUploads.isEmpty }
        XCTAssertEqual(fleetClient.deletedUploads.count, 1)
        XCTAssertEqual(fleetClient.deletedUploads.first?.transportEnvironmentId, "mac-studio")
        XCTAssertEqual(fleetClient.deletedUploads.first?.attachmentId, uploaded.uploadedAttachmentId)

        // 3. Removing a staged attachment in ThreadDetailViewModel with an uploaded ID also deletes it.
        let detailVM = ThreadDetailViewModel(threadID: "thr-b17", machineID: "mac-studio", client: fleetClient)
        detailVM.stagedAttachments = [att]
        detailVM.uploadedAttachmentIDsByLocalID[att.id] = (transportEnvironmentID: "mac-studio", uploadedAttachmentID: "att-detail-99")
        detailVM.removeStagedAttachment(id: att.id)
        await waitUntil { fleetClient.deletedUploads.count >= 2 }
        XCTAssertEqual(fleetClient.deletedUploads.last?.attachmentId, "att-detail-99")
    }

    private func waitUntil(maxYields: Int = 500, _ condition: @MainActor () -> Bool) async {
        for _ in 0..<maxYields {
            if condition() { return }
            await Task.yield()
        }
    }

    // MARK: - S2-10: Wire existing Queue & Revert RPCs into Thread Detail UI/VM

    func testQueueReorderPromoteStopHeldTurnAndRevertCheckpointWiredToOpsRPCs() async throws {
        let client = Build17ParitySpyClient()
        let entries = [
            OutboxMessageEntry(id: "q-1", threadID: "thr-b17", text: "First queued", createdAt: Date(timeIntervalSince1970: 100), status: .queued),
            OutboxMessageEntry(id: "q-2", threadID: "thr-b17", text: "Second queued", createdAt: Date(timeIntervalSince1970: 200), status: .queued),
            OutboxMessageEntry(id: "q-3", threadID: "thr-b17", text: "Third queued", createdAt: Date(timeIntervalSince1970: 300), status: .queued),
        ]
        client.detailSnapshot = makeLoadedDetail(messages: [], outboxEntries: entries)

        let vm = ThreadDetailViewModel(threadID: "thr-b17", machineID: "mac-studio", client: client)
        await vm.load()

        // 1. Reorder: move q-2 up -> [q-2, q-1, q-3]
        let movedUp = await vm.moveQueuedMessageUp(id: "q-2")
        XCTAssertTrue(movedUp)
        XCTAssertEqual(client.reorderedCalls.last?.inputIDs, ["q-2", "q-1", "q-3"])
        XCTAssertEqual(vm.outboxEntries.map(\.id), ["q-2", "q-1", "q-3"])

        // 2. Promote to steer
        let promoted = await vm.promoteQueuedMessageToSteer(id: "q-1")
        XCTAssertTrue(promoted)
        XCTAssertEqual(client.promotedInputIDs, ["q-1"])

        // 3. Stop held turn
        let stopOutcome = await vm.stopHeldTurn(nativeTurnID: "native-turn-42")
        XCTAssertEqual(stopOutcome, .stopping)
        XCTAssertEqual(client.stoppedHeldTurnIDs, ["native-turn-42"])

        // 4. Revert checkpoint + Undo revert
        let reverted = await vm.revertCheckpoint(turn: 2, restoreFiles: true, undo: false)
        XCTAssertEqual(reverted?.revertedToTurn, 2)
        XCTAssertEqual(reverted?.undoAvailable, true)
        XCTAssertTrue(vm.canUndoLastCheckpointRevert)
        XCTAssertEqual(client.revertedCalls.last?.turn, 2)
        XCTAssertEqual(client.revertedCalls.last?.restoreFiles, true)

        let undone = await vm.undoLastCheckpointRevert()
        XCTAssertNotNil(undone)
        XCTAssertEqual(client.revertedCalls.last?.undo, true)

        // 5. Thread actions menu includes Revert checkpoint when available
        let menu = ThreadHeaderLogic.threadActionEntries(
            snapshot: ThreadChromeSnapshot(threadID: "thr-b17", isDraft: false),
            layout: .phone,
            available: [.revertCheckpoint, .undoCheckpointRevert]
        )
        XCTAssertTrue(menu.contains(where: { $0.action == .revertCheckpoint }))
    }

    // MARK: - Helpers

    private func makeLoadedDetail(
        messages: [ThreadMessageItem],
        outboxEntries: [OutboxMessageEntry] = []
    ) -> ThreadDetailSnapshot {
        ThreadDetailSnapshot(
            summary: ThreadSummary(
                id: "thr-b17",
                title: "Build 17 Test Thread",
                projectName: "goat",
                machineName: "Mac Studio",
                previewText: "",
                runState: .idle,
                unreadCount: 0,
                isPinned: false,
                machineID: "mac-studio",
                projectID: "proj-goat"
            ),
            messages: messages,
            activeModelLabel: "Codex",
            outboxEntries: outboxEntries,
            isStreamingActive: false
        )
    }
}

// MARK: - Test Spies

private final class Build17ParitySpyClient: GoatCoreClientForwarding, GoatThreadOpsControlClientProtocol, ThreadDetailParityActionsClient, GoatGitAndWorkspaceOpsClientProtocol, @unchecked Sendable {
    let base = PreviewGoatCoreClient()
    var detailSnapshot: ThreadDetailSnapshot?
    var answeredSecrets: [(decisionID: String, submission: InboxSecretSubmission)] = []
    var handoffResponses: [(decisionID: String, response: InboxHandoffResponse)] = []
    var completedHandoffIDs: [String] = []
    var dismissedUsageLimitIDs: [String] = []
    var retriedRuns: [(threadID: String, expectedRunID: String?)] = []
    var reorderedCalls: [(threadID: String, inputIDs: [String], expectedQueueRevision: UInt64?)] = []
    var promotedInputIDs: [String] = []
    var stoppedHeldTurnIDs: [String] = []
    var revertedCalls: [(threadID: String, turn: Int?, restoreFiles: Bool, undo: Bool?)] = []
    var writtenWorkspaceFiles: [(cwd: String, relativePath: String, contents: String)] = []
    var sentMessages: [(threadID: String, text: String)] = []

    var readyForwardingTarget: (any GoatCoreClientProtocol)? { base }
    func forwardingTarget(operation: String) async throws -> any GoatCoreClientProtocol { base }

    func loadThreadDetail(threadID: String, machineID: String?) async throws -> ThreadDetailSnapshot {
        if let detailSnapshot { return detailSnapshot }
        return try await base.loadThreadDetail(threadID: threadID, machineID: machineID)
    }

    func sendMessage(threadID: String, text: String, attachments: [ComposerAttachmentItem], configuration: ComposerConfiguration?) async throws -> ThreadMessageItem {
        sentMessages.append((threadID, text))
        return ThreadMessageItem(
            id: "sent-\(sentMessages.count)", role: .user, authorLabel: "You",
            body: text, timestampLabel: "Now", isStreaming: false
        )
    }

    func dispatchMessage(threadID: String, text: String, attachments: [ComposerAttachmentItem], configuration: ComposerConfiguration?, dispatchMode: ComposerDispatchMode) async throws -> ComposerDispatchResult {
        sentMessages.append((threadID, text))
        let msg = ThreadMessageItem(
            id: "dispatched-\(sentMessages.count)", role: .user, authorLabel: "You",
            body: text, timestampLabel: "Now", isStreaming: false
        )
        return ComposerDispatchResult(message: msg, runState: .idle)
    }

    func updateComposerConfiguration(threadID: String, configuration: ComposerConfiguration) async throws -> ComposerConfiguration {
        if let existing = detailSnapshot {
            detailSnapshot = existing.replacing(
                messages: existing.messages,
                activeModelLabel: existing.activeModelLabel,
                composerConfig: configuration,
                outboxEntries: existing.outboxEntries,
                isStreamingActive: existing.isStreamingActive,
                runState: existing.runState
            )
        }
        return configuration
    }

    func answerSecretRequest(decisionID: String, submission: InboxSecretSubmission) async throws {
        answeredSecrets.append((decisionID, submission))
    }

    func respondHandoff(decisionID: String, response: InboxHandoffResponse) async throws {
        handoffResponses.append((decisionID, response))
    }

    func completeHumanHandoff(threadID: String, requestID: String) async throws {
        completedHandoffIDs.append(requestID)
    }

    func dismissUsageLimitRecovery(threadID: String, requestID: String) async throws {
        dismissedUsageLimitIDs.append(requestID)
    }

    func controlThreadGoal(threadID: String, action: ThreadGoalControlAction) async throws -> ThreadGoalControlResult {
        ThreadGoalControlResult(goal: nil, cleared: true)
    }

    func controlThreadPersistence(threadID: String, action: ThreadPersistenceControlAction, expectedRunID: String) async throws -> ThreadPersistenceControlResult {
        ThreadPersistenceControlResult(threadID: threadID, runID: expectedRunID)
    }

    func mergeBackThread(threadID: String, targetThreadID: String, runID: String?) async throws -> ThreadMergeBackResult {
        ThreadMergeBackResult(threadID: threadID, targetThreadID: targetThreadID, runID: runID)
    }

    func restoreThreadWorkspace(threadID: String, mode: ThreadWorkspaceRestoreMode) async throws -> ThreadWorkspaceRestoreResult {
        ThreadWorkspaceRestoreResult(threadID: threadID, worktreePath: "/repo", branch: "main", headSHA: "abc", restoredFrom: mode.rawValue, setupScript: "none", startedFrom: nil)
    }

    func changeThreadWorkspace(threadID: String, strategy: ThreadWorkspaceStrategy, expectedWorktreePath: ThreadWorkspaceExpectation, expectedBranch: ThreadWorkspaceExpectation) async throws -> ThreadWorkspaceChangeResult {
        ThreadWorkspaceChangeResult(threadID: threadID)
    }

    func reorderQueuedMessages(threadID: String, inputIDs: [String], expectedQueueRevision: UInt64?) async throws -> ThreadQueueStateSnapshot {
        reorderedCalls.append((threadID, inputIDs, expectedQueueRevision))
        return ThreadQueueStateSnapshot(
            threadID: threadID,
            queueRevision: (expectedQueueRevision ?? 0) + 1,
            held: false,
            queuedInputs: inputIDs.map { ThreadQueuedInputSummary(inputID: $0, text: $0, mode: "followup") }
        )
    }

    func promoteQueuedToSteer(threadID: String, inputID: String) async throws -> ThreadPromoteToSteerResult {
        promotedInputIDs.append(inputID)
        return ThreadPromoteToSteerResult(threadID: threadID, inputID: inputID, accepted: true, queueState: nil)
    }

    func stopHeldTurn(threadID: String, nativeTurnID: String) async throws -> ThreadStopHeldTurnOutcome {
        stoppedHeldTurnIDs.append(nativeTurnID)
        return .stopping
    }

    func revertThreadCheckpoint(threadID: String, turn: Int?, restoreFiles: Bool, undo: Bool?) async throws -> ThreadCheckpointRevertResult {
        revertedCalls.append((threadID, turn, restoreFiles, undo))
        return ThreadCheckpointRevertResult(
            threadID: threadID,
            revertedToTurn: turn,
            restoredFiles: restoreFiles,
            restoredCommit: "deadbeef",
            undoAvailable: undo != true
        )
    }

    func approveWorktreeScript(threadID: String, expectedRunID: String, expectedDigest: String) async throws -> ThreadApproveWorktreeScriptResult {
        ThreadApproveWorktreeScriptResult(threadID: threadID, runID: expectedRunID)
    }

    func resyncThreadItem(environmentID: String?, subID: String, itemID: String) async throws {}

    func retryThread(threadID: String, skipSetup: Bool?, expectedRunID: String?) async throws -> ThreadRetryResult {
        retriedRuns.append((threadID, expectedRunID))
        return ThreadRetryResult(threadID: threadID, runID: expectedRunID, accepted: true)
    }

    func loadVcsCommits(threadID: String, runID: String?) async throws -> LocalGitCommitListSnapshot {
        LocalGitCommitListSnapshot(threadID: threadID, commits: [], truncated: false)
    }

    func writeWorkspaceFile(
        environmentID: String?, cwd: String, threadID: String, relativePath: String,
        contents: String, expectedVersion: String?, textFormat: WorkspaceFileTextFormat?
    ) async throws -> WorkspaceFileWrittenResult {
        writtenWorkspaceFiles.append((cwd, relativePath, contents))
        return WorkspaceFileWrittenResult(relativePath: relativePath, version: "v1")
    }

    func deleteGitBranch(environmentID: String?, cwd: String, branch: String, force: Bool?, threadID: String?) async throws -> GitDeleteBranchOutcome {
        GitDeleteBranchOutcome(branch: branch, forced: force ?? false, deletedSHA: "abc123")
    }

    func preparePullRequestThread(environmentID: String?, cwd: String, reference: String, mode: GitPreparePullRequestMode, threadID: String?) async throws -> GitPreparePullRequestThreadOutcome {
        throw GoatCoreError.coreBindingNotAttached(operation: "preparePullRequestThread")
    }

    func loadPullRequestDiffFileContents(target: GoatPullRequestTarget, commit: String?, changeType: PullRequestDiffChangeType, oldPath: String, newPath: String) async throws -> PullRequestDiffFileContentsSnapshot {
        throw GoatCoreError.coreBindingNotAttached(operation: "loadPullRequestDiffFileContents")
    }

    func refreshVcsUpstream(environmentID: String?, cwd: String, threadID: String?, includePR: Bool?, includeBranchChanges: Bool?) async throws -> ThreadGitStatusSummary {
        throw GoatCoreError.coreBindingNotAttached(operation: "refreshVcsUpstream")
    }

    func loadWorkspaceGitStatus(environmentID: String?, cwd: String, threadID: String?) async throws -> WorkspaceGitStatusSnapshot {
        throw GoatCoreError.coreBindingNotAttached(operation: "loadWorkspaceGitStatus")
    }

    func searchWorkspaceContents(environmentID: String?, cwd: String, query: String, limit: Int, caseSensitive: Bool, wholeWord: Bool, useRegex: Bool, threadID: String?) async throws -> WorkspaceSearchContentsSnapshot {
        throw GoatCoreError.coreBindingNotAttached(operation: "searchWorkspaceContents")
    }
}

private final class Build17FleetSpyClient: GoatCoreClientForwarding, GoatCoreNewTaskFleetClient, @unchecked Sendable {
    let base = PreviewGoatCoreClient()
    var deletedUploads: [(transportEnvironmentId: String, attachmentId: String)] = []

    init() {
        var ctx = base.newTaskContext
        ctx.environments.append(
            NewTaskEnvironmentOption(id: "cc-linux-01", label: "Linux Builder", kind: .server, phase: .connected, canOperate: true)
        )
        ctx.projects.append(
            NewTaskProjectOption(id: "proj-fleet", environmentId: "cc-linux-01", title: "fleet-app", workspaceRoot: "/srv/fleet-app")
        )
        ctx.modelsByEnvironment["cc-linux-01"] = ctx.modelsByEnvironment["mac-studio"]
        base.newTaskContext = ctx
    }

    var readyForwardingTarget: (any GoatCoreClientProtocol)? { base }
    func forwardingTarget(operation: String) async throws -> any GoatCoreClientProtocol { base }

    func fleetTarget(environmentId: String) -> NewTaskFleetTarget? {
        guard environmentId == "cc-linux-01" else { return nil }
        return NewTaskFleetTarget(environmentId: "cc-linux-01", machineLabel: "Linux Builder", transportEnvironmentId: "mac-studio")
    }

    func uploadDraftAttachment(
        transportEnvironmentId: String,
        attachment: ComposerAttachmentItem,
        progress: @escaping @Sendable (Double) -> Void
    ) async throws -> NewTaskUploadedAttachment {
        progress(1.0)
        return NewTaskUploadedAttachment(
            id: attachment.id,
            uploadedAttachmentId: "att-uploaded-\(attachment.id)",
            transportEnvironmentId: transportEnvironmentId,
            fileName: attachment.fileName,
            mimeType: attachment.mimeType
        )
    }

    func deleteAttachmentUpload(transportEnvironmentId: String, attachmentId: String) async throws {
        deletedUploads.append((transportEnvironmentId, attachmentId))
    }

    func startFleetThread(_ request: NewTaskFleetStartRequest) async throws -> GoatThreadRef {
        GoatThreadRef(environmentId: request.environmentId, threadId: request.threadId)
    }
}
