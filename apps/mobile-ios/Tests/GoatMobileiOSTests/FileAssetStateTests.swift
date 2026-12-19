import XCTest
@testable import GoatMobileiOSCore

final class FileAssetStateTests: XCTestCase {
    func testRevisionAndFailureMapping() throws {
        let url = try XCTUnwrap(URL(string: "https://host.example/api/assets/file.html?token=abc"))
        XCTAssertEqual(FileAssetState.revised(url, revision: 0).absoluteString, url.absoluteString)
        XCTAssertEqual(FileAssetState.revised(url, revision: 2).absoluteString, "https://host.example/api/assets/file.html?token=abc&revision=2")
        XCTAssertEqual(FileAssetState.failure(GoatCoreError.environmentOffline(environmentID: "host")), .disconnected)
        XCTAssertEqual(FileAssetState.failure(GoatCoreError.rpcFailure(message: "missing")), .unavailable)
    }

    @MainActor
    func testOfflinePreviewCanRetry() async {
        let client = PreviewGoatCoreClient()
        client.forcedError = .environmentOffline(environmentID: "host")
        let model = FileScreenViewModel(scope: .thread("t"), client: client, path: "assets/goat-icon.png", line: nil)
        await model.load()
        XCTAssertEqual(model.assetFailure, .disconnected)
        client.forcedError = nil
        await model.retryPreview()
        XCTAssertNil(model.assetFailure)
        XCTAssertEqual(model.previewRevision, 1)
        if case .image = model.state {} else { XCTFail("Expected image after retry") }
    }

    func testPreviewClientProvidesHTMLAndPDFFixtures() async throws {
        let client = PreviewGoatCoreClient()
        for path in ["fixtures/example.html", "fixtures/example.pdf"] {
            let kind = try await client.fileKind(scope: .thread("preview"), path: path)
            XCTAssertEqual(kind, .file)
            let url = try await client.fileAssetURL(scope: .thread("preview"), path: path)
            XCTAssertEqual(url.scheme, "https")
        }
    }
}
