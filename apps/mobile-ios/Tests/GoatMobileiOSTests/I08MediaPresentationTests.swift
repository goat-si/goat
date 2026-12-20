import XCTest
@testable import GoatMobileiOSCore

final class I08MediaPresentationTests: XCTestCase {
    private func item(_ mime: String) -> ThreadMessageAttachment {
        .init(id: mime, kind: mime.hasPrefix("image/") ? .image : .file, name: "fixture", mimeType: mime, sizeBytes: 42)
    }

    func testInlineReferencesHideOnlyFilesAndPreserveImageOrder() {
        let pdf = item("application/pdf"), first = item("image/jpeg"), second = item("image/png")
        let items = [first, pdf, second]
        XCTAssertEqual(SentMediaPresentation.visible(items, inline: [first.id, pdf.id]), [first, second])
        XCTAssertEqual(SentMediaPresentation.visible(items, inline: []), items)
    }

    func testExportUsesPrivateDirectoryAndRemovesTemporaryCopy() throws {
        let contents = Data([1, 2, 3])
        var file: SentAttachmentFile? = try SentAttachmentFile(data: contents, name: "report.pdf")
        let url = try XCTUnwrap(file?.url)
        XCTAssertEqual(url.lastPathComponent, "report.pdf")
        XCTAssertEqual(try Data(contentsOf: url), contents)
        let second = try SentAttachmentFile(data: contents, name: "report.pdf")
        XCTAssertNotEqual(url, second.url)
        file = nil
        XCTAssertFalse(FileManager.default.fileExists(atPath: url.path))
        XCTAssertThrowsError(try SentAttachmentFile(data: contents, name: ".."))
    }

    @MainActor func testPDFVideoAndAudioGetDedicatedPresentations() async {
        XCTAssertEqual(SentMediaPresentation.kind(item("application/pdf")), .pdf)
        XCTAssertEqual(SentMediaPresentation.kind(item("video/mp4")), .video)
        XCTAssertEqual(SentMediaPresentation.kind(item("Audio/Mpeg; codecs=mp3")), .audio)
        XCTAssertEqual(SentMediaPresentation.kind(item("application/json")), .file)
        XCTAssertEqual(SentMediaPresentation.kind(item("image/png")), .gallery)
    }
}
