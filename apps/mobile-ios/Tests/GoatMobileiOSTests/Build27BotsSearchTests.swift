#if os(macOS)
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Build 27: the search of the Bots tab waits behind a button in the header, as on the Threads tab.
@MainActor
final class Build27BotsSearchTests: XCTestCase {
    private func tab(width: CGFloat = 393) async -> Build25Screen {
        let workspace = WorkspaceViewModel(client: PreviewGoatCoreClient(), identity: .preview)
        await workspace.refresh()
        XCTAssertGreaterThan(workspace.bots.count, 1)
        return Build25Screen(BotsTabView(workspace: workspace), size: CGSize(width: width, height: 852))
    }

    func testTheHeaderHoldsTheSearchAndTheListStartsRightBelow() async throws {
        let screen = await tab()
        defer { screen.close() }
        let search = try XCTUnwrap(screen.frames("Search bots").first), plus = try XCTUnwrap(screen.frames("New bot").first)
        XCTAssertEqual(screen.frames("Search bots").count, 1, "a button and no field")
        for button in [search, plus] {
            XCTAssertEqual(button.width, 44, accuracy: 0.5)
            XCTAssertEqual(button.height, 44, accuracy: 0.5)
        }
        XCTAssertEqual(search.midY, plus.midY, accuracy: 0.5)
        XCTAssertLessThanOrEqual(search.maxX, plus.minX, "left of the plus, and they do not overlap")
        XCTAssertLessThan(search.maxY, 53, "inside the header")
    }

    func testTheSearchOpensAndCancelBringsTheHeaderBack() async throws {
        let screen = await tab()
        defer { screen.close() }
        XCTAssertTrue(screen.press("Search bots"))
        let field = try XCTUnwrap(screen.frames("Search bots").first)
        XCTAssertGreaterThan(field.minY, 50, "the field is below the header")
        XCTAssertGreaterThan(field.width, 200)
        XCTAssertTrue(screen.press("Cancel"))
        XCTAssertEqual(try XCTUnwrap(screen.frames("Search bots").first).width, 44, accuracy: 0.5)
        XCTAssertTrue(screen.frames("Cancel").isEmpty)
    }
}
#endif
