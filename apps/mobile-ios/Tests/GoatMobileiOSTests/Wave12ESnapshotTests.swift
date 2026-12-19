import Foundation
import ImageIO
import SwiftUI
import UniformTypeIdentifiers
import XCTest
@testable import GoatMobileiOSCore

/// Opt-in headless 2x Light and Dark PNGs of the Wave 12E screens for PR evidence (GOAT_SNAPSHOT_DIR=<dir> swift test
/// --filter Wave12ESnapshotTests). ImageRenderer cannot draw text fields, text editors or scroll views, so it renders
/// the content subtrees (PRInlineReviewDiffContent, DecisionHistoryContent) with the material glass fallback.
/// Without the variable the case skips and writes nothing.
@MainActor
final class Wave12ESnapshotTests: XCTestCase, Wave12EFixtures {
    private func outputDirectory() throws -> URL {
        guard let path = ProcessInfo.processInfo.environment["GOAT_SNAPSHOT_DIR"], !path.isEmpty else {
            throw XCTSkip("Set GOAT_SNAPSHOT_DIR to write evidence PNGs")
        }
        let url = URL(fileURLWithPath: path, isDirectory: true)
        try FileManager.default.createDirectory(at: url, withIntermediateDirectories: true)
        return url
    }

    func testWriteWave12EHeadlessSnapshots() async throws {
        let directory = try outputDirectory()

        let review = await loadedReviewModel()
        review.tapLine(path: samplePath, lineIndex: 5)
        review.updateComposerBody("Release the item even when resolve throws.")
        XCTAssertTrue(review.saveComment())
        review.longPressLine(path: samplePath, lineIndex: 2)

        let history = DecisionHistoryViewModel(service: PreviewDecisionHistoryService())
        await history.load()
        await history.toggleIncludeClosed()

        var written: [String] = []
        for (theme, palette, scheme) in [
            ("light", GoatColorPalette.light, ColorScheme.light),
            ("dark", GoatColorPalette.dark, ColorScheme.dark),
        ] {
            let shots: [(String, AnyView)] = [
                ("wave12e-pr-inline-review", AnyView(PRInlineReviewDiffContent(viewModel: review))),
                ("wave12e-decision-inbox", AnyView(DecisionHistoryContent(viewModel: history, onPairMachine: {}))),
            ]
            for (name, content) in shots {
                let view = content
                    .frame(width: 390, alignment: .top)
                    .background(palette.screen.color)
                    .environment(\.goatPalette, palette)
                    .environment(\.colorScheme, scheme)
                    .environment(\.reviewForceMaterialFallback, true)
                let file = directory.appendingPathComponent("\(name)-\(theme)-headless@2x.png")
                try write(view, to: file)
                written.append(file.lastPathComponent)
            }
        }
        XCTAssertEqual(written.count, 4)
    }

    private func write<V: View>(_ view: V, to url: URL) throws {
        let renderer = ImageRenderer(content: view)
        renderer.scale = 2
        renderer.proposedSize = ProposedViewSize(width: 390, height: nil)
        let image = try XCTUnwrap(renderer.cgImage, "ImageRenderer produced no image")
        let destination = try XCTUnwrap(CGImageDestinationCreateWithURL(url as CFURL, UTType.png.identifier as CFString, 1, nil))
        CGImageDestinationAddImage(destination, image, nil)
        XCTAssertTrue(CGImageDestinationFinalize(destination), "PNG write failed: \(url.lastPathComponent)")
    }
}
