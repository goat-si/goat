import Foundation
import PDFKit
import XCTest
@testable import GoatMobileiOSCore

@MainActor final class FilePdfPreviewTests: XCTestCase {
    func testInvalidPDFIsRejected() {
        XCTAssertNil(FilePdfPreview.document(from: Data("not a pdf".utf8)))
    }

    func testGeneratedFixtureIsSmallValidPDF() throws {
        let data = try XCTUnwrap(PreviewFileFixtures.pdfData())
        XCTAssertLessThan(data.count, 100_000)
        XCTAssertNotNil(FilePdfPreview.document(from: data))
    }
}
