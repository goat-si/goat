import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore
#if canImport(UIKit)
import UIKit
#endif

/// Opt-in headless renders of the Library tab and the Artifact screen for pull request evidence.
/// Run on an iOS Simulator with `TEST_RUNNER_GOAT_S5_SNAPSHOT_DIR=<dir>`.
@MainActor
final class LibraryRenderTests: XCTestCase {
    private struct Shot {
        let name: String
        let height: CGFloat
        let view: AnyView
    }

    func testRenderLibraryAndArtifactStates() async throws {
        guard let path = ProcessInfo.processInfo.environment["GOAT_S5_SNAPSHOT_DIR"], !path.isEmpty else {
            throw XCTSkip("Set GOAT_S5_SNAPSHOT_DIR to render the Library evidence PNGs")
        }
        #if canImport(UIKit)
        let directory = URL(fileURLWithPath: path, isDirectory: true)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        var written: [String] = []
        for (themeName, palette, scheme) in [("light", GoatColorPalette.light, ColorScheme.light), ("dark", GoatColorPalette.dark, ColorScheme.dark)] {
            for shot in try await shots() {
                let file = directory.appendingPathComponent("s5-\(shot.name)-\(themeName).png")
                try await render(
                    shot.view.environment(\.goatPalette, palette).environment(\.colorScheme, scheme).background(palette.screen.color),
                    size: CGSize(width: 390, height: shot.height),
                    scheme: scheme,
                    to: file
                )
                written.append(file.lastPathComponent)
            }
        }
        XCTAssertFalse(written.isEmpty)
        #else
        throw XCTSkip("Rendering needs UIKit (run on an iOS Simulator)")
        #endif
    }

    private func workspace(segment: LibrarySegment) async -> WorkspaceViewModel {
        let workspace = WorkspaceViewModel(client: PreviewGoatCoreClient(), identity: .preview)
        GoatAppDestinations.register(into: workspace.navigator.registry, workspace: workspace)
        await workspace.refresh()
        workspace.librarySegment = segment
        return workspace
    }

    private func shots() async throws -> [Shot] {
        let preview = PreviewLibraryClient()
        let mac = libraryMachine("mac-studio")
        let denyingMachine = libraryMachine("macbookpro2")

        let tabModel = LibraryTabModel(store: InMemoryLibraryMachineStore())
        await tabModel.loadProjects(machineID: mac.id, client: preview)
        await tabModel.loadCapabilities(machineID: denyingMachine.id, connected: true, client: preview)
        func segment(_ segment: LibrarySegment, machine: MachineSummary?, model: LibraryTabModel, client: any GoatLibraryClientProtocol = preview, artifacts: any GoatArtifactsClientProtocol = preview) -> AnyView {
            AnyView(
                LibrarySegmentContent(
                    segment: segment, machine: machine, model: model, libraryClient: client, artifactsClient: artifacts,
                    artifactRefreshKey: 0, onSelectSegment: { _ in }, onOpenProject: nil, onOpenArtifact: { _ in },
                    onAddEnvironment: nil
                )
            )
        }

        let searchModel = LibraryTabModel(store: InMemoryLibraryMachineStore())
        await searchModel.loadProjects(machineID: mac.id, client: preview)
        searchModel.searchQuery = "zzz"

        let folder = HostMemoryBrowserModel(client: preview, machineID: mac.id, machineLabel: mac.name)
        await folder.connectionChanged(connected: true, supported: true)
        folder.activeFolder = "work"
        let reader = HostMemoryBrowserModel(client: preview, machineID: mac.id, machineLabel: mac.name)
        await reader.connectionChanged(connected: true, supported: true)
        await reader.openFile(path: "work/goat2-native.md", title: "GOAT 2 native port")
        let searching = HostMemoryBrowserModel(client: preview, machineID: mac.id, machineLabel: mac.name)
        let unavailable = HostMemoryBrowserModel(client: UnattachedLibraryClient(), machineID: mac.id, machineLabel: mac.name)

        let emptyArtifacts = ArtifactsBrowserModel(client: preview, machineID: mac.id, machineLabel: mac.name)
        await emptyArtifacts.loadList(connected: true)
        emptyArtifacts.kind = "svg"
        let failedArtifacts = ArtifactsBrowserModel(client: UnattachedArtifactsClient(), machineID: mac.id, machineLabel: mac.name)

        func viewer(_ id: String, source: Bool = false) async throws -> ArtifactViewerModel {
            let record = try await preview.getArtifact(machineID: mac.id, artifactID: id).artifact
            let model = ArtifactViewerModel(
                route: ArtifactViewerRoute(machineID: mac.id, machineLabel: mac.name, artifactID: id, record: record),
                client: preview
            )
            await model.start(connected: true, connecting: false)
            model.showSource = source
            return model
        }
        let markdown = try await viewer("art_latency")
        let code = try await viewer("art_backoff")
        let chart = try await viewer("art_tokens")
        let unattachedViewer = ArtifactViewerModel(
            route: ArtifactViewerRoute(machineID: mac.id, machineLabel: mac.name, artifactID: "art_latency"),
            client: UnattachedArtifactsClient()
        )
        await unattachedViewer.start(connected: true, connecting: false)
        func viewerShot(_ model: ArtifactViewerModel) -> AnyView {
            AnyView(NavigationStack { ArtifactViewerView(model: model, connected: true, connecting: false, onDeleted: {}) })
        }
        func sheetShot(_ model: ArtifactViewerModel, _ sheet: ArtifactViewerModel.Sheet) -> AnyView {
            AnyView(ArtifactViewerSheet(model: model, sheet: sheet, onDeleted: {}))
        }
        func scrollSegment(_ content: some View) -> AnyView {
            AnyView(ScrollView { VStack(alignment: .leading, spacing: 16) { content }.padding(16) })
        }

        let memoryWorkspace = await workspace(segment: .memory)
        let filesWorkspace = await workspace(segment: .files)
        let artifactsWorkspace = await workspace(segment: .artifacts)
        return [
            Shot(name: "memory", height: 844, view: AnyView(NavigationStack { LibraryTabView(workspace: memoryWorkspace, machineStore: InMemoryLibraryMachineStore()) })),
            Shot(name: "files", height: 844, view: AnyView(NavigationStack { LibraryTabView(workspace: filesWorkspace, machineStore: InMemoryLibraryMachineStore()) })),
            Shot(name: "artifacts", height: 844, view: AnyView(NavigationStack { LibraryTabView(workspace: artifactsWorkspace, machineStore: InMemoryLibraryMachineStore()) })),
            Shot(name: "memory-folder", height: 520, view: AnyView(HostMemoryBrowserView(model: folder, connected: true, supported: true, searchQuery: "", onBrowseFiles: {}))),
            Shot(name: "memory-reader", height: 620, view: AnyView(HostMemoryBrowserView(model: reader, connected: true, supported: true, searchQuery: "", onBrowseFiles: {}))),
            Shot(name: "memory-search", height: 420, view: AnyView(HostMemoryBrowserView(model: searching, connected: true, supported: true, searchQuery: "goat", onBrowseFiles: {}))),
            Shot(name: "memory-denied", height: 300, view: segment(.memory, machine: denyingMachine, model: tabModel)),
            Shot(name: "memory-unavailable", height: 300, view: AnyView(HostMemoryBrowserView(model: unavailable, connected: true, supported: true, searchQuery: "", onBrowseFiles: {}))),
            Shot(name: "memory-offline", height: 240, view: segment(.memory, machine: libraryMachine("mac-studio", status: .offline), model: tabModel)),
            Shot(name: "files-search-empty", height: 220, view: segment(.files, machine: mac, model: searchModel)),
            Shot(name: "no-machine-files", height: 300, view: segment(.files, machine: nil, model: tabModel)),
            Shot(name: "artifacts-empty-filter", height: 360, view: scrollSegment(ArtifactsBrowserView(model: emptyArtifacts, connected: true, connecting: false, searchQuery: "", refreshKey: 0, onOpenArtifact: { _ in }, onOpenActions: { _ in }))),
            Shot(name: "artifacts-error", height: 260, view: scrollSegment(ArtifactsBrowserView(model: failedArtifacts, connected: true, connecting: false, searchQuery: "", refreshKey: 0, onOpenArtifact: { _ in }, onOpenActions: { _ in }))),
            Shot(name: "viewer-markdown", height: 844, view: viewerShot(markdown)),
            Shot(name: "viewer-source", height: 844, view: viewerShot(code)),
            Shot(name: "viewer-chart", height: 844, view: viewerShot(chart)),
            Shot(name: "viewer-unattached", height: 360, view: viewerShot(unattachedViewer)),
            Shot(name: "sheet-share", height: 420, view: sheetShot(markdown, .share)),
            Shot(name: "sheet-versions", height: 420, view: sheetShot(markdown, .versions)),
            Shot(name: "sheet-more", height: 420, view: sheetShot(markdown, .more)),
        ]
    }

    #if canImport(UIKit)
    private func render<V: View>(_ view: V, size: CGSize, scheme: ColorScheme, to url: URL) async throws {
        let controller = UIHostingController(rootView: view)
        controller.overrideUserInterfaceStyle = scheme == .dark ? .dark : .light
        let window = UIWindow(frame: CGRect(origin: .zero, size: size))
        window.overrideUserInterfaceStyle = controller.overrideUserInterfaceStyle
        window.rootViewController = controller
        window.makeKeyAndVisible()
        controller.view.frame = window.bounds
        controller.view.layoutIfNeeded()
        // Suspend (not block) the main actor so the views' load tasks can answer from the preview client.
        for _ in 0..<12 {
            // discipline-allow: test-fixed-sleep opt-in evidence render; lets in-process SwiftUI load tasks answer from the preview client before drawing, no child process or deadline
            try await Task.sleep(for: .milliseconds(100))
            controller.view.setNeedsLayout()
            controller.view.layoutIfNeeded()
        }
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
