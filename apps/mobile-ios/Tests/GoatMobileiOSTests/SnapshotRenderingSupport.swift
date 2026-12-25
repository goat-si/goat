import ImageIO
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

#if canImport(UIKit)
import UIKit
#endif

/// Draws thread feed content in Light and Dark and checks that each frame is populated. Set THREAD_FEED_EVIDENCE_DIR to
/// also write the PNGs.
@MainActor
protocol ThreadFeedEvidenceRendering: XCTestCase {}

extension ThreadFeedEvidenceRendering {
    func write<V: View>(_ name: String, height: CGFloat? = nil, file: StaticString = #filePath, line: UInt = #line, _ content: () -> V) throws {
        for (palette, scheme, suffix) in [(GoatColorPalette.light, ColorScheme.light, "light"), (GoatColorPalette.dark, ColorScheme.dark, "dark")] {
            let view = content()
                .frame(width: 393, height: height, alignment: .topLeading)
                .fixedSize(horizontal: false, vertical: height == nil)
                .background(ThreadRNFeedStyle.threadCanvas(for: palette).color)
                .environment(\.goatPalette, palette)
                .environment(\.colorScheme, scheme)
                .environment(\.threadFeedStaticRendering, true)
            let renderer = ImageRenderer(content: view)
            renderer.scale = 3
            let image = try XCTUnwrap(renderer.cgImage, "\(name) \(suffix)", file: file, line: line)
            XCTAssertGreaterThan(image.height, 150, file: file, line: line)
            if let dir = ProcessInfo.processInfo.environment["THREAD_FEED_EVIDENCE_DIR"] {
                let url = URL(fileURLWithPath: dir).appendingPathComponent("headless-\(name)-\(suffix).png")
                let destination = try XCTUnwrap(CGImageDestinationCreateWithURL(url as CFURL, "public.png" as CFString, 1, nil), file: file, line: line)
                CGImageDestinationAddImage(destination, image, nil)
                XCTAssertTrue(CGImageDestinationFinalize(destination), file: file, line: line)
            }
        }
    }
}

/// Writes one Settings page to a PNG through a real window. The tests that use it skip unless GOAT_SNAPSHOT_DIR is set.
@MainActor
protocol SettingsSnapshotRendering: XCTestCase {}

#if canImport(UIKit)
extension SettingsSnapshotRendering {
    func render<V: View>(_ view: V, size: CGSize, scheme: ColorScheme, to url: URL, file: StaticString = #filePath, line: UInt = #line) throws {
        let controller = UIHostingController(rootView: view)
        controller.overrideUserInterfaceStyle = scheme == .dark ? .dark : .light
        let window = UIWindow(frame: CGRect(origin: .zero, size: size))
        window.overrideUserInterfaceStyle = controller.overrideUserInterfaceStyle
        window.rootViewController = controller
        window.makeKeyAndVisible()
        controller.view.frame = window.bounds
        controller.view.layoutIfNeeded()
        RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.6))
        controller.view.layoutIfNeeded()
        let format = UIGraphicsImageRendererFormat()
        format.scale = 2
        format.opaque = true
        let image = UIGraphicsImageRenderer(size: size, format: format).image { _ in
            controller.view.layer.render(in: UIGraphicsGetCurrentContext()!)
        }
        try XCTUnwrap(image.pngData(), file: file, line: line).write(to: url)
        window.isHidden = true
    }
}
#endif
