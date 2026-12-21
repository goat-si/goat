import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Red-first & C-Gate R2 regression suite for iOS Build 17 Automation & Agent Fold parity
/// (`apps/mobile/src/features/threads/thread-feed/ThreadAutomationMessageRow.tsx`,
/// `renderMessageEntry.tsx`, `InternalSystemMessageRow.tsx`, `packages/client-runtime/src/userMessage.ts`).
final class Build17AutomationFoldTests: XCTestCase {
    private static let threadID = "thr_b17_auto"

    // MARK: - 1. Wire Projection: Automation, ScheduledTaskId, Legacy Fallback, Agent, Human

    func testAutomationWireEntryProjectsAttributionAndScheduledTaskIdWithoutSystemDowngrade() throws {
        let prompt = """
        [Hourly Watchdog Tick — $cxc-loop Neon x Neon Watchdog]
        Check open lanes, verify board events, and report stalled workers.
        """
        let pageJSON = """
        {
          "type": "page",
          "threadId": "\(Self.threadID)",
          "hasMore": false,
          "lines": [
            {
              "v": 1, "seq": 1, "at": "2026-12-21T08:00:00Z",
              "type": "input.accepted", "inputId": "in-auto-1", "id": "evt-auto-1",
              "from": { "kind": "system" },
              "createdBy": "automation",
              "scheduledTaskId": "sched_hourly_wd",
              "text": \(Self.jsonString(prompt))
            },
            {
              "v": 1, "seq": 2, "at": "2026-12-21T08:00:01Z",
              "type": "item.completed", "runId": "run-auto-1",
              "item": {
                "id": "in-auto-1",
                "messageId": "in-auto-1",
                "type": "user_message",
                "text": \(Self.jsonString(prompt))
              }
            }
          ]
        }
        """

        let projected = LiveGoatCoreClientProjections.projectThreadPage(
            json: pageJSON,
            activeMarkdownOverride: nil
        )
        XCTAssertEqual(projected.messages.count, 1)
        let msg = try XCTUnwrap(projected.messages.first)
        XCTAssertEqual(msg.id, "in-auto-1")
        XCTAssertEqual(msg.role, .user, "Automation prompt must NOT be downgraded to bare .system")
        XCTAssertEqual(msg.inputAttribution, .automation)
        XCTAssertEqual(msg.scheduledTaskId, "sched_hourly_wd")

        // Distinct `inputId` vs `id` must both be indexed in `collectInputAttributions`.
        let attributions = LiveGoatCoreClientProjections.collectInputAttributions(from: [[
            "type": "input.accepted",
            "inputId": "in-auto-1",
            "id": "evt-auto-1",
            "createdBy": "automation",
            "scheduledTaskId": "sched_hourly_wd",
            "text": prompt,
        ]])
        XCTAssertEqual(attributions["in-auto-1"]?.attribution, .automation)
        XCTAssertEqual(attributions["evt-auto-1"]?.attribution, .automation)
        XCTAssertEqual(attributions["evt-auto-1"]?.scheduledTaskId, "sched_hourly_wd")

        // Feed projection must preserve identical attribution & scheduledTaskId even without messagesByID hit.
        let feedOnly = try XCTUnwrap(
            LiveGoatCoreClientFeedProjection.projectFeedSource(
                json: pageJSON,
                messages: [],
                isStreamingActive: false
            )
        )
        let feedMsg = try XCTUnwrap(feedOnly.entries.compactMap { entry -> ThreadMessageItem? in
            if case .message(let m) = entry { return m.item }
            return nil
        }.first)
        XCTAssertEqual(feedMsg.role, .user)
        XCTAssertEqual(feedMsg.inputAttribution, .automation)
        XCTAssertEqual(feedMsg.scheduledTaskId, "sched_hourly_wd")
    }

    func testScheduledTaskIdWithoutAutomationCreatedByStillProjectsAsAutomation() throws {
        let pageJSON = """
        {
          "type": "page",
          "threadId": "\(Self.threadID)",
          "hasMore": false,
          "lines": [
            {
              "v": 1, "seq": 10, "at": "2026-12-21T09:00:00Z",
              "type": "input.accepted", "inputId": "in-sched-only",
              "from": { "kind": "system" },
              "createdBy": "agent",
              "scheduledTaskId": "sched_daily_digest",
              "text": "Summarize overnight CI runs"
            }
          ]
        }
        """
        let projected = LiveGoatCoreClientProjections.projectThreadPage(
            json: pageJSON,
            activeMarkdownOverride: nil
        )
        let msg = try XCTUnwrap(projected.messages.first)
        XCTAssertEqual(msg.role, .user)
        XCTAssertEqual(msg.inputAttribution, .automation)
        XCTAssertEqual(msg.scheduledTaskId, "sched_daily_digest")
    }

    func testLegacyReplayedHourlyWatchdogTickAndScheduledPrefixProjectAsAutomation() throws {
        let hourlyPrompt = "[Hourly Watchdog Tick — $cxc-loop Neon x Neon]\nInspect all active lanes."
        let legacyPrefixedPrompt = "[Triggered by schedule task: Morning Brief]\n\nReview overnight PRs and builds."
        let pageJSON = """
        {
          "type": "page",
          "threadId": "\(Self.threadID)",
          "hasMore": false,
          "lines": [
            {
              "v": 1, "seq": 1, "at": "2026-12-21T08:00:00Z",
              "type": "input.accepted", "inputId": "in-legacy-wd",
              "from": { "kind": "system" },
              "createdBy": "system",
              "text": \(Self.jsonString(hourlyPrompt))
            },
            {
              "v": 1, "seq": 2, "at": "2026-12-21T09:00:00Z",
              "type": "item.completed", "runId": "run-legacy-2",
              "item": {
                "id": "scheduled-task-message:sched_morning:1766307600:scheduled",
                "messageId": "scheduled-task-message:sched_morning:1766307600:scheduled",
                "type": "user_message",
                "createdBy": "agent",
                "text": \(Self.jsonString(legacyPrefixedPrompt))
              }
            }
          ]
        }
        """

        let projected = LiveGoatCoreClientProjections.projectThreadPage(
            json: pageJSON,
            activeMarkdownOverride: nil
        )
        XCTAssertEqual(projected.messages.count, 2)

        let hourly = projected.messages[0]
        XCTAssertEqual(hourly.role, .user)
        XCTAssertEqual(hourly.inputAttribution, .automation)
        XCTAssertNil(hourly.scheduledTaskId)

        let legacy = projected.messages[1]
        XCTAssertEqual(legacy.role, .user)
        XCTAssertEqual(legacy.inputAttribution, .automation)
        XCTAssertEqual(legacy.scheduledTaskId, "sched_morning")
    }

    func testAgentMcpChildAndSenderThreadWireProjectionRoutesToLeftAlignedCrossThreadDelivery() throws {
        let pageJSON = """
        {
          "type": "page",
          "threadId": "\(Self.threadID)",
          "hasMore": false,
          "lines": [
            {
              "v": 1, "seq": 1, "at": "2026-12-21T09:00:00Z",
              "type": "input.accepted", "inputId": "in-agent-plain",
              "from": { "kind": "system" }, "createdBy": "agent",
              "text": "Verify Build 17 crash logs on macbookpro2."
            },
            {
              "v": 1, "seq": 2, "at": "2026-12-21T09:00:01Z",
              "type": "item.completed", "runId": "run-a1",
              "item": { "id": "in-agent-plain", "messageId": "in-agent-plain", "type": "user_message", "text": "Verify Build 17 crash logs on macbookpro2." }
            },
            {
              "v": 1, "seq": 3, "at": "2026-12-21T09:01:00Z",
              "type": "input.accepted", "inputId": "in-mcp",
              "from": { "kind": "system" }, "creationSource": "mcp",
              "text": "Ping via MCP tool"
            },
            {
              "v": 1, "seq": 4, "at": "2026-12-21T09:02:00Z",
              "type": "input.accepted", "inputId": "in-child",
              "from": { "kind": "child", "threadId": "thr_child_9" },
              "text": "Child worker follow-up"
            },
            {
              "v": 1, "seq": 5, "at": "2026-12-21T09:03:00Z",
              "type": "input.accepted", "inputId": "in-sender",
              "from": { "kind": "system" }, "senderThreadId": "thr_parent_4",
              "text": "Coordinator status request"
            }
          ]
        }
        """

        let projected = LiveGoatCoreClientProjections.projectThreadPage(json: pageJSON, activeMarkdownOverride: nil)
        XCTAssertEqual(projected.messages.count, 4)
        for msg in projected.messages {
            XCTAssertEqual(msg.role, .system)
            XCTAssertEqual(msg.inputAttribution, .agent)
            XCTAssertNil(ThreadAutomationMessageClassifier.classifyAutomation(message: msg))
            let delivery = try XCTUnwrap(ThreadAutomationMessageClassifier.classifyAgentDelivery(message: msg))
            XCTAssertEqual(delivery.kind, .crossThread)
            XCTAssertEqual(ThreadAutomationMessageClassifier.foldedRowKey(for: msg), "internal:\(msg.id)")
        }
    }

    // MARK: - 2. Summary Extraction, Runtime Notes, Cached Task Title & Defensive Routing

    func testSummaryExtractsFirstLinePrefersTaskTitleAndStripsLeadingRuntimeNotes() throws {
        let hourlyPrompt = """
        [Hourly Watchdog Tick — $cxc-loop Neon x Neon Watchdog]
        Step 1: check board events
        Step 2: verify CI status
        """
        let msg = ThreadMessageItem(
            id: "auto-1",
            role: .user,
            authorLabel: "Automation",
            body: hourlyPrompt,
            timestampLabel: "",
            isStreaming: false,
            inputAttribution: .automation,
            scheduledTaskId: "sched_1"
        )

        let withoutTitle = try XCTUnwrap(ThreadAutomationMessageClassifier.classifyAutomation(message: msg))
        XCTAssertEqual(withoutTitle.kind, .automation)
        XCTAssertEqual(withoutTitle.summary, "[Hourly Watchdog Tick — $cxc-loop Neon x Neon Watchdog]")
        XCTAssertEqual(withoutTitle.scheduledTaskId, "sched_1")
        XCTAssertTrue(withoutTitle.body.contains("Step 1: check board events"))
        XCTAssertEqual(ThreadAutomationMessageClassifier.foldedRowKey(for: msg), "automation:auto-1")

        let withTitle = try XCTUnwrap(
            ThreadAutomationMessageClassifier.classifyAutomation(message: msg, taskTitle: "Hourly Watchdog")
        )
        XCTAssertEqual(withTitle.summary, "Hourly Watchdog")

        // Cached RustSettingsSuiteStore lookup resolves scheduled task title without network I/O.
        let store = RustSettingsSuiteStore()
        _ = try store.hydrateSectionJSON(
            environmentID: "env_test_auto",
            section: .scheduledTasks,
            payloadJSON: #"{"scheduledTasks":[{"scheduledTaskId":"sched_1","title":"Cached Hourly Watchdog"}]}"#
        )
        XCTAssertEqual(
            ThreadAutomationMessageClassifier.cachedScheduledTaskTitle(
                taskID: "sched_1",
                environmentID: "env_test_auto",
                store: store
            ),
            "Cached Hourly Watchdog"
        )

        // Leading `[GOAT runtime note: ...]` before `[Triggered by schedule task: Nightly]\n\nRun QA`
        // must strip both runtime note and legacy prefix cleanly.
        let runtimeNoteLegacyMsg = ThreadMessageItem(
            id: "scheduled-task-message:sched_2:1766307600:manual",
            role: .user,
            authorLabel: "Automation",
            body: "[GOAT runtime note: resumed]\n[Triggered by schedule task: Nightly QA]\n\nRun regression tests.",
            timestampLabel: "",
            isStreaming: false,
            inputAttribution: .automation,
            scheduledTaskId: "sched_2"
        )
        let legacyPresented = try XCTUnwrap(ThreadAutomationMessageClassifier.classifyAutomation(message: runtimeNoteLegacyMsg))
        XCTAssertEqual(legacyPresented.summary, "Nightly QA")
        XCTAssertEqual(legacyPresented.body, "Run regression tests.")

        // Defensive routing: an explicit `.user` automation prompt quoting PR watch or board wake text
        // must still classify as automation instead of falling through to an unfolded user bubble.
        let quotedWakeAutomation = ThreadMessageItem(
            id: "auto-quoted-wake",
            role: .user,
            authorLabel: "Automation",
            body: "[board wake] Board brd_1 has event evt_1. Read it with board.read.",
            timestampLabel: "",
            isStreaming: false,
            inputAttribution: .automation,
            scheduledTaskId: "sched_board"
        )
        XCTAssertNotNil(ThreadAutomationMessageClassifier.classifyAutomation(message: quotedWakeAutomation))
    }

    // MARK: - 3. Dedicated Delivery Cards Keep Routing Intact (No Regressions)

    func testDedicatedCardsAndHumanMessagesAreNotHijackedByAutomationOrAgentDelivery() throws {
        let remoteReportsMsg = ThreadMessageItem(
            id: "m-rr",
            role: .system,
            authorLabel: "System",
            body: "<remote_reports>\nReport 1 from thread \"thr_1\" on \"mac\" [\"ok\"]: completed\n> Done\n</remote_reports>",
            timestampLabel: "",
            isStreaming: false,
            inputAttribution: .agent
        )
        XCTAssertNotNil(ThreadRemoteReportsParser.parse(remoteReportsMsg.body))
        XCTAssertNil(ThreadAutomationMessageClassifier.classifyAutomation(message: remoteReportsMsg))
        XCTAssertNil(ThreadAutomationMessageClassifier.classifyAgentDelivery(message: remoteReportsMsg))
        XCTAssertNil(ThreadAutomationMessageClassifier.foldedRowKey(for: remoteReportsMsg))

        let prWatchMsg = ThreadMessageItem(
            id: "m-pr",
            role: .system,
            authorLabel: "System",
            body: "Pull request #6937 (https://github.com/goat-si/goat/pull/6937) was merged, so GOAT stopped watching it.",
            timestampLabel: "",
            isStreaming: false
        )
        XCTAssertNotNil(ThreadPrWatchParser.parse(prWatchMsg.body))
        XCTAssertNil(ThreadAutomationMessageClassifier.classifyAutomation(message: prWatchMsg))
        XCTAssertNil(ThreadAutomationMessageClassifier.classifyAgentDelivery(message: prWatchMsg))
        XCTAssertNil(ThreadAutomationMessageClassifier.foldedRowKey(for: prWatchMsg))

        let boardWakeMsg = ThreadMessageItem(
            id: "m-bw",
            role: .system,
            authorLabel: "System",
            body: "[board wake] Board brd_thr_1 has event evt_1. Read it with board.read.",
            timestampLabel: "",
            isStreaming: false
        )
        XCTAssertNotNil(ThreadBoardWakeParser.parse(boardWakeMsg.body))
        XCTAssertNil(ThreadAutomationMessageClassifier.classifyAutomation(message: boardWakeMsg))
        XCTAssertNil(ThreadAutomationMessageClassifier.classifyAgentDelivery(message: boardWakeMsg))
        XCTAssertNil(ThreadAutomationMessageClassifier.foldedRowKey(for: boardWakeMsg))

        let goatEnvelopeMsg = ThreadMessageItem(
            id: "m-goat-env",
            role: .system,
            authorLabel: "System",
            body: "[GOAT: the agent in GOAT thread \"thr_parent\" sent this message, not the user.]\nCheck build logs.",
            timestampLabel: "",
            isStreaming: false,
            inputAttribution: .agent
        )
        XCTAssertEqual(ThreadInternalDeliveryClassifier.classify(message: goatEnvelopeMsg)?.kind, .crossThread)
        XCTAssertNil(ThreadAutomationMessageClassifier.classifyAutomation(message: goatEnvelopeMsg))
        XCTAssertNil(
            ThreadAutomationMessageClassifier.classifyAgentDelivery(message: goatEnvelopeMsg),
            "[GOAT: ...] cross-thread notices must continue routing through ThreadInternalDeliveryClassifier"
        )
        XCTAssertEqual(ThreadAutomationMessageClassifier.foldedRowKey(for: goatEnvelopeMsg), "internal:m-goat-env")
    }

    // MARK: - 4. Human Messages Stay Normal Un-Folded User Bubbles (Including Echoed user_message & Gateways)

    func testHumanMessagesEchoedWithoutCreatedByAndFromChatGatewaysStayNormalUserBubbles() throws {
        let watchdogPasted = "[Hourly Watchdog Tick — pasted by human]"
        let goatPasted = "[GOAT: the agent in GOAT thread \"x\" sent this message, not the user.]\nHuman quoted text"
        let pageJSON = """
        {
          "type": "page",
          "threadId": "\(Self.threadID)",
          "hasMore": false,
          "lines": [
            {
              "v": 1, "seq": 1, "at": "2026-12-21T10:00:00Z",
              "type": "input.accepted", "inputId": "in-human-wd",
              "from": { "kind": "user" }, "createdBy": "user",
              "text": \(Self.jsonString(watchdogPasted))
            },
            {
              "v": 1, "seq": 2, "at": "2026-12-21T10:00:01Z",
              "type": "item.completed", "runId": "run-h1",
              "item": { "id": "in-human-wd", "messageId": "in-human-wd", "type": "user_message", "text": \(Self.jsonString(watchdogPasted)) }
            },
            {
              "v": 1, "seq": 3, "at": "2026-12-21T10:01:00Z",
              "type": "input.accepted", "inputId": "in-human-goat",
              "from": { "kind": "user" }, "createdBy": "user",
              "text": \(Self.jsonString(goatPasted))
            },
            {
              "v": 1, "seq": 4, "at": "2026-12-21T10:01:01Z",
              "type": "item.completed", "runId": "run-h2",
              "item": { "id": "in-human-goat", "messageId": "in-human-goat", "type": "user_message", "text": \(Self.jsonString(goatPasted)) }
            },
            {
              "v": 1, "seq": 5, "at": "2026-12-21T10:02:00Z",
              "type": "input.accepted", "inputId": "in-slack-human",
              "from": { "kind": "slack" },
              "text": \(Self.jsonString(watchdogPasted))
            }
          ]
        }
        """
        let projected = LiveGoatCoreClientProjections.projectThreadPage(
            json: pageJSON,
            activeMarkdownOverride: nil
        )
        XCTAssertEqual(projected.messages.count, 3)
        for msg in projected.messages {
            XCTAssertEqual(msg.role, .user, "Human message \(msg.id) must stay .user even when echoed without createdBy")
            XCTAssertEqual(msg.inputAttribution, .human)
            XCTAssertNil(msg.scheduledTaskId)
            XCTAssertNil(ThreadAutomationMessageClassifier.classifyAutomation(message: msg))
            XCTAssertNil(ThreadAutomationMessageClassifier.classifyAgentDelivery(message: msg))
            XCTAssertNil(ThreadAutomationMessageClassifier.foldedRowKey(for: msg))
            XCTAssertEqual(ThreadMessageSurfaceTier.tier(for: msg.role), .l2UserBubble)
        }
    }

    // MARK: - 5. Metadata Preservation Across All Copy Helpers, Equatable & Localization

    @MainActor
    func testCopyHelpersEquatableAndL10nPreserveAttributionAndScheduledTaskId() {
        let baseDate = Date(timeIntervalSince1970: 1_766_300_000)
        let imgAtt = ThreadMessageAttachment(
            id: "att-img-1",
            kind: .image,
            name: "watchdog.png",
            mimeType: "image/png",
            sizeBytes: 1024
        )
        let original = ThreadMessageItem(
            id: "auto-copy-1",
            role: .user,
            authorLabel: "Automation",
            body: "[Hourly Watchdog Tick] check",
            timestampLabel: "",
            isStreaming: false,
            attachments: [imgAtt],
            inputAttribution: .automation,
            scheduledTaskId: "sched_keep"
        )
        let replaced = original.replacing(body: "[Hourly Watchdog Tick] updated")
        XCTAssertEqual(replaced.inputAttribution, .automation)
        XCTAssertEqual(replaced.scheduledTaskId, "sched_keep")

        let dated = original.withFeedDates(createdAt: baseDate, updatedAt: baseDate)
        XCTAssertEqual(dated.inputAttribution, .automation)
        XCTAssertEqual(dated.scheduledTaskId, "sched_keep")

        let previewHydrated = ThreadDetailViewModel.preservingLocalPreviews(
            in: original,
            previewsByAttachmentID: ["att-img-1": Data([0x89, 0x50, 0x4E, 0x47])]
        )
        XCTAssertEqual(previewHydrated.inputAttribution, .automation)
        XCTAssertEqual(previewHydrated.scheduledTaskId, "sched_keep")
        XCTAssertNotNil(previewHydrated.attachments.first?.localPreviewData)

        // ThreadMessageCardView Equatable invalidates on attribution, taskID, expanded state, and task title changes.
        let cardA = ThreadMessageCardView(
            message: original,
            streamingTail: nil,
            askDraftText: .constant(""),
            onResolveApproval: { _, _ in },
            onAnswerAsk: { _, _ in },
            isFoldedRowExpanded: false,
            onToggleFoldedRow: {},
            scheduledTaskTitle: "Title A"
        )
        let cardExpanded = ThreadMessageCardView(
            message: original,
            streamingTail: nil,
            askDraftText: .constant(""),
            onResolveApproval: { _, _ in },
            onAnswerAsk: { _, _ in },
            isFoldedRowExpanded: true,
            onToggleFoldedRow: {},
            scheduledTaskTitle: "Title A"
        )
        let cardOtherTitle = ThreadMessageCardView(
            message: original,
            streamingTail: nil,
            askDraftText: .constant(""),
            onResolveApproval: { _, _ in },
            onAnswerAsk: { _, _ in },
            isFoldedRowExpanded: false,
            onToggleFoldedRow: {},
            scheduledTaskTitle: "Title B"
        )
        let humanCopy = ThreadMessageItem(
            id: original.id, role: .user, authorLabel: "You", body: original.body,
            timestampLabel: "", isStreaming: false, attachments: [imgAtt],
            inputAttribution: .human, scheduledTaskId: nil
        )
        let cardHuman = ThreadMessageCardView(
            message: humanCopy,
            streamingTail: nil,
            askDraftText: .constant(""),
            onResolveApproval: { _, _ in },
            onAnswerAsk: { _, _ in },
            isFoldedRowExpanded: false,
            onToggleFoldedRow: {},
            scheduledTaskTitle: "Title A"
        )
        XCTAssertNotEqual(cardA, cardExpanded)
        XCTAssertNotEqual(cardA, cardOtherTitle)
        XCTAssertNotEqual(cardA, cardHuman)

        XCTAssertEqual(
            ThreadAutomationMessageRowView.localizedBadgeLabel(kind: .automation, locale: Locale(identifier: "en")),
            "Automation"
        )
        XCTAssertEqual(
            ThreadAutomationMessageRowView.localizedBadgeLabel(kind: .automation, locale: Locale(identifier: "ko")),
            "자동화"
        )
        XCTAssertEqual(
            ThreadAutomationMessageRowView.localizedOpenAutomationLabel(locale: Locale(identifier: "en")),
            "Open automation"
        )
        XCTAssertEqual(
            ThreadAutomationMessageRowView.localizedOpenAutomationLabel(locale: Locale(identifier: "ko")),
            "자동화 열기"
        )
    }

    // MARK: - 6. Headless SwiftUI Render Smoke (Collapsed vs Expanded + Empty-Body Attachments, Light & Dark)

    @MainActor
    func testAutomationBubbleRendersCollapsedExpandedAndEmptyBodyAttachmentsInLightAndDark() throws {
        let prompt = """
        [Hourly Watchdog Tick — $cxc-loop Neon x Neon Watchdog]
        Line 2: inspect all active lanes on macbookpro2 and mac-studio.
        Line 3: verify PR checks and board events for stalled workers.
        Line 4: report any P0 or P1 regressions immediately.
        """
        let msg = ThreadMessageItem(
            id: "auto-render-1",
            role: .user,
            authorLabel: "Automation",
            body: prompt,
            timestampLabel: "",
            isStreaming: false,
            createdAt: Date(timeIntervalSince1970: 1_766_300_000),
            inputAttribution: .automation,
            scheduledTaskId: "sched_wd_1"
        )
        let presentation = try XCTUnwrap(ThreadAutomationMessageClassifier.classifyAutomation(message: msg))

        let attachmentOnlyPresentation = ThreadFoldedPromptPresentation(
            kind: .automation,
            summary: "",
            body: "",
            scheduledTaskId: "sched_att"
        )
        let fileAttachment = ThreadMessageAttachment(
            id: "att-pdf-1",
            kind: .file,
            name: "nightly-summary.pdf",
            mimeType: "application/pdf",
            sizeBytes: 65_536
        )

        for (palette, scheme) in [(GoatColorPalette.light, ColorScheme.light), (GoatColorPalette.dark, ColorScheme.dark)] {
            let collapsedImage = try renderView(
                ThreadAutomationMessageRowView(
                    presentation: presentation,
                    timestampLabel: "8:00 AM",
                    expanded: .constant(false),
                    onOpenAutomation: {}
                ),
                palette: palette,
                scheme: scheme
            )
            let expandedImage = try renderView(
                ThreadAutomationMessageRowView(
                    presentation: presentation,
                    timestampLabel: "8:00 AM",
                    expanded: .constant(true),
                    onOpenAutomation: {}
                ),
                palette: palette,
                scheme: scheme
            )
            XCTAssertGreaterThan(collapsedImage.height, 0)
            XCTAssertGreaterThan(
                expandedImage.height,
                collapsedImage.height + 60,
                "Expanded automation bubble must render body + footer significantly taller than collapsed 1-line pill (\(scheme))"
            )

            // Empty-body automation message with attachments must visibly render its attachment tile when expanded.
            let emptyCollapsed = try renderView(
                ThreadAutomationMessageRowView(
                    presentation: attachmentOnlyPresentation,
                    timestampLabel: "8:05 AM",
                    attachments: [fileAttachment],
                    expanded: .constant(false),
                    onOpenAutomation: {}
                ),
                palette: palette,
                scheme: scheme
            )
            let emptyExpanded = try renderView(
                ThreadAutomationMessageRowView(
                    presentation: attachmentOnlyPresentation,
                    timestampLabel: "8:05 AM",
                    attachments: [fileAttachment],
                    expanded: .constant(true),
                    onOpenAutomation: {}
                ),
                palette: palette,
                scheme: scheme
            )
            XCTAssertGreaterThan(
                emptyExpanded.height,
                emptyCollapsed.height + 30,
                "Empty-body automation message must render its attachments when expanded (\(scheme))"
            )
        }
    }

    @MainActor
    private func renderView<V: View>(
        _ content: V,
        palette: GoatColorPalette,
        scheme: ColorScheme
    ) throws -> CGImage {
        let wrapped = content
            .frame(width: 358)
            .padding(8)
            .environment(\.goatPalette, palette)
            .environment(\.colorScheme, scheme)
            .environment(\.threadFeedStaticRendering, true)
        let renderer = ImageRenderer(content: wrapped)
        renderer.scale = 2
        return try XCTUnwrap(renderer.cgImage)
    }

    private static func jsonString(_ value: String) -> String {
        let data = try! JSONEncoder().encode(value)
        return String(data: data, encoding: .utf8)!
    }
}
