import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// S8c navigation pieces the new-task flow needs: RN `beforeRemove` during a branch checkout
/// (`NewTaskContextPickerScreens.tsx:430-460`) and prompt links that arrive before the flow registers.
@MainActor
final class S8cNavigatorGuardTests: XCTestCase {
    private func makeNavigator() -> GoatNavigator {
        let registry = GoatDestinationRegistry()
        for name: GoatRouteName in [.thread, .newTaskBranch, .newTaskEnvironment, .newTaskThreadSettings, .settings] {
            registry.register(name) { _ in Text(name.rawValue) }
        }
        let navigator = GoatNavigator(
            registry: registry,
            effects: GoatNavigatorEffects(dismissKeyboard: {}, selectionHaptic: {}),
            onUnregisteredRoute: { XCTFail("unregistered \($0.name.rawValue)") }
        )
        // The test host registers no URL schemes; these links use the production cutover's.
        navigator.linkSchemes = ["goat2"]
        return navigator
    }

    private let draft = GoatRoute.thread(.draft(GoatThreadDraft(requestId: "r1", environmentId: "mac", projectId: "p1")))

    func testRootStackPopsAreRefusedWhileTheBranchScreenIsGuarded() {
        let navigator = makeNavigator()
        var checkingOut = true
        navigator.removalGuard = { route in route == .newTaskBranch && checkingOut }
        navigator.selectDetail(draft)
        navigator.navigate(.newTaskBranch)
        XCTAssertEqual(navigator.path, [draft, .newTaskBranch])

        navigator.goBack()
        XCTAssertEqual(navigator.path, [draft, .newTaskBranch], "Back must not remove the checkout screen")
        navigator.path = [draft]
        XCTAssertEqual(navigator.path, [draft, .newTaskBranch], "a NavigationStack pop through the binding is reverted")
        navigator.popToWorkspace()
        XCTAssertEqual(navigator.path, [draft, .newTaskBranch])
        XCTAssertFalse(navigator.selectDetail(.thread(.existing(GoatThreadRef(environmentId: "mac", threadId: "t9")))))
        XCTAssertEqual(navigator.path, [draft, .newTaskBranch], "selectDetail changes nothing when refused")
        XCTAssertFalse(navigator.selectTab(.inbox))
        XCTAssertEqual(navigator.selectedTab, .threads, "a refused tab switch leaves the tab alone")
        XCTAssertFalse(navigator.selectSettingsTab())
        XCTAssertFalse(navigator.isSettingsOpen)

        checkingOut = false
        navigator.goBack()
        XCTAssertEqual(navigator.path, [draft], "Back works again once the checkout ends")
    }

    func testPresentedStackPopAndDismissAreRefusedWhileGuarded() {
        let navigator = makeNavigator()
        var checkingOut = true
        navigator.removalGuard = { route in route == .newTaskBranch && checkingOut }
        navigator.selectDetail(draft)
        navigator.navigate(.newTaskThreadSettings) // form sheet layer
        navigator.navigate(.newTaskBranch) // pushed inside the sheet
        XCTAssertEqual(navigator.presentations.count, 1)
        XCTAssertEqual(navigator.presentations[0].path, [.newTaskBranch])
        XCTAssertTrue(navigator.presentationHoldsGuardedRoute)

        navigator.goBack()
        XCTAssertEqual(navigator.presentations.first?.path, [.newTaskBranch])
        navigator.presentations[0].path = []
        XCTAssertEqual(navigator.presentations.first?.path, [.newTaskBranch], "the layer's stack binding is reverted")
        navigator.dismissPresentation()
        XCTAssertEqual(navigator.presentations.count, 1, "the sheet stays while its stack holds the checkout")
        XCTAssertFalse(navigator.selectDetail(draft))
        XCTAssertEqual(navigator.presentations.count, 1)

        checkingOut = false
        XCTAssertFalse(navigator.presentationHoldsGuardedRoute)
        navigator.dismissPresentation()
        XCTAssertTrue(navigator.presentations.isEmpty)
    }

    func testUnguardedNavigationIsUnchanged() {
        let navigator = makeNavigator()
        navigator.selectDetail(draft)
        navigator.navigate(.newTaskEnvironment)
        navigator.goBack()
        XCTAssertEqual(navigator.path, [draft])
        navigator.popToWorkspace()
        XCTAssertTrue(navigator.path.isEmpty)
    }

    func testNewLinkWithPromptParamsIsAPromptLink() throws {
        let link = try XCTUnwrap(GoatDeepLink.parse(URL(string: "goat2://new?prompt=Fix%20the%20build&repo=goat-si/goat&model=gpt-5")!))
        guard case .promptLink(.success(.new(let prompt, let repository, _, let model))) = link else {
            return XCTFail("expected a prompt link, got \(link)")
        }
        XCTAssertEqual(prompt.text, "Fix the build")
        XCTAssertEqual(repository?.fullName, "goat-si/goat")
        XCTAssertEqual(model, "gpt-5")

        guard case .promptLink(.failure) = GoatDeepLink.parse(URL(string: "goat2://new?repo=goat-si/goat")!) else {
            return XCTFail("a prompt link without a prompt is a link error RN shows")
        }
        XCTAssertEqual(GoatDeepLink.parse(URL(string: "goat2://new")!), .route(.newTaskProject(defaultMachine: false)),
                       "plain new links still open Choose project")
    }

    func testPromptLinkWaitsForTheHandlerThenIsDeliveredOnce() {
        let navigator = makeNavigator()
        XCTAssertTrue(navigator.open(url: URL(string: "goat2://new?prompt=hello")!))
        XCTAssertNotNil(navigator.pendingPromptLink, "a cold-launch link waits for the new-task flow")
        var delivered: [Result<NewThreadLink, PromptLinkError>] = []
        navigator.promptLinkHandler = { delivered.append($0) }
        XCTAssertEqual(delivered.count, 1)
        XCTAssertNil(navigator.pendingPromptLink)
        navigator.open(url: URL(string: "goat2://new?prompt=again")!)
        XCTAssertEqual(delivered.count, 2, "with a handler installed links go straight to it")
    }
}
