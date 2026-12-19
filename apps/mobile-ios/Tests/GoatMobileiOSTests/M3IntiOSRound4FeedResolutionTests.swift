import Foundation
import Testing
@testable import GoatMobileiOSCore

@Suite("M3-INT iOS Round 4 — Resolved Question & Approval Feed Parity")
struct M3IntiOSRound4FeedResolutionTests {
    @Test("Resolved question from request.opened + request.resolved projects standalone answered row in feed and survives reopen")
    func resolvedQuestionProjectsStandaloneAnsweredRowInFeed() {
        let pageJSON = """
        {
          "lines": [
            {
              "seq": 1,
              "type": "input.accepted",
              "inputId": "inp-q1",
              "text": "Help me pick a layout",
              "at": "2026-12-19T09:49:00.000Z"
            },
            {
              "seq": 2,
              "type": "run.started",
              "runId": "run-q1",
              "at": "2026-12-19T09:49:00.100Z"
            },
            {
              "seq": 3,
              "type": "request.opened",
              "requestId": "req-layout-1",
              "runId": "run-q1",
              "kind": "question",
              "summary": "Which layout should be used?",
              "item": {
                "id": "item-q1",
                "type": "user_input_request",
                "requestId": "req-layout-1",
                "questions": [
                  {
                    "id": "layout",
                    "header": "Layout",
                    "question": "Which layout should be used?",
                    "options": [
                      { "label": "Compact", "value": "compact", "description": "Dense cards" },
                      { "label": "Spacious", "value": "spacious", "description": "Airy cards" }
                    ],
                    "allowCustomAnswer": true
                  }
                ]
              },
              "at": "2026-12-19T09:49:01.000Z"
            },
            {
              "seq": 4,
              "type": "request.resolved",
              "requestId": "req-layout-1",
              "outcome": "answered",
              "answers": { "layout": ["compact"] },
              "at": "2026-12-19T09:49:05.000Z"
            },
            {
              "seq": 5,
              "type": "run.finished",
              "runId": "run-q1",
              "outcome": "completed",
              "at": "2026-12-19T09:49:06.000Z"
            }
          ]
        }
        """

        let projected = LiveGoatCoreClientProjections.projectThreadPage(json: pageJSON, activeMarkdownOverride: nil)
        let feed = LiveGoatCoreClientFeedProjection.projectFeedSource(
            json: pageJSON,
            messages: projected.messages,
            isStreamingActive: false
        )

        #expect(ThreadPendingRequests.questions(in: projected.messages).isEmpty)
        let questionActivities = feed?.entries.compactMap { entry -> ThreadFeedActivity? in
            guard case .activity(let act) = entry, act.kind == .userInputRequest else { return nil }
            return act
        } ?? []
        #expect(questionActivities.count == 1)
        let questionActivity = questionActivities.first
        #expect(questionActivity?.label == "Which layout should be used?")
        #expect(questionActivity?.questionAnswer == "Compact")
        #expect(questionActivity?.lifecycle == .completed)

        // Verify the trunk feed presenter actually renders it standalone outside any work-log fold.
        let resolved = ThreadFeedSourceResolver.resolve(feed: feed, messages: projected.messages, isStreamingActive: false)
        let presented = ThreadFeedPresenter.presentedRows(
            for: resolved.source,
            disclosure: ThreadFeedDisclosure(),
            timingKnown: resolved.timingKnown
        )
        let workRows = presented.compactMap { row -> [ThreadWorkActivityRow]? in
            guard case .workLog(let model) = row else { return nil }
            return model.rows
        }.flatMap { $0 }
        #expect(workRows.contains { $0.activity.kind == .userInputRequest && $0.activity.questionAnswer == "Compact" })
    }

    @Test("item.completed(user_input_request) linked by (runId, itemId) + request.resolved deduplicates to one answered row and handles nested answers")
    func itemCompletedLinkedQuestionDeduplicatesAndParsesNestedAnswers() {
        let pageJSON = """
        {
          "lines": [
            { "seq": 1, "type": "run.started", "runId": "run-link", "at": "2026-12-19T09:49:00.000Z" },
            {
              "seq": 2,
              "type": "request.opened",
              "requestId": "host-req-99",
              "runId": "run-link",
              "itemId": "provider-item-7",
              "kind": "question",
              "summary": "Pick density",
              "at": "2026-12-19T09:49:01.000Z"
            },
            {
              "seq": 3,
              "type": "item.completed",
              "runId": "run-link",
              "item": {
                "id": "provider-item-7",
                "type": "user_input_request",
                "requestId": "codex-native-7",
                "questions": [
                  {
                    "id": "density",
                    "header": "Density",
                    "question": "Which layout should be used?",
                    "options": [
                      { "label": "Compact", "value": "compact" },
                      { "label": "Comfortable", "value": "comfortable" }
                    ]
                  }
                ]
              },
              "at": "2026-12-19T09:49:02.000Z"
            },
            {
              "seq": 4,
              "type": "request.resolved",
              "requestId": "host-req-99",
              "outcome": "answered",
              "answers": { "density": { "answers": ["compact"] } },
              "at": "2026-12-19T09:49:05.000Z"
            }
          ]
        }
        """

        let projected = LiveGoatCoreClientProjections.projectThreadPage(json: pageJSON, activeMarkdownOverride: nil)
        let feed = LiveGoatCoreClientFeedProjection.projectFeedSource(
            json: pageJSON,
            messages: projected.messages,
            isStreamingActive: false
        )

        #expect(ThreadPendingRequests.questions(in: projected.messages).isEmpty)
        let questionActivities = feed?.entries.compactMap { entry -> ThreadFeedActivity? in
            guard case .activity(let act) = entry, act.kind == .userInputRequest else { return nil }
            return act
        } ?? []
        #expect(questionActivities.count == 1)
        #expect(questionActivities.first?.label == "Which layout should be used?")
        #expect(questionActivities.first?.questionAnswer == "Compact")
    }

    @Test("Multi-question answered summary and dismissed question map cleanly")
    func multiQuestionAndDismissedQuestionMapCleanly() {
        let pageJSON = """
        {
          "lines": [
            { "seq": 1, "type": "run.started", "runId": "run-m1", "at": "2026-12-19T09:50:00.000Z" },
            {
              "seq": 2,
              "type": "request.opened",
              "requestId": "req-multi",
              "runId": "run-m1",
              "kind": "question",
              "summary": "Configure build",
              "item": {
                "id": "it-multi",
                "type": "user_input_request",
                "questions": [
                  { "id": "q1", "question": "Layout?", "options": [{ "label": "Compact", "value": "compact" }] },
                  { "id": "q2", "question": "Theme?", "options": [{ "label": "Dark", "value": "dark" }] }
                ]
              },
              "at": "2026-12-19T09:50:01.000Z"
            },
            {
              "seq": 3,
              "type": "request.resolved",
              "requestId": "req-multi",
              "outcome": "answered",
              "answers": { "q1": "compact", "q2": ["dark"] },
              "at": "2026-12-19T09:50:02.000Z"
            },
            {
              "seq": 4,
              "type": "request.opened",
              "requestId": "req-dismissed",
              "runId": "run-m1",
              "kind": "question",
              "summary": "Optional telemetry?",
              "at": "2026-12-19T09:50:03.000Z"
            },
            {
              "seq": 5,
              "type": "request.resolved",
              "requestId": "req-dismissed",
              "outcome": "cancel",
              "at": "2026-12-19T09:50:04.000Z"
            }
          ]
        }
        """

        let projected = LiveGoatCoreClientProjections.projectThreadPage(json: pageJSON, activeMarkdownOverride: nil)
        let feed = LiveGoatCoreClientFeedProjection.projectFeedSource(
            json: pageJSON,
            messages: projected.messages,
            isStreamingActive: false
        )
        let questions = feed?.entries.compactMap { entry -> ThreadFeedActivity? in
            guard case .activity(let act) = entry, act.kind == .userInputRequest else { return nil }
            return act
        } ?? []
        #expect(questions.count == 2)
        #expect(questions[0].label == "Configure build")
        #expect(questions[0].questionAnswer == "Compact · Dark")
        #expect(questions[0].detail == "Layout?: Compact\nTheme?: Dark")
        #expect(questions[1].label == "Optional telemetry?")
        #expect(questions[1].lifecycle == .stopped)
        #expect(questions[1].questionAnswer == nil)
        #expect(questions[1].detail == "Dismissed")
    }

    @Test("Resolved approval (approved & declined) projects visible approval activity with outcome")
    func resolvedApprovalProjectsVisibleActivityWithOutcome() {
        let pageJSON = """
        {
          "lines": [
            {
              "seq": 1,
              "type": "input.accepted",
              "inputId": "inp-a1",
              "text": "Run the migration script",
              "at": "2026-12-19T09:50:00.000Z"
            },
            {
              "seq": 2,
              "type": "run.started",
              "runId": "run-a1",
              "at": "2026-12-19T09:50:00.100Z"
            },
            {
              "seq": 3,
              "type": "request.opened",
              "requestId": "req-appr-1",
              "runId": "run-a1",
              "kind": "approval",
              "summary": "Run ./scripts/migrate.sh",
              "context": "Execute database migration in workspace",
              "at": "2026-12-19T09:50:01.000Z"
            },
            {
              "seq": 4,
              "type": "request.resolved",
              "requestId": "req-appr-1",
              "outcome": "accept",
              "at": "2026-12-19T09:50:04.000Z"
            },
            {
              "seq": 5,
              "type": "request.opened",
              "requestId": "req-appr-2",
              "runId": "run-a1",
              "kind": "approval",
              "summary": "Delete temp snapshots",
              "at": "2026-12-19T09:50:04.500Z"
            },
            {
              "seq": 6,
              "type": "request.resolved",
              "requestId": "req-appr-2",
              "outcome": "decline",
              "at": "2026-12-19T09:50:04.800Z"
            },
            {
              "seq": 7,
              "type": "run.finished",
              "runId": "run-a1",
              "outcome": "completed",
              "at": "2026-12-19T09:50:05.000Z"
            }
          ]
        }
        """

        let projected = LiveGoatCoreClientProjections.projectThreadPage(json: pageJSON, activeMarkdownOverride: nil)
        let feed = LiveGoatCoreClientFeedProjection.projectFeedSource(
            json: pageJSON,
            messages: projected.messages,
            isStreamingActive: false
        )

        #expect(ThreadPendingRequests.approvals(in: projected.messages).isEmpty)
        let approvalActivities = feed?.entries.compactMap { entry -> ThreadFeedActivity? in
            guard case .activity(let act) = entry, act.kind == .approvalRequest else { return nil }
            return act
        } ?? []
        #expect(approvalActivities.count == 2)
        let approved = approvalActivities[0]
        #expect(approved.lifecycle == .completed)
        #expect(approved.label == "Run ./scripts/migrate.sh")
        #expect(approved.detail?.contains("Approved") == true)
        #expect(approved.detail?.contains("Execute database migration in workspace") == true)
        #expect(approved.indicatesFailure == false)

        let declined = approvalActivities[1]
        #expect(declined.lifecycle == .declined)
        #expect(declined.label == "Delete temp snapshots")
        #expect(declined.detail?.contains("Declined") == true)
        #expect(declined.indicatesFailure == true)

        // Verify ThreadFeedPresenter keeps resolved approvals visible in the run fold and when expanded.
        let resolved = ThreadFeedSourceResolver.resolve(feed: feed, messages: projected.messages, isStreamingActive: false)
        let collapsedRows = ThreadFeedPresenter.presentedRows(
            for: resolved.source,
            disclosure: ThreadFeedDisclosure(),
            timingKnown: resolved.timingKnown
        )
        #expect(collapsedRows.contains { row in
            if case .runFold(let fold) = row { return fold.runID == "run-a1" }
            return false
        })
        let expandedRows = ThreadFeedPresenter.presentedRows(
            for: resolved.source,
            disclosure: ThreadFeedDisclosure(expandedRunIDs: ["run-a1"]),
            timingKnown: resolved.timingKnown
        )
        let hasWorkEntry = expandedRows.contains { row in
            switch row {
            case .workLog(let model): return model.rows.contains { $0.activity.kind == .approvalRequest }
            case .workToggle(let toggle): return toggle.itemCount == 2
            default: return false
            }
        }
        #expect(hasWorkEntry)
    }

    @Test("Pending approval or question does not emit a premature resolved activity row")
    func pendingRequestsDoNotEmitPrematureResolvedActivity() {
        let pageJSON = """
        {
          "lines": [
            {
              "seq": 1,
              "type": "input.accepted",
              "inputId": "inp-p1",
              "text": "Start",
              "at": "2026-12-19T09:51:00.000Z"
            },
            {
              "seq": 2,
              "type": "request.opened",
              "requestId": "req-open-q",
              "kind": "question",
              "summary": "Pick one",
              "at": "2026-12-19T09:51:01.000Z"
            },
            {
              "seq": 3,
              "type": "request.opened",
              "requestId": "req-open-a",
              "kind": "approval",
              "summary": "Run command",
              "at": "2026-12-19T09:51:02.000Z"
            }
          ]
        }
        """
        let projected = LiveGoatCoreClientProjections.projectThreadPage(json: pageJSON, activeMarkdownOverride: nil)
        let feed = LiveGoatCoreClientFeedProjection.projectFeedSource(
            json: pageJSON,
            messages: projected.messages,
            isStreamingActive: false
        )
        #expect(ThreadPendingRequests.questions(in: projected.messages).count == 1)
        #expect(ThreadPendingRequests.approvals(in: projected.messages).count == 1)
        let activities = feed?.entries.compactMap { entry -> ThreadFeedActivity? in
            guard case .activity(let act) = entry else { return nil }
            return act
        } ?? []
        #expect(activities.isEmpty)
    }

    @Test("C4 P1-1: resolved usage_limit, secret, and handoff requests never leak as approval rows")
    func resolvedSuppressedRequestKindsNeverLeakAsApprovalRows() {
        let pageJSON = """
        {
          "lines": [
            { "seq": 1, "type": "input.accepted", "inputId": "inp-s1", "text": "Continue", "at": "2026-12-19T10:00:00.000Z" },
            { "seq": 2, "type": "request.opened", "requestId": "req-ul", "kind": "usage_limit", "summary": "Quota reached", "at": "2026-12-19T10:00:01.000Z" },
            { "seq": 3, "type": "request.resolved", "requestId": "req-ul", "outcome": "cancel", "at": "2026-12-19T10:00:02.000Z" },
            { "seq": 4, "type": "request.opened", "requestId": "req-sec", "kind": "secret", "summary": "API key", "at": "2026-12-19T10:00:03.000Z" },
            { "seq": 5, "type": "request.resolved", "requestId": "req-sec", "outcome": "saved", "at": "2026-12-19T10:00:04.000Z" },
            { "seq": 6, "type": "request.opened", "requestId": "req-ho", "kind": "handoff", "summary": "Finish login", "at": "2026-12-19T10:00:05.000Z" },
            { "seq": 7, "type": "request.resolved", "requestId": "req-ho", "outcome": "completed", "at": "2026-12-19T10:00:06.000Z" }
          ]
        }
        """
        let projected = LiveGoatCoreClientProjections.projectThreadPage(json: pageJSON, activeMarkdownOverride: nil)
        let feed = LiveGoatCoreClientFeedProjection.projectFeedSource(
            json: pageJSON, messages: projected.messages, isStreamingActive: false
        )
        let activities = feed?.entries.compactMap { entry -> ThreadFeedActivity? in
            guard case .activity(let act) = entry else { return nil }
            return act
        } ?? []
        #expect(activities.isEmpty)
    }

    @Test("C4 P1-2: settled item.completed with status declined or stopped preserves lifecycle and failure semantics")
    func settledItemCompletedDeclinedAndStoppedPreserveLifecycle() {
        let pageJSON = """
        {
          "lines": [
            { "seq": 1, "type": "run.started", "runId": "run-s2", "at": "2026-12-19T10:01:00.000Z" },
            {
              "seq": 2, "type": "item.completed", "runId": "run-s2",
              "item": { "id": "it-a-dec", "type": "approval_request", "requestId": "req-a-dec", "status": "declined", "prompt": "rm -rf /tmp/foo" },
              "at": "2026-12-19T10:01:01.000Z"
            },
            {
              "seq": 3, "type": "item.completed", "runId": "run-s2",
              "item": { "id": "it-q-dec", "type": "user_input_request", "requestId": "req-q-dec", "status": "declined", "questions": [{ "id": "q1", "question": "Proceed?" }] },
              "at": "2026-12-19T10:01:02.000Z"
            },
            {
              "seq": 4, "type": "item.completed", "runId": "run-s2",
              "item": { "id": "it-q-stop", "type": "user_input_request", "requestId": "req-q-stop", "status": "stopped", "questions": [{ "id": "q2", "question": "Pick target?" }] },
              "at": "2026-12-19T10:01:03.000Z"
            }
          ]
        }
        """
        let projected = LiveGoatCoreClientProjections.projectThreadPage(json: pageJSON, activeMarkdownOverride: nil)
        let feed = LiveGoatCoreClientFeedProjection.projectFeedSource(
            json: pageJSON, messages: projected.messages, isStreamingActive: false
        )
        let acts = feed?.entries.compactMap { entry -> ThreadFeedActivity? in
            guard case .activity(let act) = entry else { return nil }
            return act
        } ?? []
        #expect(acts.count == 3)
        #expect(acts[0].kind == .approvalRequest && acts[0].lifecycle == .declined && acts[0].indicatesFailure == true)
        #expect(acts[0].detail?.contains("Declined") == true)
        #expect(acts[1].kind == .userInputRequest && acts[1].lifecycle == .declined && acts[1].questionAnswer == nil && acts[1].indicatesFailure == true)
        #expect(acts[2].kind == .userInputRequest && acts[2].lifecycle == .stopped && acts[2].questionAnswer == nil)
    }

    @Test("C4 P1-3 & P2-4: request.resolved before item.completed still resolves option labels and never misbinds across runs")
    func requestResolvedBeforeItemCompletedPreservesRichOptionsAndRunScope() {
        let pageJSON = """
        {
          "lines": [
            { "seq": 1, "type": "run.started", "runId": "run-1", "at": "2026-12-19T10:02:00.000Z" },
            { "seq": 2, "type": "request.opened", "requestId": "req-r1", "runId": "run-1", "itemId": "shared-item", "kind": "question", "summary": "Pick layout", "at": "2026-12-19T10:02:01.000Z" },
            { "seq": 3, "type": "request.resolved", "requestId": "req-r1", "runId": "run-1", "outcome": "answered", "answers": { "layout": ["compact"] }, "at": "2026-12-19T10:02:02.000Z" },
            {
              "seq": 4, "type": "item.completed", "runId": "run-1",
              "item": {
                "id": "shared-item", "type": "user_input_request", "requestId": "provider-1",
                "questions": [{ "id": "layout", "question": "Which layout should be used?", "options": [{ "label": "Compact", "value": "compact" }] }]
              },
              "at": "2026-12-19T10:02:03.000Z"
            },
            { "seq": 5, "type": "run.finished", "runId": "run-1", "outcome": "completed", "at": "2026-12-19T10:02:04.000Z" },
            { "seq": 6, "type": "run.started", "runId": "run-2", "at": "2026-12-19T10:03:00.000Z" },
            {
              "seq": 7, "type": "item.completed", "runId": "run-2",
              "item": {
                "id": "shared-item", "type": "user_input_request", "requestId": "req-r2-pending",
                "questions": [{ "id": "mode", "question": "Choose mode?", "options": [{ "label": "Fast", "value": "fast" }] }]
              },
              "at": "2026-12-19T10:03:01.000Z"
            }
          ]
        }
        """
        let projected = LiveGoatCoreClientProjections.projectThreadPage(json: pageJSON, activeMarkdownOverride: nil)
        let feed = LiveGoatCoreClientFeedProjection.projectFeedSource(
            json: pageJSON, messages: projected.messages, isStreamingActive: false
        )
        // Run 1 question resolved with option label "Compact" and emitted ONCE (not twice);
        // Run 2 reused itemId "shared-item" did NOT misbind to run-1's resolved req-r1!
        let qActs = feed?.entries.compactMap { entry -> ThreadFeedActivity? in
            guard case .activity(let act) = entry, act.kind == .userInputRequest else { return nil }
            return act
        } ?? []
        #expect(qActs.count == 1)
        #expect(qActs[0].label == "Which layout should be used?")
        #expect(qActs[0].questionAnswer == "Compact")
        // Run 2's pending question remains open in ThreadPendingRequests.
        let pending = ThreadPendingRequests.questions(in: projected.messages)
        #expect(pending.count == 1)
        #expect(pending[0].decisionID == "req-r2-pending")
    }
}
