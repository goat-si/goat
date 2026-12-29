import XCTest
@testable import GoatMobileiOSCore

/// Thread header rules against RN (`ThreadHeader.tsx`, `ThreadGitControls.tsx`, `gitActions.ts`).
final class ThreadChromeLogicTests: XCTestCase {
    private let everything = Set(ThreadChromeActionKind.allCases)

    private func loaded(
        _ status: ThreadGitStatusSummary? = ThreadGitStatusSummary(refName: "feature/x"),
        configure: (inout ThreadChromeSnapshot) -> Void = { _ in }
    ) -> ThreadChromeSnapshot {
        var snapshot = ThreadChromeSnapshot(
            threadID: "t1",
            currentBranch: "feature/x",
            gitStatus: status,
            gitPullSupported: true,
            canWriteSourceControl: true,
            canOpenFiles: true,
            canOpenTerminal: true,
            canOperateTerminal: true
        )
        configure(&snapshot)
        return snapshot
    }

    // MARK: - Header items

    /// The width the cluster as drawn leaves (ThreadHeaderCompactBudget), no longer 56 pt per action.
    func testCompactTitleLeavesSpaceForBackAndFourActions() {
        let width = ThreadHeaderLayout.titleWidth(usableWidth: 390, actions: 4)
        XCTAssertGreaterThanOrEqual(width, ThreadHeaderCompactBudget.minTitleWidth)
        XCTAssertLessThanOrEqual(width + ThreadHeaderCompactBudget.clusterWidth(slots: 4) + 44 + 32 + 16, 390)
        XCTAssertGreaterThan(ThreadHeaderLayout.titleWidth(usableWidth: 390, actions: 2), width)
        XCTAssertEqual(ThreadHeaderLogic.subtitle(snapshot: loaded(), projectLabel: "goat", machineName: "studio"), "goat · studio")
    }

    func testPhoneHeaderIsGitFilesTerminalThenThreadActions() {
        let items = ThreadHeaderLogic.items(snapshot: loaded(), layout: .phone, available: everything)
        XCTAssertEqual(items, [
            .git, .files(disabled: false), .terminalButton(liveCount: 0, disabled: false), .threadActions,
        ])
    }

    func testSplitViewHeaderIsFilesGitTerminalMenu() {
        let items = ThreadHeaderLogic.items(snapshot: loaded(), layout: .padSplit, available: everything)
        XCTAssertEqual(items, [.files(disabled: false), .git, .terminalMenu(disabled: false), .threadActions])
    }

    func testPadOutsideSplitViewKeepsPhoneOrderWithTerminalMenu() {
        let layout = ThreadHeaderLayout(usesSplitView: false, oneTapTerminal: false)
        let items = ThreadHeaderLogic.items(snapshot: loaded(), layout: layout, available: everything)
        XCTAssertEqual(items, [.git, .files(disabled: false), .terminalMenu(disabled: false), .threadActions])
    }

    func testGitLeavesTheHeaderWithoutALocalWorkspace() {
        let snapshot = loaded { $0.localWorkspaceAvailable = false }
        let items = ThreadHeaderLogic.items(snapshot: snapshot, layout: .phone, available: everything)
        XCTAssertFalse(items.contains(.git))
        XCTAssertEqual(items.first, .files(disabled: false))
    }

    func testBeforeTheHostAnswersFilesAndTerminalAreDisabled() {
        let items = ThreadHeaderLogic.items(snapshot: .unloaded(threadID: "t1"), layout: .phone, available: everything)
        XCTAssertEqual(items, [
            .git, .files(disabled: true), .terminalButton(liveCount: 0, disabled: true), .threadActions,
        ])
    }

    func testTerminalGlyphFillsAndLabelCountsWhileTerminalsRun() {
        let snapshot = loaded {
            $0.terminalSessions = [
                ThreadTerminalSessionSummary(id: "a", displayLabel: "Terminal 1", subtitle: "Running", isLive: true),
                ThreadTerminalSessionSummary(id: "b", displayLabel: "Terminal 2", subtitle: "Exited", isLive: false),
            ]
        }
        XCTAssertTrue(ThreadHeaderLogic.items(snapshot: snapshot, layout: .phone, available: everything)
            .contains(.terminalButton(liveCount: 1, disabled: false)))
        XCTAssertEqual(ThreadHeaderLogic.terminalSymbol(liveCount: 1), "terminal.fill")
        XCTAssertEqual(ThreadHeaderLogic.terminalSymbol(liveCount: 0), "terminal")
        XCTAssertEqual(ThreadHeaderLogic.terminalButtonLabel(liveCount: 1), "Open terminal (1 running)")
        XCTAssertEqual(ThreadHeaderLogic.terminalButtonLabel(liveCount: 0), "Open terminal")
    }

    func testUnwiredDestinationsLeaveTheHeader() {
        let items = ThreadHeaderLogic.items(snapshot: loaded(), layout: .phone, available: [.findInThread])
        // P7T1b-05: a Git menu whose rows cannot run anything stays out of the bar.
        XCTAssertEqual(items, [.threadActions])
        XCTAssertEqual(ThreadHeaderLogic.items(snapshot: loaded(), layout: .phone, available: []), [])
        XCTAssertEqual(
            ThreadHeaderLogic.items(snapshot: loaded(), layout: .phone, available: [.findInThread, .openReview]),
            [.git, .threadActions]
        )
    }

    func testUnwiredControlsRNWouldShowAreReportedAsWaiting() {
        let snapshot = loaded {
            $0.board = ThreadBoardEntrySummary(boardID: "b", needsYou: 0, active: 1)
            $0.projectScripts = [ThreadProjectScript(id: "t", label: "Test", command: "c")]
            $0.canReadComputerUseHistory = true
        }
        let waiting = ThreadHeaderLogic.waitingDestinations(
            snapshot: snapshot, layout: .phone, available: [.findInThread, .openBoard]
        )
        XCTAssertEqual(waiting, [
            .openFiles, .openTerminal, .openReview, .openGitOverview,
            .copyThread, .runProjectScript, .openComputerUseHistory, .openHistorySearch,
            .revertCheckpoint, .undoCheckpointRevert, .openBrowser,
        ])
        let ahead = loaded(ThreadGitStatusSummary(refName: "f", aheadCount: 1))
        XCTAssertTrue(ThreadHeaderLogic.waitingDestinations(snapshot: ahead, layout: .phone, available: [])
            .contains(.runGitAction))
        XCTAssertTrue(ThreadHeaderLogic.waitingDestinations(snapshot: ahead, layout: .padSplit, available: [.openTerminal])
            .isSuperset(of: [.openNewTerminal]))
        XCTAssertEqual(ThreadHeaderLogic.waitingDestinations(snapshot: snapshot, layout: .phone, available: everything), [])
        // A control RN itself hides (no follow capability, no merge-back run) is not waiting.
        XCTAssertFalse(waiting.contains(.followThread))
        XCTAssertFalse(waiting.contains(.mergeBack))
    }

    // MARK: - Git menu

    func testGitMenuWhileStatusIsLoading() {
        let entries = ThreadGitMenuLogic.menuEntries(snapshot: .unloaded(threadID: "t1"), available: everything)
        XCTAssertEqual(entries.map(\.title), ["Detached HEAD", "Commit", "Review changes", "More"])
        XCTAssertEqual(entries[0].subtitle, "Checking status")
        XCTAssertTrue(entries[0].disabled)
        XCTAssertTrue(entries[1].disabled)
        XCTAssertEqual(entries[1].subtitle, "Git status is unavailable.")
    }

    func testGitMenuOrderWithMergeBack() {
        let snapshot = loaded { $0.mergeBackAvailable = true }
        let entries = ThreadGitMenuLogic.menuEntries(snapshot: snapshot, available: everything)
        XCTAssertEqual(entries.map(\.id), ["git-branch", "git-quick-action", "git-review", "git-merge-back", "git-more"])
        XCTAssertEqual(entries[3].title, "Merge back to source")
        XCTAssertEqual(entries[3].subtitle, "Bring this thread's latest turn into its source")
        XCTAssertEqual(entries[2].subtitle, "Turn diffs and worktree changes")
        XCTAssertEqual(entries[4].subtitle, "Commit, files, branches")
        XCTAssertFalse(ThreadGitMenuLogic.menuEntries(snapshot: loaded(), available: everything)
            .contains { $0.id == "git-merge-back" })
    }

    func testBeforeTheFirstMessageReviewAndMoreWait() {
        let snapshot = loaded { $0.hasThread = false }
        let entries = ThreadGitMenuLogic.menuEntries(snapshot: snapshot, available: everything)
        let review = entries.first { $0.id == "git-review" }
        let more = entries.first { $0.id == "git-more" }
        XCTAssertEqual(review?.subtitle, "Available after the first message")
        XCTAssertEqual(review?.disabled, true)
        XCTAssertEqual(more?.subtitle, "Available after the first message")
        XCTAssertEqual(more?.disabled, true)
    }

    func testNotARepository() {
        let snapshot = loaded(ThreadGitStatusSummary(isRepo: false, refName: nil))
        let entries = ThreadGitMenuLogic.menuEntries(snapshot: snapshot, available: everything)
        XCTAssertEqual(entries[0].subtitle, "Not a repo")
        XCTAssertEqual(entries[1].title, "Git unavailable")
        XCTAssertEqual(entries[1].subtitle, "This workspace is not a git repository.")
        XCTAssertEqual(entries.first { $0.id == "git-review" }?.disabled, true)
    }

    func testCompactStatusLine() {
        let busy = ThreadGitStatusSummary(
            refName: "a", hasWorkingTreeChanges: true, changedFileCount: 3, aheadCount: 2,
            openChangeRequest: ThreadOpenChangeRequest(number: 12, url: "https://x/12")
        )
        XCTAssertEqual(ThreadGitMenuLogic.compactMenuStatus(busy), "3 changed · 2 ahead · PR #12")
        XCTAssertEqual(ThreadGitMenuLogic.compactMenuStatus(ThreadGitStatusSummary(refName: "a")), "Clean")
        XCTAssertEqual(ThreadGitMenuLogic.compactMenuStatus(ThreadGitStatusSummary(refName: "a", behindCount: 1)), "1 behind")
        let gitlab = ThreadGitStatusSummary(
            refName: "a", openChangeRequest: ThreadOpenChangeRequest(number: 4, url: "u"), terminology: .mergeRequest
        )
        XCTAssertEqual(ThreadGitMenuLogic.compactMenuStatus(gitlab), "Clean · MR #4")
        XCTAssertEqual(ThreadGitMenuLogic.compactMenuStatus(nil), "Checking status")
    }

    func testBranchLabelTruncatesInTheMiddleAt24() {
        XCTAssertEqual(ThreadGitMenuLogic.compactMenuBranchLabel("main"), "main")
        XCTAssertEqual(ThreadGitMenuLogic.compactMenuBranchLabel("abcdefghijklmnopqrstuvwx"), "abcdefghijklmnopqrstuvwx")
        XCTAssertEqual(
            ThreadGitMenuLogic.compactMenuBranchLabel("goat2_nt_ios_s6_thread_chrome"),
            "goat2_nt_ios…read_chrome"
        )
    }

    func testQuickActionFollowsRN() {
        func label(_ status: ThreadGitStatusSummary, isDefault: Bool = false, origin: Bool = true) -> String {
            ThreadGitMenuLogic.resolveQuickAction(
                status: status, isBusy: false, isDefaultBranch: isDefault, hasOriginRemote: origin
            ).label
        }
        let pr = ThreadOpenChangeRequest(number: 1, url: "u")
        XCTAssertEqual(label(ThreadGitStatusSummary(refName: "a", hasWorkingTreeChanges: true)), "Commit, push & PR")
        XCTAssertEqual(label(ThreadGitStatusSummary(refName: "a", hasWorkingTreeChanges: true), isDefault: true), "Commit & push")
        XCTAssertEqual(label(ThreadGitStatusSummary(refName: "a", hasWorkingTreeChanges: true, behindCount: 1)), "Commit")
        XCTAssertEqual(label(ThreadGitStatusSummary(refName: "a", aheadCount: 1)), "Push & create PR")
        XCTAssertEqual(label(ThreadGitStatusSummary(refName: "a", aheadCount: 1, openChangeRequest: pr)), "Push")
        XCTAssertEqual(label(ThreadGitStatusSummary(refName: "a", behindCount: 2)), "Pull")
        XCTAssertEqual(label(ThreadGitStatusSummary(refName: "a", aheadCount: 1, behindCount: 1)), "Sync branch")
        XCTAssertEqual(label(ThreadGitStatusSummary(refName: "a", openChangeRequest: pr)), "View PR")
        XCTAssertEqual(label(ThreadGitStatusSummary(refName: "a", aheadOfDefaultCount: 3)), "Create PR")
        XCTAssertEqual(label(ThreadGitStatusSummary(refName: "a", aheadCount: 1, hasUpstream: false)), "Push & create PR")
        XCTAssertEqual(label(ThreadGitStatusSummary(refName: "a", aheadCount: 1, hasUpstream: false, terminology: .mergeRequest)), "Push & create MR")
        let none = ThreadGitMenuLogic.resolveQuickAction(
            status: ThreadGitStatusSummary(refName: nil), isBusy: false, isDefaultBranch: false, hasOriginRemote: true
        )
        XCTAssertEqual(none.hint, "Create and checkout a branch before pushing or opening a PR.")
        let upToDate = ThreadGitMenuLogic.resolveQuickAction(
            status: ThreadGitStatusSummary(refName: "a"), isBusy: false, isDefaultBranch: false, hasOriginRemote: true
        )
        XCTAssertEqual(upToDate.hint, "Branch is up to date. No action needed.")
        XCTAssertTrue(upToDate.disabled)
        let busy = ThreadGitMenuLogic.resolveQuickAction(
            status: ThreadGitStatusSummary(refName: "a", aheadCount: 1), isBusy: true, isDefaultBranch: false, hasOriginRemote: true
        )
        XCTAssertEqual(busy.hint, "Git action in progress.")
    }

    func testPullWithoutHostSupportIsDisabledWithTheTerminalHint() {
        let snapshot = loaded(ThreadGitStatusSummary(refName: "a", behindCount: 1)) { $0.gitPullSupported = false }
        let action = ThreadGitMenuLogic.quickAction(for: snapshot)
        XCTAssertEqual(action.label, "Pull")
        XCTAssertTrue(action.disabled)
        XCTAssertEqual(action.hint, "Branch is behind upstream. Pull or rebase in a terminal first.")
        XCTAssertEqual(ThreadGitMenuLogic.quickActionSymbol(action), "arrow.down.circle")
    }

    func testWithoutWriteScopeWritingIsDisabledButViewPRStays() {
        let writing = loaded(ThreadGitStatusSummary(refName: "a", aheadCount: 1)) { $0.canWriteSourceControl = false }
        XCTAssertEqual(ThreadGitMenuLogic.quickAction(for: writing).hint, "This connection cannot change source control.")
        XCTAssertTrue(ThreadGitMenuLogic.quickAction(for: writing).disabled)
        let pr = ThreadOpenChangeRequest(number: 1, url: "https://x/1")
        let viewing = loaded(ThreadGitStatusSummary(refName: "a", openChangeRequest: pr)) { $0.canWriteSourceControl = false }
        XCTAssertFalse(ThreadGitMenuLogic.quickAction(for: viewing).disabled)
        XCTAssertEqual(ThreadGitMenuLogic.quickIntent(for: viewing), .openChangeRequest(url: "https://x/1"))
    }

    func testDraftWorktreeLockBeatsThePermissionHint() {
        let snapshot = loaded(ThreadGitStatusSummary(refName: "a", aheadCount: 1)) {
            $0.gitWriteDisabledReason = "Start the worktree thread before changing Git"
            $0.canWriteSourceControl = false
        }
        let action = ThreadGitMenuLogic.quickAction(for: snapshot)
        XCTAssertTrue(action.disabled)
        XCTAssertEqual(action.hint, "Start the worktree thread before changing Git")
        let pr = ThreadOpenChangeRequest(number: 1, url: "u")
        let viewing = loaded(ThreadGitStatusSummary(refName: "a", openChangeRequest: pr)) {
            $0.gitWriteDisabledReason = "Start the worktree thread before changing Git"
        }
        XCTAssertFalse(ThreadGitMenuLogic.quickAction(for: viewing).disabled)
    }

    func testDefaultBranchPublishingAsksForConfirmation() {
        let push = loaded(ThreadGitStatusSummary(refName: "main", aheadCount: 1, isDefaultRef: true))
        XCTAssertEqual(ThreadGitMenuLogic.quickIntent(for: push), .confirm(.push))
        let commit = loaded(ThreadGitStatusSummary(refName: "main", hasWorkingTreeChanges: true, behindCount: 1, isDefaultRef: true))
        XCTAssertEqual(ThreadGitMenuLogic.quickIntent(for: commit), .run(.commit))
        let feature = loaded(ThreadGitStatusSummary(refName: "f", aheadCount: 1))
        XCTAssertEqual(ThreadGitMenuLogic.quickIntent(for: feature), .run(.createPR))
    }

    func testEnabledQuickActionNeedsItsDestination() {
        let snapshot = loaded(ThreadGitStatusSummary(refName: "f", aheadCount: 1))
        var available = everything
        available.remove(.runGitAction)
        XCTAssertFalse(ThreadGitMenuLogic.menuEntries(snapshot: snapshot, available: available)
            .contains { $0.id == "git-quick-action" })
        let disabled = ThreadGitMenuLogic.menuEntries(snapshot: .unloaded(threadID: "t"), available: [])
        XCTAssertEqual(disabled.map(\.id), ["git-branch", "git-quick-action"])
    }

    // MARK: - Thread actions

    func testThreadActionsInRNOrder() {
        let snapshot = loaded {
            $0.board = ThreadBoardEntrySummary(boardID: "b", needsYou: 2, active: 1)
            $0.projectScripts = [ThreadProjectScript(id: "test", label: "Test", command: "pnpm test")]
            $0.sideChat = .mainThread(canOpen: true)
            $0.canReadComputerUseHistory = true
            $0.followAvailable = true
        }
        let entries = ThreadHeaderLogic.threadActionEntries(snapshot: snapshot, layout: .phone, available: everything)
        XCTAssertEqual(entries.map(\.title), [
            "Board", "Copy thread", "Find in thread", "Open browser", "Revert to checkpoint…", "Undo last revert",
            "Run Test", "Open side chat", "New side chat", "Computer use history", "Ask a bot to follow…", "Stop following",
        ])
        XCTAssertEqual(entries[0].subtitle, "2 need you · 1 active")
    }

    func testIPadKeepsScriptsInTheTerminalMenu() {
        let snapshot = loaded { $0.projectScripts = [ThreadProjectScript(id: "t", label: "Test", command: "c")] }
        let entries = ThreadHeaderLogic.threadActionEntries(snapshot: snapshot, layout: .padSplit, available: everything)
        XCTAssertFalse(entries.contains { $0.title == "Run Test" })
        let noOperate = loaded {
            $0.projectScripts = [ThreadProjectScript(id: "t", label: "Test", command: "c")]
            $0.canOperateTerminal = false
        }
        XCTAssertFalse(ThreadHeaderLogic.threadActionEntries(snapshot: noOperate, layout: .phone, available: everything)
            .contains { $0.title == "Run Test" })
    }

    func testDraftKeepsOnlyScriptsAndSideChat() {
        let snapshot = loaded {
            $0.isDraft = true
            $0.board = ThreadBoardEntrySummary(boardID: "b", needsYou: 0, active: 0)
            $0.canReadComputerUseHistory = true
            $0.followAvailable = true
        }
        XCTAssertEqual(ThreadHeaderLogic.threadActionEntries(snapshot: snapshot, layout: .phone, available: everything), [])
        XCTAssertFalse(ThreadHeaderLogic.items(snapshot: snapshot, layout: .phone, available: everything).contains(.threadActions))
    }

    func testRemoteThreadDropsHistoryAndFollow() {
        let snapshot = loaded {
            $0.remoteManagementReason = "Manage this thread on Studio."
            $0.canReadComputerUseHistory = true
            $0.followAvailable = true
        }
        XCTAssertEqual(
            ThreadHeaderLogic.threadActionEntries(snapshot: snapshot, layout: .phone, available: everything).map(\.title),
            ["Copy thread", "Find in thread", "Open browser", "Revert to checkpoint…", "Undo last revert"]
        )
    }

    func testSideChatActions() {
        let side = loaded { $0.sideChat = .sideChat(hasParent: true, canArchive: true, subtitle: "Main · Working") }
        XCTAssertEqual(
            ThreadHeaderLogic.threadActionEntries(snapshot: side, layout: .phone, available: everything).map(\.title),
            ["Copy thread", "Find in thread", "Open browser", "Revert to checkpoint…", "Undo last revert", "Back to main thread", "Archive side chat"]
        )
        XCTAssertEqual(ThreadHeaderLogic.title(snapshot: side, threadTitle: "Fix login"), "Side chat")
        XCTAssertEqual(ThreadHeaderLogic.title(snapshot: loaded(), threadTitle: "Fix login"), "Fix login")
    }

    func testBoardSubtitle() {
        XCTAssertEqual(ThreadHeaderLogic.boardMenuSubtitle(needsYou: 1, active: 0), "1 needs you")
        XCTAssertEqual(ThreadHeaderLogic.boardMenuSubtitle(needsYou: 3, active: 2), "3 need you · 2 active")
        XCTAssertNil(ThreadHeaderLogic.boardMenuSubtitle(needsYou: 0, active: 0))
    }

    // MARK: - iPad Terminal menu

    func testTerminalMenuWithoutScripts() {
        let snapshot = loaded {
            $0.terminalSessions = [ThreadTerminalSessionSummary(id: "a", displayLabel: "Terminal 1", subtitle: "Running · goat2", isLive: true)]
        }
        let entries = ThreadHeaderLogic.terminalMenuEntries(snapshot: snapshot, available: everything)
        XCTAssertEqual(entries.map(\.title), ["No project scripts", "Terminal 1", "Open new terminal", "Close terminal"])
        XCTAssertTrue(entries[0].disabled)
        XCTAssertEqual(entries[0].subtitle, "This project has no saved scripts yet")
        XCTAssertEqual(entries[3].children?.map(\.title), ["Terminal 1"])
    }

    func testTerminalMenuClosesAllWhenSeveral() {
        let snapshot = loaded {
            $0.projectScripts = [ThreadProjectScript(id: "t", label: "Test", command: "pnpm test", symbolName: "flask")]
            $0.terminalSessions = [
                ThreadTerminalSessionSummary(id: "a", displayLabel: "Terminal 1", subtitle: "Running", isLive: true),
                ThreadTerminalSessionSummary(id: "b", displayLabel: "Terminal 2", subtitle: "Exited", isLive: false),
            ]
        }
        let entries = ThreadHeaderLogic.terminalMenuEntries(snapshot: snapshot, available: everything)
        XCTAssertEqual(entries.map(\.title), ["Test", "Terminal 1", "Terminal 2", "Open new terminal", "Close terminal"])
        XCTAssertEqual(entries[0].subtitle, "pnpm test")
        let close = entries.last?.children
        XCTAssertEqual(close?.map(\.title), ["Terminal 1", "Terminal 2", "Close all terminals"])
        XCTAssertEqual(close?.last?.subtitle, "Stops 2 shells")
        XCTAssertEqual(close?.last?.action, .closeTerminals(["a", "b"]))
        XCTAssertEqual(close?.allSatisfy(\.destructive), true)
    }

    // MARK: - Subtitle

    func testSubtitlePriority() {
        XCTAssertEqual(ThreadHeaderLogic.subtitle(snapshot: loaded(), projectLabel: "goat2", machineName: "Studio"), "goat2 · Studio")
        XCTAssertEqual(
            ThreadHeaderLogic.subtitle(snapshot: loaded { $0.remoteManagementReason = "Remote" }, projectLabel: "p", machineName: "m"),
            "Remote"
        )
        XCTAssertEqual(
            ThreadHeaderLogic.subtitle(snapshot: loaded { $0.syncLabel = "Reconnecting" ; $0.remoteManagementReason = "Remote" }, projectLabel: "p", machineName: "m"),
            "Reconnecting"
        )
        XCTAssertNil(ThreadHeaderLogic.subtitle(snapshot: loaded(), projectLabel: "", machineName: ""))
    }
}
