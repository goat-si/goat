#if os(iOS)
import SwiftUI
import WebKit
import XCTest
@testable import GoatMobileiOSCore

@MainActor
@Observable
private final class ShownPages { var path = ["legal"] }

private struct ShownPagesStack: View {
    @Bindable var shown: ShownPages
    let page: AnyView

    var body: some View {
        NavigationStack(path: $shown.path) { Text("Settings").navigationDestination(for: String.self) { _ in page } }
    }
}

/// Build 30 opened Settings > About > Legal as an empty full-screen cover without a way out: the page waited for a model
/// that only its own `onAppear` made, and at the root of a stack that does not run while the page draws nothing.
@MainActor
final class SettingsPageFirstDrawTests: XCTestCase {
    private func pages(hostedByNavigator: Bool) -> SettingsPageDestinations {
        .live(SettingsPageContext(
            client: PreviewGoatCoreClient(),
            preferences: SettingsPreferences(storage: MemoryPreferenceStorage()),
            identity: .preview,
            machines: { [SettingsMachineRecord(id: "mac-studio", label: "Mac Studio", hostAddress: "studio.local:4040", status: .online)] },
            hostedByNavigator: hostedByNavigator,
            accountService: SettingsAccountPreviewFixtures.demoService()
        ))
    }

    private func assertLegalIsDrawn(in root: UIView, _ screen: HostedScreen, line: UInt = #line) async throws {
        await screen.wait { HostedScreen.views(in: root).contains { $0 is WKWebView } }
        let web = try XCTUnwrap(HostedScreen.views(in: root).compactMap { $0 as? WKWebView }.first, "the legal page is blank", line: line)
        XCTAssertEqual(web.url?.absoluteString, "https://trygoat.ai/legal/", line: line)
        await screen.wait { HostedScreen.button("Close legal document", in: root) != nil }
        XCTAssertNotNil(HostedScreen.button("Close legal document", in: root), "there is no way out of the page", line: line)
    }

    /// What the navigator's full-screen cover shows. The cover itself never opens in a runner without a scene.
    func testLegalDrawsInTheNavigatorsLayer() async throws {
        let workspace = WorkspaceViewModel(client: PreviewGoatCoreClient(), identity: .preview)
        let navigator = workspace.navigator
        GoatAppDestinations.register(into: navigator.registry, workspace: workspace)
        GoatAppDestinations.openSettingsRoute(SettingsRouteRequest(.settingsLegal), in: navigator)
        XCTAssertEqual(navigator.presentations.last?.root, .settingsLegal)
        let screen = HostedScreen(GoatPresentedLayerView(navigator: navigator, level: 0))
        defer { screen.close() }
        try await assertLegalIsDrawn(in: screen.controller.view, screen)
    }

    /// Close ends whatever shows the page. A pushed page stands in for the cover.
    func testCloseLeavesLegal() async throws {
        let page = try XCTUnwrap(pages(hostedByNavigator: true).page(for: SettingsRouteRequest(.settingsLegal), onOpen: { _ in }))
        let shown = ShownPages()
        let screen = HostedScreen(ShownPagesStack(shown: shown, page: page))
        defer { screen.close() }
        try await assertLegalIsDrawn(in: screen.controller.view, screen)
        XCTAssertEqual(shown.path, ["legal"])
        XCTAssertTrue(try XCTUnwrap(HostedScreen.button("Close legal document", in: screen.controller.view)).accessibilityActivate())
        await screen.wait { shown.path.isEmpty }
        XCTAssertTrue(shown.path.isEmpty, "Close left the page open")
    }

    /// As the navigator hosts it, without the presentation around it.
    func testLegalDrawsInsideAStackItDoesNotOwn() async throws {
        let page = try XCTUnwrap(pages(hostedByNavigator: true).page(for: SettingsRouteRequest(.settingsLegal), onOpen: { _ in }))
        let screen = HostedScreen(NavigationStack { page })
        defer { screen.close() }
        try await assertLegalIsDrawn(in: screen.controller.view, screen)
    }

    func testLegalDrawsInItsOwnStack() async throws {
        let page = try XCTUnwrap(pages(hostedByNavigator: false).page(for: SettingsRouteRequest(.settingsLegal), onOpen: { _ in }))
        let screen = HostedScreen(page)
        defer { screen.close() }
        try await assertLegalIsDrawn(in: screen.controller.view, screen)
    }

    /// Every other page, including the ones that load their model first (Delete account, a scheduled task).
    func testNoSettingsPageIsEmpty() async throws {
        func drawsSomething(_ screen: HostedScreen) -> Bool {
            !HostedScreen.elements(in: screen.controller.view).isEmpty
                || HostedScreen.views(in: screen.controller.view).contains { $0 is UIScrollView || $0 is WKWebView || $0 is UIActivityIndicatorView }
        }
        let empty = HostedScreen(NavigationStack { EmptyView() })
        await empty.wait(seconds: 0.5) { drawsSomething(empty) }
        XCTAssertFalse(drawsSomething(empty), "the check itself sees something in an empty page")
        empty.close()
        let destinations = pages(hostedByNavigator: true)
        XCTAssertTrue(destinations.canOpen(.settingsAccountDelete))
        XCTAssertTrue(destinations.canOpen(.settingsScheduledTaskEdit))
        // These two ask the system for a permission when they open, which needs an app bundle this test runner lacks. Their
        // models are made with the page.
        let needAnApp: Set<SettingsRouteName> = [.settingsNotifications, .settingsMicrophone]
        for name in destinations.routeNames.sorted(by: { $0.rawValue < $1.rawValue }) where !needAnApp.contains(name) {
            let request = SettingsRouteRequest(name, params: ["environmentId": "mac-studio"])
            let page = try XCTUnwrap(destinations.page(for: request, onOpen: { _ in }), name.rawValue)
            // Without a title of its own, so only what the page itself draws counts.
            let screen = HostedScreen(NavigationStack { page.toolbar(.hidden, for: .navigationBar) })
            await screen.wait(seconds: 3) { drawsSomething(screen) }
            XCTAssertTrue(drawsSomething(screen), "\(name.rawValue) is empty")
            screen.close()
        }
    }
}
#endif
