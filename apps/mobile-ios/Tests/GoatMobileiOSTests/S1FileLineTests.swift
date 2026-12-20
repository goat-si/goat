import XCTest
@testable import GoatMobileiOSCore

/// A new line for the open file (RN `ThreadFilesRouteScreen.tsx:585-593`): the target changes, so a mode chosen for
/// the old line resets to the default for the new one, and the loaded file stays.
@MainActor
final class S1FileLineTests: XCTestCase {
    func testShowLineMovesTheTargetAndResetsTheModeWithoutReloading() {
        let model = FileScreenViewModel(scope: .thread("t"), client: PreviewGoatCoreClient(), path: "README.md", line: nil)
        XCTAssertEqual(model.mode, .preview, "Markdown without a line opens in Preview")
        model.state = .directory

        model.showLine(12)
        XCTAssertEqual(model.presentation.line, 12)
        XCTAssertEqual(model.mode, .source, "Markdown with a line opens in Source")
        guard case .directory = model.state else { return XCTFail("The loaded state stays") }

        model.mode = .preview
        model.showLine(12)
        XCTAssertEqual(model.mode, .preview, "The same line keeps the person's choice")
    }
}
