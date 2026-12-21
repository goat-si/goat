import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Red-first regression suite for iOS Build 17 Automation & Agent Fold parity
/// (`apps/mobile/src/features/threads/thread-feed/ThreadAutomationMessageRow.tsx`,
/// `renderMessageEntry.tsx`, `AgentMessageFold.tsx`, `packages/client-runtime/src/userMessage.ts`).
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
              "type": "input.accepted", "inputId": "in-auto-1",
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

    // MARK: - 2. Summary Extraction & Legacy Prefix Stripping

    func testSummaryExtractsFirstLineAndPrefersTaskTitleWhenProvided() throws {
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

        let withTitle = try XCTUnwrap(
            ThreadAutomationMessageClassifier.classifyAutomation(message: msg, taskTitle: "Hourly Watchdog")
        )
        XCTAssertEqual(withTitle.summary, "Hourly Watchdog")

        // Legacy `[Triggered by schedule task: <title>]\n\n<body>` strips prefix from body and uses extracted title as fallback.
        let legacyMsg = ThreadMessageItem(
            id: "scheduled-task-message:sched_2:1766307600:manual",
            role: .user,
            authorLabel: "Automation",
            body: "[Triggered by schedule task: Nightly QA]\n\nRun regression tests.",
            timestampLabel: "",
            isStreaming: false,
            inputAttribution: .automation,
            scheduledTaskId: "sched_2"
        )
        let legacyPresented = try XCTUnwrap(ThreadAutomationMessageClassifier.classifyAutomation(message: legacyMsg))
        XCTAssertEqual(legacyPresented.summary, "Nightly QA")
        XCTAssertEqual(legacyPresented.body, "Run regression tests.")
    }

    // MARK: - 3. Dedicated Delivery Cards Keep Routing Intact (No Regressions)

    func testDedicatedCardsAndHumanMessagesAreNotHijackedByAutomationOrAgentFold() throws {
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
        XCTAssertNil(ThreadAutomationMessageClassifier.classifyAgentFold(message: remoteReportsMsg))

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
        XCTAssertNil(ThreadAutomationMessageClassifier.classifyAgentFold(message: prWatchMsg))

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
        XCTAssertNil(ThreadAutomationMessageClassifier.classifyAgentFold(message: boardWakeMsg))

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
            ThreadAutomationMessageClassifier.classifyAgentFold(message: goatEnvelopeMsg),
            "[GOAT: ...] cross-thread notices must continue routing to ThreadInternalDeliveryCardView"
        )

        // Plain agent-originated prompt (without [GOAT: ...] / <remote_reports> / PR watch / Board wake) folds!
        let plainAgentMsg = ThreadMessageItem(
            id: "m-agent-plain",
            role: .system,
            authorLabel: "System",
            body: "Verify Build 17 crash logs on macbookpro2.\nPost summary when complete.",
            timestampLabel: "",
            isStreaming: false,
            inputAttribution: .agent
        )
        XCTAssertNil(ThreadInternalDeliveryClassifier.classify(message: plainAgentMsg))
        let agentFold = try XCTUnwrap(ThreadAutomationMessageClassifier.classifyAgentFold(message: plainAgentMsg))
        XCTAssertEqual(agentFold.kind, .agent)
        XCTAssertEqual(agentFold.summary, "Verify Build 17 crash logs on macbookpro2.")
    }

    // MARK: - 4. Human Messages Stay Normal Un-Folded User Bubbles

    func testHumanCreatedByUserRemainsNormalUserBubbleEvenWithWatchdogLookingText() throws {
        let pageJSON = """
        {
          "type": "page",
          "threadId": "\(Self.threadID)",
          "hasMore": false,
          "lines": [
            {
              "v": 1, "seq": 1, "at": "2026-12-21T10:00:00Z",
              "type": "input.accepted", "inputId": "in-human-1",
              "from": { "kind": "user" },
              "createdBy": "user",
              "text": "[Hourly Watchdog Tick — pasted by human]"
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
        XCTAssertEqual(msg.inputAttribution, .human)
        XCTAssertNil(msg.scheduledTaskId)
        XCTAssertNil(ThreadAutomationMessageClassifier.classifyAutomation(message: msg))
        XCTAssertNil(ThreadAutomationMessageClassifier.classifyAgentFold(message: msg))
        XCTAssertEqual(ThreadMessageSurfaceTier.tier(for: msg.role), .l2UserBubble)
    }

    // MARK: - 5. Metadata Preservation Across Copy Helpers & Localization

    func testCopyHelpersPreserveAttributionAndScheduledTaskIdAndL10n() {
        let baseDate = Date(timeIntervalSince1970: 1_766_300_000)
        let original = ThreadMessageItem(
            id: "auto-copy-1",
            role: .user,
            authorLabel: "Automation",
            body: "[Hourly Watchdog Tick] check",
            timestampLabel: "",
            isStreaming: false,
            inputAttribution: .automation,
            scheduledTaskId: "sched_keep"
        )
        let replaced = original.replacing(body: "[Hourly Watchdog Tick] updated")
        XCTAssertEqual(replaced.inputAttribution, .automation)
        XCTAssertEqual(replaced.scheduledTaskId, "sched_keep")

        let dated = original.withFeedDates(createdAt: baseDate, updatedAt: baseDate)
        XCTAssertEqual(dated.inputAttribution, .automation)
        XCTAssertEqual(dated.scheduledTaskId, "sched_keep")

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

    // MARK: - 6. Headless SwiftUI Render Smoke (Collapsed vs Expanded, Light & Dark)

    @MainActor
    func testAutomationBubbleRendersCollapsedAndExpandedInLightAndDark() throws {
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

        for (palette, scheme) in [(GoatColorPalette.light, ColorScheme.light), (GoatColorPalette.dark, ColorScheme.dark)] {
            let collapsedView = ThreadAutomationMessageRowView(
                presentation: presentation,
                timestampLabel: "8:00 AM",
                expanded: .constant(false),
                onOpenAutomation: {}
            )
            .frame(width: 358)
            .padding(8)
            .environment(\.goatPalette, palette)
            .environment(\.colorScheme, scheme)
            .environment(\.threadFeedStaticRendering, true)

            let expandedView = ThreadAutomationMessageRowView(
                presentation: presentation,
                timestampLabel: "8:00 AM",
                expanded: .constant(true),
                onOpenAutomation: {}
            )
            .frame(width: 358)
            .padding(8)
            .environment(\.goatPalette, palette)
            .environment(\.colorScheme, scheme)
            .environment(\.threadFeedStaticRendering, true)

            let collapsedRenderer = ImageRenderer(content: collapsedView)
            collapsedRenderer.scale = 2
            let collapsedImage = try XCTUnwrap(collapsedRenderer.cgImage)

            let expandedRenderer = ImageRenderer(content: expandedView)
            expandedRenderer.scale = 2
            let expandedImage = try XCTUnwrap(expandedRenderer.cgImage)

            XCTAssertGreaterThan(collapsedImage.height, 0)
            XCTAssertGreaterThan(
                expandedImage.height,
                collapsedImage.height + 60,
                "Expanded automation bubble must render body + footer significantly taller than collapsed 1-line pill (\(scheme))"
            )
        }
    }

    private static func jsonString(_ value: String) -> String {
        let data = try! JSONEncoder().encode(value)
        return String(data: data, encoding: .utf8)!
    }
}
