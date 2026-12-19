import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

#if canImport(UIKit)
import UIKit
#endif

/// Test-only host listing for the folder browser snapshots (production has no fake listing).
private actor SnapshotFolderClient: ProjectFolderBrowsingClient {
    func browse(environmentID: String, partialPath: String) async throws -> ProjectFolderListing {
        let names = ["goat2", "notes", "website", "go-tools"]
        return ProjectFolderListing(
            parentPath: partialPath,
            entries: names.map { ProjectFolderBrowseEntry(name: $0, fullPath: partialPath + $0) }
        )
    }

    func createFolder(environmentID: String, parentPath: String, name: String) async throws -> String { name }
}

@MainActor
final class Wave12CProjectsSnapshotTests: XCTestCase {
    func testWriteProjectsSnapshots() async throws {
        guard let path = ProcessInfo.processInfo.environment["GOAT_SNAPSHOT_DIR"], !path.isEmpty else {
            throw XCTSkip("Set GOAT_SNAPSHOT_DIR to write evidence PNGs")
        }
        #if canImport(UIKit)
        let directory = URL(fileURLWithPath: path, isDirectory: true)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        let model = ProjectsManagerViewModel(
            client: PreviewProjectsManagerClient(),
            folderBrowsingClient: SnapshotFolderClient(),
            now: { 0 }
        )
        await model.refresh()
        if let environment = model.environments.first(where: { $0.id == model.selectedEnvironmentID }) {
            await model.folderBrowser(for: environment, pinnedDirectoryName: "", cloning: false).load(pathInput: "~/src/")
            await model.folderBrowser(for: environment, pinnedDirectoryName: "goat", cloning: true).load(pathInput: "~/src/goat")
        }
        let shots: [(String, AnyView)] = [
            ("project-source", AnyView(AddProjectSourceView(viewModel: model))),
            ("project-local", AnyView(AddProjectLocalView(viewModel: model))),
            (
                "project-clone-destination",
                AnyView(AddProjectDestinationView(
                    viewModel: model,
                    remoteURL: "https://github.com/goat-si/goat.git",
                    repositoryTitle: "goat-si/goat"
                ))
            ),
            ("project-new", AnyView(AddProjectNewView(viewModel: model))),
            ("project-overview", AnyView(ProjectOverviewView(viewModel: model, groupID: "grp-goat"))),
            ("project-archived", AnyView(ProjectOverviewView(viewModel: model, groupID: "grp-archive"))),
            ("project-default-workspace", AnyView(NavigationStack { Form { ProjectDefaultWorkspaceSection(viewModel: model, groupID: "grp-goat") } }))
        ]
        for (name, palette, scheme) in [("light", GoatColorPalette.light, ColorScheme.light), ("dark", GoatColorPalette.dark, ColorScheme.dark)] {
            for (shotName, view) in shots {
                let content = view.environment(\.goatPalette, palette).environment(\.colorScheme, scheme)
                    .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .top).background(palette.screen.color)
                try render(content, scheme: scheme, to: directory.appendingPathComponent("wave12c-\(shotName)-\(name)@2x.png"))
            }
        }
        #else
        throw XCTSkip("Snapshot rendering needs UIKit (run on an iOS Simulator)")
        #endif
    }
    #if canImport(UIKit)
    private func render<V: View>(_ view: V, scheme: ColorScheme, to url: URL) throws {
        let size = CGSize(width: 390, height: 1400)
        let controller = UIHostingController(rootView: view)
        controller.overrideUserInterfaceStyle = scheme == .dark ? .dark : .light
        controller.safeAreaRegions = []
        let window = UIWindow(frame: CGRect(origin: .zero, size: size))
        window.overrideUserInterfaceStyle = controller.overrideUserInterfaceStyle
        window.rootViewController = controller
        window.makeKeyAndVisible()
        controller.view.frame = window.bounds
        controller.view.setNeedsLayout()
        controller.view.layoutIfNeeded()
        RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.4))
        controller.view.layoutIfNeeded()
        let format = UIGraphicsImageRendererFormat()
        format.scale = 2
        format.opaque = true
        let image = UIGraphicsImageRenderer(size: size, format: format).image { _ in
            controller.view.layer.render(in: UIGraphicsGetCurrentContext()!)
        }
        try XCTUnwrap(image.pngData()).write(to: url)
        window.isHidden = true
    }
    #endif

}
