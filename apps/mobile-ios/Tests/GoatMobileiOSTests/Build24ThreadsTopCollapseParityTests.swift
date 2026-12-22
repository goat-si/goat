import Foundation
import ImageIO
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

#if canImport(AppKit)
import AppKit
#elseif canImport(UIKit)
import UIKit
#endif

/// Build 24 lane 8: the top of the Threads tab and its folds read like RN and Web. No bot attention cards, nothing for
/// zero thread groups, and launched threads fold to RN's flat line (`thread-list-v2-group-rows.tsx:47-101`).
@MainActor
final class Build24ThreadsTopCollapseParityTests: XCTestCase {
    private typealias Groups = Build22ThreadListGroupsTests
    private typealias F = ThreadListFixtures
    private let en = Locale(identifier: "en")
    private let ko = Locale(identifier: "ko")

    // MARK: Attention and thread groups

    /// RN has no consumer of the attention stream and Web only notifies from it, so the tab neither subscribes nor draws
    /// a card. What needs the person reaches the phone as the host's `phone_alert`; a worker's result has no alert, as in RN.
    func testTheThreadsTabNeverSubscribesToBotAttention() async throws {
        let support = Groups()
        let (client, fake, _, _) = try await support.makeConnectedClient()
        let workspace = support.isolatedWorkspace(client)
        await workspace.refresh()
        let viewModel = F.viewModel()
        let subscribed = await support.host(ThreadsTabView(workspace: workspace, viewModel: viewModel)) {
            !Groups.sentFrames(fake, type: "subscribe_thread_groups").isEmpty
        }
        XCTAssertTrue(subscribed, "groups still arrive live")
        XCTAssertTrue(Groups.sentFrames(fake, type: "subscribe_attention").isEmpty)
        viewModel.threadGroups.stopAll()
    }

    /// RN `MobileThreadGroupsSection` and Web `ThreadGroupSections` return null with no groups. New group stays in the
    /// thread row's menu (Web `sectionMenu.ts:21-37`).
    func testZeroGroupsDrawNothingAndNewGroupStaysInTheRowMenu() async throws {
        let support = Groups()
        let (client, fake, socketID, _) = try await support.makeConnectedClient()
        let workspace = support.isolatedWorkspace(client)
        let viewModel = F.viewModel()
        let store = viewModel.threadGroups
        viewModel.syncThreadGroups(client: client, connectedMachineIDs: [Groups.envID])
        try await support.answerGroups(store, fake, socketID)
        XCTAssertNotNil(store.creationEnvironmentID(selected: nil), "this host keeps groups and has none")
        XCTAssertEqual(height(mount(viewModel, workspace)), 0)

        let thread = F.thread(HostScopedThreadID.format(environmentID: Groups.envID, threadID: "thr-1"), machine: Groups.envID)
        let row = ThreadListRowModel(thread: thread, lifecycle: ThreadListLifecycle(), variant: .card,
                                     snoozed: false, pinned: false, canMoveUp: false, canMoveDown: false)
        let context = viewModel.rowActionContext(for: row, destinations: ThreadsTabDestinations(openMachines: {}), client: client)
        let actions = ThreadRowActionResolver.menu(context).flatMap { [$0.action] + $0.children.map(\.action) }
        XCTAssertTrue(actions.contains(.newGroupWithThread))

        try await support.answerGroups(store, fake, socketID, groups: [[
            "groupId": "g", "title": "Release", "ownerMachine": Groups.nodeID, "createdBy": "person", "members": [], "position": 0, "revision": 1,
        ]])
        for _ in 0..<2_000 where store.allGroups.isEmpty { await Task.yield() }
        XCTAssertGreaterThan(height(mount(viewModel, workspace)), 60, "a group is listed once it exists")
        store.stopAll()
    }

    private func mount(_ viewModel: ThreadsViewModel, _ workspace: WorkspaceViewModel) -> some View {
        ThreadsGroupsMountHostView(viewModel: viewModel, workspace: workspace, threads: [], onOpenThread: { _ in })
            .frame(width: 390)
    }

    private func height(_ view: some View) -> CGFloat {
        #if canImport(AppKit)
        NSHostingView(rootView: view).fittingSize.height
        #else
        UIHostingController(rootView: view).sizeThatFits(in: CGSize(width: 390, height: CGFloat.greatestFiniteMagnitude)).height
        #endif
    }

    // MARK: Launched threads fold

    /// RN draws text, then dots at the trailing edge. A fill, border or divider would put ink outside those.
    func testTheFoldIsAFlatLineWithTrailingDots() throws {
        let states: [LaunchChildState] = [.working, .working, .working, .finished, .finished, .finished, .finished, .finished]
        for scheme in [ColorScheme.light, .dark] {
            let ink = try ink(ThreadLaunchGroupRowView(label: "23 threads · 3 running", states: states, depth: 0, expanded: false, onToggle: {}),
                              scheme: scheme)
            let columns = ink.columns
            let left = try XCTUnwrap(columns.first), right = try XCTUnwrap(columns.last)
            XCTAssertTrue((20...25).contains(left), "the chevron starts at RN's 20pt, got \(left)")
            XCTAssertEqual(right, 369, accuracy: 1, "the last dot ends 20pt from the edge")
            // Eight 6pt dots with 2pt gaps are 62pt wide.
            XCTAssertEqual(try XCTUnwrap(columns.first { $0 > 250 }), 308, accuracy: 1)
            XCTAssertTrue(columns.allSatisfy { $0 < 220 || $0 > 300 }, "nothing is drawn between the label and the dots")
            XCTAssertLessThanOrEqual(try XCTUnwrap(ink.rows.last), 30, "no divider under RN's 30pt line")
            XCTAssertGreaterThanOrEqual(ink.height, 44, "DESIGN.md's touch target")
        }
    }

    /// RN indents 16pt per level and draws no guide lines (`thread-list-v2-group-rows.tsx:29-43`).
    func testNestedLinesIndentWithoutGuideLines() throws {
        func left(_ view: some View) throws -> Int { try XCTUnwrap(ink(view, scheme: .light).columns.first) }
        func fold(_ depth: Int) -> some View {
            ThreadLaunchGroupRowView(label: "2 threads", states: [], depth: depth, expanded: true, onToggle: {})
        }
        let root = try left(fold(0))
        XCTAssertEqual(try left(fold(1)), root + 16)
        XCTAssertEqual(try left(fold(2)), root + 32)
        let more = try left(ThreadLaunchMoreRowView(hidden: 30, depth: 0, onShowMore: {}))
        XCTAssertTrue((34...36).contains(more), "RN: (depth + 1) * 16 + 18, got \(more)")
        XCTAssertEqual(try left(ThreadLaunchMoreRowView(hidden: 30, depth: 1, onShowMore: {})), more + 16)
        func row(_ depth: Int) -> some View {
            ThreadRowView(row: ThreadListRowModel(thread: F.thread("a"), lifecycle: ThreadListLifecycle(), variant: .card, snoozed: false,
                                                  pinned: false, canMoveUp: false, canMoveDown: false, depth: depth),
                          swipe: ThreadRowSwipe(primary: nil, snooze: nil), menu: [], showsPreview: false, snoozeWakeLabel: nil,
                          showsTrailingDivider: false, onOpen: {}, onAction: { _ in })
        }
        XCTAssertEqual(try left(row(1)), try left(row(0)) + 16)
    }

    #if !canImport(AppKit)
    /// The lines grow with the person's text size (macOS has no Dynamic Type).
    func testTheFoldLinesFollowDynamicType() throws {
        func height(_ view: some View, _ size: DynamicTypeSize) -> CGFloat {
            UIHostingController(rootView: view.dynamicTypeSize(size)).sizeThatFits(in: CGSize(width: 390, height: 1_000)).height
        }
        let lines: [AnyView] = [
            AnyView(ThreadLaunchGroupRowView(label: "2 threads", states: [], depth: 0, expanded: false, onToggle: {})),
            AnyView(ThreadLaunchMoreRowView(hidden: 30, depth: 0, onShowMore: {})),
            AnyView(ThreadLaunchGroupStatusRowView(depth: 0, state: .failed, onRetry: {})),
        ]
        for line in lines { XCTAssertGreaterThan(height(line, .accessibility5), height(line, .large)) }
    }
    #endif

    /// Korean copy is Web's (`ko/sidebar.json:49-61`); English is RN's and Web's.
    func testFoldCopyMatchesWeb() {
        let summary = summarizeLaunchGroup([.working, .attention, .finished], totalCount: 627, runningCount: 7, attentionCount: 2)
        XCTAssertEqual(summary.localizedDisplayText(locale: ko), "스레드 627개 · 실행 중 7개 · 확인 필요 2개")
        XCTAssertEqual(summary.localizedDisplayText(locale: en), "627 threads · 7 running · 2 need you")
        XCTAssertEqual(launchMoreLabel(hidden: 30, locale: ko).text, "25개 더 보기")
        XCTAssertEqual(launchMoreLabel(hidden: 30, locale: en).text, "+25 more")
        XCTAssertEqual(ThreadListBotsFold.headerTitle(count: 3, locale: ko), "봇 · 실행 중 3개")
        XCTAssertEqual(ThreadListBotsFold.headerTitle(count: 3, locale: en), "Bots · 3 running")
        XCTAssertEqual(ThreadListPriorityMenu.entries(canMarkAllRead: true, canClearRead: true, locale: ko).map(\.title),
                       ["모두 읽음으로 표시", "읽은 스레드 치우기"])
    }

    // MARK: Section chrome

    #if !canImport(AppKit)
    /// RN centres the ellipsis on the label and its hairline (`thread-list-v2-priority-header.tsx:100-114`). Only a
    /// window draws a menu's own label; `ImageRenderer` puts a placeholder there.
    func testThePriorityGlyphSitsOnTheLabelLine() async throws {
        let header = ThreadListPriorityHeader(count: 7, canMarkAllRead: true, canClearRead: true, onMarkAllRead: {}, onClearRead: {})
        let size = CGSize(width: 390, height: 60)
        let render = await windowImage(header.frame(height: 60, alignment: .top), size: size, scheme: .light, locale: en)
        let image = try Self.ink(XCTUnwrap(render.cgImage))
        let hairline = try XCTUnwrap(image.rows(in: 150..<300).first)
        let glyph = image.rows(in: 345..<389)
        let middle = Double(try XCTUnwrap(glyph.first) + (try XCTUnwrap(glyph.last))) / 2
        XCTAssertEqual(middle, Double(hairline), accuracy: 1.5)
    }

    private func windowImage(_ view: some View, size: CGSize, scheme: ColorScheme, locale: Locale, scale: CGFloat = 1) async -> UIImage {
        let palette = GoatColorPalette.resolved(for: scheme)
        let window = UIWindow(frame: CGRect(origin: .zero, size: size))
        window.overrideUserInterfaceStyle = scheme == .dark ? .dark : .light
        let controller = UIHostingController(rootView: view
            .background(RNWorkspaceSurfaces.listCanvas(for: palette).color)
            .environment(\.goatPalette, palette).environment(\.colorScheme, scheme).environment(\.locale, locale)
            .environment(\.scenePhase, .active))
        controller.safeAreaRegions = []
        window.rootViewController = controller
        window.makeKeyAndVisible()
        defer { window.isHidden = true; window.rootViewController = nil }
        // discipline-allow: test-fixed-sleep layout settles before a render; no child process or deadline
        try? await Task.sleep(for: .milliseconds(900))
        let format = UIGraphicsImageRendererFormat()
        format.scale = scale
        // A hostless test window has no scene, so drawHierarchy would be black.
        return UIGraphicsImageRenderer(size: size, format: format).image { window.layer.render(in: $0.cgContext) }
    }

    /// Opt-in PNGs (GOAT_SNAPSHOT_DIR=<dir>) of the whole tab as the owner reported it: launchers with many children on a
    /// host that keeps groups and has none.
    func testWriteTabSnapshots() async throws {
        guard let path = ProcessInfo.processInfo.environment["GOAT_SNAPSHOT_DIR"], !path.isEmpty else {
            throw XCTSkip("Set GOAT_SNAPSHOT_DIR to write PNGs")
        }
        let directory = URL(fileURLWithPath: path, isDirectory: true)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        let support = Groups()
        let (client, fake, socketID, _) = try await support.makeConnectedClient()
        func emit(_ frame: [String: Any]) {
            fake.emitInboundFrame(environmentID: Groups.envID, socketID: socketID, rawJSON: LiveGoatCoreClientProjections.encodeJSON(frame))
        }
        func card(_ id: String, _ title: String, running: Bool, launcher: String? = nil) -> [String: Any] {
            var card: [String: Any] = ["id": id, "kind": "thread", "title": title, "status": running ? "running" : "idle", "updatedAt": "2026-12-22T08:00:00Z"]
            if running { card["activeRunId"] = "run-\(id)" }
            if let launcher { card["launchedBy"] = ["kind": "launch", "threadId": launcher, "via": "thread_launch"] }
            return card
        }
        emit(["type": "cards_changed", "cards": [card("a", "Threads tab design", running: true), card("b", "Relay reconnect fix", running: true),
                                                 card("c", "Release checklist", running: false), card("d", "Docs pass", running: false)]
            + (0..<30).map { card("a\($0)", "Lane \($0)", running: $0 < 3, launcher: "a") }
            + (0..<5).map { card("b\($0)", "Check \($0)", running: $0 < 2, launcher: "b") }])
        await client.waitForDrainIdle()
        let workspace = support.isolatedWorkspace(client)
        await workspace.refresh()
        let viewModel = F.viewModel()
        await viewModel.loadLifecycle(threads: workspace.threads, client: client)
        viewModel.syncThreadGroups(client: client, connectedMachineIDs: [Groups.envID])
        try await support.answerGroups(viewModel.threadGroups, fake, socketID)
        for open in [false, true] {
            if open { viewModel.revealLaunchGroups(workspace.threads.filter { $0.title == "Relay reconnect fix" }.map(\.id)) }
            for (locale, scheme) in [(ko, ColorScheme.light), (en, .dark)] {
                GoatL10n.setActiveLocale(locale)
                let image = await windowImage(ThreadsTabView(workspace: workspace, viewModel: viewModel), size: CGSize(width: 390, height: 844),
                                              scheme: scheme, locale: locale, scale: 2)
                try XCTUnwrap(image.pngData()).write(to: directory.appendingPathComponent(
                    "threads-tab-\(open ? "open" : "folded")-\(locale.identifier)-\(scheme == .dark ? "dark" : "light").png"))
            }
        }
        GoatL10n.setActiveLocale(en)
        viewModel.threadGroups.stopAll()
    }
    #endif

    /// RN `showTrailingDivider` (`threadListV2ListItems.ts:396-404`): only between a row and a row right after it.
    func testRowsDrawADividerOnlyBeforeAnotherRow() {
        func row(_ id: String, depth: Int = 0) -> ThreadsListDisplayItem {
            .row(ThreadListRowModel(thread: F.thread(id), lifecycle: ThreadListLifecycle(), variant: .card, snoozed: false,
                                    pinned: false, canMoveUp: false, canMoveDown: false, depth: depth))
        }
        let items: [ThreadsListDisplayItem] = [
            .priorityHeader(count: 2), row("a"), row("b"), .threadsDivider, row("c"), row("child", depth: 1),
            .launchMore(parentID: "c", machineID: "m", depth: 0, hidden: 3, loadedCount: 1), row("last"),
        ]
        XCTAssertEqual(ThreadsListDisplayItems.dividedRowIDs(items), ["a", "c"])
    }

    // MARK: Bots fold

    private final class Clock { var now = Date(timeIntervalSince1970: 1_800_000_000) }

    private func layout(_ running: [ThreadSummary]) -> ThreadListLayout {
        var input = ThreadListPartitionInput(threads: running)
        input.hidesGoatBotThreads = true
        return ThreadListPartition.build(input)
    }

    private func botThread(_ id: String, title: String? = nil, archived: Bool = false, kind: String = "coding",
                           launchedBy: String? = nil, status: ThreadListStatus = .working) -> ThreadSummary {
        ThreadSummary(id: id, title: title ?? id, projectName: "goat", machineName: "mac-studio", previewText: "",
                      runState: status == .working ? .running : .idle, unreadCount: 0, isPinned: false, isArchived: archived,
                      machineID: "mac-studio", status: status, botWorkKind: kind,
                      launchOrigin: launchedBy.map { ThreadLaunchOrigin(kind: "launch", threadID: $0, environmentID: "mac-studio", via: "thread_launch") })
    }

    /// The host's first page, as the tab has it before live threads join.
    private func viewModelWithAPage(_ threads: [ThreadSummary]) async -> ThreadsViewModel {
        let viewModel = F.viewModel()
        let host = ThreadsHostDouble { query in
            ThreadPageResult(items: query.runStates == nil ? threads : [], nextCursor: nil, hasMore: false, totalCount: threads.count)
        }
        await viewModel.loadPage(fetch: host.fetch)
        return viewModel
    }

    private func fold(_ viewModel: ThreadsViewModel, running: [ThreadSummary], all: [ThreadSummary]) -> [String] {
        viewModel.botsFoldThreads(layout(running), threads: all).map(\.title)
    }

    /// RN and Web keep an ended thread for 2.5 s, so a gap between two turns leaves the fold as it was. When it does go,
    /// it comes back closed.
    func testTheBotsFoldOutlivesAGapBetweenTurnsAndThenCloses() {
        let clock = Clock()
        let viewModel = F.viewModel(now: { clock.now })
        let bot = botThread("bot")
        viewModel.noteRunningBotThreads(["bot"])
        viewModel.isBotsFoldExpanded = true
        XCTAssertEqual(fold(viewModel, running: [bot], all: [bot]), ["bot"])
        XCTAssertEqual(fold(viewModel, running: [], all: [bot]), ["bot"], "still drawn in the frame its run ends")

        viewModel.noteRunningBotThreads([])
        clock.now += 2
        viewModel.expireBotsFoldHold()
        XCTAssertEqual(fold(viewModel, running: [], all: [bot]), ["bot"])
        XCTAssertTrue(viewModel.isBotsFoldExpanded)

        viewModel.noteRunningBotThreads(["bot"])
        clock.now += 10
        viewModel.expireBotsFoldHold()
        XCTAssertTrue(viewModel.isBotsFoldExpanded, "the next turn began within the hold")

        viewModel.noteRunningBotThreads([])
        clock.now += 2.6
        viewModel.expireBotsFoldHold()
        XCTAssertTrue(fold(viewModel, running: [], all: [bot]).isEmpty)
        XCTAssertFalse(viewModel.isBotsFoldExpanded)
    }

    /// RN reads every thread for the fold (`threadListBotsFoldRows.ts:11-20`). A bot launches most of its coding work, and
    /// the list draws launched threads only under their launcher.
    func testCodingWorkABotLaunchedReachesTheFold() async {
        let session = ThreadSummary(id: "session", title: "GOAT", projectName: "goat", machineName: "mac-studio", previewText: "", runState: .idle,
                                    unreadCount: 0, isPinned: false, machineID: "mac-studio", botSession: true)
        let launched = botThread("launched", launchedBy: "session")
        let plain = F.thread("plain")
        let viewModel = await viewModelWithAPage([plain])
        let listed = viewModel.listedThreads(workspaceThreads: [session, launched, plain], selectedThreadID: nil)
        let layout = viewModel.layout(threads: listed, selectedThreadID: nil)
        XCTAssertEqual(layout.runningBotThreads.map(\.id), ["launched"])
        XCTAssertFalse(layout.rows.contains { $0.id == "launched" }, "never in the fold and the list at once")
        XCTAssertTrue(layout.rows.contains { $0.id == "plain" })
    }

    /// Once its run ends, a bot's thread is in no list the tab draws. The hold finds it among all the threads.
    func testAnEndedThreadIsFoundOutsideTheDrawnList() async {
        let viewModel = await viewModelWithAPage([F.thread("plain")])
        let ended = botThread("bot", launchedBy: "session", status: .ready)
        let live = [F.thread("plain"), ended]
        viewModel.noteRunningBotThreads(["bot"])
        viewModel.noteRunningBotThreads([])
        let listed = viewModel.listedThreads(workspaceThreads: live, selectedThreadID: nil)
        XCTAssertEqual(listed.map(\.id), ["plain"])
        let known = ThreadsTabView.knownThreads(live: live, listed: listed, isTabActive: true)
        XCTAssertEqual(viewModel.botsFoldThreads(viewModel.layout(threads: listed, selectedThreadID: nil), threads: known).map(\.id), ["bot"])
    }

    /// A project filter does not touch the fold, so changing it mid-run must not cost the ended thread its hold.
    func testAProjectChangeKeepsTheHoldAndAMachineChangeHidesTheOtherMachine() {
        let viewModel = F.viewModel()
        let bot = botThread("bot")
        viewModel.noteRunningBotThreads(["bot"])
        viewModel.selectProject("web")
        viewModel.noteRunningBotThreads([])
        XCTAssertEqual(fold(viewModel, running: [], all: [bot]), ["bot"])
        viewModel.selectMachine("mbp")
        XCTAssertTrue(fold(viewModel, running: [], all: [bot]).isEmpty)
    }

    /// RN drops the hold of a thread that is gone, archived or no longer coding work, and draws the current copy.
    func testAHeldThreadIsTheCurrentOneOrNone() {
        let viewModel = F.viewModel()
        viewModel.noteRunningBotThreads(["bot"])
        viewModel.noteRunningBotThreads([])
        XCTAssertEqual(fold(viewModel, running: [], all: [botThread("bot", title: "Renamed")]), ["Renamed"])
        XCTAssertTrue(fold(viewModel, running: [], all: []).isEmpty, "deleted")
        XCTAssertTrue(fold(viewModel, running: [], all: [botThread("bot", archived: true)]).isEmpty)
        XCTAssertTrue(fold(viewModel, running: [], all: [botThread("bot", kind: "general")]).isEmpty)
    }

    /// A search takes the fold away at once (`HomeScreen.tsx:797`).
    func testSearchDoesNotHoldBotThreads() {
        let viewModel = F.viewModel()
        viewModel.noteRunningBotThreads(["bot"])
        viewModel.isBotsFoldExpanded = true
        viewModel.openSearch(entryOffset: 0)
        viewModel.searchQuery = "release"
        XCTAssertTrue(fold(viewModel, running: [], all: [botThread("bot")]).isEmpty)
        viewModel.noteRunningBotThreads([])
        XCTAssertFalse(viewModel.isBotsFoldExpanded)
    }

    /// The tab's own observer follows the layout and lets the thread go when its time is up.
    func testTheObserverHoldsAndReleasesOnItsOwn() async {
        let viewModel = F.viewModel(now: { Date() })
        let shown = await Groups().host(Color.clear.modifier(ThreadBotsFoldObserver(viewModel: viewModel, running: ["bot"]))) {
            !viewModel.botsFoldHold.isEmpty
        }
        XCTAssertTrue(shown)
        viewModel.isBotsFoldExpanded = true
        let began = Date()
        let released = await Groups().host(Color.clear.modifier(ThreadBotsFoldObserver(viewModel: viewModel, running: [])), rounds: 400) {
            viewModel.botsFoldHold.isEmpty
        }
        XCTAssertTrue(released)
        XCTAssertGreaterThanOrEqual(Date().timeIntervalSince(began), 2.4)
        XCTAssertFalse(viewModel.isBotsFoldExpanded)
    }

    // MARK: Rendering

    /// Which points of a 390pt wide render differ from the list's own background.
    private struct Ink {
        let width: Int
        let height: Int
        let marked: [Bool]
        var columns: [Int] { (0..<width).filter { x in (0..<height).contains { marked[$0 * width + x] } } }
        var rows: [Int] { rows(in: 0..<width) }
        func rows(in columns: Range<Int>) -> [Int] { (0..<height).filter { y in columns.contains { marked[y * width + $0] } } }
    }

    private func ink(_ view: some View, scheme: ColorScheme) throws -> Ink {
        let palette = GoatColorPalette.resolved(for: scheme)
        let renderer = ImageRenderer(content: view
            .frame(width: 390)
            .background(RNWorkspaceSurfaces.listCanvas(for: palette).color)
            .environment(\.goatPalette, palette).environment(\.colorScheme, scheme).environment(\.locale, en))
        renderer.scale = 1
        return try Self.ink(XCTUnwrap(renderer.cgImage))
    }

    private static func ink(_ image: CGImage) throws -> Ink {
        let width = image.width, height = image.height
        var pixels = [UInt8](repeating: 0, count: width * height * 4)
        let context = try XCTUnwrap(CGContext(data: &pixels, width: width, height: height, bitsPerComponent: 8, bytesPerRow: width * 4,
                                              space: CGColorSpaceCreateDeviceRGB(), bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue))
        context.draw(image, in: CGRect(x: 0, y: 0, width: width, height: height))
        // The bottom left corner is always bare canvas.
        let corner = (height - 1) * width * 4
        let marked = (0..<(width * height)).map { index in
            (0..<3).contains { abs(Int(pixels[index * 4 + $0]) - Int(pixels[corner + $0])) > 6 }
        }
        return Ink(width: width, height: height, marked: marked)
    }

    /// Opt-in PNGs (GOAT_SNAPSHOT_DIR=<dir>) of the folds and headers in both languages and schemes.
    func testWriteFoldSnapshots() throws {
        guard let path = ProcessInfo.processInfo.environment["GOAT_SNAPSHOT_DIR"], !path.isEmpty else {
            throw XCTSkip("Set GOAT_SNAPSHOT_DIR to write PNGs")
        }
        let directory = URL(fileURLWithPath: path, isDirectory: true)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        for (scheme, locale) in [(ColorScheme.light, ko), (.dark, ko), (.light, en), (.dark, en)] {
            let palette = GoatColorPalette.resolved(for: scheme)
            let renderer = ImageRenderer(content: gallery(locale: locale)
                .frame(width: 390)
                .background(RNWorkspaceSurfaces.listCanvas(for: palette).color)
                .environment(\.goatPalette, palette).environment(\.colorScheme, scheme).environment(\.locale, locale))
            renderer.scale = 2
            let name = "folds-\(locale.identifier)-\(scheme == .dark ? "dark" : "light").png"
            let destination = try XCTUnwrap(CGImageDestinationCreateWithURL(
                directory.appendingPathComponent(name) as CFURL, "public.png" as CFString, 1, nil))
            CGImageDestinationAddImage(destination, try XCTUnwrap(renderer.cgImage), nil)
            XCTAssertTrue(CGImageDestinationFinalize(destination))
        }
    }

    private func gallery(locale: Locale) -> some View {
        func row(_ id: String, launches: Bool, depth: Int = 0, divider: Bool = false) -> some View {
            let model = ThreadListRowModel(thread: F.thread(id, runState: launches ? .running : .idle), lifecycle: ThreadListLifecycle(),
                                           variant: .card, snoozed: false, pinned: false, canMoveUp: false, canMoveDown: false,
                                           depth: depth, hasLaunchGroup: launches)
            return ThreadRowView(row: model, swipe: ThreadRowSwipe(primary: nil, snooze: nil), menu: [], showsPreview: false,
                                 snoozeWakeLabel: nil, showsTrailingDivider: divider, onOpen: {}, onAction: { _ in })
        }
        func fold(_ total: Int, _ running: Int, expanded: Bool) -> some View {
            let states = Array(repeating: LaunchChildState.working, count: running)
                + Array(repeating: LaunchChildState.finished, count: max(0, 8 - running))
            let summary = summarizeLaunchGroup(states, totalCount: total)
            return ThreadLaunchGroupRowView(label: summary.localizedDisplayText(locale: locale), states: summary.dots, depth: 0,
                                            expanded: expanded, onToggle: {})
        }
        return VStack(spacing: 0) {
            ThreadListBotsFoldView(running: [F.thread("bot-1"), F.thread("bot-2")], allThreads: [], bots: [], showsMachineLabel: false,
                                   isExpanded: .constant(false), onSelectThread: { _ in })
            ThreadListPriorityHeader(count: 7, canMarkAllRead: true, canClearRead: true, onMarkAllRead: {}, onClearRead: {})
            row("launcher", launches: true)
            fold(627, 6, expanded: false)
            row("open launcher", launches: true)
            fold(30, 3, expanded: true)
            row("child one", launches: false, depth: 1, divider: true)
            row("child two", launches: false, depth: 1)
            ThreadLaunchMoreRowView(hidden: 28, depth: 0, onShowMore: {})
            row("plain", launches: false)
            ThreadListShelfHeader(shelf: .snoozed, count: 4, expanded: false, onToggle: {})
        }
    }
}
