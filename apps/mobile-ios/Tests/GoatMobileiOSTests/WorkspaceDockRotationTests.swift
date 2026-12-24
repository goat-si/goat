#if os(iOS)
import SwiftUI
import UIKit
import XCTest
@testable import GoatMobileiOSCore

/// The bottom tabs stay through a turn to landscape and back. After the keyboard has been used once, UIKit posts a keyboard
/// show without a keyboard on every turn, and the dock left for good.
@MainActor
final class WorkspaceDockRotationTests: XCTestCase {
    private struct TypingPage: View {
        @State private var text = ""
        @FocusState private var isFocused: Bool

        var body: some View {
            TextField("Type", text: $text)
                .focused($isFocused)
                .onAppear { isFocused = true }
        }
    }

    private static let portrait = CGSize(width: 402, height: 874)
    private static let landscape = CGSize(width: 874, height: 402)

    private var window: UIWindow?

    override func tearDown() async throws {
        if let scene = window?.windowScene, scene.effectiveGeometry.interfaceOrientation != .portrait {
            await turn(to: .portrait)
        }
        window?.rootViewController = nil
        window?.isHidden = true
        window = nil
    }

    // MARK: - Recorded keyboard notifications (these run without a host app)

    func testTheTabsStayWhenATurnReportsAKeyboardThatIsNotThere() async throws {
        try requirePhone()
        let workspace = await openShell(in: nil)
        for tab in WorkspaceTab.allCases {
            workspace.navigator.selectTab(tab)
            await expectTabs("\(tab), portrait")

            resize(to: Self.landscape)
            postShow(CGRect(x: 0, y: 402, width: 874, height: 0))
            await expectTabs("\(tab), landscape")

            resize(to: Self.portrait)
            postShow(CGRect(x: 0, y: 874, width: 402, height: 0))
            await expectTabs("\(tab), back in portrait")

            // Seen on Inbox and Library: the hidden keyboard's landscape frame, in the middle of the portrait screen.
            postShow(CGRect(x: 0, y: 402, width: 402, height: 224))
            await expectTabs("\(tab), back in portrait with the landscape frame")
        }
    }

    func testTheTabsStillLeaveForAKeyboardOnTheScreen() async throws {
        try requirePhone()
        _ = await openShell(in: nil)
        await expectTabs("before typing")
        let screen = UIScreen.main.bounds
        postShow(CGRect(x: 0, y: screen.height - 328, width: screen.width, height: 328))
        await expectNoTabs("the keyboard is up")
        NotificationCenter.default.post(name: UIResponder.keyboardDidHideNotification, object: UIScreen.main)
        await expectTabs("the keyboard went away")
    }

    // MARK: - Real turns (these need the test bundle in a host app, which gives a scene)

    func testRealTurnsKeepTheTabsAfterTheKeyboardWasUsed() async throws {
        try requirePhone()
        let workspace = await openShell(in: try hostScene())
        for tab in WorkspaceTab.allCases {
            await typeOnAPushedPage(workspace)
            workspace.navigator.popToWorkspace()
            workspace.navigator.selectTab(tab)
            await expectTabs("\(tab), portrait")
            await turn(to: .landscapeRight)
            await expectTabs("\(tab), landscape")
            await turn(to: .portrait)
            await expectTabs("\(tab), back in portrait")
            await expectEveryTabAnswers(workspace)
        }
    }

    func testRealTurnsOnAPushedPageKeepTheTabsOfThePageBelow() async throws {
        try requirePhone()
        let workspace = await openShell(in: try hostScene())

        await typeOnAPushedPage(workspace)
        await turn(to: .landscapeRight)
        await turn(to: .portrait)
        workspace.navigator.popToWorkspace()
        await expectTabs("back from a page that turned twice")

        await typeOnAPushedPage(workspace)
        await turn(to: .landscapeLeft)
        workspace.navigator.popToWorkspace()
        await expectTabs("back from the page in landscape")
        await turn(to: .portrait)
        await expectTabs("portrait after going back in landscape")
        await expectEveryTabAnswers(workspace)
    }

    func testRealTurnsKeepTheTabsAwayWhileTypingOnATab() async throws {
        try requirePhone()
        _ = await openShell(in: try hostScene())
        let field = UITextField(frame: CGRect(x: 80, y: 100, width: 120, height: 40))
        try XCTUnwrap(window?.rootViewController?.view).addSubview(field)
        field.becomeFirstResponder()
        await expectNoTabs("typing in portrait")
        await turn(to: .landscapeRight)
        await expectNoTabs("typing in landscape")
        await turn(to: .portrait)
        await expectNoTabs("typing back in portrait")
        field.resignFirstResponder()
        await expectTabs("done typing")
    }

    /// The iPad's bottom bar has Settings as a fifth tab and stays whether or not the window has room for columns.
    func testTheIPadBarStaysThroughRealTurnsAndNarrowWindows() async throws {
        guard UIDevice.current.userInterfaceIdiom == .pad else { throw XCTSkip("iPad only") }
        let workspace = await openShell(in: try hostScene())
        let titles = Self.tabTitles + ["Settings"]
        await typeOnAPushedPage(workspace)
        workspace.navigator.popToWorkspace()
        for tab in WorkspaceTab.allCases {
            workspace.navigator.selectTab(tab)
            await expectTabs("\(tab), portrait", titles)
            await turn(to: .landscapeRight)
            await expectTabs("\(tab), landscape", titles)
            let window = try XCTUnwrap(window)
            let full = window.frame
            window.traitOverrides.horizontalSizeClass = .compact
            window.frame.size.width = 375
            await expectTabs("\(tab), narrow window", titles)
            window.traitOverrides.remove(UITraitHorizontalSizeClass.self)
            window.frame = full
            await expectTabs("\(tab), wide again", titles)
            await turn(to: .portrait)
            await expectTabs("\(tab), back in portrait", titles)
        }
    }

    // MARK: - Shell

    private static let tabTitles = WorkspaceTab.allCases.map { $0.localizedTitle(locale: Locale(identifier: "en")) }

    private func requirePhone() throws {
        guard UIDevice.current.userInterfaceIdiom == .phone else { throw XCTSkip("The dock is the iPhone's") }
    }

    private func hostScene() throws -> UIWindowScene {
        guard let scene = UIApplication.shared.connectedScenes.compactMap({ $0 as? UIWindowScene }).first else {
            throw XCTSkip("No host app, so there is no scene to turn")
        }
        return scene
    }

    private func openShell(in scene: UIWindowScene?) async -> WorkspaceViewModel {
        let navigator = GoatNavigator(
            registry: GoatDestinationRegistry(),
            effects: GoatNavigatorEffects(dismissKeyboard: {}, selectionHaptic: {}),
            onUnregisteredRoute: { route in XCTFail("Unregistered route \(route.name.rawValue)") }
        )
        navigator.registry.register(.goatBot) { _ in TypingPage() }
        navigator.registry.register(.newTaskProject) { _ in Text("New thread") }
        let suite = "WorkspaceDockRotationTests.\(UUID().uuidString)"
        addTeardownBlock { UserDefaults.standard.removePersistentDomain(forName: suite) }
        let workspace = WorkspaceViewModel(
            client: PreviewGoatCoreClient(), identity: .preview, navigator: navigator,
            fleetUI: FleetUIStore(defaults: UserDefaults(suiteName: suite)!)
        )
        await workspace.refresh()
        let window = scene.map { UIWindow(windowScene: $0) } ?? UIWindow(frame: CGRect(origin: .zero, size: Self.portrait))
        window.rootViewController = UIHostingController(rootView: WorkspaceShellView(viewModel: workspace).environment(\.locale, Locale(identifier: "en")))
        window.makeKeyAndVisible()
        self.window = window
        return workspace
    }

    private func typeOnAPushedPage(_ workspace: WorkspaceViewModel) async {
        let shown = expectation(forNotification: UIResponder.keyboardDidShowNotification, object: nil)
        XCTAssertTrue(workspace.navigator.navigate(.goatBot()))
        await fulfillment(of: [shown], timeout: 15)
    }

    private func turn(to orientation: UIInterfaceOrientationMask) async {
        guard let scene = window?.windowScene else { return XCTFail("No scene to turn") }
        scene.requestGeometryUpdate(.iOS(interfaceOrientations: orientation)) { XCTFail("The scene did not turn: \($0)") }
        let wantsLandscape = orientation != .portrait
        let turned = await wait { scene.effectiveGeometry.interfaceOrientation.isLandscape == wantsLandscape }
        XCTAssertTrue(turned, "the scene turned")
        // UIKit posts its keyboard notifications during the animation and just after it.
        try? await Task.sleep(for: .seconds(1.2))
    }

    private func resize(to size: CGSize) {
        window?.frame = CGRect(origin: .zero, size: size)
        window?.layoutIfNeeded()
    }

    private func postShow(_ endFrame: CGRect) {
        for name in [UIResponder.keyboardWillShowNotification, UIResponder.keyboardDidShowNotification] {
            NotificationCenter.default.post(
                name: name, object: UIScreen.main, userInfo: [UIResponder.keyboardFrameEndUserInfoKey: NSValue(cgRect: endFrame)]
            )
        }
    }

    // MARK: - Tabs

    private func tabs(_ titles: [String]) -> [NSObject] {
        guard let window else { return [] }
        let elements = HostedScreen.elements(in: window).filter { $0.accessibilityTraits.contains(.button) }
        // The Inbox tab adds how many requests wait.
        return titles.compactMap { title in
            elements.first { $0.accessibilityLabel == title || $0.accessibilityLabel?.hasPrefix("\(title), ") == true && title == "Inbox" }
        }
    }

    /// All tabs are there, inside the window, big enough to touch and side by side in one row.
    private func expectTabs(_ moment: String, _ titles: [String] = tabTitles, file: StaticString = #filePath, line: UInt = #line) async {
        // A dock that leaves does so after the last notification, so the tabs must still be there a moment later.
        try? await Task.sleep(for: .seconds(0.4))
        let bounds = window?.bounds ?? .zero
        let isLaidOut = await wait {
            let frames = self.tabs(titles).map(\.accessibilityFrame)
            return frames.count == titles.count && frames.allSatisfy { bounds.contains($0) && $0.width >= 44 && $0.height >= 47.5 }
        }
        let frames = tabs(titles).map(\.accessibilityFrame)
        XCTAssertTrue(isLaidOut, "\(moment): \(frames) in \(bounds)", file: file, line: line)
        XCTAssertEqual(Set(frames.map { $0.minY.rounded() }).count, 1, "\(moment): one row", file: file, line: line)
        for (left, right) in zip(frames, frames.dropFirst()) {
            XCTAssertLessThanOrEqual(left.maxX, right.minX + 0.5, "\(moment): no overlap", file: file, line: line)
        }
    }

    private func expectNoTabs(_ moment: String, file: StaticString = #filePath, line: UInt = #line) async {
        let areGone = await wait { self.tabs(Self.tabTitles).isEmpty }
        XCTAssertTrue(areGone, "\(moment): \(tabs(Self.tabTitles).map(\.accessibilityFrame))", file: file, line: line)
    }

    private func expectEveryTabAnswers(_ workspace: WorkspaceViewModel, file: StaticString = #filePath, line: UInt = #line) async {
        for (index, tab) in WorkspaceTab.allCases.enumerated() {
            let found = tabs(Self.tabTitles)
            guard found.indices.contains(index) else { return XCTFail("\(tab) is missing", file: file, line: line) }
            XCTAssertTrue(found[index].accessibilityActivate(), "\(tab) takes the tap", file: file, line: line)
            let isSelected = await wait { workspace.selectedTab == tab }
            XCTAssertTrue(isSelected, "\(tab) opens", file: file, line: line)
        }
    }

    private func wait(seconds: Double = 6, until isDone: () -> Bool) async -> Bool {
        let deadline = ContinuousClock.now.advanced(by: .seconds(seconds))
        while !isDone(), ContinuousClock.now < deadline {
            try? await Task.sleep(for: .milliseconds(50))
            window?.layoutIfNeeded()
        }
        return isDone()
    }
}
#endif
