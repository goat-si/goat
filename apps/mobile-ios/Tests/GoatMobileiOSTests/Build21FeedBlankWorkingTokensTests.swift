import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

#if canImport(UIKit)
import UIKit
#endif

/// Red-first regression suite for iOS Build 21 Live QA (10th Lane):
/// - BUG 1 (P0): Blank white Thread Feed on open & while scrolling (opacity-0 landing trap,
///   `.defaultScrollAnchor(.bottom, for: .alignment)`, `SelectableMarkdownTextView` zero-width
///   `textContainer.size` / TextKit 2 reuse blank frames).
/// - BUG 2 (P0): Home Threads List not reflecting live working status (`resolveThreadListStatus`
///   missing `preparing`/`starting`/`activityRunStatus`/`runtime.status`/`latestRun.status`/
///   `pendingBackgroundTasks`, stale paging vs live status/lifecycle reconciliation, trailing
///   `Working` display, and removing `ThreadChildKindBadge` from Home Threads List rows).
/// - BUG 3 (P1): Inline `$skill` / `@mention` / `/command` highlighting in Composer & sent user
///   messages while excluding currency/math and preserving Korean Hangul IME composition.
@MainActor
final class Build21FeedBlankWorkingTokensTests: XCTestCase {

    // MARK: - BUG 1: Zero Blank-White Thread Feed Invariants

    func testThreadFeedScrollViewNeverHidesContentWithOpacityZeroOrAlignmentAnchor() throws {
        let root = URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .deletingLastPathComponent()
        let scrollViewURL = root.appendingPathComponent("Sources/Features/Threads/Detail/ThreadFeedScrollView.swift")
        let source = try String(contentsOf: scrollViewURL, encoding: .utf8)
        let codeOnly = source
            .split(separator: "\n", omittingEmptySubsequences: false)
            .filter { !$0.trimmingCharacters(in: .whitespaces).hasPrefix("//") }
            .joined(separator: "\n")

        XCTAssertFalse(
            codeOnly.contains(".opacity(isLandingSettling"),
            "ThreadFeedScrollView MUST NOT apply .opacity(0) via isLandingSettling, which leaves the feed solid blank white while streaming or scrolling"
        )
        XCTAssertFalse(
            codeOnly.contains("for: .alignment"),
            "ThreadFeedScrollView MUST NOT attach .defaultScrollAnchor(.bottom, for: .alignment) onto a LazyVStack ScrollView"
        )
        XCTAssertTrue(
            codeOnly.contains(".defaultScrollAnchor(.bottom, for: .initialOffset)"),
            "ThreadFeedScrollView must keep .defaultScrollAnchor(.bottom, for: .initialOffset)"
        )
    }

    func testSelectableMarkdownResetAndCacheHitNeverLeaveZeroTextContainerWidth() throws {
        let root = URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .deletingLastPathComponent()
        let detail = root.appendingPathComponent("Sources/Features/Threads/Detail")
        let source = try ["SelectableMarkdownTextView.swift", "GoatSelectableProseUITextView.swift"]
            .map { try String(contentsOf: detail.appendingPathComponent($0), encoding: .utf8) }
            .joined(separator: "\n")
        let codeOnly = source
            .split(separator: "\n", omittingEmptySubsequences: false)
            .filter { !$0.trimmingCharacters(in: .whitespaces).hasPrefix("//") }
            .joined(separator: "\n")

        XCTAssertFalse(
            codeOnly.contains("textContainer.size = CGSize(width: 0"),
            "resetForReuse must never set textContainer.size.width = 0, which causes recycled TextKit 2 UITextViews to measure/paint blank white until keyboard resize"
        )
        XCTAssertTrue(
            codeOnly.contains("override func layoutSubviews()"),
            "GoatSelectableProseUITextView must override layoutSubviews() to sync textContainer width and TextKit 2 viewport layout immediately"
        )
    }

    func testSelectableMarkdownSizingNeverReturnsZeroHeightForNonEmptyProse() {
        let entries: [ThreadMarkdownProseEntry] = [
            .block(.paragraph(id: 0, text: "Active run output visible immediately on open and scroll.")),
        ]
        let built = ThreadMarkdownProseGroupBuilder.buildProseResult(
            entries: entries,
            rustDoc: nil,
            palette: .light,
            isMutedProse: false,
            insideBorderedSurface: false
        )
        let sizeCache = SelectableMarkdownSizeCache(capacity: 64)
        var calls = 0
        let first = SelectableMarkdownSizing.resolveSizeCached(
            cacheKey: built.cacheKey,
            proposal: ProposedViewSize(width: 361, height: nil),
            shrinkWrapsWidth: false,
            cache: sizeCache
        ) { width in
            calls += 1
            // Simulate a broken first measurement returning 0 height; cache must not poison future reads.
            return calls == 1 ? CGSize(width: width, height: 0) : CGSize(width: width, height: 46)
        }
        XCTAssertEqual(first.width, 361)
        let second = SelectableMarkdownSizing.resolveSizeCached(
            cacheKey: built.cacheKey,
            proposal: ProposedViewSize(width: 361, height: nil),
            shrinkWrapsWidth: false,
            cache: sizeCache
        ) { width in
            calls += 1
            return CGSize(width: width, height: 46)
        }
        XCTAssertEqual(second.height, 46, "Zero-height measurement must never poison SelectableMarkdownSizeCache")
        XCTAssertEqual(calls, 2)
    }

    // MARK: - BUG 2: Live Working Status Parity & Stale Paging Reconciliation

    func testResolveThreadListStatusHandlesPreparingStartingActivityRuntimeLatestRunAndPendingBackgroundWork() {
        // 1. preparing / starting status -> .working
        XCTAssertEqual(LiveGoatCoreClientFrames.resolveThreadListStatus(from: ["status": "preparing"]), .working)
        XCTAssertEqual(LiveGoatCoreClientFrames.resolveThreadListStatus(from: ["status": "starting"]), .working)

        // 2. startHold still wins over starting -> .waiting (`isRunStartHeld`)
        XCTAssertEqual(
            LiveGoatCoreClientFrames.resolveThreadListStatus(from: [
                "status": "starting",
                "startHold": ["reason": "unowned_turn", "nativeTurnId": "turn-1"],
            ]),
            .waiting
        )
        XCTAssertEqual(
            LiveGoatCoreClientFrames.resolveThreadListStatus(from: [
                "status": "starting",
                "latestRunStartHeld": true,
            ]),
            .waiting
        )

        // 3. activityRunStatus (`preparing` / `starting` / `running`) -> .working even if card status says idle
        XCTAssertEqual(
            LiveGoatCoreClientFrames.resolveThreadListStatus(from: [
                "status": "idle",
                "activityRunStatus": "preparing",
            ]),
            .working
        )
        XCTAssertEqual(
            LiveGoatCoreClientFrames.resolveThreadListStatus(from: [
                "status": "idle",
                "activityRunStatus": "starting",
            ]),
            .working
        )
        XCTAssertEqual(
            LiveGoatCoreClientFrames.resolveThreadListStatus(from: [
                "status": "idle",
                "activityRunStatus": "running",
            ]),
            .working
        )

        // 4. runtime.status (`preparing` / `starting` / `running`) -> .working
        XCTAssertEqual(
            LiveGoatCoreClientFrames.resolveThreadListStatus(from: [
                "status": "idle",
                "runtime": ["status": "running"],
            ]),
            .working
        )
        XCTAssertEqual(
            LiveGoatCoreClientFrames.resolveThreadListStatus(from: [
                "status": "idle",
                "runtime": ["status": "preparing"],
            ]),
            .working
        )
        XCTAssertEqual(
            LiveGoatCoreClientFrames.resolveThreadListStatus(from: [
                "status": "idle",
                "runtime": ["status": "running"],
                "blockedOnThreadWait": true,
            ]),
            .waiting
        )

        // 5. latestRun.status (`preparing` / `starting` / `running`) -> .working
        XCTAssertEqual(
            LiveGoatCoreClientFrames.resolveThreadListStatus(from: [
                "status": "idle",
                "latestRun": ["status": "running"],
            ]),
            .working
        )
        XCTAssertEqual(
            LiveGoatCoreClientFrames.resolveThreadListStatus(from: [
                "status": "idle",
                "latestRun": ["status": "starting"],
            ]),
            .working
        )

        // 6. pendingBackgroundTasks (`backgroundWorkHoldsCompletion`) -> .working when not failed
        XCTAssertEqual(
            LiveGoatCoreClientFrames.resolveThreadListStatus(from: [
                "status": "idle",
                "pendingBackgroundTasks": [
                    ["taskId": "sub-1", "kind": "subagent", "awaited": false],
                ],
            ]),
            .working
        )
        XCTAssertEqual(
            LiveGoatCoreClientFrames.resolveThreadListStatus(from: [
                "status": "idle",
                "pendingBackgroundTasks": [
                    ["taskId": "cmd-1", "kind": "command", "awaited": true],
                ],
            ]),
            .working
        )
        // Non-awaited command/monitor does NOT hold completion -> stays .ready
        XCTAssertEqual(
            LiveGoatCoreClientFrames.resolveThreadListStatus(from: [
                "status": "idle",
                "pendingBackgroundTasks": [
                    ["taskId": "dev-1", "kind": "command", "awaited": false],
                    ["taskId": "mon-1", "kind": "monitor", "awaited": false],
                ],
            ]),
            .ready
        )
        // Failed card with pending background task still reads as .failed
        XCTAssertEqual(
            LiveGoatCoreClientFrames.resolveThreadListStatus(from: [
                "status": "failed",
                "pendingBackgroundTasks": [
                    ["taskId": "sub-1", "kind": "subagent", "awaited": true],
                ],
            ]),
            .failed
        )

        // 7. activeBackgroundProcesses with mode == "completion" -> .working
        XCTAssertEqual(
            LiveGoatCoreClientFrames.resolveThreadListStatus(from: [
                "status": "idle",
                "activeBackgroundProcesses": [
                    ["processId": "proc-1", "label": "build", "mode": "completion", "startedAt": "2026-12-22T00:00:00Z"],
                ],
            ]),
            .working
        )

        // 8. Lifecycle record isWorking stays in sync with resolved .working status
        let prepStatus = LiveGoatCoreClientFrames.resolveThreadListStatus(from: ["status": "preparing"])
        let prepLife = LiveThreadListCatalogStore.parseLifecycleRecord(
            from: ["id": "thr-prep", "status": "preparing"],
            transportEnvironmentID: "env-a",
            rawThreadID: "thr-prep",
            status: prepStatus,
            branch: nil,
            providerInstanceID: nil,
            updatedAtMs: 1_000
        )
        XCTAssertTrue(prepLife.isWorking, "preparing card must set lifecycle.isWorking = true")

        // 9. C-Gate R1 P1-5 & P2-10 regressions:
        // - latestRunStartHeld only gates "starting", never "running" or "idle"
        XCTAssertEqual(
            LiveGoatCoreClientFrames.resolveThreadListStatus(from: ["status": "running", "latestRunStartHeld": true]),
            .working
        )
        XCTAssertEqual(
            LiveGoatCoreClientFrames.resolveThreadListStatus(from: ["status": "idle", "latestRunStartHeld": true]),
            .ready
        )
        // - providerWait with state == "exhausted" on a failed card resolves to .failed (not .waiting)
        XCTAssertEqual(
            LiveGoatCoreClientFrames.resolveThreadListStatus(from: [
                "status": "failed",
                "providerWait": ["state": "exhausted"],
            ]),
            .failed
        )
        // - blockedOnThreadWait sets lifecycle.isWorking = false while status == .waiting
        let blockedObj: [String: Any] = ["id": "thr-blocked", "status": "running", "activeRunId": "run-1", "blockedOnThreadWait": true]
        let blockedStatus = LiveGoatCoreClientFrames.resolveThreadListStatus(from: blockedObj)
        XCTAssertEqual(blockedStatus, .waiting)
        let blockedLife = LiveThreadListCatalogStore.parseLifecycleRecord(
            from: blockedObj, transportEnvironmentID: "env-a", rawThreadID: "thr-blocked",
            status: blockedStatus, branch: nil, providerInstanceID: nil, updatedAtMs: 1_000
        )
        XCTAssertFalse(blockedLife.isWorking, "blockedOnThreadWait card must not set lifecycle.isWorking = true")
        // - runtime.status "queued"/"waiting" resolves to .working per threadListPriority.ts:51-53
        XCTAssertEqual(
            LiveGoatCoreClientFrames.resolveThreadListStatus(from: ["status": "idle", "runtime": ["status": "queued"]]),
            .working
        )
        XCTAssertEqual(
            LiveGoatCoreClientFrames.resolveThreadListStatus(from: ["status": "idle", "runtime": ["status": "waiting"]]),
            .working
        )
    }

    func testStalePagedRowsYieldToLiveWorkingThreadsAndLifecycleStatus() {
        let now = Date(timeIntervalSince1970: 1_800_000_000)
        // Pager returned stale `.ready` rows (one with a slightly different scoped ID prefix on same machine/rawID,
        // one pinned & unread matching JUN's `GOAT2GOAT` screenshot, one read matching `ocx`).
        let staleOcx = ThreadSummary(
            id: "thr_ocx", title: "ocx 유휴 상태 CPU 과점유 원인", projectName: "goat",
            machineName: "Studio", previewText: "", runState: .idle, unreadCount: 0,
            isPinned: false, machineID: "env-a", status: .ready, updatedAt: now.addingTimeInterval(-840)
        )
        let staleGoat2Goat = ThreadSummary(
            id: "env-a::thr_g2g", title: "GOAT2GOAT", projectName: "goat",
            machineName: "Studio", previewText: "", runState: .idle, unreadCount: 1,
            isPinned: true, machineID: "env-a", status: .ready, updatedAt: now.addingTimeInterval(-30)
        )
        let liveOcx = ThreadSummary(
            id: "env-a::thr_ocx", title: "ocx 유휴 상태 CPU 과점유 원인", projectName: "goat",
            machineName: "Studio", previewText: "", runState: .running, unreadCount: 0,
            isPinned: false, machineID: "env-a", status: .working, updatedAt: now
        )
        let liveIndex = ThreadsViewModel.LiveThreadsLookupIndex(threads: [liveOcx])
        let lifecycle = ThreadListLifecycleSnapshot(
            lifecycles: [
                "env-a::thr_g2g": ThreadListLifecycle(isWorking: true),
            ]
        )

        let projected = ThreadsViewModel.computeListedThreadsWithRollups(
            pagerThreads: [staleOcx, staleGoat2Goat],
            workspaceThreads: [liveOcx],
            liveIndex: liveIndex,
            pageIsStale: false,
            pagerFailed: false,
            pagerPending: false,
            isBrowsing: true,
            machineFilter: nil,
            selectedThreadID: nil,
            priorityHolds: [:],
            lifecycle: lifecycle
        )

        let byRaw = Dictionary(
            uniqueKeysWithValues: projected.threads.map { (HostScopedThreadID.rawThreadID(from: $0.id), $0) }
        )
        XCTAssertEqual(byRaw["thr_ocx"]?.status, .working, "Live workspace thread matched by canonical (machineID, rawID) must override stale paged row")
        XCTAssertEqual(byRaw["thr_ocx"]?.runState, .running)
        // Working-shelf row absent from liveIndex stays .ready in ThreadSummary so ThreadListPartition
        // does not hijack Working-shelf rows out of the Working shelf, while ThreadRowTrailing still
        // renders Working consistently across visual + VoiceOver!
        XCTAssertEqual(byRaw["thr_g2g"]?.status, .ready)

        // Freshly finished live card (.ready) MUST NOT be re-promoted back to .working by lagging async lifecycle!
        let finishedLive = ThreadSummary(
            id: "env-a::thr_done", title: "Finished Thread", projectName: "goat",
            machineName: "Studio", previewText: "", runState: .idle, unreadCount: 0,
            isPinned: false, machineID: "env-a", status: .ready, updatedAt: now
        )
        let stalePagerFinished = ThreadSummary(
            id: "env-a::thr_done", title: "Finished Thread", projectName: "goat",
            machineName: "Studio", previewText: "", runState: .running, unreadCount: 0,
            isPinned: false, machineID: "env-a", status: .working, updatedAt: now.addingTimeInterval(-10)
        )
        let doneProjected = ThreadsViewModel.computeListedThreadsWithRollups(
            pagerThreads: [stalePagerFinished],
            workspaceThreads: [finishedLive],
            liveIndex: ThreadsViewModel.LiveThreadsLookupIndex(threads: [finishedLive]),
            pageIsStale: false,
            pagerFailed: false,
            pagerPending: false,
            isBrowsing: true,
            machineFilter: nil,
            selectedThreadID: nil,
            priorityHolds: [:],
            lifecycle: ThreadListLifecycleSnapshot(lifecycles: ["env-a::thr_done": ThreadListLifecycle(isWorking: true)])
        )
        XCTAssertEqual(doneProjected.threads.first?.status, .ready, "Finished live card must not be re-promoted by lagging lifecycle")

        // Even directly on a row model with stale thread.status == .ready + live lifecycle.isWorking == true,
        // ThreadRowTrailing must display Working (not `14m` or blank pin) and keep VoiceOver, unread, and Woke in sync.
        let rowStalePinnedUnread = ThreadListRowModel(
            thread: staleGoat2Goat,
            lifecycle: ThreadListLifecycle(isWorking: true, isWoke: true),
            variant: .card,
            snoozed: false,
            pinned: true,
            canMoveUp: false,
            canMoveDown: false
        )
        XCTAssertEqual(
            ThreadRowTrailing.resolve(rowStalePinnedUnread, snoozeWakeLabel: nil, canDismissWoke: true),
            .status(ThreadRowStatusPresentation.presentation(for: .working)!),
            "Pinned unread row with lifecycle.isWorking == true must render Working, never blank pin"
        )
        XCTAssertFalse(ThreadRowTrailing.isUnread(rowStalePinnedUnread))
        XCTAssertFalse(ThreadRowTrailing.showsWoke(rowStalePinnedUnread))
        XCTAssertTrue(
            ThreadRowTrailing.accessibilityLabel(rowStalePinnedUnread, timeLabel: "14m").contains("Working"),
            "VoiceOver label must match visual Working status"
        )

        // Seen failed row (status == .failed, unreadCount == 0) must NOT be mis-promoted to .working by lagging lifecycle.
        let seenFailed = ThreadSummary(
            id: "env-a::thr_fail", title: "Seen Failed", projectName: "goat",
            machineName: "Studio", previewText: "", runState: .failed, unreadCount: 0,
            isPinned: false, machineID: "env-a", status: .failed, updatedAt: now
        )
        let seenFailedRow = ThreadListRowModel(
            thread: seenFailed,
            lifecycle: ThreadListLifecycle(isWorking: true),
            variant: .card,
            snoozed: false,
            pinned: false,
            canMoveUp: false,
            canMoveDown: false
        )
        XCTAssertEqual(ThreadRowTrailing.effectiveStatus(seenFailedRow), .ready, "Seen failed row must never mis-promote to .working")
    }

    func testHomeThreadRowViewDoesNotRenderThreadChildKindBadge() throws {
        let root = URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .deletingLastPathComponent()
        let rowViewURL = root.appendingPathComponent("Sources/Features/Threads/List/ThreadRowView.swift")
        let source = try String(contentsOf: rowViewURL, encoding: .utf8)
        let codeOnly = source
            .split(separator: "\n", omittingEmptySubsequences: false)
            .filter { !$0.trimmingCharacters(in: .whitespaces).hasPrefix("//") }
            .joined(separator: "\n")

        XCTAssertFalse(
            codeOnly.contains("ThreadChildKindBadge("),
            "Home Threads List ThreadRowView must NOT render ThreadChildKindBadge pills"
        )
    }

    func testThreadFeedEndFollowSettleIfExpiredPreventsStreamingStarvation() {
        var follow = ThreadFeedEndFollow()
        XCTAssertTrue(follow.begin(key: ThreadFeedEndFollow.landingKey(threadID: "thr-stream", hasRows: true)))
        XCTAssertTrue(follow.isSettling)
        XCTAssertFalse(follow.settleIfExpired(elapsed: 0.2))
        XCTAssertTrue(follow.isSettling)
        XCTAssertTrue(follow.settleIfExpired(elapsed: ThreadFeedEndFollow.maxLandingSettleDuration))
        XCTAssertFalse(follow.isSettling, "isSettling must settle synchronously once maxLandingSettleDuration elapses")
        XCTAssertFalse(follow.settleIfExpired(elapsed: 1.0))
    }

    // MARK: - BUG 3: Inline $skill / @mention / /command Highlighting & Hangul IME Safety

    func testComposerInlineTokensParsesSkillMentionCommandAndExcludesCurrencyMathPackages() {
        // 1. Real-iPhone Korean + $skill case (`Neon $cxc-loop 파견해서`)
        let koreanSample = "Neon $cxc-loop 파견해서"
        let koreanTokens = ComposerInlineTokens.collect(in: koreanSample)
        XCTAssertEqual(koreanTokens.count, 1)
        XCTAssertEqual(koreanTokens[0].kind, .skill)
        XCTAssertEqual(koreanTokens[0].value, "cxc-loop")
        XCTAssertEqual(koreanTokens[0].source, "$cxc-loop")
        XCTAssertEqual((koreanSample as NSString).substring(with: koreanTokens[0].nsRange), "$cxc-loop")

        // 2. Leading /command + @mention + @skill: + @app: + @thread: + @file: + quoted mention + file link
        let rich = #"/compact check $dev-design and $goat2:review with @mention @skill:cxc-loop @app:figma @thread:thr_123 @file:Sources/App.swift @"my file.swift" [App.swift](Sources/App.swift)"#
        let richTokens = ComposerInlineTokens.collect(in: rich)
        XCTAssertEqual(richTokens.map(\.kind), [
            .command, .skill, .skill, .mention, .mention, .mention, .mention, .mention, .mention, .mention,
        ])
        XCTAssertEqual(richTokens.map(\.source), [
            "/compact", "$dev-design", "$goat2:review", "@mention", "@skill:cxc-loop",
            "@app:figma", "@thread:thr_123", "@file:Sources/App.swift", #"@"my file.swift""#,
            "[App.swift](Sources/App.swift)",
        ])
        // Verify every UTF-16 NSRange slices the exact token text
        let richNS = rich as NSString
        for token in richTokens {
            XCTAssertEqual(richNS.substring(with: token.nsRange), token.source)
        }

        // 3. Currency amounts, scoped npm packages, decorator calls, file paths, and math ranges are EXCLUDED
        let excluded = "/Users/jun/repo costs $100 or $50k or $10M or $1e5 or $12.50 with @types/node @MainActor(x) and $x + y$ and $$a + b$$"
        XCTAssertTrue(
            ComposerInlineTokens.collect(in: excluded).isEmpty,
            "Currency, scoped packages, decorator calls, path prefixes, and math ranges must not highlight: \(ComposerInlineTokens.collect(in: excluded))"
        )

        // 4. Two $skill tokens on the same line must NOT be mistaken for inline $...$ math
        let twoSkills = "Run $cxc-loop and $dev-design together"
        let twoTokens = ComposerInlineTokens.collect(in: twoSkills)
        XCTAssertEqual(twoTokens.map(\.source), ["$cxc-loop", "$dev-design"])

        // 5. UTF-16 offset safety with Emoji + Korean before $skill and @mention
        let emojiKorean = "🚀 안녕하세요 $cxc-loop 확인 @file:App.swift"
        let ekTokens = ComposerInlineTokens.collect(in: emojiKorean)
        XCTAssertEqual(ekTokens.count, 2)
        let ekNS = emojiKorean as NSString
        XCTAssertEqual(ekNS.substring(with: ekTokens[0].nsRange), "$cxc-loop")
        XCTAssertEqual(ekNS.substring(with: ekTokens[1].nsRange), "@file:App.swift")

        // 6. C-Gate R1 P2-9: single-pass quoted mention unescape (`\\\"` -> `\"`, not `"`)
        let escapedMention = #"Check @"foo\\\"bar" now"#
        let escapedTokens = ComposerInlineTokens.collect(in: escapedMention)
        XCTAssertEqual(escapedTokens.count, 1)
        XCTAssertEqual(escapedTokens[0].value, #"foo\"bar"#)

        // 7. C-Gate R1 P2-8: static plain highlight allows file-link mentions, rejects markdown emphasis/URLs
        XCTAssertTrue(ComposerInlineTokens.canUsePlainStaticHighlight(for: "Check [App.swift](Sources/App.swift) with $cxc-loop"))
        XCTAssertFalse(ComposerInlineTokens.canUsePlainStaticHighlight(for: "Check _italic_ $cxc-loop"))
        XCTAssertFalse(ComposerInlineTokens.canUsePlainStaticHighlight(for: "Check ~~strike~~ $cxc-loop"))
        XCTAssertFalse(ComposerInlineTokens.canUsePlainStaticHighlight(for: "See https://goat.si $cxc-loop"))
    }

    func testComposerInlineTokenHighlightsMeetWCAGAAAndSentUserMessagesPreserveLinksAndIMEGuard() throws {
        // 1. WCAG 2.2 AA >= 4.5:1 on both thread canvas and user bubble in Light & Dark modes
        for kind in [ComposerInlineTokenKind.skill, .mention, .command] {
            let light = ComposerInlineTokenStyle.resolve(for: kind, isDark: false)
            let dark = ComposerInlineTokenStyle.resolve(for: kind, isDark: true)
            XCTAssertGreaterThanOrEqual(
                light.foreground.contrastRatio(against: ThreadRNFeedStyle.threadCanvas(for: .light)),
                4.5,
                "Light \(kind) ink must meet WCAG AA >= 4.5:1 on canvas"
            )
            XCTAssertGreaterThanOrEqual(
                light.foreground.contrastRatio(against: ThreadRNFeedStyle.userBubble(for: .light)),
                4.5,
                "Light \(kind) ink must meet WCAG AA >= 4.5:1 on user bubble"
            )
            XCTAssertGreaterThanOrEqual(
                dark.foreground.contrastRatio(against: ThreadRNFeedStyle.threadCanvas(for: .dark)),
                4.5,
                "Dark \(kind) ink must meet WCAG AA >= 4.5:1 on canvas"
            )
            XCTAssertGreaterThanOrEqual(
                dark.foreground.contrastRatio(against: ThreadRNFeedStyle.userBubble(for: .dark)),
                4.5,
                "Dark \(kind) ink must meet WCAG AA >= 4.5:1 on user bubble"
            )
        }

        // 2. Sent user message highlighting styles `$cxc-loop` and `@file:App.swift` while keeping inline code & links untouched
        let entries: [ThreadMarkdownProseEntry] = [
            .block(.paragraph(id: 0, text: "Neon $cxc-loop 파견해서 `$keep-code` 그리고 @file:App.swift")),
        ]
        let built = ThreadMarkdownProseGroupBuilder.buildProseResult(
            entries: entries,
            rustDoc: nil,
            palette: .light,
            isMutedProse: false,
            insideBorderedSurface: true
        )
        let highlighted = ComposerInlineTokens.applyingHighlights(to: built.attributedString, isDark: false)
        let fullStr = highlighted.string
        let skillRange = try XCTUnwrap(fullStr.range(of: "$cxc-loop"))
        let skillLoc = NSRange(skillRange, in: fullStr).location
        XCTAssertNotNil(highlighted.attribute(.backgroundColor, at: skillLoc, effectiveRange: nil))

        let mentionRange = try XCTUnwrap(fullStr.range(of: "@file:App.swift"))
        let mentionLoc = NSRange(mentionRange, in: fullStr).location
        XCTAssertNotNil(highlighted.attribute(.backgroundColor, at: mentionLoc, effectiveRange: nil))

        // Inline code `$keep-code` keeps its original inline-code background (not overwritten by skill style)
        let codeRange = try XCTUnwrap(fullStr.range(of: "$keep-code"))
        let codeLoc = NSRange(codeRange, in: fullStr).location
        let originalCodeColor = built.attributedString.attribute(.foregroundColor, at: codeLoc, effectiveRange: nil) as? NSObject
        let finalCodeColor = highlighted.attribute(.foregroundColor, at: codeLoc, effectiveRange: nil) as? NSObject
        XCTAssertEqual(originalCodeColor, finalCodeColor, "Inline code spans must keep their original styling")

        // 2b. C-Gate R1 P1-3: applyingHighlightsCached returns identical cached instance & isolates Light vs Dark
        ComposerInlineTokens.clearHighlightedProseCacheForTesting()
        let cached1 = ComposerInlineTokens.applyingHighlightsCached(to: built.attributedString, cacheKey: built.cacheKey, isDark: false)
        let cached2 = ComposerInlineTokens.applyingHighlightsCached(to: built.attributedString, cacheKey: built.cacheKey, isDark: false)
        let cachedDark = ComposerInlineTokens.applyingHighlightsCached(to: built.attributedString, cacheKey: built.cacheKey, isDark: true)
        XCTAssertTrue(cached1 === cached2, "LRU highlight cache must return identical NSAttributedString instance on cache hit")
        XCTAssertFalse(cached1 === cachedDark, "Light and Dark highlighted prose must not collide in cache")

        // 3. IME guard strictly blocks live highlight mutation while Hangul markedTextRange != nil
        XCTAssertFalse(
            ComposerInlineTokens.shouldApplyLiveHighlight(
                hasMarkedText: true,
                currentText: "Neon $cxc-loop 파",
                lastHighlightedText: "Neon $cxc-loop ",
                currentIsDark: false,
                lastHighlightedIsDark: false
            ),
            "Live composer highlighting MUST NOT touch textStorage while Hangul IME markedTextRange is active"
        )
        XCTAssertTrue(
            ComposerInlineTokens.shouldApplyLiveHighlight(
                hasMarkedText: false,
                currentText: "Neon $cxc-loop 파견해서",
                lastHighlightedText: "Neon $cxc-loop ",
                currentIsDark: false,
                lastHighlightedIsDark: false
            )
        )
        XCTAssertFalse(
            ComposerInlineTokens.shouldApplyLiveHighlight(
                hasMarkedText: false,
                currentText: "Neon $cxc-loop 파견해서",
                lastHighlightedText: "Neon $cxc-loop 파견해서",
                currentIsDark: false,
                lastHighlightedIsDark: false
            ),
            "Unchanged text and appearance must skip redundant textStorage writes"
        )
    }

    func testLiveWorkspaceSignalCoalescesBurstInsteadOfDroppingWithinThrottleWindow() async {
        var clock = Date(timeIntervalSince1970: 1_800_000_000)
        let vm = ThreadsViewModel(now: { clock })
        let initial = vm.liveLifecycleToken
        vm.noteLiveWorkspaceSignal()
        XCTAssertEqual(vm.liveLifecycleToken, initial + 1)
        // A second signal 0.1s later must arm a trailing-edge coalesce task rather than silently dropping.
        clock = clock.addingTimeInterval(0.1)
        vm.noteLiveWorkspaceSignal()
        XCTAssertEqual(vm.liveLifecycleToken, initial + 1)
        XCTAssertNotNil(vm.liveLifecycleThrottleTask, "Throttled live workspace signal must arm trailing-edge coalesce task")
        vm.liveLifecycleThrottleTask?.cancel()
        vm.liveLifecycleThrottleTask = nil
    }

    #if os(iOS)
    func testUIKitRecycledSelectableProseTextViewMeasuresNonZeroImmediately() {
        let view = GoatSelectableProseUITextView()
        let coordinator = SelectableMarkdownTextView.Coordinator()
        view.frame = CGRect(x: 0, y: 0, width: 361, height: 60)
        view.attributedText = NSAttributedString(string: "Old cell prose")
        SelectableMarkdownTextView.resetForReuse(view, coordinator: coordinator)

        XCTAssertGreaterThan(
            view.textContainer.size.width,
            0,
            "resetForReuse must preserve a positive textContainer width so recycled TextKit 2 views never paint blank white"
        )

        let entries: [ThreadMarkdownProseEntry] = [
            .block(.paragraph(id: 0, text: "Freshly scrolled-in message on real iPhone.")),
        ]
        let built = ThreadMarkdownProseGroupBuilder.buildProseResult(
            entries: entries,
            rustDoc: nil,
            palette: .light,
            isMutedProse: false,
            insideBorderedSurface: false
        )
        view.ensurePositiveContainerWidth(fallback: 361)
        view.attributedText = built.attributedString
        view.frame = CGRect(x: 0, y: 0, width: 361, height: 60)
        view.layoutSubviews()
        XCTAssertEqual(view.textContainer.size.width, 361, accuracy: 0.5)
        let fit = view.sizeThatFits(CGSize(width: 361, height: CGFloat.greatestFiniteMagnitude))
        XCTAssertGreaterThan(fit.height, 12, "Recycled UITextView must measure non-zero height immediately")
    }

    func testUIKitLiveComposerHighlightingAppliesTokenColorsPreservesCaretAndResetsTypingAttributes() throws {
        let textView = ComposerKeyTextView()
        let baseFont = ComposerTextEditor.font
        let baseColor = UIColor.label
        let sample = "Neon $cxc-loop 파견해서 @file:App.swift"
        textView.font = baseFont
        textView.textColor = baseColor
        textView.text = sample
        let caret = NSRange(location: (sample as NSString).length, length: 0)
        textView.selectedRange = caret

        let applied = ComposerInlineTokens.applyLiveComposerHighlights(
            to: textView,
            baseFont: baseFont,
            baseTextColor: baseColor,
            isDark: false
        )
        XCTAssertTrue(applied)
        XCTAssertEqual(textView.selectedRange, caret, "Highlighting must preserve caret location")
        XCTAssertNil(textView.typingAttributes[.backgroundColor], "Base typingAttributes must never keep highlight background")

        let ns = sample as NSString
        let skillLoc = ns.range(of: "$cxc-loop").location
        let mentionLoc = ns.range(of: "@file:App.swift").location
        let plainLoc = ns.range(of: "파견해서").location
        XCTAssertNotNil(textView.textStorage.attribute(.backgroundColor, at: skillLoc, effectiveRange: nil))
        XCTAssertNotNil(textView.textStorage.attribute(.backgroundColor, at: mentionLoc, effectiveRange: nil))
        XCTAssertNil(textView.textStorage.attribute(.backgroundColor, at: plainLoc, effectiveRange: nil))
    }
    #endif
}
