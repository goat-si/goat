#if os(iOS)
import SwiftUI
import UIKit
import XCTest
@testable import GoatMobileiOSCore

/// The floating browser card's label over a page of the text's own colour, the worst page it can sit on.
@MainActor
final class BrowserFloatLabelTests: XCTestCase {
    private func shot(_ window: UIWindow) -> UIImage {
        let format = UIGraphicsImageRendererFormat()
        format.scale = 2
        // A test window has no scene, so drawHierarchy would be black.
        return UIGraphicsImageRenderer(size: window.bounds.size, format: format).image { window.layer.render(in: $0.cgContext) }
    }

    private func pixel(_ image: UIImage, _ x: Int, _ y: Int) -> [Int] {
        var bytes = [UInt8](repeating: 0, count: 4)
        guard let cg = image.cgImage?.cropping(to: CGRect(x: x * 2, y: y * 2, width: 1, height: 1)),
              let context = CGContext(data: &bytes, width: 1, height: 1, bitsPerComponent: 8, bytesPerRow: 4,
                                      space: CGColorSpace(name: CGColorSpace.sRGB)!, bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)
        else { return [] }
        context.draw(cg, in: CGRect(x: 0, y: 0, width: 1, height: 1))
        return bytes.prefix(3).map(Int.init)
    }

    private func isNear(_ a: [Int], _ b: [Int]) -> Bool { a.count == b.count && zip(a, b).allSatisfy { abs($0 - $1) <= 6 } }

    func testTheLabelSitsOnTheCardColourOverAnyPage() async throws {
        for (name, scheme, palette, page) in [
            ("light", ColorScheme.light, GoatColorPalette.light, UIColor.black), ("dark", .dark, .dark, UIColor.white),
        ] {
            let png = UIGraphicsImageRenderer(size: CGSize(width: 368, height: 224)).pngData { context in
                page.setFill()
                context.fill(CGRect(x: 0, y: 0, width: 368, height: 224))
            }
            var model = RemoteBrowserThreadFloatModel()
            var input = RemoteBrowserThreadFloatInput(threadKey: "label")
            input.tabs = [.init(id: "tab", owner: .agent)]
            input.machine = "Mac"
            input.ready = true
            input.frames = ["tab": RemoteBrowserFrame(tabId: "tab", seq: 1, width: 368, height: 224, data: png, cursor: nil)]
            model.update(input)
            let window = UIWindow(frame: CGRect(x: 0, y: 0, width: 184, height: 112))
            window.overrideUserInterfaceStyle = scheme == .dark ? .dark : .light
            let root = UIHostingController(rootView: RemoteBrowserThreadFloat(model: model, onOpen: { _ in }, onRelease: { _ in }, onHide: { _ in })
                .environment(\.goatPalette, palette).environment(\.colorScheme, scheme).ignoresSafeArea())
            window.rootViewController = root
            window.isHidden = false
            defer { window.isHidden = true; window.rootViewController = nil }

            let paper = page == .black ? [0, 0, 0] : [255, 255, 255]
            await waitUntilPolled("\(name): the page is drawn") {
                window.layoutIfNeeded()
                return isNear(pixel(shot(window), 92, 100), paper)
            }
            let image = shot(window)
            let solid = UIGraphicsImageRenderer(size: CGSize(width: 2, height: 2)).image { context in
                UIColor(palette.card.color).setFill()
                context.fill(CGRect(x: 0, y: 0, width: 2, height: 2))
            }
            let behind = pixel(image, 6, 24), card = pixel(solid, 0, 0)
            XCTAssertTrue(isNear(behind, card), "\(name): behind the label is \(behind), the card is \(card)")
            if let path = ProcessInfo.processInfo.environment["GOAT_SNAPSHOT_DIR"], !path.isEmpty {
                let folder = URL(fileURLWithPath: path, isDirectory: true)
                try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
                try XCTUnwrap(image.pngData()).write(to: folder.appendingPathComponent("browser-label-\(name).png"))
            }
        }
    }
}
#endif
