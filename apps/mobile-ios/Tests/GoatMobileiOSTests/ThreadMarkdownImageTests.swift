import XCTest
@testable import GoatMobileiOSCore

/// U3-21: a paragraph of images draws them and a tap opens the preview or the file (RN MarkdownImage.tsx:244-262).
final class ThreadMarkdownImageTests: XCTestCase {
    func testOnlyWebImagesOpenThePreview() {
        XCTAssertNotNil(ThreadMarkdownImage(alt: "", source: "https://example.com/c.png").webURL)
        XCTAssertNil(ThreadMarkdownImage(alt: "", source: "docs/shot.png").webURL, "a workspace image opens its file instead")
        XCTAssertNil(ThreadMarkdownImage(alt: "", source: "javascript:alert(1)").webURL)
    }
}
