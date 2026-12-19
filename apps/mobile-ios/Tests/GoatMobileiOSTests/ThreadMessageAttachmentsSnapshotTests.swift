import CoreGraphics
import Foundation
import ImageIO
import SwiftUI
import UniformTypeIdentifiers
import XCTest
@testable import GoatMobileiOSCore

/// Opt-in headless 2x Light and Dark PNG renders of the user message attachments bubble.
/// Run with:
/// `cd apps/mobile-ios && GOAT_SNAPSHOT_DIR=~/.cache/goat2/scratch/s8-prA swift test --filter ThreadMessageAttachmentsSnapshotTests`
/// Without `GOAT_SNAPSHOT_DIR`, the test skips and writes nothing.
@MainActor
final class ThreadMessageAttachmentsSnapshotTests: XCTestCase {
    private func outputDirectory() throws -> URL {
        guard let path = ProcessInfo.processInfo.environment["GOAT_SNAPSHOT_DIR"], !path.isEmpty else {
            throw XCTSkip("Set GOAT_SNAPSHOT_DIR to write message attachments evidence PNGs")
        }
        let url = URL(fileURLWithPath: path, isDirectory: true)
        try FileManager.default.createDirectory(at: url, withIntermediateDirectories: true)
        return url
    }

    func testWriteUserBubbleAttachmentsHeadlessSnapshots() throws {
        let directory = try outputDirectory()
        let demoMessage = try XCTUnwrap(
            PreviewGoatCoreFixtures.sampleMessagesByThreadID["thr-ci-nightly"]?.first(where: { $0.role == .user }),
            "Expected demo user message with attachments on thr-ci-nightly"
        )

        let ref = GoatThreadRef(environmentId: "cc-linux-01", threadId: "thr-ci-nightly")
        let openRegistry = GoatDestinationRegistry()
        openRegistry.register(.thread) { _ in EmptyView() }
        openRegistry.register(.threadAttachment) { _ in EmptyView() }
        let openNavigator = GoatNavigator(registry: openRegistry, effects: .none) { _ in }
        XCTAssertTrue(openNavigator.navigate(.thread(.existing(ref))))

        let samplePNG = try makeSyntheticPreviewPNG(width: 240, height: 160)
        let richMessage = ThreadMessageItem(
            id: "msg-rich-attachments",
            role: .user,
            authorLabel: "You",
            body: "Attached the local screenshot, build trace, and fallback file.",
            timestampLabel: "",
            isStreaming: false,
            createdAt: PreviewGoatCoreFixtures.feedReferenceDate,
            updatedAt: PreviewGoatCoreFixtures.feedReferenceDate,
            attachments: [
                ThreadMessageAttachment(
                    id: "att-local-img",
                    kind: .image,
                    name: "local-capture.png",
                    mimeType: "image/png",
                    sizeBytes: 98_304,
                    localPreviewData: samplePNG
                ),
                ThreadMessageAttachment(
                    id: "att-log-file",
                    kind: .file,
                    name: "xcodebuild-nightly.log",
                    mimeType: "text/plain",
                    sizeBytes: 18_432
                ),
                ThreadMessageAttachment(
                    id: "att-unknown-item",
                    kind: .unknown("calendar"),
                    name: "release-window.ics",
                    mimeType: "text/calendar",
                    sizeBytes: 2_048
                ),
            ]
        )

        var written: [String] = []
        for (theme, palette, scheme) in [
            ("light", GoatColorPalette.light, ColorScheme.light),
            ("dark", GoatColorPalette.dark, ColorScheme.dark),
        ] {
            let demoBubble = ThreadMessageCardView(
                message: demoMessage,
                streamingTail: nil,
                askDraftText: .constant(""),
                onResolveApproval: { _, _ in },
                onAnswerAsk: { _, _ in }
            )
            .padding(16)
            .frame(width: 390, alignment: .trailing)
            .background(ThreadRNFeedStyle.threadCanvas(for: palette).color)
            .environment(\.goatPalette, palette)
            .environment(\.colorScheme, scheme)

            let demoFile = directory.appendingPathComponent("s8-prA-demo-bubble-\(theme)-headless@2x.png")
            try write(demoBubble, to: demoFile)
            written.append(demoFile.lastPathComponent)

            let variants = VStack(alignment: .trailing, spacing: 16) {
                ThreadMessageCardView(
                    message: demoMessage,
                    streamingTail: nil,
                    askDraftText: .constant(""),
                    onResolveApproval: { _, _ in },
                    onAnswerAsk: { _, _ in }
                )
                ThreadMessageCardView(
                    message: richMessage,
                    streamingTail: nil,
                    askDraftText: .constant(""),
                    onResolveApproval: { _, _ in },
                    onAnswerAsk: { _, _ in }
                )
                .environment(openNavigator)
            }
            .padding(16)
            .frame(width: 390, alignment: .trailing)
            .background(ThreadRNFeedStyle.threadCanvas(for: palette).color)
            .environment(\.goatPalette, palette)
            .environment(\.colorScheme, scheme)

            let variantsFile = directory.appendingPathComponent("s8-prA-variants-\(theme)-headless@2x.png")
            try write(variants, to: variantsFile)
            written.append(variantsFile.lastPathComponent)
        }
        XCTAssertEqual(written.count, 4)
    }

    private func write<V: View>(_ view: V, to url: URL) throws {
        let renderer = ImageRenderer(content: view)
        renderer.scale = 2
        renderer.proposedSize = ProposedViewSize(width: 390, height: nil)
        let image = try XCTUnwrap(renderer.cgImage, "ImageRenderer produced no image for \(url.lastPathComponent)")
        let destination = try XCTUnwrap(CGImageDestinationCreateWithURL(url as CFURL, UTType.png.identifier as CFString, 1, nil))
        CGImageDestinationAddImage(destination, image, nil)
        XCTAssertTrue(CGImageDestinationFinalize(destination), "PNG write failed: \(url.lastPathComponent)")
    }

    private func makeSyntheticPreviewPNG(width: Int, height: Int) throws -> Data {
        let colorSpace = CGColorSpaceCreateDeviceRGB()
        let context = try XCTUnwrap(CGContext(
            data: nil,
            width: width,
            height: height,
            bitsPerComponent: 8,
            bytesPerRow: width * 4,
            space: colorSpace,
            bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue
        ))
        context.setFillColor(red: 0.14, green: 0.18, blue: 0.24, alpha: 1.0)
        context.fill(CGRect(x: 0, y: 0, width: width, height: height))
        context.setFillColor(red: 0.28, green: 0.36, blue: 0.48, alpha: 1.0)
        context.fill(CGRect(x: 20, y: 24, width: width - 40, height: height - 64))
        context.setFillColor(red: 0.85, green: 0.88, blue: 0.93, alpha: 1.0)
        context.fill(CGRect(x: 34, y: height - 30, width: width / 2, height: 10))
        let cgImage = try XCTUnwrap(context.makeImage())
        let data = NSMutableData()
        let destination = try XCTUnwrap(CGImageDestinationCreateWithData(data as CFMutableData, UTType.png.identifier as CFString, 1, nil))
        CGImageDestinationAddImage(destination, cgImage, nil)
        XCTAssertTrue(CGImageDestinationFinalize(destination))
        return data as Data
    }
}
