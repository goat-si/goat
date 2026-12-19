import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// Library destinations go through the navigator, and a control whose RN route has no screen is not offered.
@MainActor
final class LibraryNavigationTests: XCTestCase {
    private func registeredWorkspace() -> WorkspaceViewModel {
        let workspace = WorkspaceViewModel(client: PreviewGoatCoreClient(), identity: .preview)
        GoatAppDestinations.register(into: workspace.navigator.registry, workspace: workspace)
        return workspace
    }

    func testProjectRowsTargetRNProjectFilesNowRegistered() {
        let project = LibraryProject(id: "goat2", machineID: "mac-studio", title: "goat2", workspaceRoot: "~/Developer/goat2", activeThreadCount: 4)
        // RN passes the project folder and title (LibraryTabScreen.tsx:560-565).
        XCTAssertEqual(
            LibraryTabModel.projectFilesRoute(project),
            .projectFiles(environmentId: "mac-studio", projectId: "goat2", cwd: "~/Developer/goat2", projectName: "goat2")
        )
        let workspace = registeredWorkspace()
        // On the trunk ProjectFiles (#6561) and Add Environment (#6536) are registered, so rows and pair buttons open.
        XCTAssertTrue(workspace.navigator.canOpen(.projectFiles), "Project rows push RN ProjectFiles")
        XCTAssertTrue(workspace.navigator.canOpen(.settingsEnvironmentNew), "Pair buttons open Add Environment")
    }

    func testArtifactViewerIsRegisteredAndPushesWithRNParams() {
        let workspace = registeredWorkspace()
        XCTAssertTrue(workspace.navigator.canOpen(.artifactViewer))
        let viewer = ArtifactViewerRoute(machineID: "mac-studio", machineLabel: "Mac Studio", artifactID: "art_latency", version: 2, showActions: true)
        let route = ArtifactViewerDestination.route(for: viewer)
        guard case .artifactViewer(let params) = route else { return XCTFail("expected the ArtifactViewer route") }
        XCTAssertEqual(params.values, ["environmentId": "mac-studio", "machineLabel": "Mac Studio", "artifactId": "art_latency", "version": "2", "showActions": "true"])
        XCTAssertEqual(ArtifactViewerDestination.viewerRoute(from: params), viewer)
        XCTAssertNil(ArtifactViewerDestination.viewerRoute(from: GoatRouteParams(["environmentId": "mac-studio"])))
        XCTAssertTrue(workspace.navigator.navigate(route))
        XCTAssertEqual(workspace.navigator.path.last, route)
        XCTAssertFalse(
            workspace.navigator.registry.canDraw(.artifactViewer(GoatRouteParams(["environmentId": "mac-studio"]))),
            "A route that names no artifact is not drawable, so the navigator never pushes an empty screen"
        )
    }

    func testAListedRecordReachesTheViewerWithoutAnotherFetch() async throws {
        let workspace = registeredWorkspace()
        let record = try await PreviewLibraryClient().getArtifact(machineID: "mac-studio", artifactID: "art_beta").artifact
        ArtifactRecordCache.shared.remember(record, machineID: "mac-studio")
        let model = ArtifactViewerModel(
            route: ArtifactViewerRoute(
                machineID: "mac-studio", machineLabel: "mac-studio", artifactID: "art_beta",
                record: ArtifactRecordCache.shared.record(machineID: "mac-studio", artifactID: "art_beta")
            ),
            client: UnattachedArtifactsClient()
        )
        await model.start(connected: false, connecting: false)
        XCTAssertEqual(model.title, "iOS beta dashboard", "Offline, the listed record still names the screen")
        XCTAssertNotNil(ArtifactViewerDestination.view(for: .artifactViewer(GoatRouteParams(["environmentId": "mac-studio", "artifactId": "art_beta"])), workspace: workspace))
    }

    func testRetryIsOfferedOnlyWhenTheClientCanLoad() {
        XCTAssertFalse(ArtifactsBrowserModel(client: UnattachedArtifactsClient(), machineID: "a", machineLabel: "a").canLoad)
        XCTAssertTrue(ArtifactsBrowserModel(client: PreviewLibraryClient(), machineID: "a", machineLabel: "a").canLoad)
    }
}
