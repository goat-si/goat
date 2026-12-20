#if os(iOS)
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

@MainActor
final class ThreadAgentsSnapshotTests: XCTestCase {
    func testWriteThreadAgentsSnapshots() async throws {
        guard let path = ProcessInfo.processInfo.environment["GOAT_SNAPSHOT_DIR"], !path.isEmpty else {
            throw XCTSkip("Set GOAT_SNAPSHOT_DIR to write snapshots")
        }
        let directory = URL(fileURLWithPath: path, isDirectory: true)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        let client = PreviewGoatCoreClient()
        let model = ThreadAgentsViewModel(environmentID: "preview", threadID: "thread", client: client)
        for try await roster in client.subscribeThreadAgents(environmentID: "preview", threadID: "thread") {
            model.receive(roster)
            break
        }
        model.stopPermission = true
        let navigator = GoatNavigator(registry: GoatDestinationRegistry(), effects: .none)
        for (name, scheme, palette) in [("light", ColorScheme.light, GoatColorPalette.light), ("dark", .dark, .dark)] {
            let view = ThreadAgentsRouteScreen(model: model, navigator: navigator)
                .environment(\.goatPalette, palette).environment(\.colorScheme, scheme)
                .frame(width: 390, height: 640)
            let renderer = ImageRenderer(content: view)
            renderer.scale = 2
            let image = try XCTUnwrap(renderer.uiImage?.pngData())
            try image.write(to: directory.appendingPathComponent("thread-agents-\(name)@2x.png"))
        }
    }
}
#endif
