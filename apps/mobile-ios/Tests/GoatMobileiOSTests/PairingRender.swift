import ImageIO
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

@MainActor
enum PairingRender {
    static let themes = [(GoatColorPalette.light, ColorScheme.light, "light"), (GoatColorPalette.dark, ColorScheme.dark, "dark")]

    static func page(_ model: PairingViewModel, palette: GoatColorPalette, scheme: ColorScheme, name: String) throws {
        let view = AddEnvironmentContent(viewModel: model, onOpenSettings: {}).padding(16)
        try check(view, palette: palette, scheme: scheme, name: name)
    }

    static func sheet(_ model: PairingViewModel, title: String, palette: GoatColorPalette, scheme: ColorScheme, name: String) throws {
        let view = VStack(spacing: 0) {
            Capsule().fill(palette.border.color).frame(width: 36, height: 5).padding(.top, 6)
            Text(title)
                .font(.headline)
                .foregroundStyle(palette.foreground.color)
                .padding(.vertical, 14)
            AddEnvironmentContent(viewModel: model, onOpenSettings: {})
                .padding(.horizontal, 16)
                .padding(.top, 8)
                .padding(.bottom, 36)
        }
        try check(view, palette: palette, scheme: scheme, name: name)
    }

    static func check(_ content: some View, palette: GoatColorPalette, scheme: ColorScheme, name: String) throws {
        let view = content
            .frame(width: 393, alignment: .topLeading)
            .fixedSize(horizontal: false, vertical: true)
            .background(palette.screen.color)
            .environment(\.goatPalette, palette)
            .environment(\.colorScheme, scheme)
        let renderer = ImageRenderer(content: view)
        renderer.scale = 3
        let image = try XCTUnwrap(renderer.cgImage, name)
        XCTAssertGreaterThan(image.height, 300, name)
        if let dir = ProcessInfo.processInfo.environment["PAIRING_EVIDENCE_DIR"] {
            let url = URL(fileURLWithPath: dir).appendingPathComponent("\(name).png")
            let destination = try XCTUnwrap(CGImageDestinationCreateWithURL(url as CFURL, "public.png" as CFString, 1, nil))
            CGImageDestinationAddImage(destination, image, nil)
            XCTAssertTrue(CGImageDestinationFinalize(destination), name)
        }
    }
}
