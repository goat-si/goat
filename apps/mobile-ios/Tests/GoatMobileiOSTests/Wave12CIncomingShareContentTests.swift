import XCTest
@testable import GoatMobileiOSCore

actor ShareReaderFake: IncomingShareFileReader {
    var base64: [String: String] = [:]
    var sizes: [String: Int] = [:]
    var persisted: [String: String] = [:]
    var failRead: Set<String> = []
    private(set) var released: [String] = []

    func setBase64(_ uri: String, _ value: String) { base64[uri] = value }
    func setSize(_ uri: String, _ value: Int) { sizes[uri] = value }
    func setPersist(_ uri: String, _ copy: String) { persisted[uri] = copy }
    func failReading(_ uri: String) { failRead.insert(uri) }
    func releasedFiles() -> [String] { released }

    func readBase64(_ uri: String) async throws -> String {
        if failRead.contains(uri) { throw Boom(message: "denied") }
        return base64[uri] ?? ""
    }
    func removeOwnedFile(_ uri: String) async { released.append(uri) }
    func persistFile(_ uri: String, name: String) async throws -> String? { persisted[uri] }
    func readSize(_ uri: String) async -> Int? { sizes[uri] }
}

/// Shared content survives the handoff (RN incoming-share-model.ts:320-445): files are copied into app storage,
/// image bytes become a data URL, and only temporary copies no draft keeps are released.
final class Wave12CIncomingShareContentTests: XCTestCase {
    func testImageBytesBecomeADataURLAndTheTempFileIsReleased() async throws {
        let reader = ShareReaderFake()
        await reader.setBase64("file:///tmp/share/photo.png", "QUJD")
        let draft = try await buildIncomingShareDraft(
            id: "share-1",
            createdAtMs: 1,
            payloads: [IncomingSharePayload(shareType: .image, value: "file:///tmp/share/photo.png", mimeType: "image/png", originalName: "photo.png", sizeBytes: 3)],
            fileReader: reader
        )
        XCTAssertEqual(draft.attachments.first?.dataURL, "data:image/png;base64,QUJD")
        XCTAssertEqual(draft.attachments.first?.previewURI, "data:image/png;base64,QUJD")
        let released = await reader.releasedFiles()
        XCTAssertEqual(released, ["file:///tmp/share/photo.png"])
    }

    func testFilesAreCopiedIntoAppStorageAndTheSourceIsReleased() async throws {
        let reader = ShareReaderFake()
        await reader.setSize("file:///tmp/share/report.pdf", 2048)
        await reader.setPersist("file:///tmp/share/report.pdf", "file:///app/incoming-shares/report.pdf")
        await reader.setSize("file:///app/incoming-shares/report.pdf", 2048)
        let draft = try await buildIncomingShareDraft(
            id: "share-2",
            createdAtMs: 1,
            payloads: [IncomingSharePayload(shareType: .file, value: "file:///tmp/share/report.pdf", mimeType: "application/pdf", originalName: "report.pdf")],
            fileReader: reader
        )
        XCTAssertEqual(draft.attachments.first?.fileURI, "file:///app/incoming-shares/report.pdf")
        XCTAssertEqual(draft.attachments.first?.sizeBytes, 2048)
        let released = await reader.releasedFiles()
        XCTAssertEqual(released, ["file:///tmp/share/report.pdf"])
    }

    func testUnknownSizeWithoutACopyStepIsSkippedWithRNWarning() async throws {
        let reader = ShareReaderFake()
        let draft = try await buildIncomingShareDraft(
            id: "share-3",
            createdAtMs: 1,
            payloads: [
                IncomingSharePayload(shareType: .text, value: "notes"),
                IncomingSharePayload(shareType: .file, value: "file:///tmp/share/x.bin", originalName: "x.bin"),
            ],
            fileReader: reader
        )
        XCTAssertTrue(draft.attachments.isEmpty)
        XCTAssertEqual(draft.warnings, ["The size of 'x.bin' could not be determined."])
    }

    func testUnreadableImageWarnsAndIsReleased() async throws {
        let reader = ShareReaderFake()
        await reader.failReading("file:///tmp/share/a.png")
        let draft = try await buildIncomingShareDraft(
            id: "share-4",
            createdAtMs: 1,
            payloads: [
                IncomingSharePayload(shareType: .text, value: "hi"),
                IncomingSharePayload(shareType: .image, value: "file:///tmp/share/a.png", mimeType: "image/png", originalName: "a.png", sizeBytes: 3),
            ],
            fileReader: reader
        )
        XCTAssertTrue(draft.attachments.isEmpty)
        XCTAssertEqual(draft.warnings.count, 1)
        XCTAssertTrue((draft.warnings.first ?? "").hasPrefix("Could not read '"))
        let released = await reader.releasedFiles()
        XCTAssertEqual(released, ["file:///tmp/share/a.png"])
    }
}

