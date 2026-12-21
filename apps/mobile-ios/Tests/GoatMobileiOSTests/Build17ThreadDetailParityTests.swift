import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// Build 17 Wave-1 Lane B2 parity & C-Gate hardened test suite covering:
/// 1. P0 S2-13: Canonical `RequestOpened` (`secret`, `handoff`, `usage_limit` + `expiresAt`/sentinel/`withdrawn`),
///    thread-scoped RPC routing, privacy note security branches, secret redaction, and local `.opened` persistence
/// 2. P0 S2-14: Actionable `ProposedPlanCard` detection, streaming/superseded guards, single-pass heading strip,
///    leading-whitespace preservation, and failed `plan -> build` abort guard
/// 3. P0 S2-09: PR #6872 `delete_attachment_upload` on removal & draft discard + fleet-draft immediate send
/// 4. P1 S2-10: Host-queued `hostQueuedInputs`/`queueRevision`, `outbox-*` guard, `heldNativeTurnID` hydration,
///    `stopHeldTurn`, and `revertThreadCheckpoint` / undo + inline sheet error.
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

    // MARK: - S2-13: Canonical SecretRequest, HumanHandoff, UsageLimitRecovery projection

    func testCanonicalRequestOpenedProjectsSecretHandoffAndUsageLimitWithPrivacyNotesAndWithdrawnRecovery() throws {
        let sentinel = LiveGoatCoreClientProjections.usageLimitUnknownResetSentinel
        let openJSON = """
        {
          "lines": [
            { "seq": 1, "type": "user_message", "id": "u-1", "text": "Deploy release", "at": "2026-12-21T10:00:00.000Z" },
            {
              "seq": 2,
              "type": "request.opened",
              "requestId": "req-secret-login",
              "kind": "secret",
              "summary": "Registry credentials",
              "secret": {
                "kind": "login",
                "label": "NPM Registry",
                "reason": "Authenticate registry publish",
                "placeholder": "Token",
                "siteOrigin": "https://registry.npmjs.org"
              },
              "at": "2026-12-21T10:00:01.000Z"
            },
            {
              "seq": 3,
              "type": "request.opened",
              "requestId": "req-secret-file",
              "kind": "secret",
              "summary": "SSH key",
              "secret": {
                "kind": "value",
                "label": "Deploy Key",
                "reason": "Upload build",
                "delivery": "file"
              },
              "at": "2026-12-21T10:00:01.500Z"
            },
            {
              "seq": 4,
              "type": "request.opened",
              "requestId": "req-handoff-phone",
              "kind": "handoff",
              "summary": "Approve Face ID",
              "context": "Complete biometric prompt on device",
              "expiresAt": "2026-12-21T10:30:00.000Z",
              "handoff": {
                "title": "Finish Face ID check",
                "location": "GOAT Dev iPhone",
                "target": { "kind": "phone", "deviceId": "UDID-123" }
              },
              "at": "2026-12-21T10:00:02.000Z"
            },
            {
              "seq": 5,
              "type": "request.opened",
              "requestId": "usage_limit:2:run-limit-1",
              "kind": "usage_limit",
              "summary": "You hit the 5-hour usage cap.",
              "context": "\(sentinel)",
              "expiresAt": "2026-12-21T15:00:00.000Z",
              "at": "2026-12-21T10:00:03.000Z"
            }
          ]
        }
        """

        let projected = LiveGoatCoreClientProjections.projectThreadPage(json: openJSON, activeMarkdownOverride: nil)
        let secrets = ThreadPendingRequests.secretRequests(in: projected.messages)
        let handoffs = ThreadPendingRequests.humanHandoffs(in: projected.messages)
        let recoveries = ThreadPendingRequests.usageLimitRecoveries(in: projected.messages)

        XCTAssertEqual(secrets.count, 2)
        let loginSecret = try XCTUnwrap(secrets.first(where: { $0.decisionID == "req-secret-login" }))
        XCTAssertEqual(loginSecret.requestKind, .login)
        XCTAssertEqual(loginSecret.label, "NPM Registry")
        XCTAssertEqual(loginSecret.siteOrigin, "https://registry.npmjs.org")
        XCTAssertEqual(loginSecret.privacyNote, "The agent gets only a reference. GOAT fills this login on https://registry.npmjs.org")

        let fileSecret = try XCTUnwrap(secrets.first(where: { $0.decisionID == "req-secret-file" }))
        XCTAssertEqual(fileSecret.delivery, "file")
        XCTAssertEqual(fileSecret.privacyNote, "Kept out of chat, in a private file this agent's commands can read for 24 hours")

        XCTAssertEqual(handoffs.count, 1)
        XCTAssertEqual(handoffs.first?.decisionID, "req-handoff-phone")
        XCTAssertEqual(handoffs.first?.title, "Finish Face ID check")
        XCTAssertEqual(handoffs.first?.location, "GOAT Dev iPhone")
        XCTAssertEqual(handoffs.first?.target, .phone)
        XCTAssertEqual(handoffs.first?.targetMetaLabel, "Phone · Pending")
        XCTAssertEqual(handoffs.first?.expiresAt, "2026-12-21T10:30:00.000Z")

        XCTAssertEqual(recoveries.count, 1)
        XCTAssertEqual(recoveries.first?.requestID, "usage_limit:2:run-limit-1")
        XCTAssertEqual(recoveries.first?.runID, "run-limit-1")
        XCTAssertEqual(recoveries.first?.resetAt, "2026-12-21T15:00:00.000Z")
        XCTAssertEqual(recoveries.first?.resetUnknown, true)
        XCTAssertEqual(recoveries.first?.summary, "You hit the 5-hour usage cap.")

        // Post-failure withdrawn usage limit stays retryable with `requestID == nil`.
        let withdrawnAfterFailureJSON = """
        {
          "lines": [
            { "seq": 1, "type": "run.started", "runId": "run-limit-1", "at": "2026-12-21T10:00:00.000Z" },
            { "seq": 2, "type": "request.opened", "requestId": "usage_limit:1:run-limit-1", "kind": "usage_limit", "summary": "429", "expiresAt": "2026-12-21T15:00:00Z", "at": "2026-12-21T10:00:01Z" },
            { "seq": 3, "type": "run.finished", "runId": "run-limit-1", "outcome": "failed", "at": "2026-12-21T10:00:02Z" },
            { "seq": 4, "type": "request.resolved", "requestId": "usage_limit:1:run-limit-1", "outcome": "withdrawn", "at": "2026-12-21T10:00:03Z" }
          ]
        }
        """
        let withdrawnProj = LiveGoatCoreClientProjections.projectThreadPage(json: withdrawnAfterFailureJSON, activeMarkdownOverride: nil)
        let withdrawnCards = ThreadPendingRequests.usageLimitRecoveries(in: withdrawnProj.messages)
        XCTAssertEqual(withdrawnCards.count, 1)
        XCTAssertNil(withdrawnCards.first?.requestID)
        XCTAssertEqual(withdrawnCards.first?.runID, "run-limit-1")

        // Mid-run withdrawal (resolved before run.finished) does NOT keep recovery; cancel does NOT keep recovery.
        let midRunWithdrawnJSON = """
        {
          "lines": [
            { "seq": 1, "type": "run.started", "runId": "run-limit-2", "at": "2026-12-21T10:00:00Z" },
            { "seq": 2, "type": "request.opened", "requestId": "usage_limit:1:run-limit-2", "kind": "usage_limit", "summary": "429", "at": "2026-12-21T10:00:01Z" },
            { "seq": 3, "type": "request.resolved", "requestId": "usage_limit:1:run-limit-2", "outcome": "withdrawn", "at": "2026-12-21T10:00:02Z" },
            { "seq": 4, "type": "run.finished", "runId": "run-limit-2", "outcome": "failed", "at": "2026-12-21T10:00:03Z" }
          ]
        }
        """
        let midRunProj = LiveGoatCoreClientProjections.projectThreadPage(json: midRunWithdrawnJSON, activeMarkdownOverride: nil)
        XCTAssertTrue(ThreadPendingRequests.usageLimitRecoveries(in: midRunProj.messages).isEmpty)

        // Fractional & whole-second ISO timestamps both parse via cached formatter (P2-1).
        XCTAssertNotNil(ThreadParityTimestampFormatter.parse("2026-12-21T15:00:00.000Z"))
        XCTAssertNotNil(ThreadParityTimestampFormatter.parse("2026-12-21T15:00:00Z"))
    }

    func testInThreadSecretHandoffAndUsageLimitActionsRouteThreadScopedAndRedactErrors() async throws {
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

        // 1. Secret failure NEVER echoes raw secret value into pendingRequestError.
        client.failSecretWithSecretEcho = true
        let failedSave = await vm.submitSecretRequest(
            decisionID: "sec-1",
            submission: InboxSecretSubmission(value: "sk-SUPER-SECRET-TOKEN")
        )
        XCTAssertFalse(failedSave)
        XCTAssertFalse(vm.pendingRequestError?.message.contains("sk-SUPER-SECRET-TOKEN") == true)
        client.failSecretWithSecretEcho = false
        vm.pendingRequestError = nil

        // 2. Successful thread-scoped secret submission routes via answerThreadSecretRequest.
        let savedSecret = await vm.submitSecretRequest(
            decisionID: "sec-1",
            submission: InboxSecretSubmission(value: "sk-live-secret")
        )
        XCTAssertTrue(savedSecret)
        XCTAssertEqual(client.threadSecretAnswers.last?.threadID, "thr-b17")
        XCTAssertEqual(client.threadSecretAnswers.last?.requestID, "sec-1")
        XCTAssertEqual(client.threadSecretAnswers.last?.expectedKind, .value)

        // 3. Wire encoder rejects invalid cards and produces canonical save_login/save_card/decline payloads.
        XCTAssertThrowsError(
            try LiveGoatCoreClient.encodeThreadSecretRequestAnswer(
                submission: InboxSecretSubmission(card: ["number": "4242", "expiryMonth": "12", "expiryYear": "2030", "cvc": "123", "name": ""]),
                expectedKind: .card
            )
        )
        let declineWire = try LiveGoatCoreClient.encodeThreadSecretRequestAnswer(
            submission: InboxSecretSubmission(declined: true), expectedKind: .login
        )
        XCTAssertEqual(declineWire["type"] as? String, "decline")

        // 4. Human handoff review persists `.opened` across refreshSilently() (P1-2), then completes.
        let reviewed = await vm.respondToHumanHandoff(decisionID: "ho-1", action: .review)
        XCTAssertTrue(reviewed)
        XCTAssertEqual(client.threadHandoffResponses.last?.requestID, "ho-1")
        XCTAssertEqual(client.threadHandoffResponses.last?.response, .review)
        XCTAssertEqual(vm.messages.compactMap(\.humanHandoff).first?.state, .opened)

        let completed = await vm.respondToHumanHandoff(decisionID: "ho-1", action: .complete)
        XCTAssertTrue(completed)
        XCTAssertEqual(client.completedHandoffIDs, ["ho-1"])

        // 5. Usage limit recovery: switch model, retry, dismiss (plus local-only dismiss for withdrawn card).
        vm.openModelPickerForUsageLimitRecovery()
        XCTAssertTrue(vm.isModelPickerPresented)

        let retried = await vm.retryUsageLimit(cardID: "ul-1", runID: "run-9")
        XCTAssertTrue(retried)
        XCTAssertEqual(client.retriedRuns.last?.expectedRunID, "run-9")

        let dismissed = await vm.dismissUsageLimit(requestID: "ul-1")
        XCTAssertTrue(dismissed)
        XCTAssertEqual(client.dismissedUsageLimitIDs, ["ul-1"])

        let withdrawnCard = ThreadUsageLimitRecoveryCard(requestID: nil, runID: "run-w", summary: "429")
        let dismissedLocally = await vm.dismissUsageLimit(card: withdrawnCard)
        XCTAssertTrue(dismissedLocally)
        XCTAssertEqual(client.dismissedUsageLimitIDs, ["ul-1"], "Withdrawn recovery dismiss must stay local without host RPC")
    }

    // MARK: - S2-14: Actionable ProposedPlanCard

    func testProposedPlanTextDetectorFailureAbortAndSavePreserveLeadingWhitespace() async throws {
        // Single-pass CommonMark heading strip (P2-3).
        XCTAssertEqual(ThreadProposedPlanText.title(from: "# My Plan ###  "), "My Plan")
        XCTAssertEqual(ThreadProposedPlanText.title(from: "# C# ##"), "C#")
        let indentedPlan = "  # Release Plan\n\n  1. Step one\n"
        XCTAssertEqual(
            ThreadProposedPlanText.trimTrailingWhitespaceAndNewlines(indentedPlan),
            "  # Release Plan\n\n  1. Step one"
        )

        // Streaming proposed plan is NOT actionable (P1-5).
        let streamingPlan = ThreadMessageItem(
            id: "plan-stream", role: .assistant, authorLabel: "Plan", body: "# Draft", timestampLabel: "", isStreaming: true,
            proposedPlan: ThreadProposedPlanCard(planID: "plan-stream", markdown: "# Draft")
        )
        XCTAssertFalse(ThreadProposedPlanDetector.hasActionableProposedPlan(in: [streamingPlan], isRunSettled: true))

        // Superseded proposed plan (followed by user turn) is NOT actionable.
        let supersededMessages = [
            ThreadMessageItem(
                id: "plan-old", role: .assistant, authorLabel: "Plan", body: "# Old", timestampLabel: "", isStreaming: false,
                proposedPlan: ThreadProposedPlanCard(planID: "plan-old", markdown: "# Old")
            ),
            ThreadMessageItem(
                id: "u-next", role: .user, authorLabel: "You", body: "Actually do X", timestampLabel: "", isStreaming: false
            ),
        ]
        XCTAssertFalse(ThreadProposedPlanDetector.hasActionableProposedPlan(in: supersededMessages, isRunSettled: true))

        let planCard = ThreadProposedPlanCard(planID: "plan-1", markdown: "  # Release Rollout Plan\n\n1. Verify")
        let planMsg = ThreadMessageItem(
            id: "plan-1", role: .assistant, authorLabel: "Plan", body: planCard.markdown, timestampLabel: "", isStreaming: false,
            proposedPlan: planCard
        )
        let client = Build17ParitySpyClient()
        let baseDetail = makeLoadedDetail(messages: [planMsg])
        client.detailSnapshot = ThreadDetailSnapshot(
            summary: baseDetail.summary,
            messages: [planMsg],
            activeModelLabel: baseDetail.activeModelLabel,
            composerConfig: ComposerConfiguration(interactionMode: .plan),
            availableModels: baseDetail.availableModels,
            workspaceRoot: "/repo/goat"
        )

        let vm = ThreadDetailViewModel(threadID: "thr-b17", machineID: nil, client: client)
        await vm.load()
        XCTAssertTrue(vm.hasActionableProposedPlan)

        // Failed plan -> build switch MUST abort without dispatching execution (P1-4).
        client.failConfigUpdate = true
        let failedApprove = await vm.approveProposedPlan(planCard)
        XCTAssertFalse(failedApprove)
        XCTAssertTrue(client.sentMessages.isEmpty)
        XCTAssertEqual(vm.composerConfig.interactionMode, .plan)
        XCTAssertTrue(vm.hasActionableProposedPlan)
        client.failConfigUpdate = false

        // Save to workspace falls back to detail.summary.machineID and preserves leading spaces (P1-6).
        let savedPath = await vm.saveProposedPlanToWorkspace(planCard, relativePath: "docs/plan.md")
        XCTAssertEqual(savedPath, "docs/plan.md")
        XCTAssertEqual(client.writtenWorkspaceFiles.last?.environmentID, "mac-studio")
        XCTAssertTrue(client.writtenWorkspaceFiles.last?.contents.hasPrefix("  # Release Rollout Plan") == true)

        // Revise & Approve succeed cleanly.
        let revised = await vm.rejectOrReviseProposedPlan(planCard, feedback: "Add rollback step")
        XCTAssertTrue(revised)
        XCTAssertTrue(client.sentMessages.last?.text.contains("Add rollback step") == true)

        let approved = await vm.approveProposedPlan(planCard)
        XCTAssertTrue(approved)
        XCTAssertEqual(vm.composerConfig.interactionMode, .build)
        XCTAssertFalse(vm.hasActionableProposedPlan)
    }

    // MARK: - S2-09: PR #6872 delete_attachment_upload & fleet-draft immediate send

    func testFleetDraftImmediateSendA11yLabelAndAttachmentUploadDeletionOnRemoveAndDiscard() async throws {
        // 1. PR #6872 #6591: fleet machine New Task draft never defers delivery.
        XCTAssertFalse(
            ComposerSendPresentation.deliveryDeferred(
                phase: .connected, queueCount: 0, attachmentUploading: true, isDraft: true, isRemoteMachineTarget: true
            )
        )
        XCTAssertFalse(
            ComposerSendPresentation.deliveryDeferred(
                phase: .offline, queueCount: 0, attachmentUploading: false, isDraft: true, isRemoteMachineTarget: true
            )
        )
        XCTAssertTrue(
            ComposerSendPresentation.deliveryDeferred(
                phase: .offline, queueCount: 0, attachmentUploading: false, isDraft: true, isRemoteMachineTarget: false
            )
        )
        // P1-7: accessibility label reflects deferred Queue vs immediate Send.
        XCTAssertEqual(
            NewTaskDraftPresentation.sendButtonAccessibilityLabel(sendBlockReason: nil, isDeliveryDeferred: true),
            "Queue"
        )
        XCTAssertEqual(
            NewTaskDraftPresentation.sendButtonAccessibilityLabel(sendBlockReason: nil, isDeliveryDeferred: false),
            "Send"
        )

        // 2. PR #6872 #6592: removing & discarding uploaded attachments fires delete_attachment_upload.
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
        let fileURL1 = tempDir.appendingPathComponent("shot1.png")
        let fileURL2 = tempDir.appendingPathComponent("shot2.png")
        try Data("png1".utf8).write(to: fileURL1)
        try Data("png2".utf8).write(to: fileURL2)
        let att1 = ComposerAttachmentItem(
            id: "local-att-1", fileName: "shot1.png", mimeType: "image/png", sizeLabel: "4 B", localURI: fileURL1.absoluteString
        )
        let att2 = ComposerAttachmentItem(
            id: "local-att-2", fileName: "shot2.png", mimeType: "image/png", sizeLabel: "4 B", localURI: fileURL2.absoluteString
        )
        vm.addAttachment(att1)
        vm.addAttachment(att2)

        await waitUntil {
            if case .uploaded = vm.uploadState(for: "local-att-1"),
               case .uploaded = vm.uploadState(for: "local-att-2") { return true }
            return false
        }
        XCTAssertFalse(vm.isDeliveryDeferred)

        // Remove att1 -> deletes att-uploaded-local-att-1.
        vm.removeAttachment(id: "local-att-1")
        await waitUntil { fleetClient.snapshotDeletedUploads().contains(where: { $0.attachmentId == "att-uploaded-local-att-1" }) }

        // Discard remaining draft -> deletes att-uploaded-local-att-2 (P1-7).
        vm.cleanupUploadedAttachmentsOnDiscard()
        await waitUntil { fleetClient.snapshotDeletedUploads().contains(where: { $0.attachmentId == "att-uploaded-local-att-2" }) }

        // Staged ThreadDetail attachment removal deletes registered upload ID.
        let detailVM = ThreadDetailViewModel(threadID: "thr-b17", machineID: "mac-studio", client: fleetClient)
        detailVM.stagedAttachments = [att1]
        detailVM.registerUploadedAttachment(localID: att1.id, transportEnvironmentID: "mac-studio", uploadedAttachmentID: "att-detail-99")
        detailVM.removeStagedAttachment(id: att1.id)
        await waitUntil { fleetClient.snapshotDeletedUploads().contains(where: { $0.attachmentId == "att-detail-99" }) }
    }

    // MARK: - S2-10: Host Queue State, Held Turn Hydration, Outbox Guard, Revert Checkpoint

    func testCheckpointHydratesHostQueueAndHeldTurnAndRefusesLocalOutboxIDs() async throws {
        // 1. Canonical checkpoint extraction (P0-4 & P1-8).
        let checkpointLines: [[String: Any]] = [
            [
                "seq": 10,
                "type": "checkpoint",
                "card": [
                    "queueRevision": 7,
                    "startHold": [
                        "reason": "unowned_turn",
                        "nativeTurnId": "native-turn-42",
                    ],
                ],
                "fold": [
                    "queuedInputs": [
                        ["inputId": "in-1", "text": "First queued", "mode": "followup"],
                        ["inputId": "in-2", "text": "Second queued", "mode": "followup"],
                        ["inputId": "in-3", "text": "Third queued", "mode": "followup"],
                    ],
                ],
            ],
        ]
        let extracted = LiveGoatCoreClientProjections.extractQueueAndHoldState(from: checkpointLines)
        XCTAssertEqual(extracted.queueRevision, 7)
        XCTAssertEqual(extracted.heldNativeTurnID, "native-turn-42")
        XCTAssertEqual(extracted.queuedInputs.map(\.inputID), ["in-1", "in-2", "in-3"])

        let client = Build17ParitySpyClient()
        let detail = ThreadDetailSnapshot(
            summary: makeLoadedDetail(messages: []).summary,
            messages: [],
            activeModelLabel: "Codex",
            outboxEntries: [
                OutboxMessageEntry(id: "outbox-local-1", threadID: "thr-b17", text: "Offline", createdAt: Date(), status: .queued),
            ],
            isStreamingActive: false,
            hostQueuedInputs: extracted.queuedInputs,
            hostQueueRevision: extracted.queueRevision,
            heldNativeTurnID: extracted.heldNativeTurnID
        )
        client.detailSnapshot = detail

        let vm = ThreadDetailViewModel(threadID: "thr-b17", machineID: "mac-studio", client: client)
        await vm.load()
        XCTAssertEqual(vm.queueRevision, 7)
        XCTAssertEqual(vm.heldNativeTurnID, "native-turn-42")
        XCTAssertEqual(vm.hostQueuedInputs.map(\.inputID), ["in-1", "in-2", "in-3"])

        // Local offline `outbox-*` IDs are NEVER sent to host reorder/promote RPCs (P1-8).
        let rejectedPromote = await vm.promoteQueuedMessageToSteer(id: "outbox-local-1")
        XCTAssertFalse(rejectedPromote)
        let rejectedReorder = await vm.reorderQueuedMessages(inputIDs: ["outbox-local-1"])
        XCTAssertFalse(rejectedReorder)
        XCTAssertTrue(client.promotedInputIDs.isEmpty)
        XCTAssertTrue(client.reorderedCalls.isEmpty)

        // 2. Host reorder passes expectedQueueRevision=7 and updates hostQueuedInputs order.
        let movedUp = await vm.moveQueuedMessageUp(id: "in-2")
        XCTAssertTrue(movedUp)
        XCTAssertEqual(client.reorderedCalls.last?.expectedQueueRevision, 7)
        XCTAssertEqual(client.reorderedCalls.last?.inputIDs, ["in-2", "in-1", "in-3"])
        XCTAssertEqual(vm.hostQueuedInputs.map(\.inputID), ["in-2", "in-1", "in-3"])
        XCTAssertEqual(vm.queueRevision, 8)

        // 3. Promote to steer sends real host inputId.
        let promoted = await vm.promoteQueuedMessageToSteer(id: "in-1")
        XCTAssertTrue(promoted)
        XCTAssertEqual(client.promotedInputIDs, ["in-1"])

        // 4. Stop held turn uses hydrated heldNativeTurnID.
        let stopOutcome = await vm.stopHeldTurn(nativeTurnID: vm.heldNativeTurnID ?? "")
        XCTAssertEqual(stopOutcome, .stopping)
        XCTAssertEqual(client.stoppedHeldTurnIDs, ["native-turn-42"])

        // 5. Revert checkpoint failure surfaces inline error inside sheet; success enables Undo.
        vm.isCheckpointRevertSheetPresented = true
        client.failCheckpointRevert = true
        let failedRevert = await vm.revertCheckpoint(turn: 2, restoreFiles: true, undo: false)
        XCTAssertNil(failedRevert)
        XCTAssertEqual(vm.lastCheckpointRevertError, "Checkpoint busy")
        client.failCheckpointRevert = false

        let reverted = await vm.revertCheckpoint(turn: 2, restoreFiles: true, undo: false)
        XCTAssertEqual(reverted?.revertedToTurn, 2)
        XCTAssertTrue(vm.canUndoLastCheckpointRevert)
        XCTAssertNil(vm.lastCheckpointRevertError)

        let undone = await vm.undoLastCheckpointRevert()
        XCTAssertNotNil(undone)
        XCTAssertEqual(client.revertedCalls.last?.undo, true)
    }

    // MARK: - Helpers

    private func waitUntil(maxYields: Int = 500, _ condition: @MainActor () -> Bool) async {
        for _ in 0..<maxYields {
            if condition() { return }
            await Task.yield()
        }
    }

    // MARK: - R2 Regression Tests: Live ThreadCard Overlays, Mid-Run Queue Fold & Card Number Normalization

    func testLiveThreadCardLifecycleParsesStartHoldAndQueueRevisionAndPreservesAcrossMarkRead() {
        let store = LiveThreadListCatalogStore()
        let liveCard: [String: Any] = [
            "id": "thr-live-hold", "status": "queued", "appliedSeq": 42, "queueRevision": 7,
            "startHold": ["reason": "unowned_turn", "nativeTurnId": "turn-live-99"],
        ]
        let parsed = LiveThreadListCatalogStore.parseLifecycleRecord(
            from: liveCard, transportEnvironmentID: "mac-studio", rawThreadID: "thr-live-hold",
            status: .waiting, branch: nil, providerInstanceID: nil, updatedAtMs: 1_700_000_000_000
        )
        XCTAssertEqual(parsed.queueRevision, 7)
        XCTAssertEqual(parsed.heldNativeTurnID, "turn-live-99")
        store.recordLifecycle(parsed, forScopedID: "mac-studio::thr-live-hold")
        store.markLocallyVisited(scopedID: "mac-studio::thr-live-hold", visitedAtMs: 1_700_000_001_000)
        let afterRead = store.lifecycleRecord(forScopedID: "mac-studio::thr-live-hold")
        XCTAssertEqual(afterRead?.queueRevision, 7)
        XCTAssertEqual(afterRead?.heldNativeTurnID, "turn-live-99")
        let fencedParsed = LiveThreadListCatalogStore.parseLifecycleRecord(
            from: ["id": "thr-fenced", "fenced": ["reason": "disconnected"], "startHold": ["reason": "unowned_turn", "nativeTurnId": "turn-ignored"]],
            transportEnvironmentID: "mac-studio", rawThreadID: "thr-fenced", status: .ready, branch: nil, providerInstanceID: nil, updatedAtMs: 0
        )
        XCTAssertNil(fencedParsed.heldNativeTurnID)
    }

    func testExtractQueueAndHoldStateFoldsMidRunInputEventsAfterCheckpoint() {
        let lines: [[String: Any]] = [
            [
                "type": "checkpoint", "seq": 10,
                "fold": [
                    "activeRunId": "run-1", "activeRunInputIds": ["in-0"], "activeRunReachedEngine": true,
                    "queuedInputs": [["inputId": "in-1", "text": "First queued", "mode": "followup"]],
                ],
                "card": ["queueRevision": 2],
            ],
            ["type": "input.accepted", "seq": 11, "inputId": "in-2", "text": "Second queued", "mode": "followup"],
            ["type": "input.accepted", "seq": 12, "inputId": "in-start", "text": "Admitted start", "mode": "followup", "startsRun": true],
            ["type": "input.accepted", "seq": 13, "inputId": "in-cancel", "text": "Will cancel", "mode": "followup"],
            ["type": "input.changed", "seq": 14, "inputId": "in-cancel", "cancelled": true],
            ["type": "input.changed", "seq": 15, "inputId": "in-2", "text": "Edited second", "position": 0],
            ["type": "input.steering", "seq": 16, "inputId": "in-2"],
            ["type": "input.delivered", "seq": 17, "inputId": "in-2", "runId": "run-1", "as": "steer", "outcome": "declined"],
            ["type": "input.changed", "seq": 18, "inputId": "in-start", "startsRun": false],
            ["type": "input.accepted", "seq": 19, "inputId": "in-delivered", "text": "Delivered steer", "mode": "steer"],
            ["type": "input.delivered", "seq": 20, "inputId": "in-delivered", "runId": "run-1", "as": "steer", "outcome": "accepted"],
        ]
        let state = LiveGoatCoreClientProjections.extractQueueAndHoldState(from: lines)
        XCTAssertEqual(state.queueRevision, 2)
        XCTAssertEqual(state.queuedInputs.map(\.inputID), ["in-2", "in-1", "in-start"])
        XCTAssertEqual(state.queuedInputs.first?.text, "Edited second")
        let afterNextRun = LiveGoatCoreClientProjections.extractQueueAndHoldState(
            from: lines + [["type": "run.started", "seq": 21, "runId": "run-2", "inputIds": ["in-2"]]]
        )
        XCTAssertEqual(afterNextRun.queuedInputs.map(\.inputID), ["in-1", "in-start"])
    }

    func testEncodeThreadSecretRequestAnswerNormalizesCardNumber() throws {
        let submission = InboxSecretSubmission(card: [
            "number": "4242 4242-4242 4242", "expiryMonth": "12", "expiryYear": "2030", "cvc": "123", "name": "Ada Lovelace",
        ])
        let encoded = try LiveGoatCoreClient.encodeThreadSecretRequestAnswer(submission: submission, expectedKind: .card)
        XCTAssertEqual(encoded["type"] as? String, "save_card")
        XCTAssertEqual(encoded["number"] as? String, "4242424242424242")
        XCTAssertEqual(encoded["name"] as? String, "Ada Lovelace")
    }

    private func makeLoadedDetail(messages: [ThreadMessageItem], outboxEntries: [OutboxMessageEntry] = []) -> ThreadDetailSnapshot {
        ThreadDetailSnapshot(
            summary: ThreadSummary(
                id: "thr-b17", title: "Build 17 Test Thread", projectName: "goat", machineName: "Mac Studio",
                previewText: "", runState: .idle, unreadCount: 0, isPinned: false, machineID: "mac-studio", projectID: "proj-goat"
            ),
            messages: messages, activeModelLabel: "Codex", outboxEntries: outboxEntries, isStreamingActive: false
        )
    }
}

// MARK: - Thread-Safe Test Spies

private final class Build17ParitySpyClient: GoatCoreClientForwarding, GoatThreadOpsControlClientProtocol, ThreadDetailParityActionsClient, GoatGitAndWorkspaceOpsClientProtocol, @unchecked Sendable {
    private let lock = NSLock()
    let base = PreviewGoatCoreClient()
    var detailSnapshot: ThreadDetailSnapshot?
    var failSecretWithSecretEcho = false
    var failConfigUpdate = false
    var failCheckpointRevert = false

    var threadSecretAnswers: [(threadID: String, requestID: String, submission: InboxSecretSubmission, expectedKind: InboxSecretRequestKind)] = []
    var threadHandoffResponses: [(threadID: String, requestID: String, response: InboxHandoffResponse)] = []
    var completedHandoffIDs: [String] = []
    var dismissedUsageLimitIDs: [String] = []
    var retriedRuns: [(threadID: String, expectedRunID: String?)] = []
    var reorderedCalls: [(threadID: String, inputIDs: [String], expectedQueueRevision: UInt64?)] = []
    var promotedInputIDs: [String] = []
    var stoppedHeldTurnIDs: [String] = []
    var revertedCalls: [(threadID: String, turn: Int?, restoreFiles: Bool, undo: Bool?)] = []
    var writtenWorkspaceFiles: [(environmentID: String?, cwd: String, relativePath: String, contents: String)] = []
    var sentMessages: [(threadID: String, text: String)] = []

    var readyForwardingTarget: (any GoatCoreClientProtocol)? { base }
    func forwardingTarget(operation: String) async throws -> any GoatCoreClientProtocol { base }

    func loadThreadDetail(threadID: String, machineID: String?) async throws -> ThreadDetailSnapshot {
        if let snap = lock.withLock({ detailSnapshot }) { return snap }
        return try await base.loadThreadDetail(threadID: threadID, machineID: machineID)
    }

    func sendMessage(threadID: String, text: String, attachments: [ComposerAttachmentItem], configuration: ComposerConfiguration?) async throws -> ThreadMessageItem {
        let count = lock.withLock { () -> Int in sentMessages.append((threadID, text)); return sentMessages.count }
        return ThreadMessageItem(id: "sent-\(count)", role: .user, authorLabel: "You", body: text, timestampLabel: "Now", isStreaming: false)
    }

    func dispatchMessage(threadID: String, text: String, attachments: [ComposerAttachmentItem], configuration: ComposerConfiguration?, dispatchMode: ComposerDispatchMode) async throws -> ComposerDispatchResult {
        let count = lock.withLock { () -> Int in sentMessages.append((threadID, text)); return sentMessages.count }
        let msg = ThreadMessageItem(id: "dispatched-\(count)", role: .user, authorLabel: "You", body: text, timestampLabel: "Now", isStreaming: false)
        return ComposerDispatchResult(message: msg, runState: .idle)
    }

    func updateComposerConfiguration(threadID: String, configuration: ComposerConfiguration) async throws -> ComposerConfiguration {
        if lock.withLock({ failConfigUpdate }) {
            throw GoatCoreError.rpcFailure(message: "Mode switch refused")
        }
        lock.withLock {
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
        }
        return configuration
    }

    func answerThreadSecretRequest(
        threadID: String,
        requestID: String,
        submission: InboxSecretSubmission,
        expectedKind: InboxSecretRequestKind
    ) async throws {
        if lock.withLock({ failSecretWithSecretEcho }) {
            throw GoatCoreError.rpcFailure(message: "Rejected payload containing \(submission.value ?? "")")
        }
        lock.withLock { threadSecretAnswers.append((threadID, requestID, submission, expectedKind)) }
    }

    func respondThreadHumanHandoff(threadID: String, requestID: String, response: InboxHandoffResponse) async throws {
        lock.withLock { threadHandoffResponses.append((threadID, requestID, response)) }
    }

    func completeHumanHandoff(threadID: String, requestID: String) async throws {
        lock.withLock { completedHandoffIDs.append(requestID) }
    }

    func dismissUsageLimitRecovery(threadID: String, requestID: String) async throws {
        lock.withLock { dismissedUsageLimitIDs.append(requestID) }
    }

    func controlThreadGoal(threadID: String, action: ThreadGoalControlAction) async throws -> ThreadGoalControlResult { ThreadGoalControlResult(goal: nil, cleared: true) }
    func controlThreadPersistence(threadID: String, action: ThreadPersistenceControlAction, expectedRunID: String) async throws -> ThreadPersistenceControlResult { ThreadPersistenceControlResult(threadID: threadID, runID: expectedRunID) }
    func mergeBackThread(threadID: String, targetThreadID: String, runID: String?) async throws -> ThreadMergeBackResult { ThreadMergeBackResult(threadID: threadID, targetThreadID: targetThreadID, runID: runID) }
    func restoreThreadWorkspace(threadID: String, mode: ThreadWorkspaceRestoreMode) async throws -> ThreadWorkspaceRestoreResult { ThreadWorkspaceRestoreResult(threadID: threadID, worktreePath: "/repo", branch: "main", headSHA: "abc", restoredFrom: mode.rawValue, setupScript: "none", startedFrom: nil) }
    func changeThreadWorkspace(threadID: String, strategy: ThreadWorkspaceStrategy, expectedWorktreePath: ThreadWorkspaceExpectation, expectedBranch: ThreadWorkspaceExpectation) async throws -> ThreadWorkspaceChangeResult { ThreadWorkspaceChangeResult(threadID: threadID) }
    func reorderQueuedMessages(threadID: String, inputIDs: [String], expectedQueueRevision: UInt64?) async throws -> ThreadQueueStateSnapshot {
        lock.withLock { reorderedCalls.append((threadID, inputIDs, expectedQueueRevision)) }
        return ThreadQueueStateSnapshot(threadID: threadID, queueRevision: (expectedQueueRevision ?? 0) + 1, held: false, queuedInputs: inputIDs.map { ThreadQueuedInputSummary(inputID: $0, text: $0, mode: "followup") })
    }
    func promoteQueuedToSteer(threadID: String, inputID: String) async throws -> ThreadPromoteToSteerResult {
        lock.withLock { promotedInputIDs.append(inputID) }
        return ThreadPromoteToSteerResult(threadID: threadID, inputID: inputID, accepted: true, queueState: nil)
    }
    func stopHeldTurn(threadID: String, nativeTurnID: String) async throws -> ThreadStopHeldTurnOutcome {
        lock.withLock { stoppedHeldTurnIDs.append(nativeTurnID) }
        return .stopping
    }
    func revertThreadCheckpoint(threadID: String, turn: Int?, restoreFiles: Bool, undo: Bool?) async throws -> ThreadCheckpointRevertResult {
        if lock.withLock({ failCheckpointRevert }) { throw GoatCoreError.rpcFailure(message: "Checkpoint busy") }
        lock.withLock { revertedCalls.append((threadID, turn, restoreFiles, undo)) }
        return ThreadCheckpointRevertResult(threadID: threadID, revertedToTurn: turn, restoredFiles: restoreFiles, restoredCommit: "deadbeef", undoAvailable: undo != true)
    }
    func approveWorktreeScript(threadID: String, expectedRunID: String, expectedDigest: String) async throws -> ThreadApproveWorktreeScriptResult { ThreadApproveWorktreeScriptResult(threadID: threadID, runID: expectedRunID) }
    func resyncThreadItem(environmentID: String?, subID: String, itemID: String) async throws {}
    func retryThread(threadID: String, skipSetup: Bool?, expectedRunID: String?) async throws -> ThreadRetryResult {
        lock.withLock { retriedRuns.append((threadID, expectedRunID)) }
        return ThreadRetryResult(threadID: threadID, runID: expectedRunID, accepted: true)
    }
    func loadVcsCommits(threadID: String, runID: String?) async throws -> LocalGitCommitListSnapshot { LocalGitCommitListSnapshot(threadID: threadID, commits: [], truncated: false) }
    func writeWorkspaceFile(environmentID: String?, cwd: String, threadID: String, relativePath: String, contents: String, expectedVersion: String?, textFormat: WorkspaceFileTextFormat?) async throws -> WorkspaceFileWrittenResult {
        lock.withLock { writtenWorkspaceFiles.append((environmentID, cwd, relativePath, contents)) }
        return WorkspaceFileWrittenResult(relativePath: relativePath, version: "v1")
    }
    func deleteGitBranch(environmentID: String?, cwd: String, branch: String, force: Bool?, threadID: String?) async throws -> GitDeleteBranchOutcome { GitDeleteBranchOutcome(branch: branch, forced: force ?? false, deletedSHA: "abc123") }
    func preparePullRequestThread(environmentID: String?, cwd: String, reference: String, mode: GitPreparePullRequestMode, threadID: String?) async throws -> GitPreparePullRequestThreadOutcome { throw GoatCoreError.coreBindingNotAttached(operation: "preparePullRequestThread") }
    func loadPullRequestDiffFileContents(target: GoatPullRequestTarget, commit: String?, changeType: PullRequestDiffChangeType, oldPath: String, newPath: String) async throws -> PullRequestDiffFileContentsSnapshot { throw GoatCoreError.coreBindingNotAttached(operation: "loadPullRequestDiffFileContents") }
    func refreshVcsUpstream(environmentID: String?, cwd: String, threadID: String?, includePR: Bool?, includeBranchChanges: Bool?) async throws -> ThreadGitStatusSummary { throw GoatCoreError.coreBindingNotAttached(operation: "refreshVcsUpstream") }
    func loadWorkspaceGitStatus(environmentID: String?, cwd: String, threadID: String?) async throws -> WorkspaceGitStatusSnapshot { throw GoatCoreError.coreBindingNotAttached(operation: "loadWorkspaceGitStatus") }
    func searchWorkspaceContents(environmentID: String?, cwd: String, query: String, limit: Int, caseSensitive: Bool, wholeWord: Bool, useRegex: Bool, threadID: String?) async throws -> WorkspaceSearchContentsSnapshot { throw GoatCoreError.coreBindingNotAttached(operation: "searchWorkspaceContents") }
}

private final class Build17FleetSpyClient: GoatCoreClientForwarding, GoatCoreNewTaskFleetClient, @unchecked Sendable {
    private let lock = NSLock()
    let base = PreviewGoatCoreClient()
    private var deletedUploads: [(transportEnvironmentId: String, attachmentId: String)] = []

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

    func snapshotDeletedUploads() -> [(transportEnvironmentId: String, attachmentId: String)] {
        lock.withLock { deletedUploads }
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
        lock.withLock { deletedUploads.append((transportEnvironmentId, attachmentId)) }
    }

    func startFleetThread(_ request: NewTaskFleetStartRequest) async throws -> GoatThreadRef {
        GoatThreadRef(environmentId: request.environmentId, threadId: request.threadId)
    }
}
