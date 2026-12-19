import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Pass-8 thread chrome hooks: the Git lane's bridge behind the header's Git menu (P7T1b-05), View PR into the in-app
/// pull request route, and the composer's Board and side chat openers (P8B1-03, P8B1-11).
@MainActor
final class ThreadChromeHooksTests: XCTestCase {
    private let ref = GoatThreadRef(environmentId: "mac-1", threadId: "t1")

    private func pullRequestNavigator(client: PreviewGoatCoreClient) -> GoatNavigator {
        let registry = GoatDestinationRegistry()
        let coordinator = PullRequestCoordinatorStore(
            client: client,
            preferences: PullRequestPreferencesStore(
                storage: MemoryPullRequestStorage(),
                settingsPreferences: SettingsPreferences(storage: MemoryPreferenceStorage())
            )
        )
        PullRequestsDestinations.register(into: registry, coordinator: coordinator)
        return GoatNavigator(registry: registry, onUnregisteredRoute: { _ in })
    }

    func testGitHostActionsComeFromTheGitBridgeAndConfirmWaitsForItsRoute() throws {
        let client = PreviewGoatCoreClient()
        let bare = ThreadChromeDestinations.routed(
            through: GoatNavigator(registry: GoatDestinationRegistry(), onUnregisteredRoute: { _ in }),
            thread: ref,
            client: client
        )
        XCTAssertEqual(bare.available, [.pullBranch, .runGitAction])
        XCTAssertNil(bare.resolved(projectId: "proj-goat").openChangeRequest, "View PR waits for the pull request route")

        let registry = GoatDestinationRegistry()
        registry.register(.gitConfirm) { _ in EmptyView() }
        let nav = GoatNavigator(registry: registry, onUnregisteredRoute: { _ in })
        let routed = ThreadChromeDestinations.routed(through: nav, thread: ref, client: client)
        XCTAssertTrue(routed.available.contains(.confirmGitAction))
        XCTAssertNil(routed.perform(ThreadGitQuickIntent.confirm(.push)))
        XCTAssertEqual(nav.presentations.last?.root, .gitConfirm(ref, confirmAction: .push))
    }

    func testViewPROpensThePullRequestRouteInTheThreadsProject() throws {
        let nav = pullRequestNavigator(client: PreviewGoatCoreClient())
        let routed = ThreadChromeDestinations.routed(through: nav, thread: ref, client: PreviewGoatCoreClient())
        XCTAssertNil(routed.resolved(projectId: nil).openChangeRequest, "RN needs thread.projectId (useOpenPullRequest)")
        XCTAssertNil(routed.resolved(projectId: "  ").openChangeRequest)

        let resolved = routed.resolved(projectId: "proj-goat")
        XCTAssertTrue(resolved.available.contains(.openChangeRequest))
        XCTAssertNil(resolved.perform(ThreadGitQuickIntent.openChangeRequest(url: "https://github.com/goat-si/goat/pull/77")))
        XCTAssertEqual(
            nav.path.last,
            .pullRequest(
                environmentId: "mac-1",
                projectId: "proj-goat",
                repository: "goat-si/goat",
                number: 77,
                host: "github.com",
                threadId: "t1",
                navigationUrl: "https://github.com/goat-si/goat/pull/77"
            )
        )
        XCTAssertEqual(
            resolved.perform(ThreadGitQuickIntent.openChangeRequest(url: "https://example.com/not-a-pr")),
            .unableToOpenChangeRequest(.pullRequest)
        )
    }

    func testSideChatOpensTheChildThreadOnTheSameMachine() throws {
        let registry = GoatDestinationRegistry()
        let nav = GoatNavigator(registry: registry, onUnregisteredRoute: { _ in })
        XCTAssertNil(ThreadChromeDestinations.routed(through: nav, thread: ref).openThread)
        registry.registerPartial(.thread) { route in
            guard case .thread(.existing) = route else { return nil }
            return AnyView(Text("thread"))
        }
        let open = try XCTUnwrap(ThreadChromeDestinations.routed(through: nav, thread: ref).openThread)
        open("side-1", "mac-1")
        let child = GoatRoute.thread(.existing(GoatThreadRef(environmentId: "mac-1", threadId: "side-1")))
        XCTAssertEqual(nav.path.last, child, "RN pushes the side chat on the parent machine")
    }

    /// The workspace draws `.thread` with `ThreadDetailView`, whose destinations come from `routed`: building them
    /// must not draw `.thread` again (a stack overflow in `CutoverSQLiteAndRaceTests` before the fix).
    func testRoutingFromInsideTheThreadScreensOwnBuilderDoesNotRecurse() {
        let registry = GoatDestinationRegistry()
        let nav = GoatNavigator(registry: registry, onUnregisteredRoute: { _ in })
        var builds = 0
        registry.registerPartial(.thread) { [ref] route in
            guard case .thread(.existing) = route else { return nil }
            builds += 1
            guard builds < 5 else { return nil }
            _ = ThreadChromeDestinations.routed(through: nav, thread: ref, client: PreviewGoatCoreClient())
            return AnyView(Text("thread"))
        }
        XCTAssertNotNil(ThreadChromeDestinations.routed(through: nav, thread: ref, client: PreviewGoatCoreClient()).openThread)
        XCTAssertEqual(builds, 0, "building the chrome's destinations draws no thread screen")
    }

    func testGitLeavesTheBarWhileItsMenuCannotRunAnything() {
        let unknown = ThreadChromeSnapshot(threadID: "t")
        let behind = ThreadChromeSnapshot(
            threadID: "t",
            gitStatus: ThreadGitStatusSummary(refName: "f", behindCount: 2, hasUpstream: true, hasPrimaryRemote: true),
            gitPullSupported: true,
            canWriteSourceControl: true
        )
        func showsGit(_ snapshot: ThreadChromeSnapshot, _ available: Set<ThreadChromeActionKind>) -> Bool {
            ThreadHeaderLogic.items(snapshot: snapshot, layout: .phone, available: available).contains(.git)
        }
        XCTAssertFalse(showsGit(unknown, [.findInThread, .gitQuickAction]), "only the branch row and a disabled quick action")
        XCTAssertTrue(showsGit(unknown, [.openReview]))
        XCTAssertTrue(showsGit(unknown, [.openGitOverview]))
        XCTAssertFalse(showsGit(behind, []))
        XCTAssertTrue(showsGit(behind, [.pullBranch]), "Pull runs on the host")
        var remote = behind
        remote.localWorkspaceAvailable = false
        XCTAssertFalse(showsGit(remote, [.pullBranch, .openReview]))
    }

    /// RN answers "Commit & push" on the default branch of a draft with "Choose a feature branch"
    /// (`ThreadGitControls.tsx:256-279`); the row stays because the screen shows that alert itself.
    func testAQuickActionRNAnswersWithAnAlertStaysInTheMenu() {
        let draftOnMain = ThreadChromeSnapshot(
            threadID: "t",
            hasThread: false,
            gitStatus: ThreadGitStatusSummary(
                refName: "main", hasWorkingTreeChanges: true, changedFileCount: 1,
                hasUpstream: true, hasPrimaryRemote: true, isDefaultRef: true
            ),
            canWriteSourceControl: true
        )
        XCTAssertEqual(ThreadGitMenuLogic.quickIntent(for: draftOnMain), .chooseFeatureBranch)
        let chrome = ThreadChromeViewModel(threadID: "t", client: PreviewGoatCoreClient())
        let available = chrome.available(with: .none)
        let ids = ThreadGitMenuLogic.menuEntries(snapshot: draftOnMain, available: available).map(\.id)
        XCTAssertTrue(ids.contains("git-quick-action"))
        XCTAssertTrue(ThreadHeaderLogic.items(snapshot: draftOnMain, layout: .phone, available: available).contains(.git))
    }

    /// RN `onOpenBoard: board?.open` (`ThreadComposer.tsx:373`).
    func testComposerBoardFollowsTheThreadsBoard() {
        let board = ThreadBoardEntrySummary(boardID: "b", needsYou: 0, active: 1)
        let withBoard = ThreadChromeSnapshot(threadID: "t", board: board)
        XCTAssertTrue(ThreadHeaderLogic.composerOpensBoard(snapshot: withBoard, available: [.openBoard]))
        XCTAssertFalse(ThreadHeaderLogic.composerOpensBoard(snapshot: withBoard, available: []), "no board service")
        XCTAssertFalse(ThreadHeaderLogic.composerOpensBoard(snapshot: ThreadChromeSnapshot(threadID: "t"), available: [.openBoard]))
        XCTAssertFalse(ThreadHeaderLogic.composerOpensBoard(
            snapshot: ThreadChromeSnapshot(threadID: "t", isDraft: true, board: board),
            available: [.openBoard]
        ))
    }
}
