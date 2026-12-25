#if os(iOS)
import SwiftUI
import UIKit
import XCTest
@testable import GoatMobileiOSCore

/// An iPad window that goes from two columns to one and back (Slide Over, a narrow Split View, Stage Manager) keeps the pages
/// that are open, with what someone typed in them.
@MainActor
final class Build33PadResizeTests: XCTestCase {
    /// What the pages of a test did. A page keeps a draft of its own, as the board plan and scheduled task editors do.
    @MainActor
    private final class Probe {
        var made: [String: Set<UUID>] = [:]
        var drawn: [String: String] = [:]
        var drafts: [String: Binding<String>] = [:]
        var onScreen: Set<String> = []
    }

    private struct Page: View {
        let name: String
        let probe: Probe
        @State private var draft = "saved"
        @State private var identity = UUID()

        var body: some View {
            let _ = probe.drawn[name] = draft
            Text(draft)
                .onAppear {
                    probe.made[name, default: []].insert(identity)
                    probe.drafts[name] = $draft
                    probe.onScreen.insert(name)
                }
                .onDisappear { probe.onScreen.remove(name) }
        }
    }

    private var window: UIWindow?

    override func tearDown() async throws {
        window?.rootViewController = nil
        window?.isHidden = true
        window = nil
    }

    func testAnEditorKeepsItsDraftWhenTheWindowNarrowsAndWidens() async throws {
        let (navigator, probe) = try await openShell()
        XCTAssertTrue(navigator.navigate(.goatBot()))
        await type("half a plan", in: "bot", probe)

        for round in 1...2 {
            await narrow(navigator)
            await expectOnScreen("bot", probe, "narrow \(round)")
            await widen(navigator)
            await expectOnScreen("bot", probe, "wide \(round)")
        }
        XCTAssertEqual(probe.made["bot"]?.count, 1, "the page is made once")
        XCTAssertEqual(probe.drawn["bot"], "half a plan")
        XCTAssertEqual(navigator.path.map(\.name), [.goatBot])
    }

    func testAPageAboveAnotherStaysOpenAndKeepsItsDraft() async throws {
        let (navigator, probe) = try await openShell()
        XCTAssertTrue(navigator.navigate(.goatBot()))
        await type("first", in: "bot", probe)
        XCTAssertTrue(navigator.navigate(.newTaskProject(defaultMachine: false)))
        await type("second", in: "task", probe)

        await narrow(navigator)
        await expectOnScreen("task", probe, "narrow")
        XCTAssertEqual(navigator.path.map(\.name), [.goatBot, .newTaskProject], "no page is lost")
        await widen(navigator)
        await expectOnScreen("task", probe, "wide")
        XCTAssertEqual(navigator.path.map(\.name), [.goatBot, .newTaskProject])
        XCTAssertEqual(probe.made.mapValues(\.count), ["bot": 1, "task": 1])
        XCTAssertEqual(probe.drawn, ["bot": "first", "task": "second"])
    }

    func testTheNarrowWindowOpensAndLeavesPages() async throws {
        let (navigator, probe) = try await openShell()
        await narrow(navigator)
        XCTAssertTrue(navigator.navigate(.goatBot()))
        await expectOnScreen("bot", probe, "opened in the narrow window")
        navigator.popToWorkspace()
        let left = await wait { probe.onScreen.isEmpty }
        XCTAssertTrue(left, "the page left the screen")
        XCTAssertTrue(navigator.path.isEmpty)
        // Opened again, and the window gets its columns back with the page open.
        XCTAssertTrue(navigator.navigate(.goatBot()))
        await expectOnScreen("bot", probe, "opened again")
        await widen(navigator)
        await expectOnScreen("bot", probe, "wide")
        XCTAssertEqual(navigator.path.map(\.name), [.goatBot])
    }

    /// Back on the first page of the narrow window closes it, and Back on the page above it closes only that one.
    func testBackInTheNarrowWindowClosesOnePageAtATime() async throws {
        let (navigator, probe) = try await openShell()
        XCTAssertTrue(navigator.navigate(.goatBot()))
        await expectOnScreen("bot", probe, "wide")
        await narrow(navigator)
        XCTAssertTrue(navigator.navigate(.newTaskProject(defaultMachine: false)))
        await expectOnScreen("task", probe, "above")

        try await goBack()
        await expectOnScreen("bot", probe, "after the first Back")
        XCTAssertEqual(navigator.path.map(\.name), [.goatBot])
        try await goBack()
        let closed = await wait { navigator.path.isEmpty }
        XCTAssertTrue(closed, "after the second Back: \(navigator.path.map(\.name))")
        let left = await wait { probe.onScreen.isEmpty }
        XCTAssertTrue(left, "the list shows")
    }

    /// Holding Back lists the pages below, and the list of threads closes them all.
    func testJumpingBackToTheListClosesEveryPage() async throws {
        for animated in [true, false] {
            let (navigator, probe) = try await openShell()
            await narrow(navigator)
            XCTAssertTrue(navigator.navigate(.goatBot()))
            await expectOnScreen("bot", probe, "first page")
            XCTAssertTrue(navigator.navigate(.newTaskProject(defaultMachine: false)))
            await expectOnScreen("task", probe, "second page")

            try await goBack(toList: true, animated: animated)
            let closed = await wait { navigator.path.isEmpty && probe.onScreen.isEmpty }
            XCTAssertTrue(closed, "animated \(animated): \(navigator.path.map(\.name)), on screen \(probe.onScreen)")
        }
    }

    /// Back in the moment the window widens, or just before: both columns still show something, and the page is closed.
    func testBackWhileTheWindowWidensLeavesNoEmptyWindow() async throws {
        for pages in 1...2 {
            for animated in [true, false] {
                for start in [Start.back, .resize, .backThenWait] {
                    let moment = "\(pages) pages, \(start) first, animated \(animated)"
                    let (navigator, probe) = try await openShell()
                    await narrow(navigator)
                    try await openPages(pages, navigator, probe, moment)
                    let stack = try openStack()
                    if start == .resize { setWide() }
                    stack.popViewController(animated: animated)
                    if start == .backThenWait { await pause() }
                    if start != .resize { setWide() }
                    let isWide = await wait { navigator.usesColumns }
                    XCTAssertTrue(isWide, moment)
                    await settle()
                    // UIKit drops a step without a slide when the window changes in the same turn. Nobody can make one by hand.
                    if animated { XCTAssertEqual(navigator.path.count, pages - 1, moment) }
                    expectBothColumns(navigator, probe, moment)
                }
            }
        }
    }

    /// The same for a page that is just opening.
    func testAPageThatOpensWhileTheWindowWidensIsShown() async throws {
        for waits in [true, false] {
            let (navigator, probe) = try await openShell()
            await narrow(navigator)
            XCTAssertTrue(navigator.navigate(.goatBot()))
            if waits { await pause() }
            setWide()
            let isWide = await wait { navigator.usesColumns }
            XCTAssertTrue(isWide, "waits \(waits)")
            await settle()
            XCTAssertEqual(navigator.path.map(\.name), [.goatBot])
            expectBothColumns(navigator, probe, "waits \(waits)")
        }
    }

    /// The window can be narrow again before the page is gone.
    func testBackWhileTheWindowWidensAndNarrowsAgain() async throws {
        let (navigator, probe) = try await openShell()
        await narrow(navigator)
        try await openPages(2, navigator, probe, "narrow")
        try openStack().popViewController(animated: true)
        setWide()
        await pause()
        await narrow(navigator)
        await expectOnScreen("bot", probe, "narrow again")
        XCTAssertEqual(navigator.path.map(\.name), [.goatBot])
        await widen(navigator)
        expectBothColumns(navigator, probe, "wide at last")
    }

    /// The same with next to no time in between. The list then appears because the columns changed, which is no jump back to it.
    func testBackWhileTheWindowChangesTwiceAtOnceKeepsThePageBelow() async throws {
        for pause in [10, 20, 30, 40] {
            let (navigator, probe) = try await openShell()
            await narrow(navigator)
            try await openPages(2, navigator, probe, "\(pause) ms")
            try openStack().popViewController(animated: true)
            setWide()
            // discipline-allow: test-fixed-sleep lands between the unfolding and the list on purpose
            try? await Task.sleep(for: .milliseconds(pause))
            setNarrow()
            await settle()
            await expectOnScreen("bot", probe, "\(pause) ms")
            XCTAssertEqual(navigator.path.map(\.name), [.goatBot], "\(pause) ms")
            window?.isHidden = true
        }
    }

    /// Back in the wide window while it narrows.
    func testBackWhileTheWindowNarrowsShowsThePageBelow() async throws {
        for start in [Start.back, .resize, .backThenWait] {
            let moment = "\(start) first"
            let (navigator, probe) = try await openShell()
            try await openPages(2, navigator, probe, moment)
            let stack = try openStack()
            if start == .resize { setNarrow() }
            stack.popViewController(animated: true)
            if start == .backThenWait { await pause() }
            await narrow(navigator)
            await expectOnScreen("bot", probe, moment)
            XCTAssertEqual(navigator.path.map(\.name), [.goatBot], moment)
            XCTAssertTrue(shownLabels().contains("saved"), "\(moment): \(shownLabels())")
            await widen(navigator)
            expectBothColumns(navigator, probe, moment)
        }
    }

    /// The files column opens with the columns, also when the file still slides in while the window widens, and the list stays.
    /// SwiftUI shows no files column at all without the scene of a host app, so there this checks the rest and skips.
    func testAFileThatOpensWhileTheWindowWidensHasTheFilesBesideIt() async throws {
        let isInApp = !UIApplication.shared.connectedScenes.isEmpty
        for (size, hasList) in [(Self.wide, true), (CGSize(width: 834, height: 1194), false)] {
            // The file is the first page of the list, or lies above another one, and the window widens at once or in the slide.
            for (isFirst, waits) in [(true, true), (true, false), (false, true), (false, false)] {
                let moment = "\(size.width) wide, first page \(isFirst), waits \(waits)"
                let (navigator, probe) = try await openShell()
                await narrow(navigator)
                if !isFirst { try await openPages(1, navigator, probe, moment) }
                let context = GoatFilesContext(GoatThreadRef(environmentId: "mac-studio", threadId: "thr-keychain"))
                XCTAssertTrue(navigator.navigate(.threadFile(context, path: "README.md")), moment)
                if waits { await pause() }
                setWide(size)
                var hadSheet = false
                _ = await wait {
                    hadSheet = hadSheet || self.window?.rootViewController?.presentedViewController != nil
                    return navigator.usesColumns && (self.showsFiles() || !isInApp)
                }
                await settle()
                await expectOnScreen("file", probe, moment)
                XCTAssertFalse(hadSheet, "\(moment): the files are a column and no sheet")
                if isInApp {
                    XCTAssertTrue(showsFiles(), "\(moment): no files beside the file in \(shownLabels())")
                    // Beside the files the upright window has no room for the list.
                    XCTAssertEqual(shownLabels().contains("Library"), hasList, "\(moment): the list in \(shownLabels())")
                }
                window?.isHidden = true
            }
        }
        if !isInApp { throw XCTSkip("No host app, so SwiftUI shows no files column") }
    }

    /// Someone drags the edge of the window over every width in between. The list steps aside for the files on the way, which is no
    /// choice of the person, so it is there again at the end.
    func testDraggingTheWindowNarrowAndWideKeepsTheListAndTheFiles() async throws {
        guard !UIApplication.shared.connectedScenes.isEmpty else { throw XCTSkip("No host app, so SwiftUI shows no files column") }
        let (navigator, probe) = try await openShell()
        try await openFile(navigator, probe)
        for round in 1...3 {
            await drag(from: Self.wide.width, to: 375)
            let isNarrow = await wait { !navigator.usesColumns }
            XCTAssertTrue(isNarrow, "round \(round)")
            await settle()
            await drag(from: 375, to: Self.wide.width)
            let isBack = await wait { navigator.usesColumns && self.showsFiles() && self.shownLabels().contains("Library") }
            await settle()
            XCTAssertTrue(isBack && showsFiles() && shownLabels().contains("Library"), "round \(round): files \(showsFiles()), \(shownLabels())")
            await expectOnScreen("file", probe, "round \(round)")
        }
    }

    /// The files column goes before the columns fold. UIKit makes a sheet of one that is still open then.
    func testNarrowingAWindowWithTheFilesOpenShowsNoSheet() async throws {
        guard !UIApplication.shared.connectedScenes.isEmpty else { throw XCTSkip("No host app, so SwiftUI shows no files column") }
        for size in [Self.wide, CGSize(width: 834, height: 1194)] {
            let (navigator, probe) = try await openShell()
            setWide(size)
            try await openFile(navigator, probe)
            setNarrow()
            var hadSheet = false
            let isFolded = await wait(every: 10) {
                hadSheet = hadSheet || self.window?.rootViewController?.presentedViewController != nil
                return self.splits().allSatisfy(\.isCollapsed)
            }
            await settle()
            XCTAssertTrue(isFolded, "\(size.width) wide: one column")
            XCTAssertFalse(hadSheet || window?.rootViewController?.presentedViewController != nil, "\(size.width) wide: the files are no sheet")
            await expectOnScreen("file", probe, "\(size.width) wide")
            window?.isHidden = true
        }
    }

    private func openFile(_ navigator: GoatNavigator, _ probe: Probe) async throws {
        let context = GoatFilesContext(GoatThreadRef(environmentId: "mac-studio", threadId: "thr-keychain"))
        XCTAssertTrue(navigator.navigate(.threadFile(context, path: "README.md")))
        await expectOnScreen("file", probe, "opened")
        let hasFiles = await wait { self.showsFiles() }
        XCTAssertTrue(hasFiles, "the files are beside the file")
        await settle()
    }

    private func drag(from start: CGFloat, to end: CGFloat) async {
        for step in stride(from: start, through: end, by: start < end ? 39 : -39) {
            setWidth(step)
            // discipline-allow: test-fixed-sleep the pace of a hand that drags the window
            try? await Task.sleep(for: .milliseconds(16))
        }
        setWidth(end)
    }

    private func setWidth(_ width: CGFloat) {
        window?.traitOverrides.horizontalSizeClass = width < 600 ? .compact : .regular
        window?.frame = CGRect(origin: .zero, size: CGSize(width: width, height: 834))
    }

    private func splits() -> [UISplitViewController] {
        func splits(_ controller: UIViewController) -> [UISplitViewController] {
            ((controller as? UISplitViewController).map { [$0] } ?? []) + controller.children.flatMap(splits)
        }
        return window?.rootViewController.map(splits) ?? []
    }

    /// The files column is a navigation stack of its own, on the right edge of the window.
    private func showsFiles() -> Bool {
        stacks().contains { stack in
            guard let window, let view = stack.viewIfLoaded, view.window === window else { return false }
            guard stack.navigationBar.topItem?.title == GoatL10n.sourceText("Files") else { return false }
            return view.convert(view.bounds, to: window).maxX == window.bounds.maxX
        }
    }

    private enum Start { case back, resize, backThenWait }

    private func openPages(_ count: Int, _ navigator: GoatNavigator, _ probe: Probe, _ moment: String) async throws {
        XCTAssertTrue(navigator.navigate(.goatBot()))
        await expectOnScreen("bot", probe, moment)
        if count == 2 {
            XCTAssertTrue(navigator.navigate(.newTaskProject(defaultMachine: false)))
            await expectOnScreen("task", probe, moment)
        }
        await settle()
    }

    /// Into the middle of the slide of a page.
    private func pause() async {
        // discipline-allow: test-fixed-sleep lands inside UIKit's animation on purpose
        try? await Task.sleep(for: .milliseconds(120))
    }

    // MARK: - Shell

    private static let wide = CGSize(width: 1194, height: 834)

    private func openShell() async throws -> (GoatNavigator, Probe) {
        guard UIDevice.current.userInterfaceIdiom == .pad else { throw XCTSkip("iPad only") }
        let probe = Probe()
        let navigator = GoatNavigator(
            registry: GoatDestinationRegistry(),
            effects: GoatNavigatorEffects(dismissKeyboard: {}, selectionHaptic: {}),
            onUnregisteredRoute: { route in XCTFail("Unregistered route \(route.name.rawValue)") }
        )
        navigator.registry.register(.goatBot) { _ in Page(name: "bot", probe: probe) }
        navigator.registry.register(.newTaskProject) { _ in Page(name: "task", probe: probe) }
        navigator.registry.register(.threadFile) { _ in Page(name: "file", probe: probe) }
        let suite = "Build33PadResizeTests.\(UUID().uuidString)"
        addTeardownBlock { UserDefaults.standard.removePersistentDomain(forName: suite) }
        let workspace = WorkspaceViewModel(
            client: PreviewGoatCoreClient(), identity: .preview, navigator: navigator,
            fleetUI: FleetUIStore(defaults: UserDefaults(suiteName: suite)!)
        )
        await workspace.refresh()
        let scene = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.first
        let window = scene.map { UIWindow(windowScene: $0) } ?? UIWindow()
        window.frame = CGRect(origin: .zero, size: Self.wide)
        window.traitOverrides.horizontalSizeClass = .regular
        window.rootViewController = UIHostingController(
            rootView: WorkspaceShellView(viewModel: workspace).environment(\.locale, Locale(identifier: "en"))
        )
        window.makeKeyAndVisible()
        self.window = window
        let split = await wait { navigator.usesColumns }
        XCTAssertTrue(split, "the wide window has columns")
        return (navigator, probe)
    }

    private func type(_ text: String, in page: String, _ probe: Probe) async {
        await expectOnScreen(page, probe, "before typing")
        probe.drafts[page]?.wrappedValue = text
        let isDrawn = await wait { probe.drawn[page] == text }
        XCTAssertTrue(isDrawn, "\(page) shows the draft")
    }

    private func narrow(_ navigator: GoatNavigator) async {
        setNarrow()
        let done = await wait { !navigator.usesColumns }
        XCTAssertTrue(done, "the narrow window has one column")
        await settle()
    }

    private func widen(_ navigator: GoatNavigator) async {
        setWide()
        let done = await wait { navigator.usesColumns }
        XCTAssertTrue(done, "the wide window has columns again")
        await settle()
    }

    private func setNarrow() {
        window?.traitOverrides.horizontalSizeClass = .compact
        window?.frame = CGRect(origin: .zero, size: CGSize(width: 375, height: 834))
    }

    private func setWide(_ size: CGSize = wide) {
        window?.traitOverrides.horizontalSizeClass = .regular
        window?.frame = CGRect(origin: .zero, size: size)
    }

    /// The tabs of the list are on the left, and the page that is open, or the words that ask to choose one, on the right.
    private func expectBothColumns(
        _ navigator: GoatNavigator, _ probe: Probe, _ moment: String, file: StaticString = #filePath, line: UInt = #line
    ) {
        let labels = shownLabels()
        XCTAssertTrue(labels.contains("Library"), "\(moment): no list in \(labels)", file: file, line: line)
        if navigator.path.isEmpty {
            XCTAssertTrue(labels.contains("Select a thread"), "\(moment): nothing beside the list in \(labels)", file: file, line: line)
            XCTAssertTrue(probe.onScreen.isEmpty, "\(moment): \(probe.onScreen) is closed", file: file, line: line)
        } else {
            let page = navigator.path.count == 1 ? "bot" : "task"
            XCTAssertTrue(probe.onScreen.contains(page), "\(moment): \(page) is open, on screen \(probe.onScreen)", file: file, line: line)
            XCTAssertTrue(labels.contains("saved"), "\(moment): \(page) is not drawn in \(labels)", file: file, line: line)
        }
    }

    private func shownLabels() -> [String] {
        guard let window else { return [] }
        return HostedScreen.elements(in: window).filter {
            $0.accessibilityFrame.width > 1 && window.bounds.insetBy(dx: -1, dy: -1).contains($0.accessibilityFrame)
        }.compactMap(\.accessibilityLabel)
    }

    private func expectOnScreen(
        _ page: String, _ probe: Probe, _ moment: String, file: StaticString = #filePath, line: UInt = #line
    ) async {
        let isThere = await wait { probe.onScreen.contains(page) }
        XCTAssertTrue(isThere, "\(moment): \(page) in \(probe.onScreen)", file: file, line: line)
    }

    /// What the Back button does: pops the navigation stack that shows the page.
    private func goBack(toList: Bool = false, animated: Bool = true) async throws {
        await settle()
        let stack = try openStack()
        if toList { stack.popToRootViewController(animated: animated) } else { stack.popViewController(animated: animated) }
        await settle()
    }

    private func openStack() throws -> UINavigationController {
        try XCTUnwrap(stacks().last { $0.viewControllers.count > 1 && $0.viewIfLoaded?.window != nil }, "a page to leave")
    }

    private func stacks() -> [UINavigationController] {
        func stacks(_ controller: UIViewController) -> [UINavigationController] {
            ((controller as? UINavigationController).map { [$0] } ?? []) + controller.children.flatMap(stacks)
        }
        return window?.rootViewController.map(stacks) ?? []
    }

    /// UIKit moves the columns after the size changes, and a wrong write to the path comes with that.
    private func settle() async {
        // discipline-allow: test-fixed-sleep leaves room for a change that must not come
        try? await Task.sleep(for: .seconds(0.6))
        window?.layoutIfNeeded()
    }

    private func wait(seconds: Double = 8, every pause: Int = 50, until isDone: () -> Bool) async -> Bool {
        let deadline = ContinuousClock.now.advanced(by: .seconds(seconds))
        while !isDone(), ContinuousClock.now < deadline {
            // discipline-allow: test-fixed-sleep polls the condition with a deadline
            try? await Task.sleep(for: .milliseconds(pause))
            window?.layoutIfNeeded()
        }
        return isDone()
    }
}
#endif
