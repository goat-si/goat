import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

extension Build26ShellA11yIpadTests {
    private func makeWorkspace() async -> WorkspaceViewModel {
        let workspace = GoatAppRootView.makeWorkspaceViewModel(client: PreviewGoatCoreClient(), identity: .preview)
        await workspace.refresh()
        workspace.navigator.usesColumns = true
        return workspace
    }

    private func makeDefaults() -> UserDefaults {
        let name = "b26-i8-\(UUID().uuidString)"
        let defaults = UserDefaults(suiteName: name)!
        addTeardownBlock { UserDefaults.standard.removePersistentDomain(forName: name) }
        return defaults
    }

    // MARK: - TH-11 quick actions

    func testQuickActionsOfferNewTaskAndTheLastThreeThreads() {
        var recents: [GoatRecentThread] = []
        for name in ["a", "b", "c", "d", "b"] {
            recents = GoatQuickActions.recording(GoatRecentThread(environmentID: "env", threadID: name, title: "Thread \(name)"), in: recents)
        }
        XCTAssertEqual(recents.map(\.threadID), ["b", "d", "c"])
        let kept = GoatQuickActions.recording(GoatRecentThread(environmentID: "env", threadID: "d", title: ""), in: recents)
        XCTAssertEqual(kept.first?.title, "Thread d", "an unknown title does not wipe the known one")

        let actions = GoatQuickActions.actions(recents: recents, locale: Locale(identifier: "en"))
        XCTAssertEqual(actions.map(\.title), ["New task", "Thread b", "Thread d", "Thread c"])
        XCTAssertEqual(actions.map(\.href), ["/new", "/threads/env/b", "/threads/env/d", "/threads/env/c"])
        XCTAssertEqual(GoatQuickActions.actions(recents: [], locale: Locale(identifier: "ko")).map(\.title), ["새 작업"])
    }

    func testQuickActionLinksGoThroughTheDeepLinkMatcherAndNothingElsePasses() {
        XCTAssertEqual(GoatQuickActions.link(href: "/new"), .route(.newTaskProject(defaultMachine: false)))
        let spaced = GoatRecentThread(environmentID: "env 1", threadID: "env 1::thread/2", title: "Spaced")
        let href = GoatQuickActions.actions(recents: [spaced], locale: Locale(identifier: "en")).last?.href ?? ""
        XCTAssertEqual(href, "/threads/env%201/env%201%3A%3Athread%2F2")
        XCTAssertEqual(
            GoatQuickActions.link(href: href),
            .detail(.thread(.existing(GoatThreadRef(environmentId: "env 1", threadId: "env 1::thread/2"))))
        )
        for bad in ["https://evil.example", "//evil.example", "/settings", "/threads/one", "/threads/a/b/c", "/threads//x",
                    "/threads/a/b?prompt=x", "/threads/a/b#f", "/new/extra", "/new?prompt=hi", "", "/approve/x"] {
            XCTAssertNil(GoatQuickActions.link(href: bad), bad)
        }
    }

    func testOpenedThreadsBecomeQuickActionsAndGoWithTheirComputer() async throws {
        let workspace = await makeWorkspace()
        let store = GoatRecentThreadStore(defaults: makeDefaults())
        let thread = try XCTUnwrap(workspace.threads.first { !$0.machineID.isEmpty })
        let english = Locale(identifier: "en")
        GoatHomeScreenSync.record(GoatThreadRef(environmentId: thread.machineID, threadId: thread.id), workspace: workspace, store: store)
        store.recents.append(GoatRecentThread(environmentID: "unpaired", threadID: "old", title: "Old"))

        let actions = GoatHomeScreenSync.quickActions(workspace: workspace, store: store, locale: english)
        XCTAssertEqual(actions.map(\.title), ["New task", thread.title])
        XCTAssertEqual(store.recents.map(\.threadID), [thread.id], "the removed computer's thread is forgotten")

        let link = try XCTUnwrap(GoatQuickActions.link(href: XCTUnwrap(actions.last).href))
        XCTAssertTrue(workspace.navigator.open(link))
        XCTAssertEqual(workspace.selectedThreadID, thread.id)
    }

    func testTheAppDelegateAndRootWireQuickActions() throws {
        let delegate = try Self.text("Sources/App/GoatAppDelegate.swift")
        XCTAssertTrue(delegate.contains("configurationForConnecting"))
        XCTAssertFalse(delegate.contains("options.shortcutItem"), "the scene delegate alone opens a launch's action, so it opens once")
        let scene = try Self.text("Sources/App/GoatQuickActions.swift")
        XCTAssertTrue(scene.contains("connectionOptions.shortcutItem"))
        XCTAssertTrue(scene.contains("performActionFor shortcutItem"))
        XCTAssertTrue(delegate.contains("GoatQuickActionSceneDelegate.self"))
        // Inside the app's language, so the actions follow it instead of the phone's.
        let root = try Self.text("Sources/App/GoatAppRootView.swift")
        let sync = try XCTUnwrap(root.range(of: "GoatHomeScreenSync(workspace:"))
        let language = try XCTUnwrap(root.range(of: ".environment(\\.locale, activeLocale)"))
        XCTAssertLessThan(sync.lowerBound, language.lowerBound)
    }

    private static func text(_ path: String) throws -> String {
        let root = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
        return try String(contentsOf: root.appendingPathComponent(path), encoding: .utf8)
    }

    // MARK: - TH-12 keyboard shortcuts

    func testThreadNumbersDoNotUseTheOldOrderOfAListThatIsNotShowing() async throws {
        let workspace = await makeWorkspace()
        let model = workspace.threadsListModel
        workspace.navigator.selectTab(.threads)
        let rows = workspace.keyboardThreadRows()
        XCTAssertGreaterThan(rows.count, 1)
        let old = Array(workspace.threads.prefix(1))
        model.lastActiveRenderSnapshot = ThreadsViewModel.ActiveRenderSnapshot(
            threads: old, machines: [], bots: [], botSessionIDs: [], projectOptions: [], layout: model.layout(threads: old, selectedThreadID: nil)
        )
        workspace.navigator.selectTab(.bots)
        XCTAssertEqual(workspace.keyboardThreadRows().map(\.id), rows.map(\.id))
    }

    func testThePadEnablesSearchThreadNumbersAndThePaletteAndThreadToolsOnlyInAThread() async throws {
        let workspace = await makeWorkspace()
        let commands = WorkspacePadCommands(workspace: workspace, collapsed: false)
        let everywhere: Set<GoatKeyboardCommand> = [.commandPalette, .focusSearch, .threadJump(1), .threadJump(9), .newTask, .toggleSidebar]
        let threadTools: Set<GoatKeyboardCommand> = [.files, .terminal, .review]
        XCTAssertTrue(commands.enabled.isSuperset(of: everywhere))
        XCTAssertTrue(commands.enabled.isDisjoint(with: threadTools))

        let thread = try XCTUnwrap(workspace.keyboardThreadRows().first)
        workspace.openThread(id: thread.id, machineID: thread.machineID)
        XCTAssertTrue(commands.enabled.isSuperset(of: everywhere.union(threadTools)))

        workspace.isMachinePickerPresented = true
        XCTAssertTrue(commands.enabled.isDisjoint(with: everywhere.union(threadTools)), "a sheet keeps its keys")
        XCTAssertEqual(commands.perform(.commandPalette), .ignored)
    }

    func testThreadNumbersOpenTheListsRowsInOrder() async throws {
        let workspace = await makeWorkspace()
        let commands = WorkspacePadCommands(workspace: workspace, collapsed: false)
        let rows = workspace.keyboardThreadRows()
        XCTAssertGreaterThan(rows.count, 1)
        XCTAssertEqual(commands.perform(.threadJump(2)), .handled)
        XCTAssertEqual(workspace.selectedThreadID, rows[1].id)
        XCTAssertEqual(commands.perform(.threadJump(1)), .handled)
        XCTAssertEqual(workspace.selectedThreadID, rows[0].id)
        if rows.count < 9 { XCTAssertEqual(commands.perform(.threadJump(9)), .ignored) }
    }

    func testFilesTerminalAndReviewOpenForTheOpenThreadOnce() async throws {
        let workspace = await makeWorkspace()
        let commands = WorkspacePadCommands(workspace: workspace, collapsed: false)
        let thread = try XCTUnwrap(workspace.keyboardThreadRows().first)
        for (command, page) in [(GoatKeyboardCommand.files, GoatRouteName.threadFiles), (.terminal, .threadTerminal), (.review, .threadReview)] {
            workspace.openThread(id: thread.id, machineID: thread.machineID)
            XCTAssertEqual(commands.perform(command), .handled)
            XCTAssertEqual(workspace.navigator.path.last?.name, page)
            XCTAssertEqual(workspace.navigator.path.last?.threadRef?.threadId, thread.id)
            XCTAssertEqual(commands.perform(command), .ignored, "the page is already open")
        }
    }

    func testSearchFocusShowsTheListAndOpensItsSearchKeepingTheText() async {
        let workspace = await makeWorkspace()
        workspace.navigator.selectTab(.inbox)
        XCTAssertEqual(WorkspacePadCommands(workspace: workspace, collapsed: false).perform(.focusSearch), .focusSearch)
        await workspace.focusThreadsSearch(collapsed: false)
        XCTAssertEqual(workspace.selectedTab, .threads)
        XCTAssertTrue(workspace.threadsListModel.isSearchPresented)

        workspace.threadsListModel.searchQuery = "build"
        await workspace.focusThreadsSearch(collapsed: false)
        XCTAssertTrue(workspace.threadsListModel.isSearchPresented)
        XCTAssertEqual(workspace.threadsListModel.searchQuery, "build")
    }

    func testShortcutsWorkWhileTypingAndTheShellMountsBothHosts() throws {
        let enabled: Set<GoatKeyboardCommand> = [.commandPalette, .paletteDismiss, .paletteNext, .threadJump(3), .files]
        let shortcuts = WorkspacePadShortcutButtons.shortcuts(enabled: enabled)
        XCTAssertEqual(Set(shortcuts.map(\.command)), [.commandPalette, .threadJump(3), .files], "plain arrows and Escape stay with the text")
        let shell = try Self.text("Sources/Navigation/WorkspacePadShell.swift")
        for part in ["GoatHardwareKeyboardCommandsHost(", "WorkspacePadShortcutButtons(", "WorkspaceCommandPaletteView("] {
            XCTAssertTrue(shell.contains(part), part)
        }
        XCTAssertTrue(try Self.text("Sources/Navigation/WorkspaceRetainedSlots.swift").contains("viewModel: viewModel.threadsListModel"))
    }

    // MARK: - TH-12 command palette

    private func item(_ title: String, _ kind: WorkspaceCommandPaletteItem.Kind, detail: String? = nil, keywords: [String] = [], isOpen: Bool = false) -> WorkspaceCommandPaletteItem {
        WorkspaceCommandPaletteItem(
            id: "\(kind)-\(title)", kind: kind, title: title, detail: detail, symbol: "circle", keywords: keywords, action: .settingsTab, isOpen: isOpen
        )
    }

    func testPaletteRanksTitlesOverOtherTextAndKeepsProjectsForSearch() {
        let items = [
            item("Open settings", .action, keywords: ["preferences"]), item("Usage", .action, keywords: ["limits"]),
            item("goat", .project, detail: "New thread"),
            item("Fix the build", .thread, detail: "goat"), item("Build widgets", .thread, detail: "goat"),
            item("Rebuild cache", .thread), item("Release notes", .thread, detail: "build farm"),
        ]
        func titles(_ query: String) -> [String] { WorkspaceCommandPalette.results(items, query: query).map(\.title) }
        XCTAssertEqual(titles("build"), ["Build widgets", "Fix the build", "Rebuild cache", "Release notes"])
        XCTAssertEqual(titles("fix goat"), ["Fix the build"], "every word has to match")
        XCTAssertEqual(titles("goat").first, "goat")
        XCTAssertEqual(titles("PREF"), ["Open settings"])
        XCTAssertEqual(titles("> build"), [])
        XCTAssertEqual(titles(">us"), ["Usage"])
        XCTAssertFalse(titles("").contains("goat"), "projects wait for a search")
        XCTAssertEqual(titles("").first, "Open settings")
        XCTAssertEqual(titles("zzz"), [])
    }

    func testPaletteLimitsThreadsAndPutsTheOpenThreadLast() {
        let threads = (0..<30).map { item("Thread \($0)", .thread, isOpen: $0 == 0) }
        let actions = (0..<6).map { item("New thread \($0)", .action) }
        let results = WorkspaceCommandPalette.results(actions + threads, query: "thread")
        XCTAssertEqual(results.filter { $0.kind == .thread }.count, WorkspaceCommandPalette.threadLimit)
        XCTAssertEqual(results.filter { $0.kind == .action }.count, WorkspaceCommandPalette.secondaryLimit)
        let few = WorkspaceCommandPalette.results([threads[0], threads[1]], query: "thread")
        XCTAssertEqual(few.map(\.title), ["Thread 1", "Thread 0"])
    }

    func testPaletteSelectionWrapsResetsOnTypingAndPicksByNumber() {
        let model = WorkspaceCommandPaletteModel(items: [item("One", .action), item("Two", .action), item("Three", .action)])
        model.moveSelection(by: -1)
        XCTAssertEqual(model.selected?.title, "Three")
        model.moveSelection(by: 1)
        XCTAssertEqual(model.selected?.title, "One")
        model.moveSelection(by: 1)
        model.query = "t"
        XCTAssertEqual(model.selectedIndex, 0)
        XCTAssertEqual(model.item(numbered: 2)?.title, "Three")
        XCTAssertNil(model.item(numbered: 9))
        model.query = "zzz"
        XCTAssertNil(model.selected)
    }

    func testPaletteItemsComeFromTheWorkspaceAndRun() async throws {
        let workspace = await makeWorkspace()
        let commands = WorkspacePadCommands(workspace: workspace, collapsed: false)
        let thread = try XCTUnwrap(workspace.keyboardThreadRows().first { !$0.projectID.isEmpty || !$0.title.isEmpty })
        workspace.openThread(id: thread.id, machineID: thread.machineID)
        let items = WorkspaceCommandPalette.items(workspace: workspace, commands: commands, locale: Locale(identifier: "ko"))
        let ids = Set(items.map(\.id))
        for id in ["open_notes", "new_thread_in", "open_settings", "appearance", "usage", "go_to_file", "open_terminal", "review_changes", "copy_thread_id"] {
            XCTAssertTrue(ids.contains("action:\(id)"), id)
        }
        XCTAssertEqual(ids.count, items.count, "ids are unique")
        XCTAssertEqual(items.first { $0.id == "action:open_settings" }?.title, "설정 열기")
        XCTAssertTrue(items.contains { $0.action == .thread(id: thread.id, machineID: thread.machineID) && $0.isOpen })

        let appearance = try XCTUnwrap(items.first { $0.id == "action:appearance" })
        XCTAssertEqual(workspace.runPaletteItem(appearance, commands: commands), .handled)
        XCTAssertEqual(workspace.navigator.path.last?.name, .settingsAppearance)
        XCTAssertTrue(workspace.navigator.isSettingsOpen)
    }

    // MARK: - DM-05 Subscription usage widget

    private static let now = Date(timeIntervalSince1970: 1_797_000_000)

    private func account(
        _ id: String, _ provider: UsageProviderKind = .codex, session: Double, weekly: Double,
        status: UsageLimitStatus = .ready, age: TimeInterval = 60, resetIn: TimeInterval = 3_600
    ) -> UsageLimitAccount {
        UsageLimitAccount(
            id: id, provider: provider, name: "person@example.com", email: "person@example.com", status: status,
            windows: [
                UsageLimitWindow(id: "s", label: "Session", usedPercent: session, resetsAt: Self.now.addingTimeInterval(resetIn), kind: "session"),
                UsageLimitWindow(id: "w", label: "Weekly", usedPercent: weekly, resetsAt: Self.now.addingTimeInterval(90_000), kind: "weekly"),
            ],
            checkedAt: Self.now.addingTimeInterval(-age)
        )
    }

    private func environment(_ limits: [UsageLimitAccount]) -> [UsageEnvironmentRecord] {
        [UsageEnvironmentRecord(id: "studio", label: "Mac Studio", enabled: true, connected: true, limits: limits)]
    }

    func testWidgetSnapshotPoolsAccountsAndHoldsNoNames() throws {
        let environments = environment([
            account("a", session: 20, weekly: 90), account("b", session: 40, weekly: 70),
            account("paused", session: 100, weekly: 100, status: .paused), account("c", .claude, session: 5, weekly: 10),
            account("g", .grok, session: 5, weekly: 10),
        ])
        let snapshot = try XCTUnwrap(UsageWidgetSnapshot.make(environments: environments, now: Self.now))
        XCTAssertEqual(snapshot.providers.map(\.name), ["Codex", "Claude"])
        XCTAssertEqual(snapshot.providers[0].accountCount, 2)
        XCTAssertEqual(snapshot.providers[0].windows.map(\.label), ["Weekly", "Session"], "the tightest limit comes first")
        XCTAssertEqual(snapshot.providers[0].windows.map(\.remaining), [20, 70])
        XCTAssertEqual(snapshot.checkedAt, Self.now.addingTimeInterval(-60))
        XCTAssertEqual(snapshot.providers[0].expiresAt, Self.now.addingTimeInterval(-60 + 900))
        XCTAssertFalse(String(decoding: try snapshot.encoded(), as: UTF8.self).contains("person"))
    }

    func testWidgetSnapshotExpiresAtTheNextResetAndNeverShowsAnUndatedReading() throws {
        let soon = try XCTUnwrap(UsageWidgetSnapshot.make(environments: environment([account("a", session: 20, weekly: 30, resetIn: 120)]), now: Self.now))
        XCTAssertEqual(soon.providers[0].expiresAt, Self.now.addingTimeInterval(120))
        var undated = account("a", session: 20, weekly: 30)
        undated.checkedAt = nil
        let unknown = try XCTUnwrap(UsageWidgetSnapshot.make(environments: environment([undated]), now: Self.now))
        XCTAssertEqual(unknown.providers[0].windows, [])
        XCTAssertNil(unknown.providers[0].expiresAt)
        XCTAssertNil(UsageWidgetSnapshot.make(environments: environment([]), now: Self.now), "an empty read replaces nothing")
    }

    func testThePublisherWritesTheFileTheWidgetReadsOnlyWhenItChanged() throws {
        let folder = FileManager.default.temporaryDirectory.appendingPathComponent("b26-widget-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: folder) }
        let reloads = Build26CallLog()
        let publisher = AppGroupUsageWidgetPublisher(directory: folder) { reloads.append("reload", "") }
        let environments = environment([account("a", session: 20, weekly: 30)])
        publisher.publish(environments: environments, now: Self.now)
        publisher.publish(environments: environments, now: Self.now)
        publisher.publish(environments: environment([]), now: Self.now)
        XCTAssertEqual(reloads.methods.count, 1)

        let file = folder.appendingPathComponent("subscription-usage-widget.json")
        let json = try XCTUnwrap(JSONSerialization.jsonObject(with: Data(contentsOf: file)) as? [String: Any])
        let provider = try XCTUnwrap((json["providers"] as? [[String: Any]])?.first)
        let window = try XCTUnwrap((provider["windows"] as? [[String: Any]])?.first)

        // The extension cannot be linked here, so its own fields are read from its source.
        let widget = try Self.text("Extensions/Widget/WidgetSubscriptionUsage.swift")
        for key in Set(json.keys).union(provider.keys).union(window.keys) {
            XCTAssertTrue(widget.contains("var \(key): "), "the widget does not read \(key)")
        }
        XCTAssertTrue(widget.contains("\"subscription-usage-widget.json\""))
        XCTAssertTrue(widget.contains("static let kind = \"\(AppGroupUsageWidgetPublisher.widgetKind)\""))
        XCTAssertTrue(try Self.text("Extensions/Widget/GOAT2NativeWidgetBundle.swift").contains("GoatSubscriptionUsageWidget()"))

        publisher.clear()
        XCTAssertFalse(FileManager.default.fileExists(atPath: file.path))
    }

    func testReadingUsagePublishesTheLimits() async throws {
        let (client, bridge, envID) = await Build25AppearanceNotifTests.connectedClient()
        bridge.rpcResponder = { _, _ in (true, "{}", nil) }
        let publisher = RecordingPublisher()
        _ = try await ClientUsageService(client: client, widgetPublisher: publisher).loadUsage(window: UsageViewModel().window, forceRefresh: true)
        XCTAssertEqual(publisher.published, [[envID]])
    }

    func testTheWidgetsTapOpensUsageLimits() throws {
        XCTAssertTrue(try Self.text("Extensions/Widget/WidgetSubscriptionUsage.swift").contains("://settings/usage?tab=limits"))
        guard case .settingsPage(let page)? = GoatDeepLink.parse(path: "settings/usage", query: ["tab": "limits"]) else {
            return XCTFail("the link does not open Usage")
        }
        XCTAssertEqual(page.name, .settingsUsage)
    }

    /// The extensions stay out of the shipping app until Apple has their App IDs, App Group and profiles.
    func testTheShippingTargetDoesNotEmbedTheExtensionsYet() throws {
        let project = try Self.text("project.yml")
        XCTAssertFalse(project.contains("\n      - target: GOAT2NativeWidgets"))
        XCTAssertFalse(project.contains("\n      - target: GOAT2NativeShareExtension"))
        XCTAssertFalse(project.contains("\n      - target: GOAT2NativeWatchCompanion"))
    }

    // MARK: - PL-03 device name

    func testAnIPadPairsAsAnIPad() throws {
        XCTAssertEqual(LiveGoatCoreClientPairing.genericDeviceName(isPad: true), "iPad")
        XCTAssertEqual(LiveGoatCoreClientPairing.genericDeviceName(isPad: false), "iPhone")
        XCTAssertEqual(LiveGoatCoreClientPairing.sanitizedDeviceName("\u{0001}", isPad: true), "GOAT iPad")
        XCTAssertEqual(LiveGoatCoreClientPairing.sanitizedDeviceName("\u{0001}", isPad: false), "GOAT iPhone")
        XCTAssertEqual(LiveGoatCoreClientPairing.sanitizedDeviceName("Desk iPad", isPad: true), "Desk iPad")
    }
}

private final class RecordingPublisher: UsageWidgetPublishing, @unchecked Sendable {
    private let lock = NSLock()
    private var log: [[String]] = []
    var published: [[String]] { lock.withLock { log } }
    func publish(environments: [UsageEnvironmentRecord], now: Date) { lock.withLock { log.append(environments.map(\.id)) } }
    func clear() {}
}
