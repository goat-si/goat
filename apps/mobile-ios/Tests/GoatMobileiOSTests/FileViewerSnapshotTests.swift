import SwiftUI
import XCTest
import WebKit
import PDFKit
@testable import GoatMobileiOSCore
#if canImport(UIKit)
import UIKit
#endif

@MainActor
final class FileViewerSnapshotTests: XCTestCase {
    func testViewerSnapshots() async throws {
        guard let path = ProcessInfo.processInfo.environment["GOAT_SNAPSHOT_DIR"], !path.isEmpty else {
            throw XCTSkip("Set GOAT_SNAPSHOT_DIR to write snapshots")
        }
        #if canImport(UIKit)
        let directory = URL(fileURLWithPath: path, isDirectory: true)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        for (name, palette, scheme) in [("light", GoatColorPalette.light, ColorScheme.light), ("dark", GoatColorPalette.dark, ColorScheme.dark)] {
            for fixture in ["html", "pdf", "error"] {
                let file = fixture == "error" ? "fixtures/example.html" : "fixtures/example.\(fixture)"
                let model = FileScreenViewModel(scope: .thread("preview"), client: PreviewGoatCoreClient(), path: file, line: nil)
                await model.load()
                if fixture == "error" { model.assetFailure = .unavailable; model.state = .failed("unavailable") }
                let root = NavigationStack { FileScreen(viewModel: model) }.environment(\.goatPalette, palette).environment(\.colorScheme, scheme)
                let controller = UIHostingController(rootView: root)
                controller.overrideUserInterfaceStyle = scheme == .dark ? .dark : .light
                controller.safeAreaRegions = []
                let size = CGSize(width: 393, height: 852)
                let window = UIWindow(frame: CGRect(origin: .zero, size: size))
                window.rootViewController = controller
                window.makeKeyAndVisible()
                controller.view.frame = window.bounds
                controller.view.layoutIfNeeded()
                var ready = fixture == "error"
                var webCapture: (UIImage, CGRect)?
                var diagnostics = "viewer not found"
                var readinessError: (any Error)?
                await waitUntilPolled("viewer ready: \(fixture) \(name)") {
                    if ready { return true }
                    do {
                    controller.view.layoutIfNeeded()
                    if fixture == "html", let webView = descendant(controller.view, of: WKWebView.self) {
                        diagnostics = "bounds=\(webView.bounds), loading=\(webView.isLoading), progress=\(webView.estimatedProgress)"
                        if webView.bounds.width > 100, webView.bounds.height > 100, !webView.isLoading,
                           let text = try? await webView.evaluateJavaScript("document.body ? document.body.innerText : ''") as? String,
                           text.contains("Project notes") {
                            let snapshot = UIGraphicsImageRenderer(size: webView.bounds.size).image { context in
                                webView.layer.render(in: context.cgContext)
                            }
                            let value = try snapshot.cgImage.map { try contrast($0) } ?? 0
                            diagnostics += ", web contrast=\(value)"
                            if value > 8, let image = snapshot.cgImage, try containsFixtureInk(image) {
                                webCapture = (snapshot, webView.convert(webView.bounds, to: controller.view))
                                ready = true
                            }
                        }
                    } else if fixture == "pdf", let pdfView = descendant(controller.view, of: PDFView.self) {
                        ready = pdfView.document != nil
                    }
                    } catch { readinessError = error; return true }
                    return ready
                }
                if let readinessError { throw readinessError }
                XCTAssertTrue(ready, "Preview did not become ready: \(fixture) \(name): \(diagnostics)")
                let format = UIGraphicsImageRendererFormat()
                format.scale = 2
                controller.view.layoutIfNeeded()
                let image = UIGraphicsImageRenderer(size: size, format: format).image { context in
                    context.cgContext.saveGState()
                    controller.view.layer.render(in: context.cgContext)
                    context.cgContext.restoreGState()
                    if let (snapshot, bounds) = webCapture { snapshot.draw(in: bounds) }
                }
                XCTAssertGreaterThan(try contrast(XCTUnwrap(image.cgImage)), 8, "Blank snapshot: \(fixture) \(name)")
                if fixture == "html", let (_, bounds) = webCapture {
                    let region = CGRect(x: bounds.minX * format.scale, y: bounds.minY * format.scale,
                                        width: bounds.width * format.scale, height: bounds.height * format.scale)
                    let document = try XCTUnwrap(image.cgImage?.cropping(to: region))
                    XCTAssertTrue(try containsFixtureInk(document), "Document text missing: \(fixture) \(name)")
                }
                try XCTUnwrap(image.pngData()).write(to: directory.appendingPathComponent("s6c-\(fixture)-\(name).png"))
                window.isHidden = true
            }
        }
        #else
        _ = path
        throw XCTSkip("Snapshots require UIKit")
        #endif
    }

    #if canImport(UIKit)
    private func containsFixtureInk(_ image: CGImage) throws -> Bool {
        var pixels = [UInt8](repeating: 0, count: 128 * 128)
        try pixels.withUnsafeMutableBytes { buffer in
            let context = try XCTUnwrap(CGContext(data: buffer.baseAddress, width: 128, height: 128, bitsPerComponent: 8,
                                                 bytesPerRow: 128, space: CGColorSpaceCreateDeviceGray(),
                                                 bitmapInfo: CGImageAlphaInfo.none.rawValue))
            context.draw(image, in: CGRect(x: 0, y: 0, width: 128, height: 128))
        }
        let dark = pixels.filter { $0 < 80 }.count
        let light = pixels.filter { $0 > 220 }.count
        return dark > 10 && dark < pixels.count / 4 && light > pixels.count / 4
    }

    private func contrast(_ image: CGImage) throws -> Int {
        var pixels = [UInt8](repeating: 0, count: 128 * 128)
        try pixels.withUnsafeMutableBytes { buffer in
            let context = try XCTUnwrap(CGContext(data: buffer.baseAddress, width: 128, height: 128, bitsPerComponent: 8,
                                                 bytesPerRow: 128, space: CGColorSpaceCreateDeviceGray(),
                                                 bitmapInfo: CGImageAlphaInfo.none.rawValue))
            context.draw(image, in: CGRect(x: 0, y: 0, width: 128, height: 128))
        }
        return Int(pixels.max() ?? 0) - Int(pixels.min() ?? 0)
    }

    private func descendant<T: UIView>(_ root: UIView, of type: T.Type) -> T? {
        if let match = root as? T { return match }
        for child in root.subviews {
            if let match = descendant(child, of: type) { return match }
        }
        return nil
    }
    #endif
}
