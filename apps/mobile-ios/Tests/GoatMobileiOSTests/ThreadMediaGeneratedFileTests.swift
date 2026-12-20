import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// P17C-12: `ThreadMediaShare.generatedFile` derives a filename extension from an explicit `mimeType`
/// when the sanitized name has none, keeping the dot-only -> "attachment" rule intact.
@MainActor
final class ThreadMediaGeneratedFileTests: XCTestCase {
    func testExtensionlessNameWithPdfMimeTypeAppendsPdfExtension() throws {
        let file = try ThreadMediaShare.generatedFile(data: Data("pdf".utf8), name: "report", mimeType: "application/pdf")
        defer { ThreadMediaShare.discard(file) }
        XCTAssertEqual(file.lastPathComponent, "report.pdf")
    }

    func testNameWithExistingExtensionKeepsItsExtension() throws {
        let file = try ThreadMediaShare.generatedFile(data: Data("txt".utf8), name: "report.txt", mimeType: "application/pdf")
        defer { ThreadMediaShare.discard(file) }
        XCTAssertEqual(file.lastPathComponent, "report.txt")
    }

    func testUnknownOrGenericMimeTypeKeepsOriginalName() throws {
        for mime in ["application/x-unknown-goat-type", "application/octet-stream", "", "   "] {
            let file = try ThreadMediaShare.generatedFile(data: Data("bin".utf8), name: "report", mimeType: mime)
            defer { ThreadMediaShare.discard(file) }
            XCTAssertEqual(file.lastPathComponent, "report", "mime \(mime) should not fabricate an extension")
        }
        let nilMime = try ThreadMediaShare.generatedFile(data: Data("bin".utf8), name: "report", mimeType: nil)
        defer { ThreadMediaShare.discard(nilMime) }
        XCTAssertEqual(nilMime.lastPathComponent, "report")
    }

    func testMimeTypeParametersAreStrippedBeforeResolvingExtension() throws {
        let file = try ThreadMediaShare.generatedFile(data: Data("a,b\n1,2\n".utf8), name: "export", mimeType: "text/csv; charset=utf-8")
        defer { ThreadMediaShare.discard(file) }
        XCTAssertEqual(file.lastPathComponent, "export.csv")
    }

    func testDotOnlyNamesBecomeAttachmentWithOptionalMimeExtension() throws {
        let withoutMime = try ThreadMediaShare.generatedFile(data: Data("x".utf8), name: "..")
        defer { ThreadMediaShare.discard(withoutMime) }
        XCTAssertEqual(withoutMime.lastPathComponent, "attachment")

        let withPdf = try ThreadMediaShare.generatedFile(data: Data("x".utf8), name: "..", mimeType: "application/pdf")
        defer { ThreadMediaShare.discard(withPdf) }
        XCTAssertEqual(withPdf.lastPathComponent, "attachment.pdf")

        let dotWithPng = try ThreadMediaShare.generatedFile(data: Data("x".utf8), name: ".", mimeType: "image/png")
        defer { ThreadMediaShare.discard(dotWithPng) }
        XCTAssertEqual(dotWithPng.lastPathComponent, "attachment.png")
    }
}
