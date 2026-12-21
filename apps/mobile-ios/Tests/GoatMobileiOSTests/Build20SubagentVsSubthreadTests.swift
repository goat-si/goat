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

    // MARK: - 3. Parent Fold Summary Breakdown (EN & KO, Single-Kind, Mixed-Kind, Unloaded Remainder)

    func testLaunchFoldSummaryFormatsSingleMixedAndPartialBreakdownsInENAndKO() throws {
        let en = Locale(identifier: "en")
        let ko = Locale(identifier: "ko")

        // Mixed: 3 subthreads + 2 subagents (all loaded)
        let mixed = summarizeLaunchGroup(
            [.working, .attention, .finished, .finished, .finished],
            subagentCount: 2,
            subthreadCount: 3
        )
        XCTAssertEqual(mixed.subagentCount, 2)
        XCTAssertEqual(mixed.subthreadCount, 3)
        XCTAssertEqual(
            mixed.localizedDisplayText(locale: en),
            "3 subthreads · 2 subagents · 1 running · 1 needs you"
        )
        XCTAssertEqual(
            mixed.localizedDisplayText(locale: ko),
            "하위 스레드 3 · 서브에이전트 2 · 1개 실행 중 · 1건 확인 필요"
        )

        // Subagents only (2)
        let subagentsOnly = summarizeLaunchGroup(
            [.working, .finished],
            subagentCount: 2,
            subthreadCount: 0
        )
        XCTAssertEqual(subagentsOnly.localizedDisplayText(locale: en), "2 subagents · 1 running")
        XCTAssertEqual(subagentsOnly.localizedDisplayText(locale: ko), "서브에이전트 2 · 1개 실행 중")

        // Single subagent
        let singleSubagent = summarizeLaunchGroup([.finished], subagentCount: 1, subthreadCount: 0)
        XCTAssertEqual(singleSubagent.localizedDisplayText(locale: en), "1 subagent")
        XCTAssertEqual(singleSubagent.localizedDisplayText(locale: ko), "서브에이전트 1")

        // Subthreads only (5)
        let subthreadsOnly = summarizeLaunchGroup(
            Array(repeating: .finished, count: 5),
            subagentCount: 0,
            subthreadCount: 5
        )
        XCTAssertEqual(subthreadsOnly.localizedDisplayText(locale: en), "5 subthreads")
        XCTAssertEqual(subthreadsOnly.localizedDisplayText(locale: ko), "하위 스레드 5")

        // Single subthread
        let singleSubthread = summarizeLaunchGroup([.finished], subagentCount: 0, subthreadCount: 1)
        XCTAssertEqual(singleSubthread.localizedDisplayText(locale: en), "1 subthread")
        XCTAssertEqual(singleSubthread.localizedDisplayText(locale: ko), "하위 스레드 1")

        // Partial loaded (host reports total 10, only 3 loaded: 2 subthreads + 1 subagent)
        let partial = summarizeLaunchGroup(
            [.working, .finished, .finished],
            totalCount: 10,
            runningCount: 2,
            attentionCount: 0,
            subagentCount: 1,
            subthreadCount: 2
        )
        XCTAssertEqual(
            partial.localizedDisplayText(locale: en),
            "10 threads (2 subthreads · 1 subagent) · 2 running"
        )
        XCTAssertEqual(
            partial.localizedDisplayText(locale: ko),
            "스레드 10 (하위 스레드 2 · 서브에이전트 1) · 2개 실행 중"
        )

        // Unclassified unloaded host count fallback
        let unclassified = summarizeLaunchGroup([], totalCount: 4, runningCount: 1)
        XCTAssertEqual(unclassified.localizedDisplayText(locale: en), "4 threads · 1 running")
        XCTAssertEqual(unclassified.localizedDisplayText(locale: ko), "스레드 4 · 1개 실행 중")
    }

    func testThreadListPartitionPopulatesSubagentAndSubthreadCountsOnLaunchGroup() throws {
        let base = Date(timeIntervalSince1970: 1_800_000_000)
        let parent = ThreadSummary(
            id: "env-a::thr_p",
            title: "Build 20 Coordinator",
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
        let remoteSubagent = ThreadSummary(
            id: "env-b::thr_sub1",
            title: "C-Gate Reviewer",
            projectName: "goat",
            machineName: "MBP",
            previewText: "",
            runState: .running,
            unreadCount: 0,
            isPinned: false,
            machineID: "env-b",
            status: .working,
            updatedAt: base.addingTimeInterval(30),
            launchOrigin: ThreadLaunchOrigin(kind: "launch", threadID: "thr_p", environmentID: "env-a", via: "delegate_task")
        )
        let localSubagent = ThreadSummary(
            id: "env-a::thr_sub2",
            title: "Local Code Auditor",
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

        var input = ThreadListPartitionInput(threads: [parent, launched1, launched2, remoteSubagent, localSubagent])
        input.expandedLaunchGroups = [parent.id: true]
        let layout = ThreadListPartition.build(input)

        let group = try XCTUnwrap(layout.items.compactMap { item -> ThreadListLaunchGroupModel? in
            if case .launchGroup(let g) = item, g.parentID == parent.id { return g }
            return nil
        }.first)
        XCTAssertEqual(group.summary.count, 4)
        XCTAssertEqual(group.summary.subthreadCount, 2)
        XCTAssertEqual(group.summary.subagentCount, 2)
        XCTAssertEqual(
            group.summary.localizedDisplayText(locale: Locale(identifier: "ko")),
            "하위 스레드 2 · 서브에이전트 2 · 3개 실행 중"
        )
        XCTAssertEqual(
            group.summary.localizedDisplayText(locale: Locale(identifier: "en")),
            "2 subthreads · 2 subagents · 3 running"
        )

        // Expanded child rows preserve their exact canonical kind
        let expandedChildren = layout.rows.filter { $0.depth == 1 }
        XCTAssertEqual(expandedChildren.count, 4)
        let kindsByID = Dictionary(uniqueKeysWithValues: expandedChildren.map { ($0.id, ThreadChildKind.classify($0.thread)) })
        XCTAssertEqual(kindsByID[launched1.id], .subthread)
        XCTAssertEqual(kindsByID[launched2.id], .subthread)
        XCTAssertEqual(kindsByID[remoteSubagent.id], .subagent)
        XCTAssertEqual(kindsByID[localSubagent.id], .subagent)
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

    func testAgentsSheetGroupingSeparatesSubagentsFromSubthreadsAndMarksReadOnlyNative() {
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

        let rowSubthread = resolveAgentRow(launchedSubthread)
        XCTAssertEqual(rowSubthread.childKind, .subthread)
        XCTAssertFalse(rowSubthread.isReadOnlyNative)

        let ko = Locale(identifier: "ko")
        let en = Locale(identifier: "en")
        let sectionsKO = ThreadAgentsGrouping.sections(for: [localSub, nativeReadOnly, launchedSubthread], locale: ko)
        XCTAssertEqual(sectionsKO.map(\.kind), [.subagent, .subthread])
        XCTAssertEqual(sectionsKO[0].title, "서브에이전트 (2)")
        XCTAssertEqual(sectionsKO[1].title, "하위 스레드 (1)")
        XCTAssertEqual(sectionsKO[0].items.map(\.id), ["a-sub", "a-native"])
        XCTAssertEqual(sectionsKO[1].items.map(\.id), ["a-launch"])

        let sectionsEN = ThreadAgentsGrouping.sections(for: [localSub, nativeReadOnly, launchedSubthread], locale: en)
        XCTAssertEqual(sectionsEN[0].title, "Subagents (2)")
        XCTAssertEqual(sectionsEN[1].title, "Subthreads (1)")

        XCTAssertEqual(ThreadAgentsGrouping.sheetTitle(for: [localSub, launchedSubthread], locale: ko), "에이전트 · 하위 스레드")
        XCTAssertEqual(ThreadAgentsGrouping.sheetTitle(for: [localSub, launchedSubthread], locale: en), "Agents & Threads")
        XCTAssertEqual(ThreadAgentsGrouping.sheetTitle(for: [localSub], locale: ko), "서브에이전트")
        XCTAssertEqual(ThreadAgentsGrouping.sheetTitle(for: [launchedSubthread], locale: ko), "하위 스레드")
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

        // P0-2: Launched subthreads NEVER expose stop_agents target; pill accessibility distinguishes subthreads
        let now = Date(timeIntervalSince1970: 1_800_000_000)
        let runningSubthread = AgentSnapshot(
            id: "thr_subthread", threadID: "thr_parent", runID: "r1", title: nil, prompt: "",
            status: .running, progress: nil, result: nil, childThreadID: "env-hub::thr_subthread",
            remoteHost: nil, remoteThreadID: nil, workflowName: nil, isWorkflow: false,
            origin: .appOwned, driver: nil, nativeTaskID: nil, nativeRefStrong: false,
            startedAt: now, completedAt: nil, updatedAt: now, childKind: .subthread
        )
        XCTAssertNil(resolveAgentStopTarget(runningSubthread), "Launched subthreads must not offer stop_agents Stop button")
        let subthreadSheetRow = resolveAgentSheetRow(runningSubthread, environmentID: "env-hub", resolveHost: { _ in nil }, nowMs: now.timeIntervalSince1970 * 1000, metadata: nil)
        XCTAssertEqual(subthreadSheetRow.model.title, "Subthread")
        XCTAssertEqual(subthreadSheetRow.openHint, "Opens this subthread")
        let subthreadRoster = deriveAgentTurnRoster(runs: [AgentRun(id: "r1", status: .running, ordinal: 1, startedAt: now)], agents: [runningSubthread])
        XCTAssertEqual(resolveAgentPillSegment(subthreadRoster)?.accessibilityLabel, "1 of 1 subthread working")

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
                    "launchedBy": ["kind": "launch", "threadId": "thr_parent", "environmentId": "env-hub", "via": "thread_launch"],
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
