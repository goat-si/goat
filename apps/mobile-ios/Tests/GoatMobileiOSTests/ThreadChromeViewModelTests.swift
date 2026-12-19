import XCTest
@testable import GoatMobileiOSCore

/// The chrome view model: host load, Find and Board the screen runs itself, and destination routing.
@MainActor
final class ThreadChromeViewModelTests: XCTestCase {
    func testUnboundClientKeepsTheLoadingHeaderAndRecordsTheError() async {
        let chrome = ThreadChromeViewModel(threadID: "t1", client: UnconfiguredGoatCoreClient())
        await chrome.load()
        XCTAssertEqual(chrome.snapshot, .unloaded(threadID: "t1"))
        XCTAssertNotNil(chrome.lastLoadError)
    }

    func testPreviewClientLoadsHeaderData() async {
        let chrome = ThreadChromeViewModel(threadID: "t1", client: PreviewGoatCoreClient())
        await chrome.load()
        XCTAssertNil(chrome.lastLoadError)
        XCTAssertEqual(chrome.snapshot.gitStatus?.refName, "goat/thread-chrome")
        XCTAssertEqual(chrome.snapshot.terminalLiveCount, 1)
    }

    func testFindOpensAndASecondTapFocusesTheOpenBar() {
        let chrome = ThreadChromeViewModel(threadID: "t1", client: UnconfiguredGoatCoreClient())
        let message = ThreadMessageItem(id: "m1", role: .user, authorLabel: "You", body: "hello world", timestampLabel: "now", isStreaming: false)
        chrome.perform(.findInThread, destinations: .none, messages: [message])
        let find = chrome.findViewModel
        XCTAssertNotNil(find)
        let generation = find?.openGeneration ?? 0
        chrome.perform(.findInThread, destinations: .none, messages: [message])
        XCTAssertTrue(chrome.findViewModel === find)
        XCTAssertEqual(chrome.findViewModel?.openGeneration, generation + 1)
        chrome.closeFind()
        XCTAssertNil(chrome.findViewModel)
    }

    func testBoardNeedsABoardServiceAndAnAvailableBoard() async {
        let without = ThreadChromeViewModel(threadID: "t1", client: PreviewGoatCoreClient())
        await without.load()
        XCTAssertFalse(without.available(with: .none).contains(.openBoard))
        without.perform(.openBoard, destinations: .none, messages: [])
        XCTAssertNil(without.boardViewModel)

        let with = ThreadChromeViewModel(
            threadID: "t1", client: PreviewGoatCoreClient(), boardService: PreviewThreadBoardService()
        )
        with.perform(.openBoard, destinations: .none, messages: [])
        XCTAssertNil(with.boardViewModel, "no board before the host reports one")
        await with.load()
        XCTAssertTrue(with.available(with: .none).contains(.openBoard))
        with.perform(.openBoard, destinations: .none, messages: [])
        XCTAssertEqual(with.boardViewModel?.threadID, "t1")
        with.closeBoard()
        XCTAssertNil(with.boardViewModel)
    }

    func testQuickActionOnTheDefaultBranchAsksForConfirmation() {
        var confirmed: [ThreadGitStackedAction] = []
        var ran: [ThreadGitStackedAction] = []
        let destinations = ThreadChromeDestinations(
            runGitAction: { ran.append($0) },
            confirmGitAction: { confirmed.append($0) }
        )
        let snapshot = ThreadChromeSnapshot(
            threadID: "t1",
            gitStatus: ThreadGitStatusSummary(refName: "main", aheadCount: 1, isDefaultRef: true),
            gitPullSupported: true,
            canWriteSourceControl: true
        )
        XCTAssertNil(destinations.perform(ThreadGitMenuLogic.quickIntent(for: snapshot)))
        XCTAssertEqual(confirmed, [.push])
        XCTAssertEqual(ran, [])
    }

    func testDraftOnTheDefaultBranchAlertsInsteadOfConfirming() {
        var confirmed: [ThreadGitStackedAction] = []
        let destinations = ThreadChromeDestinations(confirmGitAction: { confirmed.append($0) })
        let draft = ThreadChromeSnapshot(
            threadID: "t1", hasThread: false,
            gitStatus: ThreadGitStatusSummary(refName: "main", hasWorkingTreeChanges: true, isDefaultRef: true),
            gitPullSupported: true, canWriteSourceControl: true
        )
        XCTAssertEqual(destinations.perform(ThreadGitMenuLogic.quickIntent(for: draft)), .chooseFeatureBranch)
        XCTAssertEqual(ThreadChromeAlert.chooseFeatureBranch.title, "Choose a feature branch")
        XCTAssertEqual(ThreadChromeAlert.chooseFeatureBranch.message, "Switch branches before publishing changes from this draft.")
        XCTAssertEqual(confirmed, [])
    }

    func testViewPRAlertsWhenThereIsNoURLOrItCannotOpen() {
        let missing = ThreadChromeSnapshot(
            threadID: "t1",
            gitStatus: ThreadGitStatusSummary(refName: "f", openChangeRequest: ThreadOpenChangeRequest(number: 3, url: ""), terminology: .mergeRequest),
            canWriteSourceControl: true
        )
        let alert = ThreadChromeDestinations(openChangeRequest: { _ in true })
            .perform(ThreadGitMenuLogic.quickIntent(for: missing), terms: .mergeRequest)
        XCTAssertEqual(alert, ThreadChromeAlert(title: "No open MR", message: "This branch does not have an open merge request."))
        let present = ThreadChromeSnapshot(
            threadID: "t1",
            gitStatus: ThreadGitStatusSummary(refName: "f", openChangeRequest: ThreadOpenChangeRequest(number: 3, url: "https://x/3")),
            canWriteSourceControl: true
        )
        let failed = ThreadChromeDestinations(openChangeRequest: { _ in false })
            .perform(ThreadGitMenuLogic.quickIntent(for: present))
        XCTAssertEqual(failed, ThreadChromeAlert(title: "Unable to open PR", message: "The pull request could not be opened."))
        XCTAssertNil(ThreadChromeDestinations(openChangeRequest: { _ in true }).perform(ThreadGitMenuLogic.quickIntent(for: present)))
    }

    func testSplitViewFollowsRNSizeClassAndWidthRule() {
        let wide = ThreadWindowMetrics(width: 932, height: 430, safeLeft: 59, safeRight: 59)
        XCTAssertEqual(
            ThreadHeaderLayout.derive(isPad: false, horizontalRegular: true, window: wide),
            ThreadHeaderLayout(usesSplitView: true, oneTapTerminal: true)
        )
        let narrow = ThreadWindowMetrics(width: 640, height: 900, safeLeft: 30, safeRight: 30)
        XCTAssertFalse(ThreadHeaderLayout.derive(isPad: true, horizontalRegular: true, window: narrow).usesSplitView)
        XCTAssertFalse(ThreadHeaderLayout.derive(isPad: true, horizontalRegular: false, window: wide).usesSplitView)
        XCTAssertEqual(ThreadHeaderLayout.derive(isPad: true, horizontalRegular: true, window: ThreadWindowMetrics(width: 1180, height: 820)),
                       .padSplit)
    }

    func testBoardSheetFrameFollowsRN() {
        let phone = ThreadBoardSheetFrame.derive(window: ThreadWindowMetrics(width: 402, height: 874), verticalCompact: false)
        XCTAssertNil(phone.cardWidth)
        XCTAssertEqual(phone.heightFraction, 0.62)
        let pad = ThreadBoardSheetFrame.derive(window: ThreadWindowMetrics(width: 1366, height: 1024), verticalCompact: false)
        XCTAssertEqual(pad.cardWidth, 880)
        XCTAssertEqual(pad.heightFraction, 0.85)
        let small = ThreadBoardSheetFrame.derive(window: ThreadWindowMetrics(width: 744, height: 1133), verticalCompact: false)
        XCTAssertEqual(small.cardWidth, 712)
        XCTAssertEqual(
            ThreadBoardSheetFrame.derive(window: ThreadWindowMetrics(width: 932, height: 430), verticalCompact: true).heightFraction, 1
        )
    }

    func testNewTaskAndSearchHistoryGates() {
        let snapshot = ThreadChromeSnapshot(threadID: "t1")
        let all = Set(ThreadChromeActionKind.allCases)
        XCTAssertTrue(ThreadHeaderLogic.showsNewTask(snapshot: snapshot, layout: .padSplit, available: all))
        XCTAssertFalse(ThreadHeaderLogic.showsNewTask(snapshot: snapshot, layout: .phone, available: all))
        var draft = snapshot
        draft.isDraft = true
        XCTAssertFalse(ThreadHeaderLogic.showsNewTask(snapshot: draft, layout: .padSplit, available: all))
        XCTAssertTrue(ThreadHeaderLogic.showsSearchHistory(snapshot: snapshot, available: all))
        var remote = snapshot
        remote.isRemoteMachineThread = true
        XCTAssertFalse(ThreadHeaderLogic.showsSearchHistory(snapshot: remote, available: all))
        XCTAssertTrue(ThreadHeaderLogic.waitingDestinations(snapshot: snapshot, layout: .padSplit, available: [])
            .isSuperset(of: [.startNewTask, .openHistorySearch]))
    }

    func testDestinationsRouteEveryNavigationAction() {
        var log: [String] = []
        let destinations = ThreadChromeDestinations(
            openFiles: { log.append("files") },
            openTerminal: { log.append("terminal:\($0 ?? "nil")") },
            runProjectScript: { log.append("script:\($0)") }
        )
        XCTAssertTrue(destinations.perform(.openFiles))
        XCTAssertTrue(destinations.perform(.openTerminal(terminalID: nil)))
        XCTAssertTrue(destinations.perform(.openTerminal(terminalID: "a")))
        XCTAssertFalse(destinations.perform(.closeTerminals(["a", "b"])), "the thread screen closes terminals itself")
        XCTAssertTrue(destinations.perform(.runProjectScript(id: "test")))
        XCTAssertFalse(destinations.perform(.openReview))
        XCTAssertEqual(log, ["files", "terminal:nil", "terminal:a", "script:test"])
        XCTAssertEqual(destinations.available, [.openFiles, .openTerminal, .runProjectScript])
    }

    // MARK: P6G2-05 Close terminal (RN ThreadGitControls.tsx:153-174, useCloseThreadTerminals.ts, terminalClose.ts)

    func testTerminalMenuOffersCloseWhenTheHostHasTerminals() async {
        let chrome = ThreadChromeViewModel(threadID: "t1", client: PreviewGoatCoreClient())
        await chrome.load()
        let entries = ThreadHeaderLogic.terminalMenuEntries(snapshot: chrome.snapshot, available: chrome.available(with: .none))
        let close = entries.first { $0.id == "terminal-close" }
        XCTAssertEqual(close?.title, "Close terminal")
        XCTAssertEqual(close?.children?.map(\.title), ["Terminal 1"])
    }

    func testCloseAsksForRNConfirmationBeforeClosing() async {
        let chrome = ThreadChromeViewModel(threadID: "t1", client: PreviewGoatCoreClient())
        await chrome.load()
        chrome.perform(.closeTerminals(["term-1"]), destinations: .none, messages: [])
        XCTAssertEqual(chrome.pendingTerminalClose?.title, "Close terminal \"Terminal 1\"?")
        XCTAssertEqual(chrome.pendingTerminalClose?.message, "This stops the running process and clears its history.")
        chrome.cancelTerminalClose()
        XCTAssertNil(chrome.pendingTerminalClose)
    }

    func testConfirmedCloseClosesEachTerminalOnTheHost() async throws {
        let client = PreviewGoatCoreClient()
        _ = try await client.openTerminal(threadID: "t1", terminalID: "term-1")
        let chrome = ThreadChromeViewModel(threadID: "t1", client: client)
        await chrome.load()
        chrome.perform(.closeTerminals(["term-1"]), destinations: .none, messages: [])
        await chrome.confirmTerminalClose()
        XCTAssertNil(chrome.pendingTerminalClose)
        XCTAssertNil(chrome.alert)
        let terminals = try await client.loadTerminalSnapshot(threadID: "t1")
        XCTAssertFalse(terminals.sessions.contains { $0.sessionID == "term-1" })
    }

    func testConfirmAfterTheAlertDismissedStillCloses() async throws {
        let client = PreviewGoatCoreClient()
        _ = try await client.openTerminal(threadID: "t1", terminalID: "term-1")
        let chrome = ThreadChromeViewModel(threadID: "t1", client: client)
        await chrome.load()
        chrome.perform(.closeTerminals(["term-1"]), destinations: .none, messages: [])
        let request = try XCTUnwrap(chrome.pendingTerminalClose)
        chrome.cancelTerminalClose()
        await chrome.confirmTerminalClose(request)
        let terminals = try await client.loadTerminalSnapshot(threadID: "t1")
        XCTAssertFalse(terminals.sessions.contains { $0.sessionID == "term-1" })
    }

    func testFailedCloseShowsRNAlert() async {
        let client = PreviewGoatCoreClient()
        let chrome = ThreadChromeViewModel(threadID: "t1", client: client)
        await chrome.load()
        chrome.perform(.closeTerminals(["term-1"]), destinations: .none, messages: [])
        client.forcedError = .environmentOffline(environmentID: "mac")
        await chrome.confirmTerminalClose()
        XCTAssertEqual(chrome.alert, ThreadChromeAlert(title: "Couldn't close terminal", message: "Check the connection and try again."))
    }
}

