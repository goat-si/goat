import XCTest
@testable import GoatMobileiOSCore

/// O1-6651-08: the File actions menu uses RN's symbols and an inline Preview / Source section
/// (`ThreadFilesRouteScreen.tsx:751-863`, `ThreadFilesHeaders.tsx:121-138`).
final class FileActionsMenuTests: XCTestCase {
    func testModeSectionFollowsRN() {
        let csv = FileActionsMenu.modeItems(FilePresentation(path: "data/a.csv", line: nil))
        XCTAssertEqual(csv.map(\.title), ["Table", "Source"])
        XCTAssertEqual(csv.map(\.symbol), ["tablecells", "doc.text"])
        let markdown = FileActionsMenu.modeItems(FilePresentation(path: "README.md", line: nil))
        XCTAssertEqual(markdown.map(\.title), ["Preview", "Source"])
        XCTAssertEqual(markdown.map(\.symbol), ["eye", "doc.text"])
        XCTAssertEqual(FileActionsMenu.modeItems(FilePresentation(path: "a.png", line: nil)), [], "images have no modes")
    }

    @MainActor
    func testActionSymbolsFollowRN() {
        XCTAssertEqual(FileActionsMenu.symbol(for: .wordWrap), "text.alignleft")
        XCTAssertEqual(FileActionsMenu.symbol(for: .selectText), "character.cursor.ibeam")
        XCTAssertEqual(FileActionsMenu.symbol(for: .copyPath), "doc.on.doc")
        XCTAssertEqual(FileActionsMenu.symbol(for: .copyContents), "doc.on.doc")
        XCTAssertEqual(FileActionsMenu.symbol(for: .copyPreview), "doc.on.doc")
    }
}
