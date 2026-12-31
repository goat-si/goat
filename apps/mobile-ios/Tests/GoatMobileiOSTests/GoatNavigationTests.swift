import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

@MainActor
func registeredAppWorkspace(client: any GoatCoreClientProtocol = PreviewGoatCoreClient()) -> WorkspaceViewModel {
    let navigator = GoatNavigator(registry: GoatDestinationRegistry(), effects: .none, onUnregisteredRoute: { route in
        XCTFail("Unregistered route \(route.name.rawValue)")
    })
    let workspace = WorkspaceViewModel(client: client, identity: .preview, navigator: navigator)
    GoatAppDestinations.register(into: navigator.registry, workspace: workspace)
    return workspace
}

@MainActor
func refreshedAppWorkspace() async -> WorkspaceViewModel {
    let workspace = registeredAppWorkspace()
    await workspace.refresh()
    return workspace
}

/// The route table, navigator and deep links against RN's `Stack.tsx`, `settings-navigation.ts`,
/// `workspace-tab-navigation.ts` and `appLinking.ts`.
@MainActor
final class GoatNavigationTests: XCTestCase {
    private static var repoRoot: URL {
        URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent() // GoatMobileiOSTests
            .deletingLastPathComponent() // Tests
            .deletingLastPathComponent() // mobile-ios
            .deletingLastPathComponent() // apps
            .deletingLastPathComponent()
    }

    @MainActor
    private final class Recorder {
        var unregistered: [GoatRouteName] = []
        var keyboardDismissals = 0
        var haptics = 0
    }

    private func makeNavigator(registering names: [GoatRouteName] = []) -> (GoatNavigator, Recorder) {
        let recorder = Recorder()
        let registry = GoatDestinationRegistry()
        for name in names {
            registry.register(name) { _ in Text(name.rawValue) }
        }
        let navigator = GoatNavigator(
            registry: registry,
            effects: GoatNavigatorEffects(
                dismissKeyboard: { recorder.keyboardDismissals += 1 },
                selectionHaptic: { recorder.haptics += 1 }
            ),
            onUnregisteredRoute: { recorder.unregistered.append($0.name) }
        )
        // The test host registers no URL schemes; these links use the production cutover's.
        navigator.linkSchemes = ["goat2"]
        return (navigator, recorder)
    }

    private let ref = GoatThreadRef(environmentId: "mac-studio", threadId: "thr-1")

    // MARK: - Route table

    func testRouteNamesAreExactlyTheRNRootStackRoutes() throws {
        let routes = try String(
            contentsOf: Self.repoRoot.appendingPathComponent("apps/mobile-ios/Tests/Fixtures/rn-archive/root-stack-routes.txt"), encoding: .utf8
        )
        let regex = try NSRegularExpression(pattern: #"^\s*(\w+): createNativeStackScreen\("#, options: .anchorsMatchLines)
        var rnNames = Set<String>()
        for match in regex.matches(in: routes, range: NSRange(routes.startIndex..., in: routes)) {
            rnNames.insert(String(routes[Range(match.range(at: 1), in: routes)!]))
        }
        XCTAssertGreaterThan(rnNames.count, 90, "RN route scan found too few routes")
        // Home is the workspace root; ComponentCatalog is dev-only; NotFound is the link fallback.
        rnNames.subtract(["Home", "ComponentCatalog", "NotFound"])
        // Native only: RN shows an issue inside its Issues list.
        rnNames.insert("IssueDetail")
        // Native only: the 1Password accounts of a machine and Settings -> Agent approvals.
        rnNames.insert("SettingsSecretProviders")
        rnNames.insert("SettingsAgentApprovals")
        XCTAssertEqual(Set(GoatRouteName.allCases.map(\.rawValue)), rnNames)
    }

    func testPresentationsFollowRNIOSOptions() {
        XCTAssertEqual(GoatRouteName.thread.presentation, .card)
        XCTAssertEqual(GoatRouteName.pullRequests.presentation, .card)
        XCTAssertEqual(GoatRouteName.settingsAccount.presentation, .card)
        XCTAssertEqual(GoatRouteName.goatBot.presentation, .card)
        XCTAssertEqual(GoatRouteName.gitOverview.presentation, .formSheet(detents: [.fraction(0.55), .large], grabberVisible: true))
        // formSheetDetents(0.5, 0.9): the second value is Android-only, iOS gets full height.
        XCTAssertEqual(GoatRouteName.threadAgents.presentation, .formSheet(detents: [.fraction(0.5), .large], grabberVisible: true))
        XCTAssertEqual(GoatRouteName.threadQueue.presentation, .formSheet(detents: [.fraction(0.65), .large], grabberVisible: true))
        XCTAssertEqual(GoatRouteName.gitConfirm.presentation, .formSheet(detents: [.fraction(0.55), .fraction(0.7)], grabberVisible: true))
        XCTAssertEqual(GoatRouteName.connections.presentation, .formSheet(detents: [.fraction(0.55), .fraction(0.7)], grabberVisible: true))
        XCTAssertEqual(GoatRouteName.pair.presentation, .formSheet(detents: [.fraction(0.72), .large], grabberVisible: true))
        XCTAssertEqual(GoatRouteName.threadSettingsSheet.presentation, .formSheet(detents: [.fitToContents], grabberVisible: true))
        XCTAssertEqual(GoatRouteName.threadModelPicker.presentation, .formSheet(detents: [.large], grabberVisible: true))
        for name in [GoatRouteName.threadDevicePreview, .threadBrowserPreview, .threadMcpApp, .threadInspectorFullscreen, .settingsLegal] {
            XCTAssertEqual(name.presentation, .fullScreenModal, name.rawValue)
        }
        XCTAssertEqual(GoatRouteName.settingsEnvironmentNew.title, "Add Environment")
        XCTAssertEqual(GoatRouteName.mediaStudio.title, "Media")
        XCTAssertTrue(GoatRouteName.settingsUsage.isSettingsPage)
        XCTAssertFalse(GoatRouteName.settingsLegal.isSettingsRoute, "SettingsLegal is a modal, not a Settings page")
        XCTAssertFalse(GoatRouteName.settings.isSettingsPage)
        XCTAssertNil(GoatRoute.settingsPageRoute(.thread))
        XCTAssertNil(GoatRoute.settingsPageRoute(.settingsEnvironmentDetail), "Detail needs its environmentId")
    }

    // MARK: - Opening routes

    func testCardsPushSheetsPresentAndCardsInsideASheetStayOnItsStack() {
        let (navigator, _) = makeNavigator(registering: [.threadReview, .gitOverview, .gitCommit, .threadFiles])
        XCTAssertTrue(navigator.navigate(.threadReview(ref)))
        XCTAssertTrue(navigator.navigate(.threadReview(ref)), "A double tap opens the page once")
        XCTAssertEqual(navigator.path, [.threadReview(ref)])
        XCTAssertTrue(navigator.navigate(.gitOverview(ref)))
        XCTAssertTrue(navigator.navigate(.gitOverview(ref)))
        XCTAssertEqual(navigator.presentations.map(\.root), [.gitOverview(ref)])
        XCTAssertTrue(navigator.navigate(.threadFiles(GoatFilesContext(ref))))
        XCTAssertTrue(navigator.navigate(.threadFiles(GoatFilesContext(ref))))
        XCTAssertEqual(navigator.presentations.first?.path, [.threadFiles(GoatFilesContext(ref))], "A card opened from a sheet pushes inside it")
        XCTAssertEqual(navigator.path, [.threadReview(ref)])
        navigator.navigate(.gitCommit(ref))
        XCTAssertEqual(navigator.presentations.count, 2, "A sheet opened from a sheet stacks a layer")

        navigator.goBack()
        XCTAssertEqual(navigator.presentations.count, 1)
        navigator.goBack()
        XCTAssertEqual(navigator.presentations.first?.path, [])
        navigator.goBack()
        XCTAssertTrue(navigator.presentations.isEmpty)
        navigator.goBack()
        XCTAssertEqual(navigator.path, [])
    }

    func testUnregisteredRouteIsRefusedAndReported() {
        let (navigator, recorder) = makeNavigator()
        XCTAssertFalse(navigator.navigate(.goatBot()))
        XCTAssertFalse(navigator.navigate(.pair(.none)))
        XCTAssertFalse(navigator.selectSettingsTab())
        XCTAssertEqual(recorder.unregistered, [.goatBot, .pair, .settings])
        XCTAssertEqual(navigator.path, [])
        XCTAssertTrue(navigator.presentations.isEmpty)
        XCTAssertFalse(navigator.isSettingsOpen)
        XCTAssertFalse(navigator.canOpen(.settings))
    }

    func testPartialRegistrationRefusesTheParamsItDoesNotDraw() {
        let (navigator, recorder) = makeNavigator()
        navigator.registry.registerPartial(.thread) { route in
            if case .thread(.existing) = route { return AnyView(Text("thread")) }
            return nil
        }
        XCTAssertTrue(navigator.selectDetail(.thread(.existing(ref))))
        XCTAssertFalse(navigator.selectDetail(.thread(.draft(GoatThreadDraft()))))
        XCTAssertEqual(recorder.unregistered, [.thread])
        XCTAssertEqual(navigator.path, [.thread(.existing(ref))])
    }

    // MARK: - Tabs

    func testDefaultTabIsBotsAndVisitedTabsStayMounted() {
        let (navigator, recorder) = makeNavigator()
        XCTAssertEqual(navigator.selectedTab, .bots)
        XCTAssertEqual(navigator.mountedSlots, [.tab(.bots)])
        navigator.selectTab(.threads)
        navigator.selectTab(.inbox)
        navigator.selectTab(.threads)
        XCTAssertEqual(navigator.mountedSlots, [.tab(.bots), .tab(.threads), .tab(.inbox)])
        XCTAssertEqual(navigator.activeSlot, .tab(.threads))
        XCTAssertEqual(recorder.keyboardDismissals, 3, "Every tab change dismisses the keyboard first")
    }

    func testDockReTapDoesNothingAndAChangeFiresOneHaptic() {
        let (navigator, recorder) = makeNavigator()
        navigator.dockSelect(.bots)
        XCTAssertEqual(recorder.haptics, 0)
        XCTAssertEqual(recorder.keyboardDismissals, 0)
        navigator.dockSelect(.library)
        XCTAssertEqual(recorder.haptics, 1)
        XCTAssertEqual(navigator.selectedTab, .library)
    }

    func testSettingsTabSelectsInPlaceAndKeepsTheSelectedTab() {
        let (navigator, _) = makeNavigator(registering: [.settings, .settingsUsage])
        navigator.selectTab(.inbox)
        XCTAssertTrue(navigator.selectSettingsTab())
        XCTAssertTrue(navigator.isSettingsOpen)
        XCTAssertEqual(navigator.activeSlot, .settings)
        XCTAssertEqual(navigator.selectedTab, .inbox, "RN keeps the selected tab under the Settings tab")
        XCTAssertTrue(navigator.isMounted(.settings))
        XCTAssertEqual(navigator.path, [], "Without columns the Settings tab opens on its list")

        navigator.selectTab(.inbox)
        XCTAssertFalse(navigator.isSettingsOpen, "Choosing a dock tab leaves Settings")
        XCTAssertTrue(navigator.isMounted(.settings), "Settings stays mounted once visited")
    }

    func testOpenSettingsPutsThePageAboveTheListAndBackReturnsToTheList() {
        let (navigator, _) = makeNavigator(registering: [.settings, .settingsUsage, .gitOverview])
        navigator.navigate(.gitOverview(ref))
        let usage = GoatRoute.settingsPageRoute(.settingsUsage)!
        XCTAssertTrue(navigator.openSettings(usage))
        XCTAssertTrue(navigator.isSettingsOpen)
        XCTAssertEqual(navigator.path, [usage])
        XCTAssertTrue(navigator.presentations.isEmpty, "RN resets the root stack, closing sheets")
        navigator.goBack()
        XCTAssertEqual(navigator.path, [])
        XCTAssertTrue(navigator.isSettingsOpen, "Back from a Settings page lands on the Settings list")
    }

    func testSelectDetailSelectsTheTabThePageBelongsTo() {
        let (navigator, _) = makeNavigator(registering: [.goatBot, .decisions, .thread, .settings, .gitOverview])
        navigator.selectSettingsTab()
        navigator.selectDetail(.goatBot())
        XCTAssertEqual(navigator.selectedTab, .bots)
        XCTAssertFalse(navigator.isSettingsOpen)
        navigator.selectDetail(.decisions)
        XCTAssertEqual(navigator.selectedTab, .inbox)
        navigator.selectDetail(.thread(.existing(ref)))
        XCTAssertEqual(navigator.selectedTab, .threads)
        XCTAssertEqual(navigator.path, [.thread(.existing(ref))])
        navigator.navigate(.gitOverview(ref))
        navigator.selectDetail(.decisions)
        XCTAssertTrue(navigator.presentations.isEmpty, "RN rebuilds the stack as Home + page, closing sheets")
    }

    func testDraftLinkOpensTheDraftThenItsScreen() {
        let (navigator, _) = makeNavigator(registering: [.thread, .newTaskFiles, .newTaskThreadSettings])
        XCTAssertTrue(navigator.open(url: URL(string: "goat2://new/draft/files?environmentId=mac-studio")!))
        XCTAssertEqual(navigator.selectedTab, .threads)
        XCTAssertEqual(navigator.path.count, 2)
        XCTAssertEqual(navigator.path.first?.name, .thread)
        XCTAssertEqual(navigator.path.last, .newTaskFiles)
        XCTAssertTrue(navigator.open(url: URL(string: "goat2://new/draft/settings")!))
        XCTAssertEqual(navigator.path.map(\.name), [.thread])
        XCTAssertEqual(navigator.presentations.map(\.root), [.newTaskThreadSettings], "Draft settings is a sheet over the draft")
    }

    func testProjectOverviewIsNotRememberedForColumns() {
        let (navigator, _) = makeNavigator(registering: [.settings, .settingsUsage, .settingsProjectOverview])
        navigator.usesColumns = true
        let usage = GoatRoute.settingsPageRoute(.settingsUsage)!
        navigator.openSettings(usage)
        navigator.openSettings(GoatRoute.settingsPageRoute(.settingsProjectOverview)!)
        navigator.selectTab(.bots)
        navigator.selectSettingsTab()
        XCTAssertEqual(navigator.path, [usage])
    }

    func testColumnsReopenTheRememberedThreadAndSettingsPage() {
        let (navigator, _) = makeNavigator(registering: [.thread, .settings, .settingsUsage])
        navigator.usesColumns = true
        navigator.selectDetail(.thread(.existing(ref)))
        navigator.selectTab(.inbox)
        XCTAssertEqual(navigator.path, [], "Inbox has no detail page")
        navigator.selectTab(.threads)
        XCTAssertEqual(navigator.path, [.thread(.existing(ref))], "Threads reopens the thread it last showed")

        navigator.selectSettingsTab()
        XCTAssertEqual(navigator.path, [], "No remembered page and SettingsEnvironments has no screen: empty detail")
        navigator.registry.register(.settingsEnvironments) { _ in Text("Environments") }
        navigator.selectTab(.bots)
        navigator.selectSettingsTab()
        XCTAssertEqual(navigator.path, [navigator.defaultSettingsPage])
        let usage = GoatRoute.settingsPageRoute(.settingsUsage)!
        navigator.openSettings(usage)
        navigator.selectTab(.bots)
        navigator.selectSettingsTab()
        XCTAssertEqual(navigator.path, [usage], "Settings reopens the page it last showed")
    }

    // MARK: - Deep links

    func testDeepLinksResolveLikeRNLinking() throws {
        func parse(_ string: String) -> GoatDeepLink? { GoatDeepLink.parse(URL(string: string)!) }
        XCTAssertEqual(parse("goat2://inbox"), .tab(.inbox))
        XCTAssertEqual(parse("goat2-native-dev://Library"), .tab(.library))
        XCTAssertEqual(parse("goat2://threads"), .tab(.threads))
        XCTAssertEqual(parse("goat2://threads/mac-studio"), .tab(.threads), "An incomplete thread link lands on Threads")
        XCTAssertEqual(parse("goat2://threads/mac-studio/thr-1"), .detail(.thread(.existing(ref))))
        XCTAssertEqual(parse("goat2://threads/mac-studio/thr-1/files"), .route(.threadFiles(GoatFilesContext(ref))))
        XCTAssertEqual(parse("goat2://threads/mac-studio/thr-1/files/src/a.swift"), .route(.threadFile(GoatFilesContext(ref), path: "src/a.swift")))
        XCTAssertEqual(
            parse("goat2://threads/mac-studio/thr-1/files/src/a.swift?line=12&cwd=%2Frepo%2Fwt&projectId=p1&projectName=goat"),
            .route(.threadFile(
                GoatFilesContext(environmentId: "mac-studio", threadId: "thr-1", projectId: "p1", cwd: "/repo/wt", projectName: "goat"),
                path: "src/a.swift", line: 12
            ))
        )
        XCTAssertEqual(parse("goat2://threads/mac-studio/thr-1/files/a.md?line=0"), .route(.threadFile(GoatFilesContext(ref), path: "a.md")))
        XCTAssertEqual(parse("goat2://threads/mac-studio/thr-1/review"), .route(.threadReview(ref)))
        XCTAssertEqual(parse("goat2://threads/mac-studio/thr-1/review-comment"), .route(.threadReviewComment(ref)))
        XCTAssertEqual(parse("goat2://threads/mac-studio/thr-1/git"), .route(.gitOverview(ref)))
        XCTAssertEqual(parse("goat2://threads/mac-studio/thr-1/git/commit"), .route(.gitCommit(ref)))
        XCTAssertEqual(parse("goat2://threads/mac-studio/thr-1/git/branches"), .route(.gitBranches(ref)))
        XCTAssertEqual(parse("goat2://threads/mac-studio/thr-1/git-confirm?confirmAction=commit_push"), .route(.gitConfirm(ref, confirmAction: .commitPush)))
        XCTAssertEqual(parse("goat2://threads/mac-studio/thr-1/git-confirm?confirmAction=commit_push_pr"), .route(.gitConfirm(ref, confirmAction: .commitPushPR)))
        XCTAssertEqual(parse("goat2://threads/mac-studio/thr-1/git-confirm?confirmAction=rm"), .route(.gitConfirm(ref)))
        XCTAssertEqual(parse("goat2://threads/mac-studio/thr-1/git-confirm"), .route(.gitConfirm(ref, confirmAction: nil)))
        XCTAssertEqual(parse("goat2://bot"), .detail(.goatBot()))
        XCTAssertEqual(
            parse("goat2://pull-requests/mac-studio/p1/goat/42"),
            .detail(.pullRequest(environmentId: "mac-studio", projectId: "p1", repository: "goat", number: 42))
        )
        XCTAssertEqual(parse("goat2://settings"), .settingsTab)
        XCTAssertEqual(parse("goat2://settings/usage"), .settingsPage(GoatRoute.settingsPageRoute(.settingsUsage)!))
        XCTAssertEqual(parse("goat2://settings/environments/mac-studio"), .settingsPage(.settingsEnvironmentDetail(environmentId: "mac-studio")))
        XCTAssertEqual(parse("goat2://settings/legal"), .route(.settingsLegal))
        XCTAssertEqual(parse("goat2://pair"), .route(.pair(GoatRouteParams(["intent": "add-server"]))))
        XCTAssertEqual(parse("goat2://new/project?defaultMachine=1"), .route(.newTaskProject(defaultMachine: true)))
        if case .draft(let draft, nil) = parse("goat2://new/draft?environmentId=mac-studio&projectId=p1&draftId=d7&branch=main") {
            XCTAssertEqual(draft.environmentId, "mac-studio")
            XCTAssertEqual(draft.projectId, "p1")
            XCTAssertEqual(draft.extras, ["draftId": "d7"], "RN keeps the draft object but drops branch and worktreePath")
        } else {
            XCTFail("new/draft opens a Thread draft")
        }
        if case .draft(let draft, let screen) = parse("goat2://new/draft/files/src/a.swift?environmentId=mac-studio") {
            XCTAssertEqual(draft.environmentId, "mac-studio")
            XCTAssertEqual(screen, .newTaskFile(path: "src/a.swift"), "The draft screen opens above the Thread draft")
        } else {
            XCTFail("new/draft/files/... rebuilds the draft stack")
        }
        XCTAssertEqual(parse("goat2://threads//thr-1/files"), .tab(.threads), "An empty machine segment is an incomplete thread link")
        for ignored in ["goat2://", "goat2://approve/abc", "goat2://oauth/callback?state=1", "goat2://settings/auth",
                        "goat2://expo-development-client/?url=x", "https://goat.app/inbox", "goat2://no-such-page"] {
            XCTAssertNil(parse(ignored), ignored)
        }
    }

    func testTabLinkResetsTheStackEvenOnTheSelectedTab() {
        let (navigator, _) = makeNavigator(registering: [.thread, .gitOverview])
        navigator.usesColumns = true
        navigator.selectDetail(.thread(.existing(ref)))
        navigator.navigate(.gitOverview(ref))
        XCTAssertTrue(navigator.open(url: URL(string: "goat2://threads")!))
        XCTAssertEqual(navigator.selectedTab, .threads)
        XCTAssertEqual(navigator.path, [], "A tab link opens the bare list, even where columns would restore the thread")
        XCTAssertTrue(navigator.presentations.isEmpty)
        XCTAssertTrue(navigator.open(url: URL(string: "goat2://inbox")!))
        XCTAssertEqual(navigator.selectedTab, .inbox)
        XCTAssertTrue(navigator.open(url: URL(string: "goat2://threads/mac-studio/thr-1")!))
        XCTAssertEqual(navigator.path, [.thread(.existing(ref))])
        XCTAssertEqual(navigator.selectedTab, .threads)
        XCTAssertFalse(navigator.open(url: URL(string: "goat2://approve/x")!))
    }

    // MARK: - Workspace wiring

    func testWorkspaceOpensThreadsThroughTheNavigatorAndStartsOnBots() async {
        let workspace = WorkspaceViewModel(client: PreviewGoatCoreClient(), identity: .preview)
        XCTAssertEqual(workspace.selectedTab, .bots, "RN cold launch starts on Bots")
        await workspace.refresh()
        workspace.openThread(id: "thr-ios-scaffold")
        XCTAssertEqual(workspace.selectedThreadID, "thr-ios-scaffold")
        XCTAssertEqual(workspace.navigator.path.count, 1)
        XCTAssertNotNil(workspace.navigator.registry.view(for: workspace.navigator.path[0]), "The workspace draws existing threads")
        workspace.selectedThreadID = nil
        XCTAssertEqual(workspace.navigator.path, [])

        // A thread opened while Settings is open leaves Settings, so the list and the page agree.
        workspace.navigator.registry.register(.settings) { _ in Text("Settings") }
        workspace.navigator.selectSettingsTab()
        workspace.openThread(id: "thr-ios-scaffold")
        XCTAssertFalse(workspace.navigator.isSettingsOpen)
        XCTAssertEqual(workspace.selectedThreadID, "thr-ios-scaffold")
    }
}
