import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Red-first verification suite for Build 17 Wave-2 Lane B1 (iOS Threads List RN Recent Optimizations):
/// 1. PR #6838 (`223107afe1a`): `launch_pages/2` (`crossMachineLaunchChildren`), `shell_launcher_counts` rollup,
///    unfolded child subtraction, and lazy 25-row child expansion without eager materialization.
/// 2. PR #6936 (`30d374a1feb`): Managed bare-repo (`--<sha12>.git`) suffix stripping and cross-machine
///    canonical `repositoryIdentity` project grouping & filtering.
/// 3. PR #6404 (`7d8fcd204cf`, OPT-19): Saved/route-expanded launch-group 25-row initial cap, zero-loaded
///    marker emission, single-shot per-pager initial auto-read with reconnect re-arm, and visible-only row ticks
///    with recycled-cell guard.
/// 4. Build 16 Soak Follow-Up (Linked PR Sheet): Verify `Sources/Features/PRs/ThreadPullRequestsSheetView.swift`
///    remains untouched (owned by Wave-1 Library lane) and documented cleanly for integration.
@MainActor
final class Build17ThreadsListRNPerfTests: XCTestCase {

    // MARK: - 1. PR #6838: `launch_pages/2` (`crossMachineLaunchChildren`) & Lazy 25-Row Child Paging

    func testPR6838_ResolveLauncherChildCountsCrossMachineVsSameMachineAndUnfolded() {
        // launch_pages/2 (crossMachine = true): hostTotal already spans machines, so localTotal subtracts from effectiveHostTotal.
        let crossMachine = ThreadLaunchPageResolver.resolveLauncherChildCounts(
            loadedCount: 5,
            sqliteTotal: 12,
            unsent: 40,
            hostTotal: 50,
            hostCrossMachine: true,
            unfoldedCount: 2,
            sameMachineLoadedCount: 3
        )
        // localTotal = max(5, 12) = 12; effectiveHostTotal = max(0, 50 - 2) = 48
        // hostUnsent = min(40, 48 - 12) = 36; totalCount = 12 + 36 = 48
        XCTAssertEqual(crossMachine.localTotal, 12)
        XCTAssertEqual(crossMachine.hostUnsent, 36)
        XCTAssertEqual(crossMachine.totalCount, 48)

        // launch_pages/1 (crossMachine = false): hostTotal covers same-machine only; remote children loaded locally
        // must not reduce same-machine hostUnsent!
        let sameMachineOnly = ThreadLaunchPageResolver.resolveLauncherChildCounts(
            loadedCount: 15, // e.g., 3 same-machine + 12 cross-machine loaded
            sqliteTotal: 15,
            unsent: 10,
            hostTotal: 13, // 13 same-machine total (3 sent + 10 unsent)
            hostCrossMachine: false,
            unfoldedCount: 0,
            sameMachineLoadedCount: 3
        )
        // sameMachineCached = min(15, max(3, 13 - 10)) = 3
        // hostUnsent = min(10, 13 - 3) = 10; totalCount = 15 + 10 = 25
        XCTAssertEqual(sameMachineOnly.localTotal, 15)
        XCTAssertEqual(sameMachineOnly.hostUnsent, 10)
        XCTAssertEqual(sameMachineOnly.totalCount, 25)

        // Legacy fallback when hostTotal is nil: preserves unsent directly on top of localTotal.
        let noHostTotal = ThreadLaunchPageResolver.resolveLauncherChildCounts(
            loadedCount: 4,
            sqliteTotal: 6,
            unsent: 19,
            hostTotal: nil,
            hostCrossMachine: false,
            unfoldedCount: 0,
            sameMachineLoadedCount: 4
        )
        XCTAssertEqual(noHostTotal.localTotal, 6)
        XCTAssertEqual(noHostTotal.hostUnsent, 19)
        XCTAssertEqual(noHostTotal.totalCount, 25)
    }

    func testPR6838_PartitionUsesLaunchPagesUnsentAndLauncherRollupNotHardcodedZero() throws {
        let base = Date(timeIntervalSince1970: 1_800_000_000)
        let parent = ThreadSummary(
            id: "env-a::thr-parent",
            title: "Coordinator",
            projectName: "goat",
            machineName: "Mac Studio",
            previewText: "",
            runState: .idle,
            unreadCount: 0,
            isPinned: false,
            machineID: "env-a",
            updatedAt: base
        )
        let loadedChildren = (0..<5).map { idx in
            ThreadSummary(
                id: "env-b::thr-child-\(idx)",
                title: "Remote Child \(idx)",
                projectName: "goat",
                machineName: "Cloud Box",
                previewText: "",
                runState: idx == 0 ? .running : .idle,
                unreadCount: 0,
                isPinned: false,
                machineID: "env-b",
                status: idx == 0 ? .working : .ready,
                updatedAt: base.addingTimeInterval(Double(-idx)),
                launchOrigin: ThreadLaunchOrigin(
                    kind: "launch",
                    threadID: "thr-parent",
                    environmentID: "env-a",
                    via: "thread_launch"
                )
            )
        }
        // Unfolded pinned child must be subtracted from rollup/hostTotal so it is never double-counted.
        let pinnedChild = ThreadSummary(
            id: "env-a::thr-pinned",
            title: "Pinned Child",
            projectName: "goat",
            machineName: "Mac Studio",
            previewText: "",
            runState: .idle,
            unreadCount: 0,
            isPinned: true,
            machineID: "env-a",
            updatedAt: base.addingTimeInterval(-10),
            launchOrigin: ThreadLaunchOrigin(kind: "launch", threadID: "thr-parent", via: "thread_launch")
        )

        var input = ThreadListPartitionInput(threads: [parent, pinnedChild] + loadedChildren)
        input.expandedLaunchGroups = [parent.id: true]
        input.launcherRollups = [
            parent.id: ThreadLauncherCountRollup(totalCards: 12, runningCards: 2, needsYouCards: 1)
        ]
        input.launchPages = [
            parent.id: ThreadLaunchPageTarget(
                pagerGeneration: 1,
                parentID: parent.id,
                unsent: 30,
                hostTotal: 42,
                crossMachineLaunchChildren: true
            )
        ]
        input.now = base.addingTimeInterval(30)

        let layout = ThreadListPartition.build(input)
        let group = try XCTUnwrap(layout.items.compactMap { item -> ThreadListLaunchGroupModel? in
            if case .launchGroup(let model) = item { return model }
            return nil
        }.first)
        // Rollup total 12 - 1 unfolded pinned child = 11 local; hostTotal 42 - 1 unfolded = 41 -> 30 unsent -> 41 total!
        XCTAssertEqual(group.summary.count, 41)
        XCTAssertEqual(group.summary.running, 2)
        XCTAssertEqual(group.summary.attention, 1)
        XCTAssertEqual(group.loadedCount, 5)
        XCTAssertEqual(group.unsentCount, 30)

        // Expanded shows the 5 loaded children AND emits `.launchMore` for the remaining 36 (41 - 5)!
        let moreHidden = try XCTUnwrap(layout.items.compactMap { item -> Int? in
            if case .launchMore(let pid, _, let hidden) = item, pid == parent.id { return hidden }
            return nil
        }.first)
        XCTAssertEqual(moreHidden, 36, "launchMore must surface remaining rollup + unsent children instead of hardcoded unsent: 0")
    }

    func testPR6838_Lazy25RowChildMaterializationAvoidsEagerCollapsedExpansion() async throws {
        let base = Date(timeIntervalSince1970: 1_800_000_000)
        let parent = ThreadSummary(
            id: "env-1::root-mega",
            title: "Mega Launcher",
            projectName: "goat",
            machineName: "Mac Studio",
            previewText: "",
            runState: .idle,
            unreadCount: 0,
            isPinned: false,
            machineID: "env-1",
            updatedAt: base
        )
        var all: [ThreadSummary] = [parent]
        for idx in 0..<120 {
            let status: ThreadListStatus = idx == 7 ? .approval : (idx == 19 ? .working : .ready)
            all.append(ThreadSummary(
                id: "env-1::child-\(idx)",
                title: "Child \(idx)",
                projectName: "goat",
                machineName: "Mac Studio",
                previewText: "",
                runState: status.runState,
                unreadCount: idx == 7 ? 1 : 0,
                isPinned: false,
                machineID: "env-1",
                status: status,
                updatedAt: base.addingTimeInterval(Double(-idx)),
                launchOrigin: ThreadLaunchOrigin(kind: "launch", threadID: "root-mega", via: "thread_launch")
            ))
        }

        let vm = ThreadListFixtures.viewModel()
        await vm.loadPage { _ in
            ThreadPageResult(items: [parent], nextCursor: nil, hasMore: false, totalCount: 1)
        }

        // Collapsed: listedThreads must NOT eagerly materialize all 120 quiet finished children,
        // yet launcherRollups preserves the exact 120 count + 1 running + 1 needsYou AND lifts parent to Priority!
        let collapsedListed = vm.listedThreads(workspaceThreads: all, selectedThreadID: nil)
        XCTAssertLessThan(
            collapsedListed.count,
            20,
            "Collapsed launch group must not eagerly materialize all 120 quiet children into listedThreads"
        )
        let collapsedLayout = vm.layout(threads: collapsedListed, selectedThreadID: nil)
        XCTAssertEqual(collapsedLayout.priorityThreadIDs, [parent.id], "Urgent child #7 must still lift collapsed parent into Priority")
        let collapsedGroup = try XCTUnwrap(collapsedLayout.items.compactMap { item -> ThreadListLaunchGroupModel? in
            if case .launchGroup(let g) = item { return g }
            return nil
        }.first)
        XCTAssertEqual(collapsedGroup.summary.count, 120)
        XCTAssertEqual(collapsedGroup.summary.running, 1)
        XCTAssertEqual(collapsedGroup.summary.attention, 1)

        // Expanded (Page 1): materializes 25 children active-first, +95 remaining!
        vm.toggleLaunchGroup(parentID: parent.id, isExpanded: false, onRoute: false)
        let page1Listed = vm.listedThreads(workspaceThreads: all, selectedThreadID: nil)
        XCTAssertLessThanOrEqual(page1Listed.count, 27, "Expanded page 1 must lazily materialize only the 25-row child window")
        let page1Layout = vm.layout(threads: page1Listed, selectedThreadID: nil)
        XCTAssertEqual(page1Layout.rows.count, 26, "1 parent + 25 expanded children")
        XCTAssertEqual(page1Layout.rows[1].id, "env-1::child-7")
        XCTAssertEqual(page1Layout.rows[2].id, "env-1::child-19")
        let more1 = try XCTUnwrap(page1Layout.items.compactMap { item -> Int? in
            if case .launchMore(let pid, _, let hidden) = item, pid == parent.id { return hidden }
            return nil
        }.first)
        XCTAssertEqual(more1, 95)

        // Show more (Page 2): grows lazily to 50 children, +70 remaining!
        vm.showMoreLaunchChildren(parentID: parent.id)
        let page2Listed = vm.listedThreads(workspaceThreads: all, selectedThreadID: nil)
        let page2Layout = vm.layout(threads: page2Listed, selectedThreadID: nil)
        XCTAssertEqual(page2Layout.rows.count, 51, "1 parent + 50 expanded children")
        let more2 = try XCTUnwrap(page2Layout.items.compactMap { item -> Int? in
            if case .launchMore(let pid, _, let hidden) = item, pid == parent.id { return hidden }
            return nil
        }.first)
        XCTAssertEqual(more2, 70)
    }

    // MARK: - 2. PR #6936: Bare-Repo Suffix Stripping & Cross-Machine `repositoryIdentity` Grouping

    func testPR6936_StripsManagedBareRepoSuffixInFolderLabelsAndTitles() {
        XCTAssertEqual(ThreadProjectLabel.stripManagedBareRepoSuffix("goat--daba010135ed.git"), "goat")
        XCTAssertEqual(ThreadProjectLabel.stripManagedBareRepoSuffix("goat--daba010135ed"), "goat")
        XCTAssertEqual(ThreadProjectLabel.stripManagedBareRepoSuffix("my-repo--0123456789AB.GIT"), "my-repo")
        // Entire-segment hash without prefix is never stripped to empty string.
        XCTAssertEqual(ThreadProjectLabel.stripManagedBareRepoSuffix("--daba010135ed.git"), "--daba010135ed.git")
        // Non-12-hex suffixes remain untouched.
        XCTAssertEqual(ThreadProjectLabel.stripManagedBareRepoSuffix("goat--short.git"), "goat--short.git")

        // Managed bare-repo checkout path & managed worktree path both display clean repo name.
        XCTAssertEqual(
            ThreadProjectLabel.folderLabel("/home/ubuntu/.goat2/repos/github.com/goat-si/goat--daba010135ed.git", nil),
            "goat"
        )
        XCTAssertEqual(
            ThreadProjectLabel.folderLabel("/Users/jun/.goat2/worktrees/goat--daba010135ed/goat-873967dd-1e7f3b66925e85da", nil),
            "goat"
        )
        XCTAssertEqual(
            ThreadProjectLabel.folderLabel("/Users/jun/dev/other", "goat--daba010135ed.git"),
            "goat"
        )
    }

    func testPR6936_UnifiesCrossMachineProjectsByCanonicalRepositoryIdentity() throws {
        let vm = ThreadListFixtures.viewModel()
        let catalog = ThreadProjectRepositoryCatalog(projects: [
            NewTaskProjectOption(
                id: "proj-cloud",
                environmentId: "env-cloud",
                title: "goat--daba010135ed.git",
                workspaceRoot: "/home/ubuntu/.goat2/repos/github.com/goat-si/goat--daba010135ed.git",
                isGitRepository: true,
                repositoryIdentity: "github.com/goat-si/goat"
            ),
            NewTaskProjectOption(
                id: "proj-review",
                environmentId: "env-mac",
                title: "goat_review",
                workspaceRoot: "/Users/jun/Developer/goat_review",
                isGitRepository: true,
                repositoryIdentity: "github.com/goat-si/goat"
            ),
            NewTaskProjectOption(
                id: "proj-mac",
                environmentId: "env-mac",
                title: "goat",
                workspaceRoot: "/Users/jun/Developer/goat",
                isGitRepository: true,
                repositoryIdentity: "GITHUB.COM/GOAT-SI/GOAT"
            ),
            NewTaskProjectOption(
                id: "proj-other",
                environmentId: "env-mac",
                title: "pen",
                workspaceRoot: "/Users/jun/Developer/pen",
                isGitRepository: true,
                repositoryIdentity: "github.com/goat-si/pen"
            ),
        ])
        vm.setProjectRepositoryCatalog(catalog)

        let cloudThread = ThreadSummary(
            id: "env-cloud::t1", title: "Cloud work", projectName: "proj-cloud", machineName: "Cloud",
            previewText: "", runState: .idle, unreadCount: 0, isPinned: false, machineID: "env-cloud",
            projectID: "proj-cloud", projectTitle: "goat--daba010135ed.git",
            projectWorkspaceRoot: "/home/ubuntu/.goat2/repos/github.com/goat-si/goat--daba010135ed.git"
        )
        let reviewThread = ThreadSummary(
            id: "env-mac::t2", title: "Review work", projectName: "proj-review", machineName: "Mac Studio",
            previewText: "", runState: .idle, unreadCount: 0, isPinned: false, machineID: "env-mac",
            projectID: "proj-review", projectTitle: "goat_review",
            projectWorkspaceRoot: "/Users/jun/Developer/goat_review"
        )
        let macThread = ThreadSummary(
            id: "env-mac::t3", title: "Mac work", projectName: "proj-mac", machineName: "Mac Studio",
            previewText: "", runState: .idle, unreadCount: 0, isPinned: false, machineID: "env-mac",
            projectID: "proj-mac", projectTitle: "goat",
            projectWorkspaceRoot: "/Users/jun/Developer/goat"
        )
        let penThread = ThreadSummary(
            id: "env-mac::t4", title: "Pen work", projectName: "proj-other", machineName: "Mac Studio",
            previewText: "", runState: .idle, unreadCount: 0, isPinned: false, machineID: "env-mac",
            projectID: "proj-other", projectTitle: "pen",
            projectWorkspaceRoot: "/Users/jun/Developer/pen"
        )

        let all = [cloudThread, reviewThread, macThread, penThread]
        let options = vm.projectOptions(from: all)
        // Three checkouts of github.com/goat-si/goat across 2 machines collapse into ONE unified option labeled "goat"!
        XCTAssertEqual(options.count, 2)
        let goatOption = try XCTUnwrap(options.first(where: { $0.repositoryIdentity == "github.com/goat-si/goat" }))
        XCTAssertEqual(goatOption.key, "repo:github.com/goat-si/goat")
        XCTAssertEqual(goatOption.label, "goat", "Canonical non-auxiliary checkout label wins over bare-repo / _review")
        XCTAssertEqual(
            goatOption.memberProjectKeys,
            ["env-cloud:proj-cloud", "env-mac:proj-review", "env-mac:proj-mac"]
        )

        // Filtering by unified key matches threads across ALL machines sharing that repositoryIdentity!
        vm.selectProject(goatOption.key)
        let filteredLayout = vm.layout(threads: all, selectedThreadID: nil)
        XCTAssertEqual(Set(filteredLayout.rows.map(\.id)), [cloudThread.id, reviewThread.id, macThread.id])

        // Legacy persisted per-machine key ("env-cloud:proj-cloud") seamlessly resolves to the unified group!
        vm.selectProject("env-cloud:proj-cloud")
        XCTAssertEqual(vm.scopedProjectKey(in: options), "repo:github.com/goat-si/goat")
        XCTAssertEqual(vm.selectedProjectLabel(in: options), "goat")
        let legacyFilteredLayout = vm.layout(threads: all, selectedThreadID: nil)
        XCTAssertEqual(Set(legacyFilteredLayout.rows.map(\.id)), [cloudThread.id, reviewThread.id, macThread.id])

        // Row origin for the bare-repo thread shows clean "goat", never "goat--daba010135ed.git".
        XCTAssertEqual(cloudThread.rowProjectLabel, "goat")
    }

    // MARK: - 3. PR #6404 (OPT-19): Saved-Group 25-Cap, Auto-Read Re-Arm & Visible-Only Child Ticks

    func testPR6404_OPT19_SavedAndRouteExpandedGroupsCapAt25AndEmitZeroLoadedUnsentMarker() throws {
        let base = Date(timeIntervalSince1970: 1_800_000_000)
        let parent = ThreadSummary(
            id: "env-1::saved-parent",
            title: "Saved Expanded Group",
            projectName: "goat",
            machineName: "Mac",
            previewText: "",
            runState: .idle,
            unreadCount: 0,
            isPinned: false,
            machineID: "env-1",
            updatedAt: base
        )
        let children = (0..<40).map { idx in
            ThreadSummary(
                id: "env-1::saved-child-\(idx)",
                title: "Child \(idx)",
                projectName: "goat",
                machineName: "Mac",
                previewText: "",
                runState: .idle,
                unreadCount: 0,
                isPinned: false,
                machineID: "env-1",
                updatedAt: base.addingTimeInterval(Double(-idx)),
                launchOrigin: ThreadLaunchOrigin(kind: "launch", threadID: "saved-parent", via: "thread_launch")
            )
        }

        // Persist expanded state across relaunch; initial window MUST stay capped at 25 (not 40!).
        let suite = "b17.opt19.\(UUID().uuidString)"
        let defaults = UserDefaults(suiteName: suite)!
        defer { defaults.removePersistentDomain(forName: suite) }
        let store1 = ThreadListPreferencesStore(defaults: defaults)
        store1.setLaunchGroupExpanded(parent.id, expanded: true)

        let vm = ThreadsViewModel(preferences: ThreadListPreferencesStore(defaults: defaults))
        let layout = vm.layout(threads: [parent] + children, selectedThreadID: nil)
        XCTAssertEqual(layout.rows.count, 26, "Saved-expanded group must open capped at 25 children")
        let more1 = try XCTUnwrap(layout.items.compactMap { item -> Int? in
            if case .launchMore(let pid, _, let hidden) = item, pid == parent.id { return hidden }
            return nil
        }.first)
        XCTAssertEqual(more1, 15)

        // Growing to 50 then switching scope resets session limit back to 25 cap!
        vm.showMoreLaunchChildren(parentID: parent.id)
        XCTAssertEqual(vm.layout(threads: [parent] + children, selectedThreadID: nil).rows.count, 41)
        vm.selectMachine("env-1")
        vm.syncPageWindow()
        XCTAssertEqual(vm.layout(threads: [parent] + children, selectedThreadID: nil).rows.count, 26)

        // OPT-19 P2: Zero-loaded expanded group with unsent > 0 MUST still emit `.launchGroup` + `.launchMore`!
        let emptyParent = ThreadSummary(
            id: "env-1::zero-loaded",
            title: "Zero Loaded Launcher",
            projectName: "goat",
            machineName: "Mac",
            previewText: "",
            runState: .idle,
            unreadCount: 0,
            isPinned: false,
            machineID: "env-1",
            updatedAt: base
        )
        var zeroInput = ThreadListPartitionInput(threads: [emptyParent])
        zeroInput.expandedLaunchGroups = [emptyParent.id: true]
        zeroInput.launchPages = [
            emptyParent.id: ThreadLaunchPageTarget(
                pagerGeneration: 1,
                parentID: emptyParent.id,
                unsent: 18,
                hostTotal: 18,
                crossMachineLaunchChildren: true
            )
        ]
        let zeroLayout = ThreadListPartition.build(zeroInput)
        let zeroGroup = try XCTUnwrap(zeroLayout.items.compactMap { item -> ThreadListLaunchGroupModel? in
            if case .launchGroup(let g) = item, g.parentID == emptyParent.id { return g }
            return nil
        }.first)
        XCTAssertEqual(zeroGroup.summary.count, 18)
        XCTAssertEqual(zeroGroup.loadedCount, 0)
        XCTAssertEqual(zeroGroup.unsentCount, 18)
        let zeroMore = try XCTUnwrap(zeroLayout.items.compactMap { item -> Int? in
            if case .launchMore(let pid, _, let hidden) = item, pid == emptyParent.id { return hidden }
            return nil
        }.first)
        XCTAssertEqual(zeroMore, 18)
    }

    func testPR6404_OPT19_AutoReadTrackerReadsOncePerPagerAndRearmsOnResetOrReconnect() {
        var tracker = ThreadLaunchGroupAutoReadTracker()
        let group = ThreadListLaunchGroupModel(
            parentID: "env-1::p1",
            depth: 0,
            summary: summarizeLaunchGroup([], unsent: 20),
            expanded: true,
            loadedCount: 5,
            unsentCount: 20
        )
        let items: [ThreadListItem] = [.launchGroup(group)]
        let target1 = ThreadLaunchPageTarget(
            pagerGeneration: 1,
            parentID: "env-1::p1",
            unsent: 20,
            hostTotal: 25,
            crossMachineLaunchChildren: true,
            loading: false,
            failed: false
        )

        // Hidden tab dispatches zero reads.
        XCTAssertTrue(tracker.nextReadsToDispatch(
            visible: false,
            items: items,
            targets: ["env-1::p1": target1]
        ).isEmpty)

        // First visible pass dispatches once; second pass with same pagerGeneration is deduplicated.
        let first = tracker.nextReadsToDispatch(visible: true, items: items, targets: ["env-1::p1": target1])
        XCTAssertEqual(first.map(\.parentID), ["env-1::p1"])
        let second = tracker.nextReadsToDispatch(visible: true, items: items, targets: ["env-1::p1": target1])
        XCTAssertTrue(second.isEmpty, "Must not re-read on same pagerGeneration while already attempted")

        // Failed target does NOT retry-loop!
        let failedTarget = ThreadLaunchPageTarget(
            pagerGeneration: 1,
            parentID: "env-1::p1",
            unsent: 20,
            hostTotal: 25,
            crossMachineLaunchChildren: true,
            loading: false,
            failed: true
        )
        XCTAssertTrue(tracker.nextReadsToDispatch(visible: true, items: items, targets: ["env-1::p1": failedTarget]).isEmpty)

        // Same-pager reset (failed -> !failed) re-arms ONE fresh read (OPT-19 Round 2!).
        let resetTarget = ThreadLaunchPageTarget(
            pagerGeneration: 1,
            parentID: "env-1::p1",
            unsent: 20,
            hostTotal: 25,
            crossMachineLaunchChildren: true,
            loading: false,
            failed: false
        )
        let afterReset = tracker.nextReadsToDispatch(visible: true, items: items, targets: ["env-1::p1": resetTarget])
        XCTAssertEqual(afterReset.map(\.parentID), ["env-1::p1"], "Failed -> reset transition must re-arm one initial read")

        // New pagerGeneration (reconnect) re-arms one fresh read.
        let reconnected = ThreadLaunchPageTarget(
            pagerGeneration: 2,
            parentID: "env-1::p1",
            unsent: 20,
            hostTotal: 25,
            crossMachineLaunchChildren: true,
            loading: false,
            failed: false
        )
        let afterReconnect = tracker.nextReadsToDispatch(visible: true, items: items, targets: ["env-1::p1": reconnected])
        XCTAssertEqual(afterReconnect.map(\.parentID), ["env-1::p1"])
    }

    func testPR6404_OPT19_VisibleOnlyChildTicksAndRecycledCellTokenGuard() {
        // Tick gate requires ALL THREE: tab active, scene active, AND row visible in viewport.
        XCTAssertTrue(ThreadRowTickGate.shouldTick(isTabActive: true, scenePhase: .active, isRowVisible: true))
        XCTAssertFalse(ThreadRowTickGate.shouldTick(isTabActive: true, scenePhase: .active, isRowVisible: false))
        XCTAssertFalse(ThreadRowTickGate.shouldTick(isTabActive: false, scenePhase: .active, isRowVisible: true))
        XCTAssertFalse(ThreadRowTickGate.shouldTick(isTabActive: true, scenePhase: .inactive, isRowVisible: true))
        XCTAssertFalse(ThreadRowTickGate.shouldTick(isTabActive: true, scenePhase: .background, isRowVisible: true))

        // Visibility tracker guards out-of-order onDisappear from recycled SwiftUI rows (OPT-19 Round 2!).
        var vis = ThreadRowVisibilityState()
        XCTAssertFalse(vis.isVisible)

        let tokenA = vis.markAppeared(rowKey: "row:child-A")
        XCTAssertTrue(vis.isVisible)

        // Cell recycles to child-B before child-A's disappear fires!
        let tokenB = vis.markAppeared(rowKey: "row:child-B")
        XCTAssertTrue(vis.isVisible)

        // Out-of-order disappear for old child-A MUST be ignored so child-B stays visible!
        vis.markDisappeared(rowKey: "row:child-A", token: tokenA)
        XCTAssertTrue(vis.isVisible, "Stale onDisappear from recycled rowKey must not mark active row invisible")

        // Disappear matching active child-B + token marks row invisible and stops timers/spinners.
        vis.markDisappeared(rowKey: "row:child-B", token: tokenB)
        XCTAssertFalse(vis.isVisible)

        // Expanded child rows (depth > 0) ignore minute-only snoozeWakeLabel drift in ThreadRowView equality
        // because they own their visibility-gated clock (OPT-19 P2).
        let childThread = ThreadSummary(
            id: "env-1::child-snoozed", title: "Snoozed Child", projectName: "goat", machineName: "Mac",
            previewText: "", runState: .idle, unreadCount: 0, isPinned: false, machineID: "env-1"
        )
        let wakeDate = Date(timeIntervalSince1970: 1_800_003_600)
        let childRow = ThreadListRowModel(
            thread: childThread,
            lifecycle: ThreadListLifecycle(snoozedUntil: wakeDate),
            variant: .slim,
            snoozed: true,
            pinned: false,
            canMoveUp: false,
            canMoveDown: false,
            depth: 1
        )
        let view1 = ThreadRowView(
            row: childRow,
            swipe: ThreadRowSwipe(primary: nil, snooze: nil),
            menu: [],
            showsPreview: false,
            snoozeWakeLabel: "in 59m",
            onOpen: {},
            onAction: { _ in }
        )
        let view2 = ThreadRowView(
            row: childRow,
            swipe: ThreadRowSwipe(primary: nil, snooze: nil),
            menu: [],
            showsPreview: false,
            snoozeWakeLabel: "in 58m",
            onOpen: {},
            onAction: { _ in }
        )
        XCTAssertEqual(view1, view2, "Expanded child rows (depth > 0) must ignore minute-only snoozeWakeLabel drift")
    }

    // MARK: - 4. C-Gate R1 Regressions (P0-1, P1-1..P1-5, P2-1..P2-4)

    func testCGateR1_P0_1_HiddenSubagentsNeverFabricatePhantomLaunchGroupsOrStarveRealChildren() async throws {
        let base = Date(timeIntervalSince1970: 1_800_000_000)
        let subagentOnlyParent = ThreadSummary(
            id: "env-1::parent-sub-only", title: "Subagent Only Parent", projectName: "goat", machineName: "Mac",
            previewText: "", runState: .idle, unreadCount: 0, isPinned: false, machineID: "env-1", updatedAt: base
        )
        let hiddenSubagents = (0..<12).map { idx in
            ThreadSummary(
                id: "env-1::hidden-sub-\(idx)", title: "Hidden Sub \(idx)", projectName: "goat", machineName: "Mac",
                previewText: "", runState: .idle, unreadCount: 0, isPinned: false, machineID: "env-1",
                updatedAt: base.addingTimeInterval(Double(-idx)),
                lineageParentThreadID: "parent-sub-only",
                lineageRelationship: "subagent",
                parentThreadID: "parent-sub-only"
            )
        }

        let mixedParent = ThreadSummary(
            id: "env-1::parent-mixed", title: "Mixed Parent", projectName: "goat", machineName: "Mac",
            previewText: "", runState: .idle, unreadCount: 0, isPinned: false, machineID: "env-1", updatedAt: base
        )
        let mixedHiddenSubs = (0..<30).map { idx in
            ThreadSummary(
                id: "env-1::mixed-sub-\(idx)", title: "Mixed Sub \(idx)", projectName: "goat", machineName: "Mac",
                previewText: "", runState: .idle, unreadCount: 0, isPinned: false, machineID: "env-1",
                updatedAt: base.addingTimeInterval(Double(idx)),
                lineageParentThreadID: "parent-mixed",
                lineageRelationship: "subagent",
                parentThreadID: "parent-mixed"
            )
        }
        let mixedRealChildren = (0..<4).map { idx in
            ThreadSummary(
                id: "env-1::mixed-real-\(idx)", title: "Real Child \(idx)", projectName: "goat", machineName: "Mac",
                previewText: "", runState: .idle, unreadCount: 0, isPinned: false, machineID: "env-1",
                updatedAt: base.addingTimeInterval(Double(-100 - idx)),
                launchOrigin: ThreadLaunchOrigin(kind: "launch", threadID: "parent-mixed", via: "thread_launch")
            )
        }

        let all = [subagentOnlyParent, mixedParent] + hiddenSubagents + mixedHiddenSubs + mixedRealChildren
        let vm = ThreadListFixtures.viewModel()
        await vm.loadPage { _ in
            ThreadPageResult(items: [subagentOnlyParent, mixedParent], nextCursor: nil, hasMore: false, totalCount: 2)
        }
        vm.toggleLaunchGroup(parentID: mixedParent.id, isExpanded: false, onRoute: false)
        let listed = vm.listedThreads(workspaceThreads: all, selectedThreadID: nil)
        let layout = vm.layout(threads: listed, selectedThreadID: nil)

        // Subagent-only parent MUST have ZERO launchGroup / launchMore markers!
        XCTAssertFalse(layout.items.contains {
            if case .launchGroup(let g) = $0 { return g.parentID == subagentOnlyParent.id }
            return false
        }, "Hidden subagents must never fabricate a phantom launch group")

        // Mixed parent MUST report strictly the 4 real children (never inflated by 30 hidden subagents).
        let mixedGroup = try XCTUnwrap(layout.items.compactMap { item -> ThreadListLaunchGroupModel? in
            if case .launchGroup(let g) = item, g.parentID == mixedParent.id { return g }
            return nil
        }.first)
        XCTAssertEqual(mixedGroup.summary.count, 4)
        XCTAssertEqual(mixedGroup.loadedCount, 4)
        XCTAssertFalse(layout.items.contains {
            if case .launchMore(let pid, _, _) = $0 { return pid == mixedParent.id }
            return false
        })
    }

    func testCGateR1_P1_1_And_P1_3_NoDoubleSubtractionOfPinnedChildrenAndNoRawHostCountsPhantomGroup() async throws {
        let base = Date(timeIntervalSince1970: 1_800_000_000)
        let parent = ThreadSummary(
            id: "env-1::p11-parent", title: "Parent", projectName: "goat", machineName: "Mac",
            previewText: "", runState: .idle, unreadCount: 0, isPinned: false, machineID: "env-1", updatedAt: base
        )
        let normalChildren = (0..<50).map { idx in
            ThreadSummary(
                id: "env-1::p11-child-\(idx)", title: "Child \(idx)", projectName: "goat", machineName: "Mac",
                previewText: "", runState: .idle, unreadCount: 0, isPinned: false, machineID: "env-1",
                updatedAt: base.addingTimeInterval(Double(-idx)),
                launchOrigin: ThreadLaunchOrigin(kind: "launch", threadID: "p11-parent", via: "thread_launch")
            )
        }
        let pinnedChildren = (0..<5).map { idx in
            ThreadSummary(
                id: "env-1::p11-pinned-\(idx)", title: "Pinned \(idx)", projectName: "goat", machineName: "Mac",
                previewText: "", runState: .idle, unreadCount: 0, isPinned: true, machineID: "env-1",
                updatedAt: base.addingTimeInterval(Double(-idx)),
                launchOrigin: ThreadLaunchOrigin(kind: "launch", threadID: "p11-parent", via: "thread_launch")
            )
        }

        let vm = ThreadListFixtures.viewModel()
        await vm.loadPage { _ in
            ThreadPageResult(items: [parent] + pinnedChildren, nextCursor: nil, hasMore: false, totalCount: 6)
        }
        let listed = vm.listedThreads(workspaceThreads: [parent] + pinnedChildren + normalChildren, selectedThreadID: nil)
        let collapsed = vm.layout(threads: listed, selectedThreadID: nil)
        let group = try XCTUnwrap(collapsed.items.compactMap { item -> ThreadListLaunchGroupModel? in
            if case .launchGroup(let g) = item, g.parentID == parent.id { return g }
            return nil
        }.first)
        XCTAssertEqual(group.summary.count, 50, "Pinned children already excluded from computedLauncherRollups must never be double-subtracted")

        // P1-3: When rollup - unfolded == 0 (the launcher's only running child is pinned), raw hostCounts.running
        // must NOT fabricate a phantom "1 thread · 1 running" group!
        let singlePinnedParent = ThreadSummary(
            id: "env-1::p13-parent", title: "Single Pinned Parent", projectName: "goat", machineName: "Mac",
            previewText: "", runState: .idle, unreadCount: 0, isPinned: false, machineID: "env-1",
            updatedAt: base, childCounts: ThreadChildCounts(running: 1, total: 1, needsYou: 0)
        )
        let onlyPinnedRunningChild = ThreadSummary(
            id: "env-1::p13-child", title: "Pinned Running", projectName: "goat", machineName: "Mac",
            previewText: "", runState: .running, unreadCount: 0, isPinned: true, machineID: "env-1",
            status: .working, updatedAt: base,
            launchOrigin: ThreadLaunchOrigin(kind: "launch", threadID: "p13-parent", via: "thread_launch")
        )
        var p13Input = ThreadListPartitionInput(threads: [singlePinnedParent, onlyPinnedRunningChild])
        p13Input.launcherRollups = [
            singlePinnedParent.id: ThreadLauncherCountRollup(totalCards: 1, runningCards: 1, needsYouCards: 0, includesPinnedOrDetached: true)
        ]
        let p13Layout = ThreadListPartition.build(p13Input)
        XCTAssertFalse(p13Layout.items.contains {
            if case .launchGroup(let g) = $0 { return g.parentID == singlePinnedParent.id }
            return false
        }, "Raw hostCounts must not fabricate a phantom group when rollup - unfolded == 0")
    }

    func testCGateR1_P1_2_LifecycleRevisionInvalidatesCachedListedThreadsAndRollups() async throws {
        let base = Date(timeIntervalSince1970: 1_800_000_000)
        let parent = ThreadSummary(
            id: "env-1::p12-parent", title: "Parent", projectName: "goat", machineName: "Mac",
            previewText: "", runState: .idle, unreadCount: 0, isPinned: false, machineID: "env-1", updatedAt: base
        )
        let children = (0..<20).map { idx in
            ThreadSummary(
                id: "env-1::p12-child-\(idx)", title: "Child \(idx)", projectName: "goat", machineName: "Mac",
                previewText: "", runState: .idle, unreadCount: 0, isPinned: false, machineID: "env-1",
                updatedAt: base.addingTimeInterval(Double(-idx)),
                launchOrigin: ThreadLaunchOrigin(kind: "launch", threadID: "p12-parent", via: "thread_launch")
            )
        }
        let all = [parent] + children
        let vm = ThreadListFixtures.viewModel()
        await vm.loadPage { _ in
            ThreadPageResult(items: [parent], nextCursor: nil, hasMore: false, totalCount: 1)
        }

        let before = vm.listedThreads(workspaceThreads: all, selectedThreadID: nil)
        XCTAssertFalse(before.contains(where: { $0.id == "env-1::p12-child-19" }))

        // Lifecycle updates child #19 to `isWoke: true` (must invalidate cachedListedThreads and pull child #19 in!).
        let actionsClient = PreviewThreadListActionsClient(
            snapshot: ThreadListLifecycleSnapshot(
                lifecycles: ["env-1::p12-child-19": ThreadListLifecycle(isWoke: true)]
            )
        )
        await vm.loadLifecycle(threads: all, client: actionsClient)
        let after = vm.listedThreads(workspaceThreads: all, selectedThreadID: nil)
        XCTAssertTrue(
            after.contains(where: { $0.id == "env-1::p12-child-19" }),
            "lifecycleRevision change must invalidate cachedListedThreads so newly woke child #19 is materialized"
        )
    }

    func testCGateR1_P1_5_BackgroundProjectionPropagatesComputedLauncherRollupsToViewModel() async throws {
        let base = Date(timeIntervalSince1970: 1_800_000_000)
        let parent = ThreadSummary(
            id: "env-1::p15-parent", title: "Mega Fleet Parent", projectName: "goat", machineName: "Mac",
            previewText: "", runState: .idle, unreadCount: 0, isPinned: false, machineID: "env-1", updatedAt: base
        )
        var all: [ThreadSummary] = [parent]
        for idx in 0..<300 {
            all.append(ThreadSummary(
                id: "env-1::p15-child-\(idx)", title: "Child \(idx)", projectName: "goat", machineName: "Mac",
                previewText: "", runState: idx == 0 ? .running : .idle, unreadCount: 0, isPinned: false,
                machineID: "env-1", status: idx == 0 ? .working : .ready,
                updatedAt: base.addingTimeInterval(Double(-idx)),
                launchOrigin: ThreadLaunchOrigin(kind: "launch", threadID: "p15-parent", via: "thread_launch")
            ))
        }
        let vm = ThreadListFixtures.viewModel()
        vm.backReturnSettleDelayNanoseconds = 0
        await vm.loadPage { _ in
            ThreadPageResult(items: [parent], nextCursor: nil, hasMore: false, totalCount: 1)
        }
        _ = vm.resolveRenderSnapshot(active: true, workspaceThreads: all, machines: [], bots: [], selectedThreadID: nil)
        await vm.waitForBackgroundProjectionIdle()
        XCTAssertEqual(vm.effectiveLauncherRollups[parent.id]?.totalCards, 300)
        XCTAssertEqual(vm.effectiveLauncherRollups[parent.id]?.runningCards, 1)
    }

    func testCGateR1_P2_1_P2_2_P2_3_P2_4_ScopedRootsSnoozeScheduleUnindexedPagerAndRollupLift() throws {
        // P2-1: Identical workspace root paths on DIFFERENT machines must NOT collide in identityByWorkspaceRoot!
        let catalog = ThreadProjectRepositoryCatalog(projects: [
            NewTaskProjectOption(
                id: "p-a", environmentId: "env-a", title: "app",
                workspaceRoot: "/Users/dev/app", isGitRepository: true, repositoryIdentity: "github.com/org/repo-a"
            ),
        ])
        let threadOnMacB = ThreadSummary(
            id: "env-b::t1", title: "Mac B App", projectName: "p-b", machineName: "Mac B",
            previewText: "", runState: .idle, unreadCount: 0, isPinned: false, machineID: "env-b",
            projectID: "p-b", projectTitle: "app", projectWorkspaceRoot: "/Users/dev/app"
        )
        XCTAssertNil(
            catalog.repositoryIdentity(for: threadOnMacB),
            "Same path on another machine without a matching repoIdentity must not collide with env-a"
        )

        // P2-2: ThreadSnoozeWakeSchedule steps every 60s under 2h so `2h -> 1h -> 59m` never stalls 54 minutes.
        let start = Date(timeIntervalSince1970: 1_800_000_300) // 05m past hour
        let until = start.addingTimeInterval(3_660) // 1h 01m away
        var iter = ThreadSnoozeWakeSchedule(until: until).entries(from: start, mode: .normal)
        let first = try XCTUnwrap(iter.next())
        let second = try XCTUnwrap(iter.next())
        XCTAssertEqual(first, start)
        XCTAssertLessThanOrEqual(second.timeIntervalSince(first), 60, "Schedule under 2h must step at <= 60s")

        // P2-4: Rollup-driven Priority lift lifts quiet parent when unloaded SQLite rollup has needsYou/running!
        let quietParent = ThreadSummary(
            id: "env-1::p24-parent", title: "Quiet Launcher", projectName: "goat", machineName: "Mac",
            previewText: "", runState: .idle, unreadCount: 0, isPinned: false, machineID: "env-1"
        )
        var liftInput = ThreadListPartitionInput(threads: [quietParent])
        liftInput.launcherRollups = [
            quietParent.id: ThreadLauncherCountRollup(totalCards: 10, runningCards: 1, needsYouCards: 1)
        ]
        let liftLayout = ThreadListPartition.build(liftInput)
        XCTAssertEqual(liftLayout.priorityThreadIDs, [quietParent.id], "Unloaded rollup needsYou/running must lift quiet parent into Priority")
        XCTAssertEqual(liftLayout.rows.first?.lift, .approval)

        // P1-4: Keyed visibility probe & VoiceOver snooze wake label for depth > 0.
        let rowSource = try String(
            contentsOf: URL(fileURLWithPath: #filePath)
                .deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
                .appendingPathComponent("Sources/Features/Threads/List/ThreadRowView.swift"),
            encoding: .utf8
        )
        XCTAssertTrue(rowSource.contains("ThreadRowVisibilityProbe(rowKey: row.id"), "ThreadRowView must use keyed visibility probe")
        XCTAssertTrue(rowSource.contains("snoozeWakeLabel: resolvedSnoozeWakeLabel"), "VoiceOver must use resolvedSnoozeWakeLabel for depth > 0")
    }

    func testCGateR1_P2_3_UnindexedPagerRowDoesNotDisableLazyCapsForIndexedMegaLauncher() async throws {
        let base = Date(timeIntervalSince1970: 1_800_000_000)
        let indexedParent = ThreadSummary(
            id: "env-1::p23-indexed", title: "Indexed Mega", projectName: "goat", machineName: "Mac",
            previewText: "", runState: .idle, unreadCount: 0, isPinned: false, machineID: "env-1", updatedAt: base
        )
        let unindexedPage2Row = ThreadSummary(
            id: "env-1::p23-page2-only", title: "Older Page2 Root", projectName: "goat", machineName: "Mac",
            previewText: "", runState: .idle, unreadCount: 0, isPinned: false, machineID: "env-1", updatedAt: base
        )
        let children = (0..<60).map { idx in
            ThreadSummary(
                id: "env-1::p23-child-\(idx)", title: "Child \(idx)", projectName: "goat", machineName: "Mac",
                previewText: "", runState: .idle, unreadCount: 0, isPinned: false, machineID: "env-1",
                updatedAt: base.addingTimeInterval(Double(-idx)),
                launchOrigin: ThreadLaunchOrigin(kind: "launch", threadID: "p23-indexed", via: "thread_launch")
            )
        }
        let vm = ThreadListFixtures.viewModel()
        await vm.loadPage { _ in
            ThreadPageResult(items: [indexedParent, unindexedPage2Row], nextCursor: nil, hasMore: false, totalCount: 2)
        }
        let listed = vm.listedThreads(workspaceThreads: [indexedParent] + children, selectedThreadID: nil)
        XCTAssertLessThan(
            listed.count,
            20,
            "A single unindexed page-2 row must not fall back to eagerly materializing all 60 children of an indexed launcher"
        )
        XCTAssertEqual(vm.effectiveLauncherRollups[indexedParent.id]?.totalCards, 60)
    }
}

private final class PreviewThreadListActionsClient: GoatCoreClientProtocol, ThreadListActionsClient, @unchecked Sendable {
    private let underlying = PreviewGoatCoreClient()
    let snapshot: ThreadListLifecycleSnapshot

    init(snapshot: ThreadListLifecycleSnapshot) {
        self.snapshot = snapshot
    }

    func loadThreadListLifecycle(threadIDs: [String]) async throws -> ThreadListLifecycleSnapshot { snapshot }
    func settleThread(threadID: String) async throws {}
    func unsettleThread(threadID: String) async throws {}
    func snoozeThread(threadID: String, until: Date) async throws {}
    func unsnoozeThread(threadID: String) async throws {}
    func renameThread(threadID: String, title: String) async throws {}
    func deleteThread(threadID: String) async throws {}
    func markThreadUnread(threadID: String) async throws {}
    func markThreadRead(threadID: String, visitedAt: Date?) async throws {}
    func moveThread(threadID: String, direction: ThreadListMoveDirection) async throws {}
    func setThreadAutoSettle(threadID: String, enabled: Bool) async throws {}
    func turnThreadIntoProject(threadID: String) async throws {}
    func regenerateThreadTitle(threadID: String) async throws {}

    func loadWorkspaceSnapshot() async throws -> WorkspaceSnapshot { try await underlying.loadWorkspaceSnapshot() }
    func selectMachine(id: String) async throws -> WorkspaceSnapshot { try await underlying.selectMachine(id: id) }
    func reconnectMachine(id: String) async throws -> MachineSummary { try await underlying.reconnectMachine(id: id) }
    func removeMachine(id: String) async throws -> WorkspaceSnapshot { try await underlying.removeMachine(id: id) }
    func pairMachine(input: PairingMethodInput) async throws -> MachineSummary { try await underlying.pairMachine(input: input) }
    func launchBotPrompt(botID: String, prompt: String, modelID: String?) async throws -> ThreadSummary { try await underlying.launchBotPrompt(botID: botID, prompt: prompt, modelID: modelID) }
    func searchThreads(query: ThreadSearchQuery) async throws -> ThreadPageResult { try await underlying.searchThreads(query: query) }
    func setThreadPinned(threadID: String, isPinned: Bool) async throws -> ThreadSummary { try await underlying.setThreadPinned(threadID: threadID, isPinned: isPinned) }
    func setThreadArchived(threadID: String, isArchived: Bool) async throws -> ThreadSummary { try await underlying.setThreadArchived(threadID: threadID, isArchived: isArchived) }
    func resolveDecision(decisionID: String, action: InboxDecisionAction) async throws { try await underlying.resolveDecision(decisionID: decisionID, action: action) }
    func answerDecision(decisionID: String, answer: String) async throws { try await underlying.answerDecision(decisionID: decisionID, answer: answer) }
    func answerDecision(decisionID: String, answers: [String: ThreadUserInputAnswer]) async throws { try await underlying.answerDecision(decisionID: decisionID, answers: answers) }
    func dismissDecisionQuestion(decisionID: String) async throws { try await underlying.dismissDecisionQuestion(decisionID: decisionID) }
    func loadKeptItemOutput(threadID: String, itemID: String) async throws -> String { try await underlying.loadKeptItemOutput(threadID: threadID, itemID: itemID) }
    func loadWorkspaceMedia(threadID: String, path: String) async throws -> URL { try await underlying.loadWorkspaceMedia(threadID: threadID, path: path) }
    var canLoadWorkspaceMedia: Bool { underlying.canLoadWorkspaceMedia }
    var canLoadMemory: Bool { underlying.canLoadMemory }
    var canLoadProviderAccounts: Bool { underlying.canLoadProviderAccounts }
    func subscribeThreadAgents(environmentID: String, threadID: String) -> AsyncThrowingStream<ThreadAgentRoster, any Error> { underlying.subscribeThreadAgents(environmentID: environmentID, threadID: threadID) }
    func subscribeThreadBackgroundWork(environmentID: String, threadID: String) -> AsyncThrowingStream<ThreadBackgroundWork, any Error> { underlying.subscribeThreadBackgroundWork(environmentID: environmentID, threadID: threadID) }
    func interruptThreadTurn(environmentID: String, threadID: String) async throws { try await underlying.interruptThreadTurn(environmentID: environmentID, threadID: threadID) }
    func stopThreadAgent(environmentID: String, target: AgentStopTarget) async throws { try await underlying.stopThreadAgent(environmentID: environmentID, target: target) }
    func canStopThreadAgents(environmentID: String) async throws -> Bool { try await underlying.canStopThreadAgents(environmentID: environmentID) }
    func loadThreadDetail(threadID: String, machineID: String?) async throws -> ThreadDetailSnapshot { try await underlying.loadThreadDetail(threadID: threadID, machineID: machineID) }
    func sendMessage(threadID: String, text: String, attachments: [ComposerAttachmentItem], configuration: ComposerConfiguration?) async throws -> ThreadMessageItem { try await underlying.sendMessage(threadID: threadID, text: text, attachments: attachments, configuration: configuration) }
    func stopThreadRun(threadID: String) async throws -> ThreadDetailSnapshot { try await underlying.stopThreadRun(threadID: threadID) }
    func dispatchMessage(threadID: String, text: String, attachments: [ComposerAttachmentItem], configuration: ComposerConfiguration?, dispatchMode: ComposerDispatchMode) async throws -> ComposerDispatchResult { try await underlying.dispatchMessage(threadID: threadID, text: text, attachments: attachments, configuration: configuration, dispatchMode: dispatchMode) }
    func resumeThread(threadID: String) async throws -> ThreadDetailSnapshot { try await underlying.resumeThread(threadID: threadID) }
    func startSideChat(threadID: String, prompt: String) async throws -> ThreadSummary { try await underlying.startSideChat(threadID: threadID, prompt: prompt) }
    func updateComposerConfiguration(threadID: String, configuration: ComposerConfiguration) async throws -> ComposerConfiguration { try await underlying.updateComposerConfiguration(threadID: threadID, configuration: configuration) }
    func queueOutboxMessage(threadID: String, text: String, attachments: [ComposerAttachmentItem]) async throws -> OutboxMessageEntry { try await underlying.queueOutboxMessage(threadID: threadID, text: text, attachments: attachments) }
    func retryOutboxMessage(entryID: String) async throws -> ThreadMessageItem { try await underlying.retryOutboxMessage(entryID: entryID) }
    func cancelOutboxMessage(entryID: String) async throws { try await underlying.cancelOutboxMessage(entryID: entryID) }
    func loadLibrarySettings(identity: GoatAppIdentity) async throws -> LibrarySettingsSnapshot { try await underlying.loadLibrarySettings(identity: identity) }
    func updateNotificationPrivacy(_ mode: NotificationPrivacyMode) async throws -> NotificationPrivacyMode { try await underlying.updateNotificationPrivacy(mode) }
    func updateAppearancePreference(_ preference: AppearancePreference) async throws -> AppearancePreference { try await underlying.updateAppearancePreference(preference) }
    func clearVolatileCache() async throws -> StorageCacheBreakdown { try await underlying.clearVolatileCache() }
    func loadDiffSnapshot(threadID: String?, scope: DiffScope) async throws -> DiffSnapshot { try await underlying.loadDiffSnapshot(threadID: threadID, scope: scope) }
    func loadDiffFile(threadID: String?, scope: DiffScope, path: String) async throws -> DiffFileDetail { try await underlying.loadDiffFile(threadID: threadID, scope: scope, path: path) }
    func toggleDiffFileReviewed(threadID: String?, scope: DiffScope, path: String) async throws -> Bool { try await underlying.toggleDiffFileReviewed(threadID: threadID, scope: scope, path: path) }
    func loadDiffReviewComments(threadID: String?, path: String) async throws -> [PrReviewCommentItem] { try await underlying.loadDiffReviewComments(threadID: threadID, path: path) }
    func loadFilesSnapshot(threadID: String?, dirPath: String) async throws -> FilesSnapshot { try await underlying.loadFilesSnapshot(threadID: threadID, dirPath: dirPath) }
    func setDirectoryExpanded(threadID: String?, dirPath: String, expanded: Bool) async throws -> FilesSnapshot { try await underlying.setDirectoryExpanded(threadID: threadID, dirPath: dirPath, expanded: expanded) }
    func loadFilePreview(threadID: String?, path: String, startLine: Int, endLine: Int) async throws -> FilePreviewResult { try await underlying.loadFilePreview(threadID: threadID, path: path, startLine: startLine, endLine: endLine) }
    func searchFiles(threadID: String?, query: String, limit: Int) async throws -> [FileSearchMatchItem] { try await underlying.searchFiles(threadID: threadID, query: query, limit: limit) }
    func invalidateFilePath(threadID: String?, path: String) async throws -> FilesSnapshot { try await underlying.invalidateFilePath(threadID: threadID, path: path) }
    func loadTerminalSnapshot(threadID: String?) async throws -> TerminalSnapshot { try await underlying.loadTerminalSnapshot(threadID: threadID) }
    func selectTerminalSession(sessionID: String) async throws -> TerminalSnapshot { try await underlying.selectTerminalSession(sessionID: sessionID) }
    func createTerminalSession(threadID: String?, cwd: String?, title: String?) async throws -> TerminalSessionItem { try await underlying.createTerminalSession(threadID: threadID, cwd: cwd, title: title) }
    func sendTerminalInput(sessionID: String, input: String) async throws -> TerminalSessionItem { try await underlying.sendTerminalInput(sessionID: sessionID, input: input) }
    func clearTerminalScrollback(sessionID: String) async throws -> TerminalSessionItem { try await underlying.clearTerminalScrollback(sessionID: sessionID) }
    func reconnectTerminalSession(sessionID: String) async throws -> TerminalSessionItem { try await underlying.reconnectTerminalSession(sessionID: sessionID) }
    func closeTerminalSession(sessionID: String) async throws -> TerminalSnapshot { try await underlying.closeTerminalSession(sessionID: sessionID) }
    func subscribeTerminalOutput(sessionID: String) async throws -> AsyncThrowingStream<Data, any Error> { try await underlying.subscribeTerminalOutput(sessionID: sessionID) }
    func openTerminal(threadID: String?, terminalID: String) async throws -> TerminalSnapshot { try await underlying.openTerminal(threadID: threadID, terminalID: terminalID) }
    func resizeTerminal(sessionID: String, cols: Int, rows: Int) async throws -> TerminalSessionItem { try await underlying.resizeTerminal(sessionID: sessionID, cols: cols, rows: rows) }
    func loadPullRequests(filter: PrFilter) async throws -> PrSnapshot { try await underlying.loadPullRequests(filter: filter) }
    func loadPullRequestDetail(prID: String) async throws -> PrDetailItem { try await underlying.loadPullRequestDetail(prID: prID) }
    func setPullRequestWatched(prID: String, watched: Bool) async throws -> PrSummaryItem { try await underlying.setPullRequestWatched(prID: prID, watched: watched) }
    func performPullRequestAction(prID: String, action: PrActionKind) async throws -> PrDetailItem { try await underlying.performPullRequestAction(prID: prID, action: action) }
}
