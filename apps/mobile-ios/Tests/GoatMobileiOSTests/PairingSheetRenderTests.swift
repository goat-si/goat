import ImageIO
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Headless evidence for the pairing exit row: the Pair a machine sheet a `goat2://pair` link opens over the current
/// tab (RN `Pair`, `Stack.tsx:1096-1107`), built from the link's cleaned params. Light and Dark; set
/// PAIRING_EVIDENCE_DIR to write PNGs.
@MainActor
final class PairingSheetRenderTests: XCTestCase {
    func testPairLinkSheet() throws {
        guard case .route(let route)? = GoatDeepLink.parse(URL(string: "goat2://pair")!) else {
            return XCTFail("pair link")
        }
        let params = try XCTUnwrap(route.pairingParams).values
        XCTAssertEqual(params, ["intent": "add-server"])
        for (palette, scheme, suffix) in [(GoatColorPalette.light, ColorScheme.light, "light"), (GoatColorPalette.dark, ColorScheme.dark, "dark")] {
            let model = PairingViewModel(
                client: PreviewGoatCoreClient(), identity: .preview, route: AddEnvironmentRoute(settingsParams: params)
            )
            let view = VStack(spacing: 0) {
                Capsule().fill(palette.border.color).frame(width: 36, height: 5).padding(.top, 6)
                Text(route.title ?? "")
                    .font(.headline)
                    .foregroundStyle(palette.foreground.color)
                    .padding(.vertical, 14)
                AddEnvironmentContent(viewModel: model, onOpenSettings: {})
                    .padding(.horizontal, 16)
                    .padding(.top, 8)
                    .padding(.bottom, 36)
            }
            .frame(width: 393, alignment: .topLeading)
            .fixedSize(horizontal: false, vertical: true)
            .background(palette.screen.color)
            .environment(\.goatPalette, palette)
            .environment(\.colorScheme, scheme)
            let renderer = ImageRenderer(content: view)
            renderer.scale = 3
            let image = try XCTUnwrap(renderer.cgImage, suffix)
            XCTAssertGreaterThan(image.height, 300)
            if let dir = ProcessInfo.processInfo.environment["PAIRING_EVIDENCE_DIR"] {
                let url = URL(fileURLWithPath: dir).appendingPathComponent("headless-pair-link-sheet-\(suffix).png")
                let destination = try XCTUnwrap(CGImageDestinationCreateWithURL(url as CFURL, "public.png" as CFString, 1, nil))
                CGImageDestinationAddImage(destination, image, nil)
                XCTAssertTrue(CGImageDestinationFinalize(destination))
            }
        }
    }
}

