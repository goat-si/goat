#if canImport(UIKit)
import QuickLook
import SwiftUI
import UIKit
import XCTest
@testable import GoatMobileiOSCore

@MainActor final class FileFullScreenPDFTests: XCTestCase {
    func testRemotePDFStagingAndCleanup() async throws {
        let configuration = URLSessionConfiguration.ephemeral
        configuration.protocolClasses = [PDFURLProtocol.self]
        let session = URLSession(configuration: configuration)
        defer { session.invalidateAndCancel() }
        let remote = try XCTUnwrap(URL(string: "https://pdf-test.invalid/report.pdf"))
        let staged = try await StagedPDF.prepare(url: remote, name: "report.pdf", fixture: false, session: session)
        defer { staged.remove() }
        XCTAssertTrue(staged.file.isFileURL)
        XCTAssertEqual(try Data(contentsOf: staged.file), Data("%PDF-1.4 test".utf8))
        staged.remove()
        XCTAssertFalse(FileManager.default.fileExists(atPath: staged.file.path))
        do {
            let missing = try XCTUnwrap(URL(string: "https://pdf-test.invalid/missing.pdf"))
            _ = try await StagedPDF.prepare(url: missing, name: "missing.pdf", fixture: false, session: session)
            XCTFail("HTTP failure was accepted as a PDF")
        } catch let error as URLError {
            XCTAssertEqual(error.code, .badServerResponse)
        }
    }
}

private final class PDFURLProtocol: URLProtocol, @unchecked Sendable {
    override class func canInit(with request: URLRequest) -> Bool { request.url?.host == "pdf-test.invalid" }
    override class func canonicalRequest(for request: URLRequest) -> URLRequest { request }
    override func startLoading() {
        guard let url = request.url, let response = HTTPURLResponse(url: url, statusCode: url.path == "/missing.pdf" ? 404 : 200,
                                                                   httpVersion: nil, headerFields: nil) else {
            client?.urlProtocol(self, didFailWithError: URLError(.badServerResponse))
            return
        }
        client?.urlProtocol(self, didReceive: response, cacheStoragePolicy: .notAllowed)
        client?.urlProtocol(self, didLoad: Data("%PDF-1.4 test".utf8))
        client?.urlProtocolDidFinishLoading(self)
    }
    override func stopLoading() { }
}
#endif
