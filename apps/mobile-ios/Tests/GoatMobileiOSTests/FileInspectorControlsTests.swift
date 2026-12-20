import XCTest
@testable import GoatMobileiOSCore

/// O1-6651-01 (this lane's half): RN's split-view file header controls (`ThreadFilesHeaders.tsx:96-118`).
final class FileInspectorControlsTests: XCTestCase {
    func testLabelsFollowRN() {
        XCTAssertEqual(FileInspectorControls.returnToChatLabel, "Return to chat")
        XCTAssertEqual(FileInspectorControls.navigatorLabel(visible: true), "Hide file navigator")
        XCTAssertEqual(FileInspectorControls.navigatorLabel(visible: false), "Show file navigator")
    }
}
