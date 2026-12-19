import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Wave 12A-iOS headless render proofs (plan T18): ImageRenderer at 2x, Light and Dark, both screens, from the preview
/// fixture. Every run asserts the image is drawn; PNGs are written only when GOAT_SNAPSHOT_DIR is set.
@MainActor
final class Wave12AGoatBotFullRenderTests: XCTestCase {
    private static let width: CGFloat = 390

    func testRenderProofs() async throws {
        let viewModel = GoatBotFullViewModel(
            service: PreviewGoatBotFullService(),
            clock: GoatBotFullFixtures.clock,
            now: { GoatBotFullFixtures.referenceDate }
        )
        await viewModel.start()
        await viewModel.loadTask?.value
        await viewModel.homeTask?.value
        XCTAssertEqual(viewModel.loadPhase, .loaded)
        XCTAssertEqual(viewModel.homePhase, .loaded)

        for (name, palette, scheme) in [("light", GoatColorPalette.light, ColorScheme.light), ("dark", .dark, .dark)] {
            let chat = GoatBotChatView(viewModel: viewModel, staticLayout: true)
                .frame(width: Self.width)
                .fixedSize(horizontal: false, vertical: true)
            try render(chat, palette: palette, scheme: scheme, name: "goat-bot-chat-\(name)")

            let routines = GoatBotRoutinesContent(viewModel: viewModel)
                .frame(width: Self.width)
                .fixedSize(horizontal: false, vertical: true)
            try render(routines, palette: palette, scheme: scheme, name: "goat-bot-routines-\(name)")
        }
    }

    private func render(_ content: some View, palette: GoatColorPalette, scheme: ColorScheme, name: String) throws {
        let view = content
            .background(palette.screen.color)
            .environment(\.goatPalette, palette)
            .environment(\.colorScheme, scheme)
            .environment(\.goatBotHeadlessRender, true)
        let renderer = ImageRenderer(content: view)
        renderer.scale = 2
        let image = try XCTUnwrap(renderer.cgImage, "\(name) did not render")
        XCTAssertEqual(image.width, Int(Self.width * 2), name)
        XCTAssertGreaterThan(image.height, 400, name)
        XCTAssertGreaterThan(try Self.inkRatio(image), 0.02, "\(name) is blank")
        try Self.write(image, name: name)
    }

    /// Share of pixels that differ from the top-left background pixel.
    private static func inkRatio(_ image: CGImage) throws -> Double {
        let width = image.width
        let height = image.height
        var pixels = [UInt8](repeating: 0, count: width * height * 4)
        let drawn = pixels.withUnsafeMutableBytes { buffer -> Bool in
            guard let context = CGContext(
                data: buffer.baseAddress,
                width: width,
                height: height,
                bitsPerComponent: 8,
                bytesPerRow: width * 4,
                space: CGColorSpaceCreateDeviceRGB(),
                bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue
            ) else { return false }
            context.draw(image, in: CGRect(x: 0, y: 0, width: width, height: height))
            return true
        }
        XCTAssertTrue(drawn)
        let background = Array(pixels[0..<4])
        var differing = 0
        for index in stride(from: 0, to: pixels.count, by: 4) {
            let delta = abs(Int(pixels[index]) - Int(background[0]))
                + abs(Int(pixels[index + 1]) - Int(background[1]))
                + abs(Int(pixels[index + 2]) - Int(background[2]))
            if delta > 24 { differing += 1 }
        }
        return Double(differing) / Double(width * height)
    }

    private static func write(_ image: CGImage, name: String) throws {
        guard let path = ProcessInfo.processInfo.environment["GOAT_SNAPSHOT_DIR"], !path.isEmpty else { return }
        let folder = URL(fileURLWithPath: path, isDirectory: true)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        let url = folder.appendingPathComponent("\(name).png")
        guard let destination = CGImageDestinationCreateWithURL(url as CFURL, "public.png" as CFString, 1, nil) else {
            throw CocoaError(.fileWriteUnknown)
        }
        CGImageDestinationAddImage(destination, image, nil)
        XCTAssertTrue(CGImageDestinationFinalize(destination))
    }
}

