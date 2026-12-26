import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

@MainActor
final class DemoModeControllerTests: XCTestCase {
    private var support: URL!
    private var suite: String!
    private var defaults: UserDefaults!

    override func setUp() async throws {
        suite = "demo-mode-controller-\(UUID().uuidString)"
        defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        support = FileManager.default.temporaryDirectory.appendingPathComponent(suite, isDirectory: true)
        try FileManager.default.createDirectory(at: support, withIntermediateDirectories: true)
    }

    override func tearDown() async throws {
        defaults.removePersistentDomain(forName: suite)
        try? FileManager.default.removeItem(at: support)
    }

    private var storage: DemoModeStorageGuard { DemoModeStorageGuard(defaults: defaults, domain: suite, support: support) }

    private func makeController(
        released: @escaping @MainActor (Set<String>) async -> Void = { _ in }, reload: @escaping @MainActor () -> Void = {}
    ) -> DemoModeController {
        DemoModeController(storage: storage, stores: DemoModeSharedStores(release: released, reload: reload), retryDelay: .zero)
    }

    func testTheWayOutRestoresTheStorageAndOpensPairingOnce() async throws {
        var released: Set<String> = [], hadDemoValueAtReload: Bool?
        let defaults = try XCTUnwrap(defaults)
        let controller = makeController(released: { released = $0 }, reload: { hadDemoValueAtReload = defaults.object(forKey: "goat.demo-only") != nil })
        XCTAssertTrue(controller.enter())
        XCTAssertEqual(controller.phase, .active)
        defaults.set("demo", forKey: "goat.demo-only")

        controller.exit()
        XCTAssertEqual(controller.phase, .leaving, "the storage waits until the demo's screens are gone")
        XCTAssertNotNil(defaults.object(forKey: "goat.demo-only"))
        await controller.finishLeaving()

        XCTAssertEqual(controller.phase, .off)
        XCTAssertNil(controller.client)
        XCTAssertNil(defaults.object(forKey: "goat.demo-only"))
        XCTAssertEqual(released, DemoModeFixtures.machineIDs)
        XCTAssertEqual(hadDemoValueAtReload, false, "the stores read the storage after it was put back")
        XCTAssertEqual(try FileManager.default.contentsOfDirectory(atPath: support.path), [])
        XCTAssertTrue(controller.takePairingRequest())
        XCTAssertFalse(controller.takePairingRequest())
    }

    #if os(macOS)
    /// The header of the shell is a bar that ignores the safe area, so the whole page has to start below the pill.
    func testThePillNeverCoversThePageAndLeavesItAloneWithoutADemo() async throws {
        let controller = makeController()
        XCTAssertEqual(pageTop(under: controller), 0)
        controller.enter()
        XCTAssertGreaterThanOrEqual(pageTop(under: controller), GoatTokens.Layout.minTouchTarget)
    }

    private func pageTop(under controller: DemoModeController) -> CGFloat {
        final class Box { var top: CGFloat = -1 }
        let box = Box()
        let page = GeometryReader { proxy in
            let _ = box.top = proxy.frame(in: .global).minY
            Color.clear
        }
        .ignoresSafeArea()
        .modifier(DemoModePillInset(controller: controller))
        let hosting = NSHostingView(rootView: page)
        hosting.frame = CGRect(x: 0, y: 0, width: 390, height: 700)
        hosting.layoutSubtreeIfNeeded()
        return box.top
    }
    #endif

    func testAPairingLinkDuringTheDemoIsKeptForTheRealShell() async throws {
        let controller = makeController(), link = try XCTUnwrap(URL(string: "goat2-native://pair/x"))
        controller.enter()
        controller.exit(link: link)
        await controller.finishLeaving()
        XCTAssertFalse(controller.takePairingRequest(), "the link opens its own page")
        XCTAssertEqual(controller.takePendingLink(), link)
        XCTAssertNil(controller.takePendingLink())
    }

    func testWithoutACopyOfTheStorageTheDemoDoesNotStart() {
        let controller = DemoModeController(storage: nil)
        XCTAssertFalse(controller.enter())
        XCTAssertEqual(controller.phase, .off)
    }

    /// The real app must not go on over the demo's storage: a later restore would replace what the person did in between.
    func testAFailedRestoreHoldsTheRealAppUntilItWorks() async throws {
        defaults.set("real", forKey: "goat.value")
        let controller = makeController()
        controller.enter()
        defaults.set("demo", forKey: "goat.value")
        let copy = storage.session.appendingPathComponent("defaults.plist"), moved = support.appendingPathComponent("moved.plist")
        try FileManager.default.moveItem(at: copy, to: moved)
        controller.exit()
        await controller.finishLeaving()
        XCTAssertEqual(controller.phase, .leaving)
        XCTAssertTrue(controller.restoreFailed)
        XCTAssertFalse(controller.takePairingRequest())
        XCTAssertFalse(controller.enter())

        let nextLaunch = makeController()
        nextLaunch.recoverAtLaunch()
        XCTAssertEqual(nextLaunch.phase, .leaving, "also after a restart")

        try FileManager.default.moveItem(at: moved, to: copy)
        await controller.finishLeaving()
        XCTAssertEqual(controller.phase, .off)
        XCTAssertFalse(controller.restoreFailed)
        XCTAssertEqual(defaults.string(forKey: "goat.value"), "real")
    }

    /// Each window asks for the end of the demo, and it happens once.
    func testSeveralWindowsLeaveOnce() async throws {
        var releases = 0, reloads = 0
        let controller = makeController(released: { _ in releases += 1; await Task.yield() }, reload: { reloads += 1 })
        controller.enter()
        controller.exit(link: try XCTUnwrap(URL(string: "goat2-native://pair/x")))
        async let first: Void = controller.finishLeaving()
        async let second: Void = controller.finishLeaving()
        _ = await (first, second)
        XCTAssertEqual([releases, reloads], [1, 1])
        XCTAssertNotNil(controller.takePendingLink())
        XCTAssertFalse(controller.takePairingRequest(), "a second window does not open pairing")
    }

    /// The stores that write later on their own, around a real restore of their files.
    func testTheDraftStoresNeverWriteTheDemoAgain() async throws {
        let threads = support.appendingPathComponent("composer-drafts/drafts.json"), tasks = support.appendingPathComponent("new-task-drafts/drafts.json")
        let composer = ComposerDraftStore(fileURL: threads, scheduler: { _, _ in }), newTask = NewTaskDraftStore(fileURL: tasks, scheduler: { _, _ in })
        let real = ComposerDraftStore.key(environmentID: "real", threadID: "t"), demo = ComposerDraftStore.key(environmentID: DemoModeFixtures.studioID, threadID: "t")
        composer.setDraft("real", attachments: [], for: real)
        composer.flush()
        newTask.setLastThreadProject(NewTaskProjectRef(environmentId: "real", projectId: "p"))
        newTask.flush()

        let controller = makeController(
            released: { _ in composer.pauseWrites(); newTask.pauseWrites(); composer.flush(); newTask.flush() },
            reload: { composer.reloadAndResumeWrites(); newTask.reloadAndResumeWrites() }
        )
        controller.enter()
        composer.setDraft("demo", attachments: [], for: demo)
        composer.flush()
        newTask.setLastThreadProject(NewTaskProjectRef(environmentId: DemoModeFixtures.studioID, projectId: "demo"))
        controller.exit()
        await controller.finishLeaving()

        composer.flush()
        newTask.flush()
        XCTAssertEqual(composer.draft(for: real)?.text, "real")
        XCTAssertNil(composer.draft(for: demo))
        XCTAssertEqual(newTask.lastThreadProject?.environmentId, "real")
        for file in [threads, tasks] { XCTAssertFalse(try String(contentsOf: file, encoding: .utf8).contains(DemoModeFixtures.studioID)) }
    }
    func testEachVisitStartsFromNewSampleData() async throws {
        let controller = makeController()
        controller.enter()
        try await XCTUnwrap(controller.client).resolveDecision(decisionID: "dec-demo-ship", action: .approve)
        controller.exit()
        await controller.finishLeaving()
        controller.enter()
        let items = try await XCTUnwrap(controller.client).loadWorkspaceSnapshot().inboxItems
        XCTAssertTrue(items.contains { $0.id == "dec-demo-ship" })
    }

    /// Every thread answers a message with a finished reply, and the thread with a work log shows both too.
    func testAMessageGetsAFinishedReply() async throws {
        let client = DemoModeFixtures.makeClient()
        for thread in try await client.loadWorkspaceSnapshot().threads {
            let result = try await client.dispatchMessage(threadID: thread.id, text: "Hello", attachments: [], configuration: nil, dispatchMode: .auto)
            XCTAssertEqual(result.runState.phase, .idle, thread.id)
            let detail = try await client.loadThreadDetail(threadID: thread.id, machineID: thread.machineID)
            XCTAssertFalse(detail.isStreamingActive, thread.id)
            XCTAssertEqual(detail.messages.suffix(2).map(\.body), ["Hello", DemoModeText.sampleReply.string()], thread.id)
            if let feed = detail.feed { XCTAssertEqual(feed.entries.count, 8, "six entries and the two new messages") }
        }
    }

    /// No computer tells the page about the reply, so the page has to read the thread again by itself.
    func testTheThreadPageShowsTheReply() async throws {
        let model = ThreadDetailViewModel(threadID: "thr-demo-checkout", client: DemoModeFixtures.makeClient())
        await model.load()
        model.draftText = "Please add a test"
        let sent = await model.sendDraft()
        XCTAssertTrue(sent)
        XCTAssertNil(model.sendErrorMessage)
        guard case .loaded(let detail) = model.loadState else { return XCTFail("the thread is open") }
        XCTAssertEqual(detail.messages.suffix(2).map(\.body), ["Please add a test", DemoModeText.sampleReply.string()])
    }

    func testEveryRequestInTheInboxCanBeAnswered() async throws {
        let client = DemoModeFixtures.makeClient()
        try await client.resolveDecision(decisionID: "dec-demo-tests", action: .approve)
        try await client.resolveDecision(decisionID: "dec-demo-ship", action: .approve)
        try await client.answerDecision(decisionID: "dec-demo-search", answer: "Newest")
        let left = try await client.loadWorkspaceSnapshot().inboxItems
        XCTAssertTrue(left.isEmpty)
    }

    /// The thread list says "Approval" or "Input" only while the inbox still has something of that thread.
    func testAThreadStopsWaitingWhenItsRequestsAreAnswered() async throws {
        let client = DemoModeFixtures.makeClient()
        func status(_ title: String) async throws -> ThreadListStatus? {
            try await client.loadWorkspaceSnapshot().threads.first { $0.title == title }?.status
        }
        let before = try await status("Prepare release 2.4")
        XCTAssertEqual(before, .approval)
        try await client.resolveDecision(decisionID: "dec-demo-tests", action: .approve)
        let withDecisionLeft = try await status("Prepare release 2.4")
        XCTAssertEqual(withDecisionLeft, .input)
        try await client.answerDecision(decisionID: "dec-demo-ship", answer: "ship")
        try await client.answerDecision(decisionID: "dec-demo-search", answer: "Newest")
        let released = try await status("Prepare release 2.4"), searched = try await status("Speed up help center search")
        XCTAssertEqual(released, .ready)
        XCTAssertEqual(searched, .ready)
    }

    func testAnEditedArtifactKeepsItsEarlierText() async throws {
        let client = DemoModeFixtures.makeClient(), machine = "mac-studio"
        let listed = try await client.listArtifacts(machineID: machine)
        let artifact = try XCTUnwrap(listed.first), first = artifact.latestVersion
        let original = try await client.readArtifactText(machineID: machine, artifactID: artifact.artifactId, version: first).text
        _ = try await client.updateArtifact(machineID: machine, artifactID: artifact.artifactId, expectedVersion: first, text: "Shorter")
        let edited = try await client.readArtifactText(machineID: machine, artifactID: artifact.artifactId, version: first + 1).text
        let earlier = try await client.readArtifactText(machineID: machine, artifactID: artifact.artifactId, version: first).text
        XCTAssertEqual(edited, "Shorter")
        XCTAssertEqual(earlier, original)
        _ = try await client.restoreArtifact(machineID: machine, artifactID: artifact.artifactId, version: first, expectedVersion: first + 1)
        let restored = try await client.readArtifactText(machineID: machine, artifactID: artifact.artifactId, version: first + 2).text
        XCTAssertEqual(restored, original)
    }

    func testABotKeepsTheConversation() async throws {
        let client = DemoModeFixtures.makeClient(), service = GoatBotRouteScreen.service(for: client)
        let bots = try await service.listBots()
        XCTAssertEqual(bots.first?.name, "GOAT Bot")
        for bot in bots {
            let chat = try XCTUnwrap(bot.chats.first), before = try await service.loadChat(botID: bot.id, chatID: chat.id).rows.count
            try await service.send(botID: bot.id, chatID: chat.id, text: "Hello", attachments: [], clientKey: "k-\(bot.id)")
            let rows = try await service.loadChat(botID: bot.id, chatID: chat.id).rows
            XCTAssertEqual(rows.count, before + 2, bot.id)
            XCTAssertEqual(rows.last?.text, DemoModeText.sampleReply.string(), bot.id)
            XCTAssertFalse(rows.contains(where: \.isStreaming), bot.id)
        }
    }

    /// A home screen action waits in its own store. Pairing must not open over it.
    func testLeavingForAWaitingLinkDoesNotOpenPairing() async {
        let controller = makeController()
        controller.enter()
        controller.exit(opensPairing: false)
        await controller.finishLeaving()
        XCTAssertEqual(controller.phase, .off)
        XCTAssertFalse(controller.takePairingRequest())
        XCTAssertNil(controller.takePendingLink())
    }

    /// What was typed a moment before the demo is part of the copy.
    func testUnsavedDraftsAreSavedBeforeTheCopy() async throws {
        let file = support.appendingPathComponent("composer-drafts/drafts.json")
        let composer = ComposerDraftStore(fileURL: file, scheduler: { _, _ in }), key = ComposerDraftStore.key(environmentID: "real", threadID: "t")
        composer.setDraft("typed just now", attachments: [], for: key)
        let stores = DemoModeSharedStores(
            save: { composer.flushAndWait() }, release: { _ in composer.pauseWrites() }, reload: { composer.reloadAndResumeWrites() }
        )
        let controller = DemoModeController(storage: storage, stores: stores, retryDelay: .zero)
        controller.enter()
        controller.exit()
        await controller.finishLeaving()
        XCTAssertEqual(composer.draft(for: key)?.text, "typed just now")
    }

    /// Sample data cannot pair, and the browser and device views have no sample, so their buttons stay hidden.
    func testTheDemoOpensOnlyItsOwnPages() {
        let workspace = GoatAppRootView.makeWorkspaceViewModel(client: DemoModeFixtures.makeClient(), identity: .preview)
        for name in [GoatRouteName.settingsEnvironmentNew, .pair, .connectionsNew] { XCTAssertTrue(workspace.navigator.canOpen(name)) }
        for name in [GoatRouteName.goatBot, .thread, .notes, .artifactViewer, .settings] { XCTAssertTrue(workspace.navigator.canOpen(name), name.rawValue) }
        XCTAssertTrue(workspace.navigator.registry.registeredNames.isSubset(of: DemoModePages.allowed))
        for name in [GoatRouteName.pullRequests, .threadTerminal, .threadFiles, .projectFiles, .mediaStudio, .newTaskProject, .decisions, .settingsMicrophone, .settingsNotifications] {
            XCTAssertFalse(workspace.navigator.canOpen(name), name.rawValue)
        }
        XCTAssertFalse(workspace.canStartNewTask)
        XCTAssertFalse(DecisionsRouteScreen.showsHistoryButton(workspace.navigator), "the inbox header offers no history")
        XCTAssertNil(workspace.threadBoardService, "a board would show the design fixtures")
        XCTAssertNil(workspace.liveSurfaceClients.device)
        XCTAssertNil(workspace.liveSurfaceClients.browser)
        XCTAssertFalse(ConnectAppsGoogle.googleDisconnectPurgeConfirmationUIImplemented)
    }

    /// A call would promise that messages go to a voice provider, on a page without the demo label.
    func testTheDemoOffersNoVoiceCall() async throws {
        let client = DemoModeFixtures.makeClient()
        XCTAssertTrue(ThreadDetailViewModel(threadID: "thr-demo-checkout", client: client).isDemoMode)
        XCTAssertFalse(ThreadDetailViewModel(threadID: "thr-demo-checkout", client: PreviewGoatCoreClient()).isDemoMode)
        for (isOffered, expectsVoice) in [(true, true), (false, false)] {
            let entry = ThreadLiveVoiceEntryPolicy.resolve(
                threadID: "thr-demo-checkout", machineID: "computer", loadedMachineID: nil, threadTitle: nil, draftText: "",
                hasStagedAttachments: false, isEditingQueuedMessage: false, isThreadLoaded: true, isSending: false, isDictationBusy: false,
                connection: ComposerConnectionState(phase: .connected), awaitingQuestionAnswer: false, isSessionActive: false, isOffered: isOffered
            )
            XCTAssertEqual(entry != .standardSend, expectsVoice)
        }
        let model = GoatBotFullViewModel(service: GoatBotRouteScreen.service(for: client))
        await model.start()
        XCTAssertNotNil(model.liveVoiceTarget, "the chat is open, so only the demo hides the call")
        XCTAssertTrue(model.canOpenModelPicker)
        XCTAssertTrue(model.composerMenuItems.contains(.resetBotMemory))
        XCTAssertTrue(model.interceptsClear("/clear"))
        model.isDemo = true
        XCTAssertFalse(model.interceptsClear("/clear"), "it is a message like any other then")
        XCTAssertFalse(model.composerMenuItems.contains(.resetSession) || model.composerMenuItems.contains(.resetBotMemory))
        XCTAssertNil(model.liveVoiceTarget)
        XCTAssertFalse(model.canOpenModelPicker, "the picker would open without models")
    }

    #if os(macOS)
    /// The capsule lays out exactly four subviews and collapses with any other number, so a hidden button leaves a view behind.
    func testTheBotsMessageBoxKeepsItsSizeInTheDemo() async throws {
        let model = GoatBotFullViewModel(service: GoatBotRouteScreen.service(for: DemoModeFixtures.makeClient()))
        await model.start()
        func height() -> CGFloat {
            let bar = GoatBotComposerBar(viewModel: model, staticLayout: false).frame(width: 390).fixedSize(horizontal: false, vertical: true)
            let hosting = NSHostingView(rootView: bar)
            hosting.layoutSubtreeIfNeeded()
            return hosting.fittingSize.height
        }
        let normal = height()
        XCTAssertGreaterThanOrEqual(normal, ComposerCapsuleStyle.compactRowHeight)
        model.isDemo = true
        XCTAssertEqual(height(), normal, accuracy: 1)
    }
    #endif

    /// The sample data takes no new artifact, so a code block of a sample thread has no button to save it.
    func testACodeBlockInTheDemoOffersNoSaving() {
        func target(_ client: PreviewGoatCoreClient) -> ArtifactSaveTarget? {
            ArtifactSaveTarget(context: ThreadMcpAppFeedContext(
                client: client, viewModel: ThreadDetailViewModel(threadID: "thr-demo-checkout", client: client), environmentID: "computer"
            ))
        }
        XCTAssertNotNil(target(PreviewGoatCoreClient()))
        XCTAssertNil(target(DemoModeFixtures.makeClient()))
    }

    /// The allowed pages have rows of their own. A row for a page the demo does not open would do nothing.
    func testAllowedPagesOfferNothingThatCannotWork() async throws {
        let client = DemoModeFixtures.makeClient()
        func aboutRows(_ client: PreviewGoatCoreClient) -> [String] {
            let navigator = GoatAppRootView.makeWorkspaceViewModel(client: client, identity: .preview).navigator
            let about = SettingsAboutViewModel(
                build: SettingsAboutBuildInfo(version: "1", build: nil, bundleIdentifier: "si.goat.goat2.native", penChannel: .release),
                canOpen: { name in GoatRouteName(rawValue: name.rawValue).map(navigator.canOpen) ?? false }, onOpen: { _ in }
            )
            return about.sections.flatMap(\.rows).map(\.id)
        }
        XCTAssertEqual(aboutRows(PreviewGoatCoreClient()), ["storage", "diagnostics", "licenses", "legal", "report", "version"])
        XCTAssertEqual(aboutRows(client), ["licenses", "legal", "report", "version"])
        let service = GoatBotRouteScreen.service(for: client)
        for bot in try await service.listBots() {
            let home = try await service.loadHome(botID: bot.id)
            XCTAssertFalse(home.routines.contains(where: \.canRunNow), "no computer runs it")
            XCTAssertEqual(home.routineAccess, .readOnly, "a saved check-in would offer Run now")
        }
    }

    /// Nothing from the design fixtures or from a real setup is in what a reviewer reads.
    func testTheSampleDataHasNoInternalWords() async throws {
        let client = DemoModeFixtures.makeClient(), snapshot = try await client.loadWorkspaceSnapshot()
        var words = snapshot.threads.map { "\($0.title) \($0.projectName) \($0.machineName)" }
        words += snapshot.bots.map { "\($0.name) \($0.roleSummary)" } + snapshot.inboxItems.map { "\($0.title) \($0.summary)" }
        for thread in snapshot.threads {
            words += try await client.loadThreadDetail(threadID: thread.id, machineID: nil).messages.map(\.body)
            words.append("\(try await client.loadThreadChrome(threadID: thread.id).gitStatus as Any)")
            let allowsSideChat = try await client.loadThreadDetail(threadID: thread.id, machineID: nil).sideChatAllowed
            XCTAssertFalse(allowsSideChat, thread.id)
            for query in ["app", "goat", "src", "s"] {
                words += try await client.searchFiles(threadID: thread.id, query: query, limit: 20).map(\.path)
            }
        }
        let service = GoatBotRouteScreen.service(for: client)
        for bot in try await service.listBots() {
            words.append(bot.machineName)
            words += try await service.loadChat(botID: bot.id, chatID: bot.chats[0].id).rows.map(\.text)
            let home = try await service.loadHome(botID: bot.id)
            words += [home.machineLabel] + home.routines.map { "\($0.title) \($0.prompt)" }
            words += try await service.listBotFiles(botID: bot.id).files.map(\.relativePath)
        }
        for machine in DemoModeFixtures.machineIDs {
            for row in try await client.loadNotesFeed(environmentID: machine).notes {
                words += [row.title, try await client.readNote(environmentID: machine, path: row.path).body]
            }
            words += await client.loadLibraryProjects(machineID: machine).map { "\($0.title) \($0.workspaceRoot)" }
            for file in try await client.loadHostMemorySnapshot(machineID: machine).files {
                words += [file.path, try await client.readHostMemoryFile(machineID: machine, path: file.path).content]
            }
            for artifact in try await client.listArtifacts(machineID: machine) {
                words += [artifact.title, try await client.readArtifactText(machineID: machine, artifactID: artifact.artifactId, version: 1).text]
            }
            words += await client.loadArchivedThreads(machineID: machine).map(\.title)
        }
        words += try await client.loadProjectOverviewSnapshot().groups.map(\.label)
        let terminals = try await client.loadTerminalSnapshot(threadID: nil).sessions
        XCTAssertTrue(terminals.isEmpty)
        XCTAssertGreaterThan(words.count, 50, "the check reads the pages")
        for word in ["goat2", "jun", "U9ATA", "keychain", "cutover", "macbookpro2", "mac-studio", "cc-linux", "kim_wiki", "goat-si", "RN parity"] {
            XCTAssertFalse(words.contains { $0.localizedCaseInsensitiveContains(word) }, word)
        }
    }
}
