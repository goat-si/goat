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
    private var lastKeyboardNotification = ContinuousClock.now
    /// What UIKit said about the keyboard, for the message of a failed check.
    private var keyboardLog: [String] = []

    override func setUp() async throws {
        for name in [
            UIResponder.keyboardWillShowNotification, UIResponder.keyboardDidShowNotification,
            UIResponder.keyboardWillHideNotification, UIResponder.keyboardDidHideNotification,
        ] {
            NotificationCenter.default.addObserver(self, selector: #selector(keyboardMoved(_:)), name: name, object: nil)
        }
    }

    @objc private func keyboardMoved(_ note: Notification) {
        lastKeyboardNotification = .now
        let endFrame = (note.userInfo?[UIResponder.keyboardFrameEndUserInfoKey] as? CGRect) ?? .null
        let screen = (note.object as? UIScreen)?.bounds.size ?? .zero
        let focus = window.flatMap { HostedScreen.views(in: $0).first(where: \.isFirstResponder) }.map { "\(type(of: $0))" } ?? "none"
        let time = String(format: "%.2f", Date().timeIntervalSince1970.truncatingRemainder(dividingBy: 1000))
        let name = note.name.rawValue.replacingOccurrences(of: "UIKeyboard", with: "").replacingOccurrences(of: "Notification", with: "")
        keyboardLog.append("\(time) \(name) \(endFrame) on \(screen), focus \(focus), key window \(window?.isKeyWindow == true)")
    }

    override func tearDown() async throws {
        if let scene = window?.windowScene, scene.effectiveGeometry.interfaceOrientation.isLandscape {
            await turn(to: .portrait)
        }
        NotificationCenter.default.removeObserver(self)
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

            // On a very small screen the old frame reaches the bottom edge like a real keyboard, but nothing has the focus.
            let screen = UIScreen.main.bounds
            postShow(CGRect(x: 0, y: screen.height - 328, width: screen.width, height: 328))
            await expectTabs("\(tab), back in portrait with a frame at the bottom and no focus")
        }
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
        let field = try addField()
        // Before the shell is drawn there are no tabs either.
        await expectTabs("before typing")
        await waitForTheKeyboard { field.becomeFirstResponder() }
        await expectNoTabs("typing in portrait")
        await turn(to: .landscapeRight)
        await expectNoTabs("typing in landscape")
        await turn(to: .portrait)
        await expectNoTabs("typing back in portrait")
        field.resignFirstResponder()
        await expectTabs("done typing")
    }

    /// The Bots search is a SwiftUI field, whose first responder is SwiftUI's own.
    func testRealTurnsKeepTheTabsAwayWhileSearchingBots() async throws {
        try requirePhone()
        _ = await openShell(in: try hostScene())
        await expectTabs("before the search")
        try await waitForTheKeyboard { try press("Search bots") }
        await expectNoTabs("searching in portrait")
        await turn(to: .landscapeRight)
        await expectNoTabs("searching in landscape")
        await turn(to: .portrait)
        await expectNoTabs("searching back in portrait")
        try press("Cancel")
        await expectTabs("the search is closed")
        await turn(to: .landscapeLeft)
        await expectTabs("landscape after the search")
        await turn(to: .portrait)
        await expectTabs("portrait after the search")
    }

    /// The iPad's bottom bar has Settings as a fifth tab and stays whether or not the window has room for columns. iPadOS does
    /// not turn when the app asks, so the window takes the sizes of a turn and of Slide Over.
    func testTheIPadBarStaysWhenTheWindowTurnsAndNarrows() async throws {
        guard UIDevice.current.userInterfaceIdiom == .pad else { throw XCTSkip("iPad only") }
        let workspace = await openShell(in: try hostScene())
        workspace.navigator.registry.register(.settings) { _ in Text("Settings page") }
        let titles = Self.tabTitles + ["Settings"]
        await typeOnAPushedPage(workspace)
        workspace.navigator.popToWorkspace()
        let full = try XCTUnwrap(window).frame
        for tab in WorkspaceTab.allCases {
            workspace.navigator.selectTab(tab)
            await expectTabs("\(tab), first", titles)
            resize(to: CGSize(width: full.height, height: full.width))
            await expectTabs("\(tab), turned", titles)
            window?.traitOverrides.horizontalSizeClass = .compact
            resize(to: CGSize(width: 375, height: full.height))
            await expectTabs("\(tab), narrow window", titles)
            window?.traitOverrides.remove(UITraitHorizontalSizeClass.self)
            resize(to: full.size)
            await expectTabs("\(tab), turned back", titles)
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
        await waitForTheKeyboard { XCTAssertTrue(workspace.navigator.navigate(.goatBot())) }
    }

    /// The first keyboard after a while takes several seconds.
    private func waitForTheKeyboard(after focus: () throws -> Void) async rethrows {
        let shown = expectation(forNotification: UIResponder.keyboardDidShowNotification, object: nil)
        try focus()
        await fulfillment(of: [shown], timeout: 30)
    }

    private func press(_ label: String) throws {
        let button = try XCTUnwrap(window.flatMap { HostedScreen.button(label, in: $0) }, "the button \(label)")
        XCTAssertTrue(button.accessibilityActivate(), "\(label) takes the tap")
    }

    /// A text field on the tab itself.
    private func addField() throws -> UITextField {
        let field = UITextField(frame: CGRect(x: 80, y: 100, width: 120, height: 40))
        try XCTUnwrap(window?.rootViewController?.view).addSubview(field)
        return field
    }

    private func turn(to orientation: UIInterfaceOrientationMask) async {
        guard let scene = window?.windowScene else { return XCTFail("No scene to turn") }
        let wantsLandscape = orientation != .portrait
        // UIKit refuses to turn while a page slides, so ask until it does.
        var turned = false
        for _ in 0..<20 where !turned {
            scene.requestGeometryUpdate(.iOS(interfaceOrientations: orientation))
            turned = await wait(seconds: 0.5) { scene.effectiveGeometry.interfaceOrientation.isLandscape == wantsLandscape }
        }
        XCTAssertTrue(turned, "the scene turned")
        // UIKit posts its keyboard notifications during the animation and just after it, if it posts any.
        let turnedAt = ContinuousClock.now
        let isQuiet = await wait(seconds: 15) { max(turnedAt, self.lastKeyboardNotification).duration(to: .now) > .seconds(1) }
        XCTAssertTrue(isQuiet, "the keyboard notifications ended")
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
        await letTheDockChange()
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
        await letTheDockChange()
        XCTAssertTrue(
            tabs(Self.tabTitles).isEmpty, "\(moment): the tabs stay away. \(keyboardLog.suffix(8).joined(separator: " | "))", file: file, line: line
        )
    }

    /// Time for a dock that must not come or go to do so anyway.
    private func letTheDockChange() async {
        // discipline-allow: test-fixed-sleep leaves room for a change that must not come
        try? await Task.sleep(for: .seconds(0.4))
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
            // discipline-allow: test-fixed-sleep polls the condition with a deadline
            try? await Task.sleep(for: .milliseconds(50))
            window?.layoutIfNeeded()
        }
        return isDone()
    }
}
#endif
