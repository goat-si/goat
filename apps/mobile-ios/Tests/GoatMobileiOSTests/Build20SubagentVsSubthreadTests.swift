import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Red-first verification suite for iOS Build 20 P0 UX Lane:
/// Clear visual & structural distinction between Subagents (서브에이전트) and Launched Subthreads (하위 스레드)
/// ported faithfully from Desktop (`apps/web`) and RN (`apps/mobile` + `packages/client-runtime` + `packages/shared`):
///
/// Ground-truth references:
/// - `crates/goat2-contracts/src/card.rs:804-842` (`parent`, `launched_by`, `organized_parent_thread_id`, `side_chat_of`)
/// - `apps/web/src/components/Sidebar.logic.ts:675-730,918` (`isSidebarSubagentThread`, `isSideChatThread`)
/// - `packages/shared/src/threadLaunchState.ts:57-83` (`foldsUnderLauncher`, `isRemoteDelegatedChild`)
/// - `packages/client-runtime/src/state/launchFold.ts:68-100` (`foldsUnderLauncherRow`, `launchFoldParentKey`)
/// - `apps/web/src/components/chat/turnThreadTargets.ts:44-169` & `packages/shared/src/turnThreadTargets.ts:38-205`
/// - `apps/mobile/src/features/threads/TurnThreadCards.tsx:31-227`
/// - `apps/mobile/src/features/threads/ThreadAgentsSheet.tsx`, `SubagentRow.tsx`, `NativeChildWorkSheet.tsx`
@MainActor
final class Build20SubagentVsSubthreadTests: XCTestCase {

    // MARK: - 1. Canonical Classification (Subagent vs Delegated Task vs Launched Subthread vs Side Chat)

    func testCanonicalClassificationMatchesDesktopAndRNContracts() {
        let base = Date(timeIntervalSince1970: 1_800_000_000)

        // 1. Local task.create / thread.start subagent (`parent.threadId` + `lineageRelationship == "subagent"`)
        let localSubagent = ThreadSummary(
            id: "env-a::thr_sub_local",
            title: "Local Subagent",
            projectName: "goat",
            machineName: "Studio",
            previewText: "",
            runState: .running,
            unreadCount: 0,
            isPinned: false,
            machineID: "env-a",
            status: .working,
            updatedAt: base,
            lineageParentThreadID: "thr_parent",
            lineageRelationship: "subagent",
            parentThreadID: "thr_parent"
        )
        XCTAssertEqual(ThreadChildKind.classify(localSubagent), .subagent)

        // 2. Local direct parentThreadID even when lineageRelationship is absent
        let directParentSubagent = ThreadSummary(
            id: "env-a::thr_sub_direct",
            title: "Direct Parent Worker",
            projectName: "goat",
            machineName: "Studio",
            previewText: "",
            runState: .idle,
            unreadCount: 0,
            isPinned: false,
            machineID: "env-a",
            updatedAt: base,
            parentThreadID: "thr_parent"
        )
        XCTAssertEqual(ThreadChildKind.classify(directParentSubagent), .subagent)

        // 3. Remote delegated task (`launchedBy.kind == "launch"`, `via == "delegate_task"`, `environmentId != nil`)
        let remoteDelegated = ThreadSummary(
            id: "env-b::thr_sub_remote",
            title: "Remote Delegated Task",
            projectName: "goat",
            machineName: "MBP",
            previewText: "",
            runState: .running,
            unreadCount: 0,
            isPinned: false,
            machineID: "env-b",
            status: .working,
            updatedAt: base,
            launchedBy: "launch",
            launchedByVia: "delegate_task",
            launchedByEnvironmentID: "env-a",
            lineageParentThreadID: "thr_parent",
            lineageRelationship: "launch",
            launchOrigin: ThreadLaunchOrigin(
                kind: "launch",
                threadID: "thr_parent",
                environmentID: "env-a",
                via: "delegate_task"
            )
        )
        XCTAssertEqual(ThreadChildKind.classify(remoteDelegated), .subagent)

        // 4. Cold-start SQLite card shape for delegate_task (`launchOrigin == nil`, `launchedByVia == "delegate_task"`)
        let coldStartDelegated = ThreadSummary(
            id: "env-b::thr_sub_cold",
            title: "Cold Start Delegated",
            projectName: "goat",
            machineName: "MBP",
            previewText: "",
            runState: .idle,
            unreadCount: 0,
            isPinned: false,
            machineID: "env-b",
            updatedAt: base,
            launchedBy: "launch",
            launchedByVia: "delegate_task",
            launchedByEnvironmentID: "env-a",
            lineageParentThreadID: "thr_parent"
        )
        XCTAssertEqual(ThreadChildKind.classify(coldStartDelegated), .subagent)

        // 5. Launched subthread (`thread.launch`: `launchedBy.kind == "launch"`, `via == "thread_launch"`)
        let launchedSubthread = ThreadSummary(
            id: "env-a::thr_launch_1",
            title: "Launched Lane",
            projectName: "goat",
            machineName: "Studio",
            previewText: "",
            runState: .running,
            unreadCount: 0,
            isPinned: false,
            machineID: "env-a",
            status: .working,
            updatedAt: base,
            launchedBy: "launch",
            launchedByVia: "thread_launch",
            lineageParentThreadID: "thr_parent",
            lineageRelationship: "launch",
            launchOrigin: ThreadLaunchOrigin(
                kind: "launch",
                threadID: "thr_parent",
                environmentID: nil,
                via: "thread_launch"
            )
        )
        XCTAssertEqual(ThreadChildKind.classify(launchedSubthread), .subthread)

        // 6. Launched subthread without explicit `via` (older host / ssh_thread_launch / create_threads)
        let legacyLaunched = ThreadSummary(
            id: "env-b::thr_launch_legacy",
            title: "Legacy Launched Thread",
            projectName: "goat",
            machineName: "MBP",
            previewText: "",
            runState: .idle,
            unreadCount: 0,
            isPinned: false,
            machineID: "env-b",
            updatedAt: base,
            launchOrigin: ThreadLaunchOrigin(kind: "launch", threadID: "thr_parent", environmentID: "env-a", via: nil)
        )
        XCTAssertEqual(ThreadChildKind.classify(legacyLaunched), .subthread)

        // 7. Manually organized child (`organizedParent == .parent(...)`) -> `.subthread`
        let organizedChild = ThreadSummary(
            id: "env-a::thr_org_child",
            title: "Organized Child",
            projectName: "goat",
            machineName: "Studio",
            previewText: "",
            runState: .idle,
            unreadCount: 0,
            isPinned: false,
            machineID: "env-a",
            updatedAt: base,
            organizedParent: .parent("thr_parent")
        )
        XCTAssertEqual(ThreadChildKind.classify(organizedChild), .subthread)

        // 8. Side chat (`sideChatOfThreadID != nil`) MUST stay `.sideChat` and NEVER be misclassified as `.subagent`
        let sideChat = ThreadSummary(
            id: "env-a::thr_side_chat",
            title: "Quick Side Chat",
            projectName: "goat",
            machineName: "Studio",
            previewText: "",
            runState: .idle,
            unreadCount: 0,
            isPinned: false,
            machineID: "env-a",
            updatedAt: base,
            lineageParentThreadID: "thr_parent",
            lineageRelationship: "subagent",
            sideChatOfThreadID: "thr_parent",
            parentThreadID: "thr_parent"
        )
        XCTAssertEqual(ThreadChildKind.classify(sideChat), .sideChat)

        // 9. Top-level normal thread, fork, and promoted thread return `nil` (PHIL-02 Default Is Silent)
        let normalRoot = ThreadSummary(
            id: "env-a::thr_root",
            title: "Top Level",
            projectName: "goat",
            machineName: "Studio",
            previewText: "",
            runState: .idle,
            unreadCount: 0,
            isPinned: false,
            machineID: "env-a",
            updatedAt: base
        )
        let forkThread = ThreadSummary(
            id: "env-a::thr_fork",
            title: "Forked Thread",
            projectName: "goat",
            machineName: "Studio",
            previewText: "",
            runState: .idle,
            unreadCount: 0,
            isPinned: false,
            machineID: "env-a",
            updatedAt: base,
            lineageParentThreadID: "thr_root",
            lineageRelationship: "fork"
        )
        let promotedThread = ThreadSummary(
            id: "env-a::thr_promoted",
            title: "Promoted Thread",
            projectName: "goat",
            machineName: "Studio",
            previewText: "",
            runState: .idle,
            unreadCount: 0,
            isPinned: false,
            machineID: "env-a",
            updatedAt: base,
            launchedBy: "promotion",
            launchOrigin: ThreadLaunchOrigin(kind: "promotion", threadID: "thr_bot")
        )
        XCTAssertNil(ThreadChildKind.classify(normalRoot))
        XCTAssertNil(ThreadChildKind.classify(forkThread))
        XCTAssertNil(ThreadChildKind.classify(promotedThread))
    }

    // MARK: - 2. WCAG AA >= 4.5:1 Contrast, Non-Slop Icons & EN/KO Copy

    func testBadgeContrastMeetsWCAGAAAndIconsAreDistinctNonSlop() {
        let forbiddenSlopSymbols: Set<String> = [
            "sparkles", "brain", "brain.head.profile", "flame", "wand.and.stars", "arrow.triangle.branch",
        ]
        for kind in ThreadChildKind.allCases {
            let lightStyle = ThreadChildKindBadgeStyle.resolve(for: kind, isDark: false)
            let darkStyle = ThreadChildKindBadgeStyle.resolve(for: kind, isDark: true)

            XCTAssertGreaterThanOrEqual(
                lightStyle.foreground.contrastRatio(against: lightStyle.background),
                4.5,
                "Light \(kind) badge must meet WCAG AA >= 4.5:1"
            )
            XCTAssertGreaterThanOrEqual(
                darkStyle.foreground.contrastRatio(against: darkStyle.background),
                4.5,
                "Dark \(kind) badge must meet WCAG AA >= 4.5:1"
            )
            XCTAssertGreaterThanOrEqual(
                lightStyle.foreground.contrastRatio(against: GoatColorPalette.light.card),
                4.5,
                "Light \(kind) ink must remain legible against card surface"
            )
            XCTAssertGreaterThanOrEqual(
                darkStyle.foreground.contrastRatio(against: GoatColorPalette.dark.card),
                4.5,
                "Dark \(kind) ink must remain legible against card surface"
            )
            XCTAssertFalse(
                forbiddenSlopSymbols.contains(kind.systemImage),
                "\(kind) icon '\(kind.systemImage)' must avoid AI-slop and git-branch collisions"
            )
        }
        XCTAssertNotEqual(ThreadChildKind.subagent.systemImage, ThreadChildKind.subthread.systemImage)

        let en = Locale(identifier: "en")
        let ko = Locale(identifier: "ko")
        XCTAssertEqual(ThreadChildKind.subagent.localizedLabel(locale: en), "Subagent")
        XCTAssertEqual(ThreadChildKind.subagent.localizedLabel(locale: ko), "서브에이전트")
        XCTAssertEqual(ThreadChildKind.subthread.localizedLabel(locale: en), "Subthread")
        XCTAssertEqual(ThreadChildKind.subthread.localizedLabel(locale: ko), "하위 스레드")
        XCTAssertEqual(ThreadChildKind.sideChat.localizedLabel(locale: en), "Side chat")
        XCTAssertEqual(ThreadChildKind.sideChat.localizedLabel(locale: ko), "사이드 채팅")
        XCTAssertEqual(ThreadChildKind.readOnlyNativeBadgeLabel(locale: en), "Read-only")
        XCTAssertEqual(ThreadChildKind.readOnlyNativeBadgeLabel(locale: ko), "읽기 전용")
    }

    // MARK: - 3. Parent Fold Summary (Strict RN `launchGroupSummaryText` Parity — EN & KO)

    func testLaunchFoldSummaryMatchesPureRNLaunchGroupSummaryTextInENAndKO() throws {
        let en = Locale(identifier: "en")
        let ko = Locale(identifier: "ko")

        // Mixed children counts passed in MUST NEVER produce "(하위 스레드 X · 서브에이전트 Y)" or "서브에이전트" text
        let mixed = summarizeLaunchGroup(
            [.working, .attention, .finished, .finished, .finished],
            subagentCount: 2,
            subthreadCount: 3
        )
        XCTAssertNil(mixed.soleChildKind, "RN fold pill never renders a child-kind icon in Threads List")
        XCTAssertEqual(
            mixed.localizedDisplayText(locale: en),
            "5 threads · 1 running · 1 needs you"
        )
        XCTAssertEqual(
            mixed.localizedDisplayText(locale: ko),
            "스레드 5개 · 실행 중 1개 · 확인 필요 1개"
        )

        // Multiple needing attention -> English plural "need you"
        let twoNeed = summarizeLaunchGroup([.attention, .attention])
        XCTAssertEqual(twoNeed.localizedDisplayText(locale: en), "2 threads · 2 need you")
        XCTAssertEqual(twoNeed.localizedDisplayText(locale: ko), "스레드 2개 · 확인 필요 2개")

        // Single thread
        let single = summarizeLaunchGroup([.finished], subagentCount: 0, subthreadCount: 1)
        XCTAssertEqual(single.localizedDisplayText(locale: en), "1 thread")
        XCTAssertEqual(single.localizedDisplayText(locale: ko), "스레드 1개")

        // Partial loaded (host reports total 406, only 83 loaded) -> pure "스레드 406개 · 실행 중 3개", zero parenthetical breakdown!
        let partial = summarizeLaunchGroup(
            [.working, .working, .working, .finished],
            totalCount: 406,
            runningCount: 3,
            attentionCount: 0,
            subagentCount: 20,
            subthreadCount: 63
        )
        let partialKO = partial.localizedDisplayText(locale: ko)
        let partialEN = partial.localizedDisplayText(locale: en)
        XCTAssertEqual(partialKO, "스레드 406개 · 실행 중 3개")
        XCTAssertEqual(partialEN, "406 threads · 3 running")
        XCTAssertFalse(partialKO.contains("서브에이전트"))
        XCTAssertFalse(partialKO.contains("하위 스레드"))
        XCTAssertFalse(partialEN.contains("subagent"))
        XCTAssertFalse(partialEN.contains("subthread"))
    }

    func testThreadListPartitionExcludesAllLocalSubagentsAndUsesPureRNFoldSummary() throws {
        let base = Date(timeIntervalSince1970: 1_800_000_000)
        let parent = ThreadSummary(
            id: "env-a::thr_p",
            title: "Build 21 Coordinator",
            projectName: "goat",
            machineName: "Studio",
            previewText: "",
            runState: .idle,
            unreadCount: 0,
            isPinned: false,
            machineID: "env-a",
            updatedAt: base
        )
        let launched1 = ThreadSummary(
            id: "env-a::thr_l1",
            title: "iOS Lane",
            projectName: "goat",
            machineName: "Studio",
            previewText: "",
            runState: .running,
            unreadCount: 0,
            isPinned: false,
            machineID: "env-a",
            status: .working,
            updatedAt: base.addingTimeInterval(10),
            launchOrigin: ThreadLaunchOrigin(kind: "launch", threadID: "thr_p", via: "thread_launch")
        )
        let launched2 = ThreadSummary(
            id: "env-a::thr_l2",
            title: "Android Lane",
            projectName: "goat",
            machineName: "Studio",
            previewText: "",
            runState: .idle,
            unreadCount: 0,
            isPinned: false,
            machineID: "env-a",
            status: .ready,
            updatedAt: base.addingTimeInterval(20),
            launchOrigin: ThreadLaunchOrigin(kind: "launch", threadID: "thr_p", via: "thread_launch")
        )
        // Active local subagent MUST NEVER appear in Threads List (top-level or expanded), matching RN `threadListV2.ts:390`.
        let activeLocalSubagent = ThreadSummary(
            id: "env-a::thr_sub_active",
            title: "Active Local Subagent",
            projectName: "goat",
            machineName: "Studio",
            previewText: "",
            runState: .running,
            unreadCount: 0,
            isPinned: false,
            machineID: "env-a",
            status: .working,
            updatedAt: base.addingTimeInterval(40),
            lineageParentThreadID: "thr_p",
            lineageRelationship: "subagent",
            parentThreadID: "thr_p"
        )
        // A thread launched BY that hidden active subagent folds under `parent` via invisible owner-chain bridge (`launchFold.ts:95,140-165`).
        let launchedByActiveSubagent = ThreadSummary(
            id: "env-b::thr_via_sub",
            title: "Launched By Hidden Subagent",
            projectName: "goat",
            machineName: "MBP",
            previewText: "",
            runState: .running,
            unreadCount: 0,
            isPinned: false,
            machineID: "env-b",
            status: .working,
            updatedAt: base.addingTimeInterval(50),
            launchOrigin: ThreadLaunchOrigin(kind: "launch", threadID: "thr_sub_active", environmentID: "env-a", via: "thread_launch")
        )

        var input = ThreadListPartitionInput(threads: [parent, launched1, launched2, activeLocalSubagent, launchedByActiveSubagent])
        input.expandedLaunchGroups = [parent.id: true]
        let layout = ThreadListPartition.build(input)

        // Active local subagent MUST NOT appear anywhere in Threads List rows!
        XCTAssertFalse(layout.rows.contains { $0.id == activeLocalSubagent.id }, "Active local subagents must NEVER appear in Threads List")

        let group = try XCTUnwrap(layout.items.compactMap { item -> ThreadListLaunchGroupModel? in
            if case .launchGroup(let g) = item, g.parentID == parent.id { return g }
            return nil
        }.first)
        // Exactly 3 launched threads: launched1, launched2, and launchedByActiveSubagent (bridged through hidden subagent).
        XCTAssertEqual(group.summary.count, 3)
        XCTAssertEqual(group.summary.running, 2)
        XCTAssertNil(group.summary.soleChildKind)
        XCTAssertEqual(
            group.summary.localizedDisplayText(locale: Locale(identifier: "ko")),
            "스레드 3개 · 실행 중 2개"
        )
        XCTAssertEqual(
            group.summary.localizedDisplayText(locale: Locale(identifier: "en")),
            "3 threads · 2 running"
        )

        let expandedIDs = Set(layout.rows.filter { $0.depth == 1 }.map(\.id))
        XCTAssertEqual(expandedIDs, Set([launched1.id, launched2.id, launchedByActiveSubagent.id]))

        // Even during search, local subagents remain excluded (matching RN `threadListV2.ts:390` `listable`).
        var searchInput = ThreadListPartitionInput(threads: [parent, activeLocalSubagent, launched1])
        searchInput.searchQuery = "Subagent"
        let searchLayout = ThreadListPartition.build(searchInput)
        XCTAssertFalse(searchLayout.rows.contains { $0.id == activeLocalSubagent.id }, "Local subagents must stay hidden even during search")
    }

    // MARK: - 4. Thread Agents / Children Sheet Grouping & Live Runtime Store Ingestion

    func testLiveRuntimeStoreClassifiesLocalSubagentRemoteDelegateAndLaunchedSubthreadWhileExcludingSideChat() {
        let store = LiveThreadRuntimeStore()
        // 1. Local parent.threadId subagent
        store.handleFrame(
            "card_changed",
            root: [
                "card": [
                    "id": "thr_local_sub",
                    "title": "Local Auditor",
                    "status": "running",
                    "activeRunId": "run_sub",
                    "parent": ["threadId": "thr_parent"],
                ],
            ],
            environmentID: "env-a"
        )
        // 2. Remote delegate_task subagent launched from env-a
        store.handleFrame(
            "card_changed",
            root: [
                "card": [
                    "id": "thr_remote_sub",
                    "title": "Remote C-Gate",
                    "status": "running",
                    "machine": ["nodeId": "node-b", "name": "macbookpro2"],
                    "launchedBy": [
                        "kind": "launch",
                        "threadId": "thr_parent",
                        "environmentId": "env-a",
                        "via": "delegate_task",
                    ],
                ],
            ],
            environmentID: "env-a"
        )
        // 3. Launched subthread (`thread.launch`)
        store.handleFrame(
            "card_changed",
            root: [
                "card": [
                    "id": "thr_subthread_1",
                    "title": "iOS Build 20 Lane",
                    "status": "running",
                    "launchedBy": [
                        "kind": "launch",
                        "threadId": "thr_parent",
                        "via": "thread_launch",
                    ],
                ],
            ],
            environmentID: "env-a"
        )
        // 4. Side chat MUST NOT appear in childThreads
        store.handleFrame(
            "card_changed",
            root: [
                "card": [
                    "id": "thr_side",
                    "title": "Quick Question",
                    "status": "idle",
                    "sideChatOf": "thr_parent",
                    "parent": ["threadId": "thr_parent"],
                ],
            ],
            environmentID: "env-a"
        )

        let children = store.childThreads(environmentID: "env-a", parentRawThreadID: "thr_parent")
        let byID = Dictionary(uniqueKeysWithValues: children.map { ($0.rawThreadID, $0) })
        XCTAssertEqual(byID["thr_local_sub"]?.childKind, .subagent)
        XCTAssertEqual(byID["thr_remote_sub"]?.childKind, .subagent)
        XCTAssertEqual(byID["thr_remote_sub"]?.remoteHost, "macbookpro2")
        XCTAssertEqual(byID["thr_subthread_1"]?.childKind, .subthread)
        XCTAssertNil(byID["thr_side"], "Side chat must never be ingested as a subagent or subthread")
    }

    func testAgentsSheetExcludesLaunchedSubthreadsAndUsesPureRNAgentsTitle() {
        let now = Date(timeIntervalSince1970: 1_800_000_000)
        let localSub = AgentSnapshot(
            id: "a-sub", threadID: "thr_p", runID: "r1", title: "Code Reviewer", prompt: "Review diff",
            status: .running, progress: "Checking files", result: nil, childThreadID: "env-a::thr_sub",
            remoteHost: nil, remoteThreadID: nil, workflowName: nil, isWorkflow: false,
            origin: .appOwned, driver: "codex", nativeTaskID: nil, nativeRefStrong: false,
            startedAt: now, completedAt: nil, updatedAt: now, childKind: .subagent
        )
        let nativeReadOnly = AgentSnapshot(
            id: "a-native", threadID: "thr_p", runID: "r1", title: "Explore Agent", prompt: "Search repo",
            status: .completed, progress: nil, result: "Done", childThreadID: nil,
            remoteHost: nil, remoteThreadID: nil, workflowName: nil, isWorkflow: false,
            origin: .providerNative, driver: "claudeAgent", nativeTaskID: "nat-1", nativeRefStrong: true,
            startedAt: now, completedAt: now.addingTimeInterval(5), updatedAt: now.addingTimeInterval(5),
            childKind: .subagent
        )
        let launchedSubthread = AgentSnapshot(
            id: "a-launch", threadID: "thr_p", runID: "r1", title: "iOS Build 20 Lane", prompt: "Build UI",
            status: .running, progress: nil, result: nil, childThreadID: "env-a::thr_lane",
            remoteHost: nil, remoteThreadID: nil, workflowName: nil, isWorkflow: false,
            origin: .appOwned, driver: "antigravity", nativeTaskID: nil, nativeRefStrong: false,
            startedAt: now, completedAt: nil, updatedAt: now, childKind: .subthread
        )

        XCTAssertFalse(localSub.isReadOnlyNative)
        XCTAssertTrue(nativeReadOnly.isReadOnlyNative)
        XCTAssertFalse(launchedSubthread.isReadOnlyNative)

        let rowNative = resolveAgentRow(nativeReadOnly)
        XCTAssertEqual(rowNative.childKind, .subagent)
        XCTAssertTrue(rowNative.isReadOnlyNative)

        let ko = Locale(identifier: "ko")
        let en = Locale(identifier: "en")
        // Defense-in-depth: deriveAgentTurnRoster excludes launched subthreads completely!
        let roster = deriveAgentTurnRoster(
            runs: [AgentRun(id: "r1", status: .running, ordinal: 1, startedAt: now)],
            agents: [localSub, nativeReadOnly, launchedSubthread]
        )
        XCTAssertEqual(roster?.agents.map(\.id), ["a-native", "a-sub"])
        XCTAssertEqual(resolveAgentPillSegment(roster, locale: en)?.label, "1/2")
        XCTAssertEqual(resolveAgentPillSegment(roster, locale: en)?.accessibilityLabel, "1 of 2 agents working")

        let sectionsKO = ThreadAgentsGrouping.sections(for: [localSub, nativeReadOnly, launchedSubthread], locale: ko)
        XCTAssertEqual(sectionsKO.map(\.kind), [.subagent])
        XCTAssertEqual(sectionsKO[0].items.map(\.id), ["a-sub", "a-native"])

        // Pure RN ThreadAgentsSheet.tsx:160 title: always "Agents" / "에이전트"
        XCTAssertEqual(ThreadAgentsGrouping.sheetTitle(for: [localSub, launchedSubthread], locale: ko), "에이전트")
        XCTAssertEqual(ThreadAgentsGrouping.sheetTitle(for: [localSub, launchedSubthread], locale: en), "Agents")
        XCTAssertEqual(ThreadAgentsGrouping.sheetTitle(for: [localSub], locale: ko), "에이전트")
        XCTAssertEqual(ThreadAgentsGrouping.sheetTitle(for: [launchedSubthread], locale: ko), "에이전트")
    }

    // MARK: - 5. Inline TurnThreadCards Extraction & Feed Attachment (Desktop + RN Parity)

    func testTurnThreadCardsExtractionDistinguishesDelegateTaskSubagentFromThreadLaunchSubthread() throws {
        let now = Date(timeIntervalSince1970: 1_800_000_000)

        // 1. thread_created item -> `.subthread`
        let threadCreatedActivity = ThreadFeedActivity(
            id: "act-tc-1", createdAt: now, runID: "run-1",
            kind: .threadCreated, lifecycle: .completed, action: .threadCreate,
            label: "iOS Build 20 UI Lane",
            detail: "claude-opus-4-6",
            isProminentItem: true,
            notifiedChildThreadID: "thr_lane_ios",
            turnThreadCards: [ThreadFeedTurnThreadCard(
                threadID: "thr_lane_ios",
                title: "iOS Build 20 UI Lane",
                childKind: .subthread,
                via: .launch,
                hostLabel: "mac-studio",
                modelLabel: "claude-opus-4-6",
                placed: true
            )]
        )
        // 2. delegate_task dynamic tool -> `.subagent`
        let delegateTaskActivity = ThreadFeedActivity(
            id: "act-dt-1", createdAt: now.addingTimeInterval(2), runID: "run-1",
            kind: .dynamicTool, lifecycle: .completed, action: .other,
            label: "task.create",
            callText: #"{"title":"Neon C-Gate Review","host":"macbookpro2"}"#,
            detail: #"{"threadId":"thr_cgate_1","host":"macbookpro2","peerNodeId":"node-mbp2"}"#,
            delegatedChildID: "thr_cgate_1",
            turnThreadCards: [ThreadFeedTurnThreadCard(
                threadID: "thr_cgate_1",
                title: "Neon C-Gate Review",
                childKind: .subagent,
                via: .launch,
                hostLabel: "macbookpro2",
                nodeID: "node-mbp2",
                placed: true
            )]
        )
        // 3. thread.send to the SAME `thr_lane_ios` -> deduplicated into 1 card with `.launch` winning!
        let sendSameThreadActivity = ThreadFeedActivity(
            id: "act-send-1", createdAt: now.addingTimeInterval(3), runID: "run-1",
            kind: .dynamicTool, lifecycle: .completed, action: .other,
            label: "thread.send",
            turnThreadCards: [ThreadFeedTurnThreadCard(
                threadID: "thr_lane_ios",
                title: nil,
                childKind: .subthread,
                via: .send,
                hostLabel: "mac-studio",
                placed: true
            )]
        )
        let reply = ThreadFeedMessage(
            item: ThreadMessageItem(
                id: "msg-a1", role: .assistant, authorLabel: "GOAT",
                body: "Dispatched both the UI lane and the reviewer.", timestampLabel: "",
                isStreaming: false, createdAt: now.addingTimeInterval(5), updatedAt: now.addingTimeInterval(5)
            ),
            runID: "run-1",
            createdAt: now.addingTimeInterval(5)
        )
        let source = ThreadFeedSource(entries: [
            .activity(threadCreatedActivity),
            .activity(delegateTaskActivity),
            .activity(sendSameThreadActivity),
            .message(reply),
        ])

        let rows = ThreadFeedPresenter.rows(for: source, disclosure: ThreadFeedDisclosure(), timingKnown: true)
        let messageRow = try XCTUnwrap(rows.compactMap { row -> ThreadFeedMessageRow? in
            if case .message(let m) = row, m.id == "msg-a1" { return m }
            return nil
        }.first)
        XCTAssertTrue(messageRow.showsAssistantMeta)
        XCTAssertEqual(messageRow.turnThreadCards.count, 2, "Duplicate launch+send to same thread must merge into one card")
        XCTAssertEqual(messageRow.turnThreadCards[0].threadID, "thr_lane_ios")
        XCTAssertEqual(messageRow.turnThreadCards[0].childKind, .subthread)
        XCTAssertEqual(messageRow.turnThreadCards[0].via, .launch)
        XCTAssertEqual(messageRow.turnThreadCards[0].hostLabel, "mac-studio")
        XCTAssertEqual(messageRow.turnThreadCards[1].threadID, "thr_cgate_1")
        XCTAssertEqual(messageRow.turnThreadCards[1].childKind, .subagent)
        XCTAssertEqual(messageRow.turnThreadCards[1].hostLabel, "macbookpro2")
        XCTAssertEqual(messageRow.turnThreadCards[1].resolvedOpenThreadID, "goat2-remote:node-mbp2:thr_cgate_1")
        // P1-2: standalone `thread_created` row is suppressed once the closing assistant reply carries `turnThreadCards`
        let visibleThreadCreatedRows = rows.compactMap { row -> ThreadFeedActivity? in
            if case .workLog(let model) = row {
                return model.rows.first(where: { $0.activity.kind == .threadCreated })?.activity
            }
            return nil
        }
        XCTAssertTrue(visibleThreadCreatedRows.isEmpty, "thread_created must not double-render once TurnThreadCards cover the run")
    }

    func testCGateR1Regressions_NodeIDResolutionStopGuardMultiThreadMCPNamesAndLiveEnrichment() {
        // P0-1: Pen nodeId -> transport environmentID resolution + cards_reset/card_removed/archivedAt + composite key isolation
        let store = LiveThreadRuntimeStore()
        store.handleFrame("phone_hello", root: ["nodeId": "node-hub-pen", "environmentId": "env-hub"], environmentID: "env-hub")
        store.handleFrame(
            "card_changed",
            root: [
                "card": [
                    "id": "thr_same_id",
                    "title": "Remote Delegate On MBP2",
                    "status": "running",
                    "machine": ["nodeId": "node-mbp2", "name": "macbookpro2"],
                    "launchedBy": ["kind": "launch", "threadId": "thr_parent", "environmentId": "node-hub-pen", "via": "delegate_task"],
                ],
            ],
            environmentID: "env-hub"
        )
        store.handleFrame(
            "card_changed",
            root: [
                "card": [
                    "id": "thr_same_id",
                    "title": "Remote Launch On Studio",
                    "status": "running",
                    "machine": ["nodeId": "node-studio", "name": "mac-studio"],
                    "launchedBy": ["kind": "launch", "threadId": "thr_parent", "environmentId": "node-hub-pen", "via": "thread_launch"],
                ],
            ],
            environmentID: "env-hub"
        )
        let children = store.childThreads(environmentID: "env-hub", parentRawThreadID: "thr_parent")
        XCTAssertEqual(children.count, 2, "Composite (childEnv, rawID) key must prevent cross-host collisions and resolve Pen nodeId")
        XCTAssertEqual(Set(children.map(\.childKind)), [.subagent, .subthread])

        // card_removed & archivedAt evict remote children from parent's bucket
        store.handleFrame("card_removed", root: ["threadId": "thr_same_id", "machine": ["nodeId": "node-mbp2"]], environmentID: "env-hub")
        XCTAssertEqual(store.childThreads(environmentID: "env-hub", parentRawThreadID: "thr_parent").count, 1)
        store.handleFrame(
            "card_changed",
            root: ["card": ["id": "thr_same_id", "archivedAt": "2026-12-22T00:00:00Z", "machine": ["nodeId": "node-studio"]]],
            environmentID: "env-hub"
        )
        XCTAssertTrue(store.childThreads(environmentID: "env-hub", parentRawThreadID: "thr_parent").isEmpty)

        // P0-2: Launched subthreads NEVER expose stop_agents target AND are excluded from deriveAgentTurnRoster
        let now = Date(timeIntervalSince1970: 1_800_000_000)
        let runningSubthread = AgentSnapshot(
            id: "thr_subthread", threadID: "thr_parent", runID: "r1", title: nil, prompt: "",
            status: .running, progress: nil, result: nil, childThreadID: "env-hub::thr_subthread",
            remoteHost: nil, remoteThreadID: nil, workflowName: nil, isWorkflow: false,
            origin: .appOwned, driver: nil, nativeTaskID: nil, nativeRefStrong: false,
            startedAt: now, completedAt: nil, updatedAt: now, childKind: .subthread
        )
        XCTAssertNil(resolveAgentStopTarget(runningSubthread), "Launched subthreads must not offer stop_agents Stop button")
        let subthreadRoster = deriveAgentTurnRoster(runs: [AgentRun(id: "r1", status: .running, ordinal: 1, startedAt: now)], agents: [runningSubthread])
        XCTAssertNil(subthreadRoster, "Launched subthreads must never appear in the turn subagents roster or floating pill")

        // P0-4 & P1-1 & P1-4: MCP-namespaced names, {name, arguments}, create_threads multi-card, outputOmitted, local host suppression & dedup
        let multi = TurnThreadCardsExtractor.parseDynamicToolCards(
            toolName: "mcp__goat__create_threads",
            inputObj: ["host": "local-mbp"],
            outputRaw: #"{"threads":[{"threadId":"t1","title":"One","host":"local-mbp"},{"threadId":"t2","title":"Two","host":"studio","peerNodeId":"node-s"}]}"#,
            outputMeta: nil
        )
        XCTAssertEqual(multi.map(\.threadID), ["t1", "t2"])
        XCTAssertNil(multi[0].hostLabel, "Local launch with peerNodeId == nil must not stamp local hostLabel")
        XCTAssertEqual(multi[1].hostLabel, "studio")
        XCTAssertEqual(multi[1].resolvedOpenThreadID, "goat2-remote:node-s:t2")

        let dotNamespaced = TurnThreadCardsExtractor.parseDynamicToolCards(
            toolName: "goat.goat_call",
            inputObj: ["name": "delegate_task", "arguments": #"{"title":"Audit"}"#],
            outputRaw: nil,
            outputMeta: ["threads": ["t_omitted"]],
            sourceItemID: "item-99",
            outputOmitted: true
        )
        XCTAssertEqual(dotNamespaced.count, 1)
        XCTAssertEqual(dotNamespaced[0].childKind, .subagent)
        XCTAssertFalse(dotNamespaced[0].placed)
        XCTAssertEqual(dotNamespaced[0].pendingSourceItemID, "item-99")
        let kept = TurnThreadCardsExtractor.keptResultPlace(
            threadID: "t_omitted",
            keptOutputRaw: #"{"status":"ok","value":{"threadId":"t_omitted","host":"studio","peerNodeId":"node-s"}}"#
        )
        XCTAssertEqual(kept?.hostLabel, "studio")
        XCTAssertEqual(kept?.nodeID, "node-s")

        // P1-4: Unplaced local thread_created MUST NOT merge with a remote send to another machine
        let unplacedLocal = ThreadFeedTurnThreadCard(threadID: "t_dup", title: "Local", childKind: .subthread, via: .launch, placed: false)
        let remoteSend = ThreadFeedTurnThreadCard(threadID: "t_dup", title: nil, childKind: .subthread, via: .send, hostLabel: "studio", nodeID: "node-s", placed: true)
        XCTAssertEqual(TurnThreadCardsExtractor.deduplicateAndMerge([unplacedLocal, remoteSend]).count, 2)

        // P2-1: Promoted thread with stray `via` stays nil; legacy SQLite `launchedBy` thread ID classifies as `.subthread`
        XCTAssertNil(ThreadChildKind.classify(
            sideChatOfThreadID: nil, parentThreadID: nil, lineageRelationship: nil,
            launchedByKind: "promotion", launchedByVia: "delegate_task"
        ))
        XCTAssertEqual(ThreadChildKind.classify(
            sideChatOfThreadID: nil, parentThreadID: nil, lineageRelationship: nil,
            launchedByKind: "thr_parent_legacy", launchedByVia: nil
        ), .subthread)

        // P2-2: Live ThreadSummary enrichment populates live status, title, excerpt, and unique scoped open ID
        let liveThread = ThreadSummary(
            id: "node-s::t2", title: "Live Studio Lane", projectName: "goat", machineName: "studio",
            previewText: "Tests green", runState: .running, unreadCount: 0, isPinned: false,
            machineID: "node-s", status: .working, updatedAt: now
        )
        let matched = TurnThreadCardsExtractor.matchLiveThread(for: multi[1], in: [liveThread])
        let enriched = multi[1].enriched(with: matched)
        XCTAssertEqual(enriched.title, "Live Studio Lane")
        XCTAssertEqual(enriched.status, .working)
        XCTAssertEqual(enriched.excerpt, "Tests green")
        XCTAssertEqual(enriched.resolvedOpenThreadID, "node-s::t2")

        // R2 P2-1: host-only remote send without peerNodeId recovers host from kept output AND preserves live scoped ID
        let keptSend = TurnThreadCardsExtractor.keptResultPlace(
            threadID: "t_send",
            keptOutputRaw: #"{"status":"ok","value":{"threadId":"t_send","host":"studio"}}"#,
            via: .send
        )
        XCTAssertEqual(keptSend?.hostLabel, "studio")
        XCTAssertNil(keptSend?.nodeID)
        let hostOnlySendCard = ThreadFeedTurnThreadCard(threadID: "t_send", title: nil, childKind: .subthread, via: .send, hostLabel: "studio", nodeID: nil)
        let liveSend = ThreadSummary(
            id: "env-studio::t_send", title: "Remote Send Target", projectName: "goat", machineName: "studio",
            previewText: "", runState: .idle, unreadCount: 0, isPinned: false, machineID: "env-studio", updatedAt: now
        )
        let enrichedHostOnly = hostOnlySendCard.enriched(with: TurnThreadCardsExtractor.matchLiveThread(for: hostOnlySendCard, in: [liveSend]))
        XCTAssertEqual(enrichedHostOnly.resolvedOpenThreadID, "env-studio::t_send")

        // R2 P1-1: During a live/streaming run, `thread_created` stays visible because `TurnThreadCards` are not yet rendered
        let streamingTC = ThreadFeedActivity(
            id: "act-tc-live", createdAt: now, runID: "run-live",
            kind: .threadCreated, lifecycle: .completed, action: .threadCreate,
            label: "Streaming Launch", isProminentItem: true, notifiedChildThreadID: "thr_live_child",
            turnThreadCards: [ThreadFeedTurnThreadCard(threadID: "thr_live_child", title: "Streaming Launch", childKind: .subthread, via: .launch)]
        )
        let streamingReply = ThreadFeedMessage(
            item: ThreadMessageItem(
                id: "msg-live", role: .assistant, authorLabel: "GOAT", body: "Working...",
                timestampLabel: "", isStreaming: true, createdAt: now.addingTimeInterval(1), updatedAt: now.addingTimeInterval(1)
            ),
            runID: "run-live",
            createdAt: now.addingTimeInterval(1)
        )
        let liveSource = ThreadFeedSource(
            entries: [.activity(streamingTC), .message(streamingReply)],
            latestRun: ThreadFeedRun(runID: "run-live", status: .running, startedAt: now),
            activeWorkStartedAt: now
        )
        let liveRows = ThreadFeedPresenter.rows(for: liveSource, disclosure: ThreadFeedDisclosure(), timingKnown: true)
        let stillVisibleTC = liveRows.contains { row in
            if case .workLog(let model) = row { return model.rows.contains { $0.activity.id == "act-tc-live" } }
            return false
        }
        XCTAssertTrue(stillVisibleTC, "thread_created must stay visible while the run is still active/streaming")
    }

    func testCGateR2_DuplicateRemoteHostDisplayNamesRemainSymmetricallyOpenable() async throws {
        let bridge = FakeNativeClientBridge()
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        let client = LiveGoatCoreClient(bridge: bridge, identity: .dev, machineStore: store, enableNetworkMonitor: false)
        client.lock.withLock {
            client.activeMachineID = "env-hub"
            client.socketIDByEnv["env-hub"] = "sock-hub"
        }
        client.frames.botSettings.runtimeStore.handleFrame(
            "card_changed",
            root: [
                "card": [
                    "id": "thr_c1", "title": "Child On MBP 1", "status": "running",
                    "machine": ["nodeId": "node-mbp-1", "name": "MacBook Pro"],
                    "launchedBy": ["kind": "launch", "threadId": "thr_parent", "environmentId": "env-hub", "via": "delegate_task"],
                ],
            ],
            environmentID: "env-hub"
        )
        client.frames.botSettings.runtimeStore.handleFrame(
            "card_changed",
            root: [
                "card": [
                    "id": "thr_c2", "title": "Child On MBP 2", "status": "running",
                    "machine": ["nodeId": "node-mbp-2", "name": "MacBook Pro"],
                    "launchedBy": ["kind": "launch", "threadId": "thr_parent", "environmentId": "env-hub", "via": "delegate_task"],
                ],
            ],
            environmentID: "env-hub"
        )
        var roster: ThreadAgentRoster?
        for try await value in client.subscribeThreadAgents(environmentID: "env-hub", threadID: "thr_parent") {
            roster = value
            break
        }
        let unwrapped = try XCTUnwrap(roster)
        XCTAssertEqual(unwrapped.agents.count, 2)
        for agent in unwrapped.agents {
            let target = resolveAgentOpenTarget(agent, environmentID: "env-hub", resolveHost: { unwrapped.hostEnvironments[$0] })
            XCTAssertNotNil(target, "Every colliding peer child (\(agent.id)) must remain openable via its canonical environmentID")
        }
    }

    // MARK: - 5b. Build 21 Strict RN Parity: Floating Capsule 1/419 Fix & Turn Run Scoping

    func testBuild21StrictRNParity_FloatingCapsuleExcludes419LaunchedSubthreadsAndHistoricalSettledChildren() async throws {
        let bridge = FakeNativeClientBridge()
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        let client = LiveGoatCoreClient(bridge: bridge, identity: .dev, machineStore: store, enableNetworkMonitor: false)
        client.lock.withLock {
            client.activeMachineID = "env-hub"
            client.socketIDByEnv["env-hub"] = "sock-hub"
        }
        let runtime = client.frames.botSettings.runtimeStore

        // Parent thread is in active run `run-21`
        runtime.handleFrame(
            "thread_reset",
            root: [
                "threadId": "thr_coord",
                "fold": ["activeRunId": "run-21"],
                "lines": [
                    ["type": "run.started", "runId": "run-1", "at": "2026-12-21T01:00:00Z"],
                    ["type": "child.started", "runId": "run-1", "childThreadId": "thr_old_sub_0", "task": "Old audit", "at": "2026-12-21T01:00:05Z"],
                    ["type": "run.finished", "runId": "run-1", "outcome": "completed", "at": "2026-12-21T01:05:00Z"],
                    ["type": "run.started", "runId": "run-21", "at": "2026-12-22T00:00:00Z"],
                    ["type": "child.started", "runId": "run-21", "childThreadId": "thr_live_sub", "task": "Current audit", "at": "2026-12-22T00:00:05Z"],
                ],
            ],
            environmentID: "env-hub"
        )

        // 419 historical launched subthreads (`thread.launch`) — MUST NEVER enter the Agents pill or sheet!
        for i in 0..<419 {
            runtime.handleFrame(
                "card_changed",
                root: [
                    "card": [
                        "id": "thr_launched_\(i)",
                        "title": "Lane \(i)",
                        "status": "idle",
                        "launchedBy": ["kind": "launch", "threadId": "thr_coord", "via": "thread_launch"],
                    ],
                ],
                environmentID: "env-hub"
            )
        }
        // 20 historical settled local subagents from earlier turns — MUST NOT be stamped with `run-21`!
        for i in 0..<20 {
            runtime.handleFrame(
                "card_changed",
                root: [
                    "card": [
                        "id": "thr_old_sub_\(i)",
                        "title": "Historical Subagent \(i)",
                        "status": "idle",
                        "parent": ["threadId": "thr_coord"],
                    ],
                ],
                environmentID: "env-hub"
            )
        }
        // 1 currently active subagent in `run-21`
        runtime.handleFrame(
            "card_changed",
            root: [
                "card": [
                    "id": "thr_live_sub",
                    "title": "Live Subagent",
                    "status": "running",
                    "activeRunId": "child-run-99",
                    "parent": ["threadId": "thr_coord"],
                ],
            ],
            environmentID: "env-hub"
        )

        var roster: ThreadAgentRoster?
        for try await value in client.subscribeThreadAgents(environmentID: "env-hub", threadID: "thr_coord") {
            roster = value
            break
        }
        let unwrapped = try XCTUnwrap(roster)
        XCTAssertTrue(unwrapped.agents.allSatisfy { $0.childKind == .subagent }, "Launched subthreads must never enter ThreadAgentRoster")
        let turn = try XCTUnwrap(deriveAgentTurnRoster(runs: unwrapped.runs, agents: unwrapped.agents))
        XCTAssertEqual(turn.agents.map(\.id), ["thr_live_sub"], "Only the current turn's active subagent belongs in the turn roster")
        XCTAssertEqual(turn.liveCount, 1)
        let pill = try XCTUnwrap(resolveAgentPillSegment(turn))
        XCTAssertEqual(pill.label, "1/1", "419 launched subthreads + 20 historical subagents + 1 active subagent must show 1/1, NOT 1/419")

        // When `thr_live_sub` completes and `run-21` finishes (no newer turn yet), pill shows "1 done" / "1개 완료".
        runtime.handleFrame(
            "card_changed",
            root: [
                "card": [
                    "id": "thr_live_sub",
                    "title": "Live Subagent",
                    "status": "idle",
                    "parent": ["threadId": "thr_coord"],
                ],
            ],
            environmentID: "env-hub"
        )
        runtime.handleFrame(
            "thread_event",
            root: [
                "threadId": "thr_coord",
                "line": ["type": "run.finished", "runId": "run-21", "outcome": "completed", "at": "2026-12-22T00:05:00Z"],
            ],
            environmentID: "env-hub"
        )
        var settledRoster: ThreadAgentRoster?
        for try await value in client.subscribeThreadAgents(environmentID: "env-hub", threadID: "thr_coord") {
            settledRoster = value
            break
        }
        let settledUnwrapped = try XCTUnwrap(settledRoster)
        let settledTurn = try XCTUnwrap(deriveAgentTurnRoster(runs: settledUnwrapped.runs, agents: settledUnwrapped.agents))
        XCTAssertEqual(settledTurn.agents.map(\.id), ["thr_live_sub"])
        XCTAssertEqual(settledTurn.liveCount, 0)
        XCTAssertEqual(settledTurn.settledCount, 1)
        XCTAssertEqual(resolveAgentPillSegment(settledTurn, locale: Locale(identifier: "en"))?.label, "1 done")
        XCTAssertEqual(resolveAgentPillSegment(settledTurn, locale: Locale(identifier: "ko"))?.label, "1개 완료")

        // Once a later turn `run-22` starts and completes with NO subagents, pill MUST hide (`nil`)!
        runtime.handleFrame(
            "thread_event_batch",
            root: [
                "threadId": "thr_coord",
                "lines": [
                    ["type": "run.started", "runId": "run-22", "at": "2026-12-22T00:10:00Z"],
                    ["type": "run.finished", "runId": "run-22", "outcome": "completed", "at": "2026-12-22T00:11:00Z"],
                ],
            ],
            environmentID: "env-hub"
        )
        var afterLaterTurnRoster: ThreadAgentRoster?
        for try await value in client.subscribeThreadAgents(environmentID: "env-hub", threadID: "thr_coord") {
            afterLaterTurnRoster = value
            break
        }
        let afterLaterTurn = try XCTUnwrap(afterLaterTurnRoster)
        let laterTurnDerived = deriveAgentTurnRoster(runs: afterLaterTurn.runs, agents: afterLaterTurn.agents)
        XCTAssertNil(resolveAgentPillSegment(laterTurnDerived), "Stale finished subagents must hide once a newer turn completes")
    }

    func testBuild21StrictRNParity_NoLoudChildKindPillBadgesInListOrInlineSurfaces() throws {
        let root = URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .appendingPathComponent("Sources")
        let checkedRelativePaths = [
            "Features/Threads/List/ThreadRowView.swift",
            "Features/Threads/Detail/TurnThreadCards.swift",
            "Features/Threads/Detail/ThreadWorkActivityRowView.swift",
            "Features/Threads/Detail/ThreadWorkLogHeaderViews.swift",
            "Features/Threads/Agents/SubagentTreeAndLaunchFoldView.swift",
            "Features/Threads/Agents/ThreadAgentsRouteScreen.swift",
        ]
        for rel in checkedRelativePaths {
            let source = try String(contentsOf: root.appendingPathComponent(rel), encoding: .utf8)
            XCTAssertFalse(
                source.contains("ThreadChildKindBadge("),
                "\(rel) must not render ThreadChildKindBadge pills (RN/Web parity)"
            )
            XCTAssertFalse(
                source.contains("ThreadReadOnlyNativeBadge("),
                "\(rel) must not render ThreadReadOnlyNativeBadge pills (RN/Web parity)"
            )
        }
    }

    func testBuild21CGateR1Fixes_CaughtUpRunsRemoteRelayedThreadsSeqMonotonicityAndKoreanVoiceOver() async throws {
        let bridge = FakeNativeClientBridge()
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        let client = LiveGoatCoreClient(bridge: bridge, identity: .dev, machineStore: store, enableNetworkMonitor: false)
        client.lock.withLock {
            client.activeMachineID = "env-hub"
            client.socketIDByEnv["env-hub"] = "sock-hub"
        }
        let runtime = client.frames.botSettings.runtimeStore

        // P1-1(1) & (2): Live `thread_caught_up` with `card` (NO `fold`) settles active runs & preserves `latestRunId: "run-42"`
        // so settled native agents from `run-42` show `"1 done"` / `"1개 완료"` (never hidden by a fabricated `"run-..."`).
        runtime.handleFrame(
            "thread_event",
            root: ["threadId": "thr_cu", "line": ["type": "run.started", "runId": "run-42", "at": "2026-12-22T00:00:00Z"]],
            environmentID: "env-hub"
        )
        runtime.handleFrame(
            "thread_caught_up",
            root: [
                "threadId": "thr_cu",
                "cursor": "10",
                "card": [
                    "id": "thr_cu",
                    "status": "idle",
                    "latestRunId": "run-42",
                    "latestRunOutcome": "completed",
                    "latestRunCompletedAt": "2026-12-22T00:01:00Z",
                ],
                "nativeAgents": [[
                    "subagentId": "nat-42",
                    "driver": "claudeAgent",
                    "runId": "run-42",
                    "status": "completed",
                    "title": "Code Explorer",
                    "lastAt": "2026-12-22T00:00:55Z",
                ]],
            ],
            environmentID: "env-hub"
        )
        var cuRoster: ThreadAgentRoster?
        for try await value in client.subscribeThreadAgents(environmentID: "env-hub", threadID: "thr_cu") {
            cuRoster = value
            break
        }
        let cu = try XCTUnwrap(cuRoster)
        XCTAssertTrue(cu.runs.allSatisfy { !$0.status.isActive }, "Idle thread_caught_up with card must settle active runs")
        let cuTurn = try XCTUnwrap(deriveAgentTurnRoster(runs: cu.runs, agents: cu.agents))
        XCTAssertFalse(cuTurn.turnActive)
        XCTAssertTrue(cuTurn.latestTurn)
        let cuPill = try XCTUnwrap(resolveAgentPillSegment(cuTurn))
        XCTAssertEqual(cuPill.label, "1 done")
        XCTAssertEqual(cuPill.localizedLabel(locale: Locale(identifier: "ko")), "1개 완료")
        // P2-2: Korean VoiceOver accessibility label matches localized visible pill
        XCTAssertEqual(cuPill.localizedAccessibilityLabel(locale: Locale(identifier: "ko")), "에이전트 1개 완료")
        let livePill = AgentPillSegment(label: "1/3", accessibilityLabel: "1 of 3 agents working")
        XCTAssertEqual(livePill.localizedAccessibilityLabel(locale: Locale(identifier: "ko")), "에이전트 3개 중 1개 실행 중")

        // P1-1(3): Historical settled subagent cards with NO `child.started` draft and NO parent card never leak `"N done"`,
        // and stale runless settled native agents from before a newer turn do not haunt later idle turns.
        runtime.handleFrame(
            "card_changed",
            root: ["card": ["id": "thr_old_only", "title": "Old Worker", "status": "idle", "parent": ["threadId": "thr_empty_parent"]]],
            environmentID: "env-hub"
        )
        var emptyParentRoster: ThreadAgentRoster?
        for try await value in client.subscribeThreadAgents(environmentID: "env-hub", threadID: "thr_empty_parent") {
            emptyParentRoster = value
            break
        }
        XCTAssertTrue(try XCTUnwrap(emptyParentRoster).agents.isEmpty, "Unmatched historical settled child cards must not leak into idle Agents pill")

        runtime.handleFrame(
            "thread_caught_up",
            root: [
                "threadId": "thr_runless",
                "cursor": "2",
                "card": ["id": "thr_runless", "status": "idle", "latestRunId": "run-newer", "latestRunCompletedAt": "2026-12-22T02:00:00Z"],
                "nativeAgents": [[
                    "subagentId": "nat-old-runless",
                    "driver": "codex",
                    "runId": "",
                    "status": "completed",
                    "title": "Old Runless",
                    "lastAt": "2026-12-22T01:00:00Z",
                ]],
            ],
            environmentID: "env-hub"
        )
        var runlessRoster: ThreadAgentRoster?
        for try await value in client.subscribeThreadAgents(environmentID: "env-hub", threadID: "thr_runless") {
            runlessRoster = value
            break
        }
        XCTAssertTrue(try XCTUnwrap(runlessRoster).agents.isEmpty, "Stale runless settled native agent older than latest started run must not haunt idle turns")

        // P1-2 & P2-1: Hub-relayed remote thread (`goat2-remote:node-mbp2:thr_remote_coord`), nodeId -> transportEnv migration,
        // remote-prefixed `childThreadId` normalization, and `seq` monotonicity on `child.started`.
        runtime.handleFrame(
            "thread_event_batch",
            root: [
                "threadId": "thr_remote_coord",
                "machine": ["nodeId": "node-mbp2", "name": "macbookpro2"],
                "lines": [
                    ["seq": 10, "type": "run.started", "runId": "run-r2", "at": "2026-12-22T03:00:00Z"],
                    ["seq": 11, "type": "child.started", "runId": "run-r2", "childThreadId": "goat2-remote:node-mbp2:thr_rsub", "task": "Newer"],
                    // Older out-of-order replay (seq 5 < 11) MUST NOT clobber `run-r2`!
                    ["seq": 5, "type": "child.started", "runId": "run-r1-stale", "childThreadId": "thr_rsub", "task": "Older"],
                ],
            ],
            environmentID: "env-hub"
        )
        runtime.handleFrame(
            "card_changed",
            root: [
                "card": [
                    "id": "thr_rsub",
                    "title": "Remote Active Subagent",
                    "status": "running",
                    "machine": ["nodeId": "node-mbp2", "name": "macbookpro2"],
                    "parent": ["threadId": "thr_remote_coord"],
                ],
            ],
            environmentID: "env-hub"
        )
        // Migrate nodeId -> transport env after frames already arrived
        runtime.recordLocalNodeID("node-mbp2", forTransport: "env-mbp2")

        var remoteRoster: ThreadAgentRoster?
        for try await value in client.subscribeThreadAgents(environmentID: "env-hub", threadID: "goat2-remote:node-mbp2:thr_remote_coord") {
            remoteRoster = value
            break
        }
        let remoteUnwrapped = try XCTUnwrap(remoteRoster)
        XCTAssertEqual(remoteUnwrapped.agents.map(\.id), ["thr_rsub"])
        XCTAssertEqual(remoteUnwrapped.agents.first?.threadID, "goat2-remote:node-mbp2:thr_remote_coord", "AgentSnapshot.threadID must preserve goat2-remote prefix so stopThreadAgent routes to the remote peer")
        XCTAssertEqual(remoteUnwrapped.agents.first?.runID, "run-r2", "Out-of-order seq 5 child.started must not overwrite seq 11 run-r2")
        let remoteTurn = try XCTUnwrap(deriveAgentTurnRoster(runs: remoteUnwrapped.runs, agents: remoteUnwrapped.agents))
        XCTAssertEqual(resolveAgentPillSegment(remoteTurn)?.label, "1/1")

        // P1-R2-1: `stopThreadAgent` on a hub-relayed remote thread resolves targets and includes `"machine"` + `"threadId"`.
        runtime.handleFrame(
            "card_changed",
            root: [
                "card": [
                    "id": "thr_rsub",
                    "title": "Remote Active Subagent",
                    "status": "running",
                    "activeRunId": "child-run-r2",
                    "machine": ["nodeId": "node-mbp2", "name": "macbookpro2"],
                    "parent": ["threadId": "thr_remote_coord"],
                ],
            ],
            environmentID: "env-hub"
        )
        bridge.rpcResponder = { _, _ in (true, #"{"stopAgents":[]}"#, nil) }
        let stopTarget = try XCTUnwrap(resolveAgentStopTarget(try XCTUnwrap(remoteUnwrapped.agents.first)))
        try await client.stopThreadAgent(environmentID: "env-hub", target: stopTarget)
        let stopRPC = try XCTUnwrap(bridge.recordedRPCs.last(where: { $0.method == "stop_agents" }))
        let params = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(stopRPC.paramsJSON))
        XCTAssertEqual(params["threadId"] as? String, "thr_remote_coord")
        let machineObj = try XCTUnwrap(params["machine"] as? [String: Any])
        XCTAssertEqual(machineObj["nodeId"] as? String, "node-mbp2")

        // P2-R2-1: `.rolledBack` terminal status must NOT be overwritten by later `card_changed` / `thread_caught_up` / `checkpoint`
        // carrying `latestRunId` without an explicit `latestRunOutcome`.
        runtime.handleFrame(
            "thread_event_batch",
            root: [
                "threadId": "thr_rb",
                "lines": [
                    ["type": "run.started", "runId": "run-rb", "at": "2026-12-22T04:00:00Z"],
                    ["type": "run.finished", "runId": "run-rb", "outcome": "rolled_back", "at": "2026-12-22T04:01:00Z"],
                ],
            ],
            environmentID: "env-hub"
        )
        runtime.handleFrame(
            "card_changed",
            root: ["card": ["id": "thr_rb", "status": "idle", "latestRunId": "run-rb"]],
            environmentID: "env-hub"
        )
        runtime.handleFrame(
            "thread_event",
            root: ["threadId": "thr_rb", "line": ["type": "checkpoint", "fold": ["latestRunId": "run-rb"]]],
            environmentID: "env-hub"
        )
        XCTAssertEqual(runtime.runs(environmentID: "env-hub", rawThreadID: "thr_rb").first?.status, .rolledBack)
    }

    func testTurnThreadCardJSONExtractionParsesGoatCallDelegateTaskAndThreadLaunch() {
        // 1. goat_call wrapping thread.launch
        let launchCard = TurnThreadCardsExtractor.parseDynamicToolCard(
            toolName: "goat_call",
            inputObj: [
                "path": "thread.launch",
                "args": ["title": "Android Lane", "host": "lidge"],
            ],
            outputRaw: #"{"status":"ok","value":{"threadId":"thr_and_1","host":"lidge","peerNodeId":"node-lidge"}}"#,
            outputMeta: nil
        )
        XCTAssertEqual(launchCard?.threadID, "thr_and_1")
        XCTAssertEqual(launchCard?.title, "Android Lane")
        XCTAssertEqual(launchCard?.childKind, .subthread)
        XCTAssertEqual(launchCard?.via, .launch)
        XCTAssertEqual(launchCard?.hostLabel, "lidge")
        XCTAssertEqual(launchCard?.nodeID, "node-lidge")

        // 2. Direct delegate_task / task.create -> `.subagent`
        let taskCard = TurnThreadCardsExtractor.parseDynamicToolCard(
            toolName: "delegate_task",
            inputObj: ["title": "Audit Store"],
            outputRaw: #"{"threadId":"thr_task_9"}"#,
            outputMeta: nil
        )
        XCTAssertEqual(taskCard?.threadID, "thr_task_9")
        XCTAssertEqual(taskCard?.title, "Audit Store")
        XCTAssertEqual(taskCard?.childKind, .subagent)
        XCTAssertEqual(taskCard?.via, .launch)

        // 3. goat_call wrapping task.create -> `.subagent`
        let goatCallTask = TurnThreadCardsExtractor.parseDynamicToolCard(
            toolName: "goat_call",
            inputObj: ["path": "task.create", "args": ["title": "Verify Perf"]],
            outputRaw: #"{"status":"ok","value":{"thread":{"threadId":"thr_task_10"}}}"#,
            outputMeta: nil
        )
        XCTAssertEqual(goatCallTask?.threadID, "thr_task_10")
        XCTAssertEqual(goatCallTask?.childKind, .subagent)
    }

    // MARK: - 6. SwiftUI Headless Render Proof (Light & Dark, EN & KO)

    func testSwiftUISurfacesRenderCleanlyInLightAndDarkAndKorean() throws {
        let now = Date(timeIntervalSince1970: 1_800_000_000)
        let subagentThread = ThreadSummary(
            id: "env-a::thr_sub", title: "Code Auditor", projectName: "goat", machineName: "Studio",
            previewText: "", runState: .running, unreadCount: 0, isPinned: false, machineID: "env-a",
            status: .working, updatedAt: now, lineageParentThreadID: "thr_p", lineageRelationship: "subagent",
            parentThreadID: "thr_p"
        )
        let subthread = ThreadSummary(
            id: "env-a::thr_child", title: "iOS Build 20 Lane", projectName: "goat", machineName: "Studio",
            previewText: "", runState: .idle, unreadCount: 0, isPinned: false, machineID: "env-a",
            status: .ready, updatedAt: now,
            launchOrigin: ThreadLaunchOrigin(kind: "launch", threadID: "thr_p", via: "thread_launch")
        )
        let summary = summarizeLaunchGroup([.working, .finished], subagentCount: 1, subthreadCount: 1)
        let cards = [
            ThreadFeedTurnThreadCard(
                threadID: "thr_sub", title: "Code Auditor", childKind: .subagent,
                via: .launch, hostLabel: "macbookpro2", modelLabel: "gemini-4-neon"
            ),
            ThreadFeedTurnThreadCard(
                threadID: "thr_child", title: "iOS Build 20 Lane", childKind: .subthread,
                via: .launch, hostLabel: "mac-studio", modelLabel: "claude-opus-4-6"
            ),
        ]
        let sheetRows = [
            AgentSheetRow(
                model: AgentRowModel(title: "Explore Agent", detail: "Read-only search", statusLabel: "Completed", tone: .completed, live: false, childKind: .subagent, isReadOnlyNative: true),
                openTarget: nil, openHint: "Provider-managed agent", metadata: "claude-opus", elapsedLabel: "4s", stop: nil
            ),
            AgentSheetRow(
                model: AgentRowModel(title: "iOS Build 20 Lane", detail: nil, statusLabel: "Working", tone: .working, live: true, childKind: .subthread, isReadOnlyNative: false),
                openTarget: AgentOpenTarget(environmentID: "env-a", threadID: "thr_child"),
                openHint: "Opens this thread", metadata: "mac-studio", elapsedLabel: "12s", stop: nil
            ),
        ]

        for (palette, scheme, localeID) in [
            (GoatColorPalette.light, ColorScheme.light, "ko"),
            (GoatColorPalette.dark, ColorScheme.dark, "en"),
        ] {
            let view = VStack(alignment: .leading, spacing: 12) {
                ThreadLaunchGroupRowView(
                    label: summary.localizedDisplayText(locale: Locale(identifier: localeID)),
                    states: summary.dots,
                    depth: 0,
                    expanded: true,
                    onToggle: {}
                )
                ThreadRowView(
                    row: ThreadListRowModel(
                        thread: subagentThread, lifecycle: ThreadListLifecycle(), variant: .card,
                        snoozed: false, pinned: false, canMoveUp: false, canMoveDown: false, depth: 1
                    ),
                    swipe: ThreadRowSwipe(primary: nil, snooze: nil),
                    menu: [],
                    showsPreview: false,
                    snoozeWakeLabel: nil,
                    onOpen: {},
                    onAction: { _ in }
                )
                ThreadRowView(
                    row: ThreadListRowModel(
                        thread: subthread, lifecycle: ThreadListLifecycle(), variant: .slim,
                        snoozed: false, pinned: false, canMoveUp: false, canMoveDown: false, depth: 1
                    ),
                    swipe: ThreadRowSwipe(primary: nil, snooze: nil),
                    menu: [],
                    showsPreview: false,
                    snoozeWakeLabel: nil,
                    onOpen: {},
                    onAction: { _ in }
                )
                TurnThreadCardsStackView(cards: cards, onOpenThread: { _ in })
                ThreadAgentsSheetView(rows: sheetRows, onClose: {})
            }
            .frame(width: 390)
            .environment(\.goatPalette, palette)
            .environment(\.colorScheme, scheme)
            .environment(\.locale, Locale(identifier: localeID))

            let renderer = ImageRenderer(content: view)
            #if os(macOS)
            _ = try XCTUnwrap(renderer.nsImage)
            #else
            _ = try XCTUnwrap(renderer.uiImage)
            #endif
        }
    }
}
