import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

@MainActor
final class ThreadAgentsRenderingTests: XCTestCase {
    func testRenderingRosterDoesNotBuildChildThreadScreens() async throws {
        let client = PreviewGoatCoreClient()
        let model = ThreadAgentsViewModel(environmentID: "mac-studio", threadID: "thr-ios-scaffold", client: client)
        for try await roster in client.subscribeThreadAgents(environmentID: "mac-studio", threadID: "thr-ios-scaffold") {
            model.receive(roster)
            break
        }
        var builds = 0
        let registry = GoatDestinationRegistry()
        registry.registerPartial(.thread) { _ in builds += 1; return AnyView(Text("Child")) }
        let navigator = GoatNavigator(registry: registry, effects: .none)
        for _ in 0..<2 {
            let renderer = ImageRenderer(content: ThreadAgentsRouteScreen(model: model, navigator: navigator).frame(width: 390, height: 640))
            #if os(macOS)
            _ = try XCTUnwrap(renderer.nsImage)
            #else
            _ = try XCTUnwrap(renderer.uiImage)
            #endif
        }
        XCTAssertEqual(builds, 0)
    }
}
