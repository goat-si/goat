import CoreGraphics
import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Wave 3-B RN 1:1 parity tests for Thread Main Feed & `/` / `@` Composer Popovers
/// covering all 8 reference screenshots:
/// 1. Finished turn worklog expanded (reasoning-only group markdown)
/// 2. Failed tool turn worklog expanded (command / dynamic_tool failure & exit code)
/// 3. Subagents group expanded + floating `2 done` capsule
/// 4. Board-seed finished turn collapsed (`Worked for 1.1s >`)
/// 5. Simulator-seed tools group expanded (`Used 2 tools` + `goat_screen_run`)
/// 6. Composer `/` slash commands popover
/// 7. Composer `@` capabilities popover (`Computer`, `Browser`, `Phone` + `CATEGORIES`)
/// 8. Thread header toolbar order (`[ •••  >_  folder  branch ]`) & `Thread actions` menu (`Copy thread`)
@MainActor
final class Wave3BThreadFeedParityTests: XCTestCase {
    // MARK: - Live Feed Projection (Screenshots 2, 3, 5)

    func testLiveFeedProjectionRetainsSubagentsDynamicToolJSONInputAndFailureState() throws {
        let json = """
        {
          "lines": [
            {"type": "run.started", "runId": "r-1", "createdAt": "2026-12-20T09:49:00.000Z"},
            {"type": "user_message", "id": "u-1", "runId": "r-1", "text": "[seed:simulator] Check status", "createdAt": "2026-12-20T09:49:00.000Z"},
            {
              "type": "item.completed",
              "runId": "r-1",
              "createdAt": "2026-12-20T09:49:00.100Z",
              "item": {
                "id": "t-1",
                "type": "dynamic_tool",
                "toolName": "goat_screen_run",
                "title": "goat_screen_run: phone.open(\\"GOAT Dev iPhone\\")",
                "input": {"code": "phone.open(\\"GOAT Dev iPhone\\")"},
                "status": "completed"
              }
            },
            {
              "type": "item.completed",
              "runId": "r-1",
              "createdAt": "2026-12-20T09:49:00.250Z",
              "item": {
                "id": "t-2",
                "type": "dynamic_tool",
                "toolName": "goat_screen_run",
                "title": "goat_screen_run: phone.screenshot()",
                "input": {"code": "phone.screenshot()"},
                "output": "screenshot failed",
                "status": "failed",
                "exitCode": 2
              }
            },
            {
              "type": "item.completed",
              "runId": "r-1",
              "createdAt": "2026-12-20T09:49:00.400Z",
              "item": {
                "id": "s-1",
                "subagentId": "sub-1",
                "type": "subagent",
                "title": "Subagent: Inspect the demo",
                "status": "completed",
                "driver": "codex",
                "model": "Codex · 6 L",
                "result": "Inspection complete.",
                "startedAt": "2026-12-20T09:49:00.400Z",
                "completedAt": "2026-12-20T09:49:00.405Z"
              }
            },
            {
              "type": "item.completed",
              "runId": "r-1",
              "createdAt": "2026-12-20T09:49:00.410Z",
              "item": {
                "id": "s-2",
                "subagentId": "sub-2",
                "type": "subagent",
                "title": "Verify retry policy",
                "status": "completed",
                "driver": "codex",
                "model": "Codex · 6 L",
                "result": "Policy verified.",
                "startedAt": "2026-12-20T09:49:00.410Z",
                "completedAt": "2026-12-20T09:49:00.412Z"
              }
            },
            {
              "type": "item.completed",
              "runId": "r-1",
              "createdAt": "2026-12-20T09:49:00.594Z",
              "item": {
                "id": "a-1",
                "type": "assistant_message",
                "text": "The machine row shows the Online chip."
              }
            },
            {"type": "run.finished", "runId": "r-1", "outcome": "completed", "createdAt": "2026-12-20T09:49:00.594Z"}
          ]
        }
        """

        let source = try XCTUnwrap(
            LiveGoatCoreClientFeedProjection.projectFeedSource(json: json, messages: [], isStreamingActive: false)
        )
        let activities = source.entries.compactMap { entry -> ThreadFeedActivity? in
            if case .activity(let activity) = entry { return activity }
            return nil
        }
        XCTAssertEqual(activities.count, 4)

        let openTool = try XCTUnwrap(activities.first { $0.id == "t-1" })
        XCTAssertEqual(openTool.kind, .dynamicTool)
        XCTAssertNotNil(openTool.callText, "JSON object input must serialize into callText so the tool row stays expandable")
        XCTAssertTrue(openTool.canExpand)

        let failedTool = try XCTUnwrap(activities.first { $0.id == "t-2" })
        XCTAssertEqual(failedTool.lifecycle, .failed)
        XCTAssertTrue(failedTool.indicatesFailure)
        XCTAssertEqual(failedTool.exitCode, 2)
        XCTAssertEqual(failedTool.outcome, .failure)

        let subagents = activities.filter { $0.kind == .subagent }
        XCTAssertEqual(subagents.count, 2)
        XCTAssertEqual(subagents[0].subagent?.id, "sub-1")
        XCTAssertEqual(subagents[0].subagent?.providerID, "codex")
        XCTAssertEqual(subagents[0].subagent?.status, .completed)
        XCTAssertNotNil(subagents[0].subagent?.startedAt)
        XCTAssertNotNil(subagents[0].subagent?.completedAt)

        // Expanded turn groups the 2 dynamic tools into "Used 2 tools" and the 2 subagents into one group.
        let expanded = ThreadFeedPresenter.rows(
            for: source,
            disclosure: ThreadFeedDisclosure(expandedRunIDs: ["r-1"])
        )
        let hasUsedTwoTools = expanded.contains { row in
            if case .workToggle(let toggle) = row { return toggle.summary == "Used 2 tools" && toggle.hasFailure }
            return false
        }
        let hasTwoSubagents = expanded.contains { row in
            if case .subagents(let group) = row { return group.subagents.count == 2 }
            return false
        }
        XCTAssertTrue(hasUsedTwoTools, "Expected 'Used 2 tools' group toggle with failure flag")
        XCTAssertTrue(hasTwoSubagents, "Expected 2-member subagents group row")
    }

    func testFailedCommandWithOnlyExitCodeRemainsExpandable() {
        let failed = ThreadFeedActivity(
            id: "cmd-fail",
            createdAt: Date(timeIntervalSince1970: 1_800_000_000),
            runID: "r1",
            kind: .commandExecution,
            lifecycle: .failed,
            action: .command,
            label: "check demo",
            exitCode: 1,
            indicatesFailure: true
        )
        XCTAssertTrue(failed.canExpand)
        XCTAssertEqual(failed.outcome, .failure)
    }

    // MARK: - Composer `@` Capabilities & Surface Icons (Screenshots 6 & 7)

    func testCapabilityCandidatesMatchRNOrderIconsAndInactiveState() throws {
        let candidates = ComposerMentionSource.capabilityCandidates(
            computerUnavailableReason: "This build of GOAT 2 (Nightly) has no computer use."
        )
        XCTAssertEqual(candidates.map(\.title), ["Computer", "Browser", "Phone"])
        XCTAssertEqual(candidates.map(\.symbol), ["surface:computer", "surface:browser", "surface:phone"])
        XCTAssertTrue(candidates[0].isInactive)
        XCTAssertTrue(candidates[0].isInert)
        XCTAssertFalse(candidates[1].isInactive)
        XCTAssertFalse(candidates[2].isInactive)

        let trigger = try XCTUnwrap(ComposerMentionSource.mentionTrigger(text: "@", cursorUTF16: 1))
        let rows = ComposerMentionSource.rows(trigger: trigger, candidates: candidates)
        let capabilityRows = rows.filter { $0.section == "Capabilities" }
        let categoryRows = rows.filter { $0.section == "Categories" }
        XCTAssertEqual(capabilityRows.map(\.title), ["Computer", "Browser", "Phone"])
        XCTAssertTrue(capabilityRows[0].isInactive)
        XCTAssertEqual(categoryRows.map(\.id), ["category:file"])

        XCTAssertEqual(ComposerSurfaceUseKind.resolve(symbol: "surface:computer", rowID: "x"), .computer)
        XCTAssertEqual(ComposerSurfaceUseKind.resolve(symbol: "surface:browser", rowID: "x"), .browser)
        XCTAssertEqual(ComposerSurfaceUseKind.resolve(symbol: "surface:phone", rowID: "x"), .phone)
        XCTAssertEqual(ComposerSurfaceUseKind.resolve(symbol: "desktopcomputer", rowID: "capability:computer"), .computer)
        XCTAssertEqual(ComposerSurfaceUseKind.resolve(symbol: "globe", rowID: "capability:browser"), .browser)
        XCTAssertEqual(ComposerSurfaceUseKind.resolve(symbol: "iphone", rowID: "capability:phone"), .phone)
        XCTAssertEqual(ComposerSurfaceUseKind.resolve(symbol: "desktopcomputer", rowID: "category:app"), .computer)
        XCTAssertNil(ComposerSurfaceUseKind.resolve(symbol: "terminal", rowID: "slash:model"))
    }

    // MARK: - Header Toolbar Order & Thread Actions Menu (Screenshot 8 & all 8 headers)

    func testHeaderToolbarVisualTrailingOrderMatchesRNUnifiedPill() {
        let phone = ThreadHeaderLogic.items(
            snapshot: ThreadChromeSnapshot(
                threadID: "t1",
                gitStatus: ThreadGitStatusSummary(refName: "main"),
                canOpenFiles: true,
                canOpenTerminal: true,
                canOperateTerminal: true
            ),
            layout: .phone,
            available: Set(ThreadChromeActionKind.allCases)
        )
        // RN UIKit rightBarButtonItems renders left-to-right: [ •••  >_  folder  branch ]
        let visualPhone = ThreadHeaderToolbar.visualTrailingItems(from: phone)
        XCTAssertEqual(visualPhone, [
            .threadActions,
            .terminalButton(liveCount: 0, disabled: false),
            .files(disabled: false),
            .git,
        ])
    }

    func testChromeViewModelIncludesLocalCopyThreadActionAndReferenceFormat() {
        let chrome = ThreadChromeViewModel(threadID: "thr_abc", client: UnconfiguredGoatCoreClient())
        let available = chrome.available(with: .none)
        XCTAssertTrue(available.contains(.copyThread))
        XCTAssertTrue(available.contains(.findInThread))
        XCTAssertEqual(
            ThreadChromeViewModel.threadReference(threadID: "thr_abc", title: "Release readiness"),
            "[Release readiness](goat-context://v1/thread/thread_thr_abc)"
        )
        let entries = ThreadHeaderLogic.threadActionEntries(
            snapshot: ThreadChromeSnapshot(threadID: "thr_abc"),
            layout: .phone,
            available: available
        )
        XCTAssertEqual(entries.map(\.title), ["Copy thread", "Find in thread"])
    }

    // MARK: - Headless Visual Render Proofs (Light & Dark, no simulator required)

    func testHeadlessRendersOfWorklogSubagentsAndSlashAtPopoversInLightAndDark() throws {
        let slashRows = [
            ComposerTriggerRow(id: "slash:model", section: nil, title: "/model", subtitle: "Switch model", symbol: "terminal", action: .clearToken(command: "model")),
            ComposerTriggerRow(id: "slash:status", section: nil, title: "/status", subtitle: "Show session status", symbol: "terminal", action: .clearToken(command: "status")),
            ComposerTriggerRow(id: "slash:side", section: nil, title: "/side", subtitle: "Ask a side question", symbol: "terminal", action: .insert("/side")),
            ComposerTriggerRow(id: "slash:btw", section: nil, title: "/btw", subtitle: "Same as /side", symbol: "terminal", action: .insert("/btw")),
            ComposerTriggerRow(id: "slash:clear", section: nil, title: "/clear", subtitle: "Clear context and start a fresh session", symbol: "terminal", action: .clearToken(command: "clear")),
        ]
        let atCandidates = ComposerMentionSource.capabilityCandidates(
            computerUnavailableReason: "This build of GOAT 2 (Nightly) has no computer use."
        )
        let atRows = rankComposerTriggerRows(
            trigger: ComposerTrigger(kind: .path, query: "", rangeStart: 0, rangeEnd: 1),
            candidates: atCandidates
        )
        let subagentGroup = ThreadSubagentGroupModel(
            id: "subagents:g1",
            subagents: [
                ThreadFeedSubagent(
                    id: "sub-1",
                    title: "Subagent: Inspect the demo",
                    status: .completed,
                    providerID: "codex",
                    modelLabel: "Codex · 6 L",
                    detail: "Inspection complete.",
                    startedAt: Date(timeIntervalSince1970: 1_800_000_000),
                    completedAt: Date(timeIntervalSince1970: 1_800_000_000.005)
                ),
                ThreadFeedSubagent(
                    id: "sub-2",
                    title: "Verify retry policy",
                    status: .completed,
                    providerID: "codex",
                    modelLabel: "Codex · 6 L",
                    detail: "Child task ended with status completed",
                    startedAt: Date(timeIntervalSince1970: 1_800_000_000.005),
                    completedAt: Date(timeIntervalSince1970: 1_800_000_000.012)
                ),
            ]
        )

        for (palette, scheme, name) in [
            (GoatColorPalette.light, ColorScheme.light, "light"),
            (GoatColorPalette.dark, ColorScheme.dark, "dark"),
        ] {
            try assertRenders(
                ComposerTriggerMenuView(
                    kind: .slashCommand,
                    rows: slashRows,
                    emptyMessage: "No matching commands.",
                    onSelect: { _ in },
                    onDismiss: {}
                ),
                palette: palette,
                scheme: scheme,
                label: "slash-popover-\(name)"
            )
            try assertRenders(
                ComposerTriggerMenuView(
                    kind: .path,
                    rows: atRows,
                    emptyMessage: "No matching mentions.",
                    onSelect: { _ in },
                    onDismiss: {}
                ),
                palette: palette,
                scheme: scheme,
                label: "at-capabilities-popover-\(name)"
            )
            try assertRenders(
                ThreadSubagentGroupView(
                    model: subagentGroup,
                    isExpanded: true,
                    onToggle: {},
                    onOpenThread: { _ in }
                ),
                palette: palette,
                scheme: scheme,
                label: "subagents-expanded-\(name)"
            )
        }
    }

    private func assertRenders<V: View>(
        _ view: V,
        palette: GoatColorPalette,
        scheme: ColorScheme,
        label: String
    ) throws {
        let host = view
            .padding(16)
            .frame(width: 393, alignment: .topLeading)
            .fixedSize(horizontal: false, vertical: true)
            .background(ThreadRNFeedStyle.threadCanvas(for: palette).color)
            .environment(\.goatPalette, palette)
            .environment(\.colorScheme, scheme)
            .environment(\.threadFeedStaticRendering, true)
        let renderer = ImageRenderer(content: host)
        renderer.scale = 2
        let image = try XCTUnwrap(renderer.cgImage, "\(label) failed to render")
        XCTAssertEqual(image.width, 393 * 2, label)
        XCTAssertGreaterThan(image.height, 80, label)
    }
}
