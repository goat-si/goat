import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// P11N-01: an existing thread opened through the app's registry keeps the full thread chrome. The workspace registers
/// `.thread` with `threadChromeDestinations(for:)` (Git bridge, View PR, iPad files inspector); the New thread lane's
/// later registration of the same route must keep those destinations for `.existing`.
@MainActor
final class ExistingThreadRouteChromeTests: XCTestCase {
    private let ref = GoatThreadRef(environmentId: "mac-studio", threadId: "thr-ios-scaffold")

    /// The app's order: `WorkspaceViewModel.init` registers the workspace routes, then `GoatAppRootView` calls
    /// `GoatAppDestinations.register`. iPad split view with room for the inspector column.
    private func appWorkspace() async -> WorkspaceViewModel {
        let workspace = WorkspaceViewModel(client: PreviewGoatCoreClient(), identity: .preview)
        GoatAppDestinations.register(into: workspace.navigator.registry, workspace: workspace)
        await workspace.refresh()
        workspace.navigator.usesColumns = true
        workspace.inspectorViewportWidth = 1376
        workspace.navigator.selectDetail(.thread(.existing(ref)))
        return workspace
    }

    private func registeredDestinations(_ workspace: WorkspaceViewModel) throws -> ThreadChromeDestinations {
        let screen = try XCTUnwrap(workspace.navigator.registry.view(for: .thread(.existing(ref))), "no screen for an existing thread")
        let detail = try XCTUnwrap(firstValue(of: ThreadDetailView.self, in: screen), "the existing-thread screen is not ThreadDetailView")
        let destinations = Mirror(reflecting: detail).children.first { $0.label == "destinations" }?.value
        return try XCTUnwrap(destinations as? ThreadChromeDestinations, "ThreadDetailView has no destinations")
    }

    func testAnExistingThreadFromTheAppRegistryKeepsGitViewPRAndTheFilesInspector() async throws {
        let workspace = await appWorkspace()
        let destinations = try registeredDestinations(workspace)
        XCTAssertNotNil(destinations.pullBranch, "Git pull (ThreadGitChromeBridge)")
        XCTAssertNotNil(destinations.runGitAction, "Git quick action (ThreadGitChromeBridge)")
        XCTAssertNotNil(destinations.openChangeRequestInProject, "View PR in the thread's project")

        let openFiles = try XCTUnwrap(destinations.openFiles)
        openFiles()
        XCTAssertTrue(workspace.isFilesInspectorPresented, "iPad header Files opens the inspector column")
        XCTAssertEqual(workspace.navigator.path, [.thread(.existing(ref))], "the column opens beside the thread, no push")
    }

    /// Pass 12 P12O1-09: the winning `.thread` registration (NewTaskDestinations) passes the workspace's board service,
    /// as the workspace's own registration does (WorkspaceRouteRegistrations.swift:15), so the header offers Open board.
    func testAnExistingThreadFromTheAppRegistryOffersOpenBoard() async throws {
        let workspace = await appWorkspace()
        XCTAssertNotNil(workspace.threadBoardService, "the Preview client reaches boards")
        let screen = try XCTUnwrap(workspace.navigator.registry.view(for: .thread(.existing(ref))))
        let detail = try XCTUnwrap(firstValue(of: ThreadDetailView.self, in: screen))
        let chrome = try XCTUnwrap(firstValue(of: ThreadChromeViewModel.self, in: detail), "the screen's chrome model")
        XCTAssertTrue(chrome.available(with: .none).contains(.openBoard), "Open board is offered on an existing thread")
    }

    /// Finds the first value of `type` inside a view tree (AnyView storage, modifiers) by reflection.
    private func firstValue<T>(of type: T.Type, in subject: Any, depth: Int = 0) -> T? {
        if let match = subject as? T { return match }
        guard depth < 16 else { return nil }
        var mirror: Mirror? = Mirror(reflecting: subject)
        while let current = mirror {
            for child in current.children {
                if let found = firstValue(of: type, in: child.value, depth: depth + 1) { return found }
            }
            mirror = current.superclassMirror
        }
        return nil
    }
}
