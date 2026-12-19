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

    func testFullScreenPDFUsesQuickLook() async throws {
        let model = FileScreenViewModel(scope: .thread("preview"), client: PreviewGoatCoreClient(),
                                        path: "fixtures/example.pdf", line: nil)
        model.assetURL = URL(fileURLWithPath: "/example.pdf")
        let controller = UIHostingController(rootView: FileScreen(viewModel: model).fullScreenPDF)
        let window = UIWindow(frame: CGRect(x: 0, y: 0, width: 393, height: 852))
        window.rootViewController = controller
        window.makeKeyAndVisible()
        defer { window.isHidden = true }
        var preview: QLPreviewController?
        await waitUntilPolled("PDF preview presented") {
            controller.view.layoutIfNeeded()
            preview = descendant(controller, QLPreviewController.self)
            return preview != nil
        }
        let quickLook = try XCTUnwrap(preview, "Full-screen PDF did not present QLPreviewController")
        let source = try XCTUnwrap(quickLook.dataSource)
        let item = source.previewController(quickLook, previewItemAt: 0)
        XCTAssertEqual(item.previewItemTitle, "example.pdf")
        let file = try XCTUnwrap(item.previewItemURL)
        XCTAssertTrue(file.isFileURL)
        XCTAssertTrue(FileManager.default.fileExists(atPath: file.path))
        window.isHidden = true
        window.rootViewController = nil
        await waitUntilPolled("PDF preview file removed") { !FileManager.default.fileExists(atPath: file.path) }
        XCTAssertFalse(FileManager.default.fileExists(atPath: file.path), "Preview file survived dismissal")
    }

    private func descendant<T: UIViewController>(_ root: UIViewController, _ type: T.Type) -> T? {
        if let match = root as? T { return match }
        for child in root.children {
            if let match = descendant(child, type) { return match }
        }
        return nil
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
