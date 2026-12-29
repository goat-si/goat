import Foundation
import ImageIO
import SwiftUI
import UniformTypeIdentifiers
import XCTest
@testable import GoatMobileiOSCore
#if canImport(AppKit)
import AppKit
#endif

/// Headless Light + Dark SwiftUI snapshot evidence for the iOS <-> Android parity sweep.
/// Set `GOAT_PARITY_RENDER_DIR` to emit BEFORE / AFTER PNGs via `swift test`.
@MainActor
final class IosAndroidParitySweepSnapshotTests: XCTestCase {
    func testWriteIosParitySweepSnapshots() async throws {
        let env = ProcessInfo.processInfo.environment
        guard let path = env["GOAT_PARITY_RENDER_DIR"] ?? env["GOAT_SNAPSHOT_DIR"], !path.isEmpty else {
            throw XCTSkip("Set GOAT_PARITY_RENDER_DIR to write evidence PNGs")
        }
        let directory = URL(fileURLWithPath: path, isDirectory: true)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)

        let fastDescriptor = ProviderOptionDescriptor.boolean(
            id: "fastMode",
            label: "Fast",
            currentValue: false
        )
        let persistentDescriptor = ProviderOptionDescriptor.boolean(
            id: "persistenceMode",
            label: "Persistent",
            currentValue: false
        )
        let config = ComposerConfiguration(
            modelID: "gpt-5.4",
            modelLabel: "GPT-5.4",
            providerInstanceID: "codex",
            effort: .high,
            optionSelections: [
                ProviderOptionSelection(id: "fastMode", value: .bool(true)),
                ProviderOptionSelection(id: "persistenceMode", value: .bool(true)),
            ]
        )
        let phrase = ComposerRailPhrase(
            config: config,
            descriptors: [fastDescriptor, persistentDescriptor],
            supportsEffort: true,
            providerLabel: "Codex"
        )

        let checks: [PrCheckRunItem] = [
            PrCheckRunItem(
                checkID: "c1",
                name: "Android Unit Tests",
                status: .completed,
                conclusion: .failure,
                detailsURL: "https://github.com/goat-si/goat/actions/runs/1"
            ),
            PrCheckRunItem(
                checkID: "c2",
                name: "iOS SwiftPM Tests",
                status: .completed,
                conclusion: .success,
                detailsURL: "https://github.com/goat-si/goat/actions/runs/2"
            ),
        ]

        for (scheme, suffix) in [(ColorScheme.light, "light"), (ColorScheme.dark, "dark")] {
            let palette = GoatColorPalette.resolved(for: scheme)
            let canvas = VStack(alignment: .leading, spacing: 14) {
                VStack(alignment: .leading, spacing: 6) {
                    Text("Compact Composer Rail")
                        .font(GoatTokens.Typography.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                    HStack(spacing: 8) {
                        ComposerRailPhraseView(phrase: phrase, isExpanded: false)
                            .padding(.horizontal, 8)
                            .background(RoundedRectangle(cornerRadius: 12).fill(palette.card.color))
                        ComposerRailPhraseView(phrase: phrase, isExpanded: true)
                            .padding(.horizontal, 8)
                            .background(RoundedRectangle(cornerRadius: 12).fill(palette.card.color))
                    }
                }
                .padding(12)
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(RoundedRectangle(cornerRadius: 16).fill(palette.groupedCard.color))

                PullRequestChecksRow(
                    checks: checks,
                    rollupState: .failing,
                    checksUrl: "https://github.com/goat-si/goat/pull/7800/checks",
                    providerName: "GitHub",
                    canApproveWorkflows: false,
                    isExpanded: .constant(true),
                    onApproveWorkflows: {},
                    onOpenChecks: { _ in },
                    onFixFailingChecks: {},
                    onViewCheckLog: { _ in },
                    onRerunFailedChecks: {},
                    onRerunAllChecks: {}
                )
                .background(RoundedRectangle(cornerRadius: 16).fill(palette.groupedCard.color))

                Spacer(minLength: 0)
            }
            .padding(16)
            .frame(width: 390, height: 540, alignment: .topLeading)
            .background(palette.screen.color)
            .environment(\.goatPalette, palette)
            .environment(\.colorScheme, scheme)
            .environment(\.locale, Locale(identifier: "ko"))

            try renderPNG(
                canvas,
                size: CGSize(width: 390, height: 540),
                scheme: scheme,
                to: directory.appendingPathComponent("headless-ios-parity-sweep-\(suffix).png")
            )
        }
    }

    private func renderPNG<V: View>(_ view: V, size: CGSize, scheme: ColorScheme, to url: URL) throws {
        #if canImport(AppKit)
        let hosting = NSHostingView(rootView: view)
        hosting.frame = CGRect(origin: .zero, size: size)
        hosting.appearance = NSAppearance(named: scheme == .dark ? .darkAqua : .aqua)
        let window = NSWindow(
            contentRect: CGRect(origin: .zero, size: size),
            styleMask: [.borderless],
            backing: .buffered,
            defer: false
        )
        window.appearance = hosting.appearance
        window.contentView = hosting
        hosting.layoutSubtreeIfNeeded()
        RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.15))
        hosting.layoutSubtreeIfNeeded()
        let width = Int(size.width * 2)
        let height = Int(size.height * 2)
        let rep = try XCTUnwrap(
            NSBitmapImageRep(
                bitmapDataPlanes: nil,
                pixelsWide: width,
                pixelsHigh: height,
                bitsPerSample: 8,
                samplesPerPixel: 4,
                hasAlpha: true,
                isPlanar: false,
                colorSpaceName: .deviceRGB,
                bytesPerRow: 0,
                bitsPerPixel: 0
            )
        )
        rep.size = size
        hosting.cacheDisplay(in: hosting.bounds, to: rep)
        let data = try XCTUnwrap(rep.representation(using: .png, properties: [:]))
        try data.write(to: url)
        window.orderOut(nil)
        #else
        let renderer = ImageRenderer(content: view)
        renderer.scale = 2
        let image = try XCTUnwrap(renderer.cgImage, "ImageRenderer produced no image for \(url.lastPathComponent)")
        let destination = try XCTUnwrap(
            CGImageDestinationCreateWithURL(url as CFURL, UTType.png.identifier as CFString, 1, nil)
        )
        CGImageDestinationAddImage(destination, image, nil)
        XCTAssertTrue(CGImageDestinationFinalize(destination), "PNG write failed: \(url.lastPathComponent)")
        #endif
    }
}
