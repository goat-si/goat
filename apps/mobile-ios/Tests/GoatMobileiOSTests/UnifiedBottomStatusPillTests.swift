import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// JUN's phone, 2026-12-26: "탭 1개 열림", "컴퓨터 조작 중 · 긴급 중지" and "백그라운드 작업 1개" stood as three bars above the
/// composer. They are one pill now, with Emergency Stop on it and everything else one tap away in its sheet.
@MainActor
final class UnifiedBottomStatusPillTests: XCTestCase {
    private typealias Line = ThreadStatusLine
    private static let en = Locale(identifier: "en"), ko = Locale(identifier: "ko")
    private let thread = GoatThreadRef(environmentId: "env-1", threadId: "thr-1")
    private let pnpm = [Line.Task(label: "pnpm test")]

    private func input(tabs: Int = 0, devices: Int = 0) -> ThreadFloatingControlInput {
        var input = ThreadFloatingControlInput()
        input.isReady = true
        input.browserTabCount = tabs
        input.devicePreviewCount = devices
        input.canOpenBrowserPreview = true
        input.canOpenDevicePreview = true
        return input
    }

    private func height(_ view: some View, width: CGFloat) -> CGFloat {
        let renderer = ImageRenderer(content: view.frame(width: width).environment(\.goatPalette, .light))
        return CGFloat(renderer.cgImage?.height ?? 0) / renderer.scale
    }

    // MARK: One pill

    func testBrowserComputerUseAndBackgroundWorkAreOnePillWithEmergencyStop() throws {
        // The floating band above the composer no longer draws its own tabs pill.
        let band = ThreadFloatingControlLogic.bandState(input(tabs: 1, devices: 1))
        XCTAssertFalse(band.hasCapsule, "a second pill floats above the line: \(band.visibleSegments)")
        XCTAssertEqual(band.visibleSegments, [])

        let live = ThreadFloatingControlLogic.state(input(tabs: 1))
        let facts = Line.Facts(tasks: pnpm, stop: .tasks, computerUse: .active(target: nil), browserTabs: live.browserTabCount)
        let line = try XCTUnwrap(Line.resolve(facts, locale: Self.en))
        XCTAssertEqual(line.text(), "Computer use active · Running: pnpm test · One tab open")
        XCTAssertEqual(Line.resolve(facts, locale: Self.ko)?.text(), "컴퓨터 조작 중 · \(ThreadStatusCopy(locale: Self.ko).running("pnpm test")) · 탭 1개 열림")
        XCTAssertEqual(line.symbol, .computer)
        XCTAssertEqual(line.stop, .computerUse, "Emergency Stop is the pill's one-tap action while the computer is used")
        XCTAssertEqual(ThreadStatusCopy(locale: Self.ko).stopLabel(.computerUse), "긴급 중지")

        // One bar: the 44 pt line and its 8 pt gap, at the narrowest and a common width, in Korean and English.
        for locale in [Self.en, Self.ko] {
            let line = try XCTUnwrap(Line.resolve(facts, locale: locale))
            for width: CGFloat in [320, 393] {
                XCTAssertEqual(height(ThreadStatusLineView(line: line, onOpen: {}, onStop: {}), width: width), 52, accuracy: 1, "\(locale) \(width)")
            }
        }
    }

    func testTheComputerUseStripIsNoLongerAnotherBar() throws {
        let banner = try String(contentsOf: Self.detail("FloatingWorkingStatus.swift"), encoding: .utf8)
        XCTAssertFalse(banner.contains("ThreadComputerUseStopStrip("), "the pending slot draws computer use as its own bar")
        let detail = try String(contentsOf: Self.detail("ThreadDetailView.swift"), encoding: .utf8)
        XCTAssertTrue(detail.contains("ThreadFloatingControlLogic.bandState("), "the band draws the tabs pill again")
    }

    func testOnlyBrowserTabsAreTheSameSinglePill() throws {
        XCTAssertFalse(ThreadFloatingControlLogic.bandState(input(tabs: 1)).hasCapsule)
        let line = try XCTUnwrap(Line.resolve(.init(browserTabs: 1), locale: Self.ko))
        XCTAssertEqual(line.text(), "탭 1개 열림")
        XCTAssertEqual(line.symbol, .browser)
        XCTAssertNil(line.stop)
        XCTAssertEqual(Line.resolve(.init(browserTabs: 3, devices: 2), locale: Self.en)?.text(), "3 tabs open · 2 devices open")
        XCTAssertEqual(Line.resolve(.init(devices: 1), locale: Self.en)?.symbol, .device)
    }

    func testTheBandStillOffersScrollToEnd() {
        var scrolled = input(tabs: 1)
        scrolled.followsEnd = false
        let band = ThreadFloatingControlLogic.bandState(scrolled)
        XCTAssertTrue(band.showsScrollToEnd)
        XCTAssertFalse(ThreadFloatingControlLogic.reservesCoverage(band, hasStatus: false), "the circle alone keeps no room")
    }

    func testAStoppedComputerSaysSoAndLeavesTheOtherStop() throws {
        let facts = Line.Facts(agents: .init(live: 1, total: 2), stop: .agents, computerUse: .stopped)
        let line = try XCTUnwrap(Line.resolve(facts, locale: Self.en))
        XCTAssertEqual(line.text(), "Computer use stopped · Resume on desktop · Agents 1/2")
        XCTAssertEqual(line.text(step: 1), "Computer use stopped · Agents 1/2")
        XCTAssertEqual(line.symbol, .computerStopped)
        XCTAssertEqual(line.stop, .agents)
    }

    func testTheEmergencyStopShowsItsOwnProgress() throws {
        let busy = try XCTUnwrap(Line.resolve(.init(stop: .agents, isStopping: false, computerUse: .active(target: "Notes"), isStoppingComputer: true), locale: Self.en))
        XCTAssertEqual(busy.text(), "Controlling Notes")
        XCTAssertTrue(busy.isStopping)
        let idle = try XCTUnwrap(Line.resolve(.init(stop: .agents, isStopping: true, computerUse: .active(target: "Notes")), locale: Self.en))
        XCTAssertFalse(idle.isStopping, "stopping the agents does not dim Emergency Stop")
    }

    // MARK: The stops never give way

    func testAnOpenRequestKeepsTheWholeLineAndALoadingThreadOnlyComputerUse() async {
        let floating = ThreadFloatingControlModel(stopStore: ThreadBackgroundStopStore())
        floating.backgroundWork = ThreadBackgroundWork(
            items: [.init(taskID: "cmd", kind: .command, label: "pnpm test", description: nil, childThreadID: nil, waiting: false)],
            parentBusy: false, canOperateThread: true, delegatesChildStopToParent: false
        )
        let approval = ThreadMessageItem(
            id: "approval", role: .assistant, authorLabel: "GOAT", body: "May I push?", timestampLabel: "", isStreaming: false,
            inlineApproval: ThreadInlineApprovalCard(decisionID: "dec-1", title: "Run git push", summary: "Pushes.", requiresBiometricApproval: false)
        )
        let client = PreviewGoatCoreClient(snapshot: TestGoatCoreClient.sampleSnapshot, page2Threads: [], messagesByThreadID: ["thr-keychain": [approval]])
        let vm = ThreadDetailViewModel(threadID: "thr-keychain", machineID: "mac-studio", client: client)
        let ref = GoatThreadRef(environmentId: "mac-studio", threadId: "thr-keychain")

        XCTAssertNil(ThreadStatusLineMount.facts(viewModel: vm, floating: floating, thread: ref, isDraft: false), "nothing while it loads")
        let loading = ThreadStatusLineMount.facts(viewModel: vm, floating: floating, thread: ref, isDraft: false, computerUse: .active(target: nil))
        XCTAssertEqual(loading, Line.Facts(computerUse: .active(target: nil)))

        await vm.load()
        XCTAssertEqual(ThreadPendingRequests.approvals(in: vm.messages).count, 1)
        let beside = ThreadStatusLineMount.facts(viewModel: vm, floating: floating, thread: ref, isDraft: false)
        XCTAssertEqual(beside?.tasks, pnpm, "an approval hid the line and the Stop of the background work with it")
        XCTAssertEqual(beside?.stop, .tasks)
        let asking = ThreadStatusLineMount.facts(viewModel: vm, floating: floating, thread: ref, isDraft: false, computerUse: .active(target: nil))
        XCTAssertEqual(asking.flatMap { Line.resolve($0, locale: Self.en) }?.stop, .computerUse)
        XCTAssertEqual(asking.flatMap { Line.resolve($0, locale: Self.en) }?.text(), "Computer use active · Running: pnpm test")
    }

    /// The pending slot scrolls and is capped. The Force stop of a turn that does not answer Stop sits below it, above the composer.
    func testTheForceStopIsPinnedAboveTheComposer() throws {
        let detail = try String(contentsOf: Self.detail("ThreadDetailView.swift"), encoding: .utf8)
        let pending = try XCTUnwrap(detail.range(of: "} pending: {")), composer = try XCTUnwrap(detail.range(of: "} composer: {"))
        let banner = try XCTUnwrap(detail.range(of: "ThreadRunStopBannerView(viewModel: viewModel)"))
        let line = try XCTUnwrap(detail.range(of: "ThreadStatusLineMount("))
        XCTAssertFalse(banner.lowerBound > pending.lowerBound && banner.lowerBound < composer.lowerBound, "Force stop scrolls with the cards")
        XCTAssertTrue(banner.lowerBound > composer.lowerBound && banner.lowerBound < line.lowerBound, "Force stop is not in the dock above the line")
    }

    /// The band showed a device in a draft, and tabs and devices while a thread loads or is a provider's sub-agent. The line does too.
    func testLiveViewsStayOnTheLineWhereTheBandShowedThem() async {
        let floating = ThreadFloatingControlModel(stopStore: ThreadBackgroundStopStore())
        floating.receiveTabs([RemoteBrowserTab(id: "tab", owner: .agent)])
        floating.receiveDevices(DeviceServiceSnapshot(hosts: [], devices: [], sessions: [
            DeviceSessionRecord(threadId: "thr-keychain", hostId: "h", deviceId: "d", platform: .ios, openedAt: "0"),
        ]), threadId: "thr-keychain")
        let entries = ThreadFloatingControlDestinations(openDevicePreview: { _ in }, openBrowserPreview: { _ in })
        let vm = ThreadDetailViewModel(threadID: "thr-keychain", machineID: "mac-studio", client: PreviewGoatCoreClient())
        let ref = GoatThreadRef(environmentId: "mac-studio", threadId: "thr-keychain")
        func facts(draft: Bool) -> Line.Facts? {
            ThreadStatusLineMount.facts(viewModel: vm, floating: floating, thread: ref, isDraft: draft, entries: entries)
        }
        XCTAssertEqual(facts(draft: false), Line.Facts(browserTabs: 1, devices: 1), "while it loads")
        XCTAssertEqual(facts(draft: true), Line.Facts(devices: 1), "a draft has no browser, as on the band")
        await vm.load()
        vm.turnControl.control.isProviderSubagent = true
        XCTAssertEqual(facts(draft: false), Line.Facts(browserTabs: 1, devices: 1), "a provider's sub-agent")
        XCTAssertNil(ThreadStatusLineMount.facts(viewModel: vm, floating: floating, thread: ref, isDraft: false), "no screen to open, no row")
    }

    func testTheComputerShowsOnlyWhileItCanBeStopped() {
        let model = ThreadComputerUseStopModel(), click = ThreadComputerUseActivity(itemID: "a", target: "Notes")
        XCTAssertEqual(model.status(activity: click, state: .init(canStop: true, hostStopped: false)), .active(target: "Notes"))
        XCTAssertNil(model.status(activity: click, state: .init(canStop: false, hostStopped: false)), "no stop, no bar, as before")
        XCTAssertNil(model.status(activity: nil, state: .init(canStop: true, hostStopped: false)))
        XCTAssertEqual(model.status(activity: nil, state: .init(canStop: true, hostStopped: true)), nil)
        XCTAssertEqual(model.status(activity: click, state: .init(canStop: true, hostStopped: true)), .stopped)
    }

    // MARK: The sheet

    func testTheSheetReachesEverySectionInOneTap() {
        let everything = ThreadStatusSheet.sections(
            hasGoal: true, hasPersistence: true, hasAgents: true, hasTasks: true,
            live: .init(computerUse: .active(target: nil), browserTabs: 1, devices: 1), canOpenBrowser: true, canOpenDevices: true
        )
        XCTAssertEqual(everything, [.computerUse, .goal, .persistence, .agents, .tasks, .browser, .devices])
        let browserOnly = ThreadStatusSheet.sections(
            hasGoal: false, hasPersistence: false, hasAgents: false, hasTasks: false,
            live: .init(browserTabs: 2), canOpenBrowser: true, canOpenDevices: true
        )
        XCTAssertEqual(browserOnly, [.browser])
        let cannotOpen = ThreadStatusSheet.sections(
            hasGoal: false, hasPersistence: false, hasAgents: false, hasTasks: true,
            live: .init(browserTabs: 2, devices: 1), canOpenBrowser: false, canOpenDevices: false
        )
        XCTAssertEqual(cannotOpen, [.tasks], "a row that cannot open is not shown")
    }

    // MARK: Pictures

    /// Opt-in pictures of the pill in both palettes, in Korean as on JUN's phone. Set GOAT_SNAPSHOT_DIR to write them.
    func testWriteUnifiedPillPictures() throws {
        guard let path = ProcessInfo.processInfo.environment["GOAT_SNAPSHOT_DIR"], !path.isEmpty else {
            throw XCTSkip("Set GOAT_SNAPSHOT_DIR to write the pictures")
        }
        let directory = URL(fileURLWithPath: path, isDirectory: true)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        let everything = try XCTUnwrap(Line.resolve(.init(tasks: pnpm, stop: .tasks, computerUse: .active(target: nil), browserTabs: 1), locale: Self.ko))
        let browser = try XCTUnwrap(Line.resolve(.init(browserTabs: 1), locale: Self.ko))
        let pills = VStack(spacing: 0) {
            ThreadStatusLineView(line: everything, onOpen: {}, onStop: {})
            ThreadStatusLineView(line: browser, onOpen: {}, onStop: {})
        }
        .environment(\.locale, Self.ko)
        for scheme in [ColorScheme.light, .dark] {
            let file = directory.appendingPathComponent("unified-pill-ko-\(scheme == .dark ? "dark" : "light").png")
            try Build32ComposerModelNameTests.picture(pills, height: 130, scheme: scheme).write(to: file)
        }
    }

    private static func detail(_ name: String) -> URL {
        URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
            .appendingPathComponent("Sources/Features/Threads/Detail/\(name)")
    }
}
