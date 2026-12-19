import Foundation
import PDFKit
import SwiftUI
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

    func testPDFViewInstallsLinkDelegate() throws {
        let document = try XCTUnwrap(PDFDocument(data: XCTUnwrap(PreviewFileFixtures.pdfData())))
        var opened: [URL] = []
        let view = FilePdfView(document: document, openURL: OpenURLAction { opened.append($0); return .handled })
        let coordinator = view.makeCoordinator()
        let pdfView = view.makePDFView(coordinator: coordinator)
        XCTAssertNotNil(pdfView.delegate)
        for raw in ["https://example.com/page", "http://example.com", "file:///private/test", "https://user:pass@example.com"] {
            coordinator.pdfViewWillClick(onLink: pdfView, with: try XCTUnwrap(URL(string: raw)))
        }
        XCTAssertEqual(opened.map(\.absoluteString), ["https://example.com/page"])
    }
}
