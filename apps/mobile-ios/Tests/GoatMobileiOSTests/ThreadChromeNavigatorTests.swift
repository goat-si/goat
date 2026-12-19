import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// The thread chrome through the shell navigator: a control exists only while its route has a screen.
@MainActor
final class ThreadChromeNavigatorTests: XCTestCase {
    private let ref = GoatThreadRef(environmentId: "mac-1", threadId: "t1")

    private func navigator(registering names: [GoatRouteName]) -> GoatNavigator {
        let registry = GoatDestinationRegistry()
        for name in names {
            registry.register(name) { _ in Text(name.rawValue) }
        }
        return GoatNavigator(registry: registry, onUnregisteredRoute: { _ in })
    }

    func testNothingRegisteredLeavesEveryRoutedControlOut() {
        let destinations = ThreadChromeDestinations.routed(through: navigator(registering: []), thread: ref)
        XCTAssertEqual(destinations.available, [])
    }

    func testRegisteredRoutesAppearAndPushRNRoutes() {
        let nav = navigator(registering: [.threadFiles, .threadTerminal])
        let destinations = ThreadChromeDestinations.routed(through: nav, thread: ref)
        XCTAssertEqual(destinations.available, [.openFiles, .openTerminal, .openNewTerminal, .runProjectScript])

        destinations.perform(.openFiles)
        destinations.perform(.openTerminal(terminalID: nil))
        destinations.perform(.openTerminal(terminalID: "term-2"))
        destinations.perform(.runProjectScript(id: "test"))
        destinations.perform(.openNewTerminal(listed: ["default", "term-2"]))
        let newID = nextOpenTerminalId(listed: ["default", "term-2"], active: nil)
        XCTAssertFalse(["default", "term-2"].contains(newID), "Open new terminal picks an id the thread does not list")
        XCTAssertEqual(nav.path, [
            .threadFiles(GoatFilesContext(ref)),
            .threadTerminal(ref, terminal: .new),
            .threadTerminal(ref, terminal: .existing(terminalId: "term-2")),
            .threadTerminal(ref, terminal: .projectScript(scriptId: "test")),
            .threadTerminal(ref, terminal: .existing(terminalId: newID)),
        ])
    }

    /// P7T1b-06: with a files inspector (iPad split view) Files opens it instead of pushing (RN ThreadGitControls.tsx:305-313).
    func testFilesOpensTheInspectorWhenTheShellHasOne() {
        let nav = navigator(registering: [.threadFiles])
        var opened = 0
        let destinations = ThreadChromeDestinations.routed(through: nav, thread: ref, openFilesInspector: { opened += 1 })
        destinations.perform(.openFiles)
        XCTAssertEqual(opened, 1)
        XCTAssertEqual(nav.path, [])
        let withoutInspector = ThreadChromeDestinations.routed(through: nav, thread: ref)
        withoutInspector.perform(.openFiles)
        XCTAssertEqual(nav.path, [.threadFiles(GoatFilesContext(ref))])
    }

    func testReviewAndMoreFollowTheirRoutes() {
        let nav = navigator(registering: [.threadReview, .gitOverview])
        let destinations = ThreadChromeDestinations.routed(through: nav, thread: ref)
        XCTAssertEqual(destinations.available, [.openReview, .openGitOverview])
        destinations.perform(.openReview)
        XCTAssertEqual(nav.path, [.threadReview(ref)])
        destinations.perform(.openGitOverview)
        XCTAssertEqual(nav.presentations.last?.root, .gitOverview(ref))
    }

    func testNewTaskWaitsForTheDraftScreen() {
        let registry = GoatDestinationRegistry()
        registry.registerPartial(.thread) { route in
            guard case .thread(.existing) = route else { return nil }
            return AnyView(Text("thread"))
        }
        let nav = GoatNavigator(registry: registry, onUnregisteredRoute: { _ in })
        XCTAssertNil(ThreadChromeDestinations.routed(through: nav, thread: ref).startNewTask)
        registry.register(.thread) { _ in Text("any thread") }
        XCTAssertNotNil(ThreadChromeDestinations.routed(through: nav, thread: ref).startNewTask)
    }

    func testAPartialRegistrationThatRefusesTheRouteLeavesTheControlOut() {
        let registry = GoatDestinationRegistry()
        registry.registerPartial(.threadFiles) { route in
            guard case .threadFiles(let context) = route, context.projectId != nil else { return nil }
            return AnyView(Text("project files only"))
        }
        let nav = GoatNavigator(registry: registry, onUnregisteredRoute: { _ in })
        XCTAssertNil(ThreadChromeDestinations.routed(through: nav, thread: ref).openFiles)
        registry.unregister(.threadFiles)
        registry.register(.threadFiles) { _ in Text("files") }
        XCTAssertNotNil(ThreadChromeDestinations.routed(through: nav, thread: ref).openFiles)
    }
}
