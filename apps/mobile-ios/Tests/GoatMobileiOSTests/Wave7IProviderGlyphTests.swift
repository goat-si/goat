import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore
#if canImport(AppKit)
import AppKit
#endif

final class Wave7IProviderGlyphTests: XCTestCase {
    func testRetiredProvidersKeepReadableNamesAndGenericGlyphs() {
        for raw in ["cursor", "cursorCloud", "gemini-cli", "geminiCli", "acpRegistry_gemini"] {
            XCTAssertEqual(GoatProviderKind.resolve(raw), .generic, raw)
        }
        XCTAssertEqual(ProviderAccountIdentity.kind(driver: "acpRegistry", instanceID: "acpRegistry_gemini", label: "Gemini CLI"), .generic)
        XCTAssertEqual(ProviderAccountIdentity.kind(driver: nil, instanceID: "cursor", label: "Claude"), .generic)
        XCTAssertEqual(ProviderAccountIdentity.driverName("cursor"), "Cursor")
        XCTAssertEqual(ProviderAccountIdentity.driverName("gemini-cli"), "Gemini CLI")
        XCTAssertEqual(SettingsProviderAccountsSelection.displayName(driver: "acpRegistry", instanceID: "acpRegistry_gemini", displayName: nil, modelRoute: nil), "Gemini CLI")
    }

    func testEveryCoreProviderIDAndAliasResolvesToCanonicalKind() {
        let cases: [(String, GoatProviderKind)] = [
            ("codex", .codex),
            ("openai", .codex),
            ("OpenAI", .codex),
            ("OpenAI Codex", .codex),
            ("chatgpt", .codex),
            ("gpt", .codex),
            ("claude", .claude),
            ("claudeAgent", .claude),
            ("claudeCloud", .claude),
            ("claude-code", .claude),
            ("anthropic", .claude),
            ("Anthropic", .claude),
            ("grok", .grok),
            ("xai", .grok),
            ("xAI", .grok),
            ("x.ai", .grok),
            ("grok-build", .grok),
            ("antigravity", .antigravity),
            ("Antigravity", .antigravity),
            ("agy", .antigravity),
            ("gemini", .gemini),
            ("Gemini", .gemini),
            ("Google", .gemini),
            ("opencode", .opencode),
            ("OpenCode", .opencode),
            ("open-code", .opencode),
            ("pi", .pi),
            ("Pi", .pi),
            ("pi-acp", .pi),
            ("muse", .muse),
            ("Muse Code", .muse),
            ("fx", .fx),
            ("acp", .acp),
            ("acpRegistry", .acp),
            ("ACP Registry", .acp),
            ("omo", .omo),
            ("mhc", .mhc),
            ("devin", .devin),
            ("devinCloud", .devin),
        ]

        for (raw, expected) in cases {
            let resolved = GoatProviderKind.resolve(raw)
            XCTAssertEqual(resolved, expected, "Expected '\(raw)' to resolve to \(expected), got \(resolved)")
            XCTAssertNotEqual(resolved, .generic, "Known provider '\(raw)' must not fall back to generic")
        }
    }

    func testRemoteNumberedProviderAccountsResolveWithoutCatalogEntry() {
        let cases: [(String, GoatProviderKind)] = [
            ("antigravity-2", .antigravity),
            ("antigravity-3", .antigravity),
            ("antigravity_3", .antigravity),
            ("antigravity3", .antigravity),
            ("codex-2", .codex),
            ("codex2", .codex),
            ("claude-2", .claude),
            ("claudeAgent-2", .claude),
            ("claudeCloud-2", .claude),
            ("devinCloud-2", .devin),
            ("acpRegistry-2", .acp),
            ("grok-2", .grok),
            ("opencode-2", .opencode),
            ("aside-2", .aside),
            ("pi-2", .pi),
            ("muse-2", .muse),
            ("fx-2", .fx),
            ("omo-2", .omo),
            ("mhc-2", .mhc),
        ]
        for (raw, expected) in cases {
            XCTAssertEqual(GoatProviderKind.resolve(raw), expected, "Expected '\(raw)' to resolve to \(expected)")
        }
        for retired in ["cursor-2", "cursor2", "gemini-cli-2", "geminiCli2"] {
            XCTAssertEqual(GoatProviderKind.resolve(retired), .generic, "Retired '\(retired)' must remain .generic")
        }
        XCTAssertEqual(ProviderAccountIdentity.kind(driver: "acpRegistry", instanceID: "acpRegistry_gemini-2", label: "Gemini CLI 2"), .generic)
        XCTAssertEqual(ProviderAccountIdentity.kind(driver: nil, instanceID: "cursor-2", label: "Claude"), .generic)
    }

    func testUnknownOrEmptyProviderIDsFallBackGracefullyToGenericVector() {
        for raw in [nil, "", "   ", "unknown-vendor-xyz", "custom/local-model"] {
            let resolved = GoatProviderKind.resolve(raw)
            XCTAssertEqual(resolved, .generic, "Expected '\(raw ?? "<nil>")' to resolve to .generic")
            let shape = GoatProviderGlyphShape(provider: resolved)
            let rect = CGRect(x: 0, y: 0, width: 16, height: 16)
            let path = shape.path(in: rect)
            XCTAssertFalse(path.isEmpty, "Generic fallback vector must still produce a non-empty bounded Path")
            let bounds = path.boundingRect
            XCTAssertGreaterThan(bounds.width, 0)
            XCTAssertGreaterThan(bounds.height, 0)
            XCTAssertLessThanOrEqual(bounds.maxX, rect.maxX + 0.5)
            XCTAssertLessThanOrEqual(bounds.maxY, rect.maxY + 0.5)
            XCTAssertGreaterThanOrEqual(bounds.minX, rect.minX - 0.5)
            XCTAssertGreaterThanOrEqual(bounds.minY, rect.minY - 0.5)
        }
    }

    func testEveryProviderGlyphProducesNonEmptyBoundedVectorPathAcrossSizes() {
        let sizes: [CGFloat] = [14, 16, 18, 20, 24]
        for provider in GoatProviderKind.allCases {
            let vector = provider.vectorAsset
            XCTAssertFalse(vector.layers.isEmpty, "Provider \(provider) must define at least one vector layer")
            XCTAssertGreaterThan(vector.viewBox.width, 0, "Provider \(provider) viewBox width must be positive")
            XCTAssertGreaterThan(vector.viewBox.height, 0, "Provider \(provider) viewBox height must be positive")
            XCTAssertTrue(vector.parseIssues.isEmpty, "Provider \(provider) had SVG parse issues: \(vector.parseIssues)")

            for size in sizes {
                let rect = CGRect(x: 0, y: 0, width: size, height: size)
                let combined = GoatProviderGlyphShape(provider: provider).path(in: rect)
                XCTAssertFalse(combined.isEmpty, "Provider \(provider) path must be non-empty at \(size)pt")

                let bounds = combined.boundingRect
                XCTAssertTrue(bounds.origin.x.isFinite && bounds.origin.y.isFinite)
                XCTAssertTrue(bounds.size.width.isFinite && bounds.size.height.isFinite)
                XCTAssertGreaterThan(bounds.width, size * 0.25, "Provider \(provider) unexpectedly tiny width at \(size)pt")
                XCTAssertGreaterThan(bounds.height, size * 0.25, "Provider \(provider) unexpectedly tiny height at \(size)pt")
                // Allow a small margin for cubic control handles slightly outside nominal viewBox (e.g. Antigravity arch).
                XCTAssertGreaterThanOrEqual(bounds.minX, -size * 0.15, "Provider \(provider) minX out of bounds at \(size)pt")
                XCTAssertGreaterThanOrEqual(bounds.minY, -size * 0.15, "Provider \(provider) minY out of bounds at \(size)pt")
                XCTAssertLessThanOrEqual(bounds.maxX, size * 1.15, "Provider \(provider) maxX out of bounds at \(size)pt")
                XCTAssertLessThanOrEqual(bounds.maxY, size * 1.15, "Provider \(provider) maxY out of bounds at \(size)pt")
            }
        }
    }

    func testEveryChannelIDResolvesAndProducesNonEmptyBoundedVectorPath() {
        let channelCases: [(String, GoatChannelKind)] = [
            ("slack", .slack),
            ("Slack", .slack),
            ("discord", .discord),
            ("Discord", .discord),
            ("telegram", .telegram),
            ("Telegram", .telegram),
        ]

        for (raw, expected) in channelCases {
            XCTAssertEqual(GoatChannelKind.resolve(raw), expected)
        }
        XCTAssertNil(GoatChannelKind.resolve("unknown-channel"))
        XCTAssertNil(GoatChannelKind.resolve(""))

        let sizes: [CGFloat] = [14, 16, 18, 20, 24]
        for channel in GoatChannelKind.allCases {
            let vector = channel.vectorAsset
            XCTAssertFalse(vector.layers.isEmpty, "Channel \(channel) must define at least one vector layer")
            XCTAssertTrue(vector.parseIssues.isEmpty, "Channel \(channel) had SVG parse issues: \(vector.parseIssues)")

            for size in sizes {
                let rect = CGRect(x: 0, y: 0, width: size, height: size)
                let path = GoatChannelGlyphShape(channel: channel).path(in: rect)
                XCTAssertFalse(path.isEmpty, "Channel \(channel) path must be non-empty at \(size)pt")
                let bounds = path.boundingRect
                XCTAssertGreaterThan(bounds.width, size * 0.5, "Channel \(channel) width too small at \(size)pt")
                XCTAssertGreaterThan(bounds.height, size * 0.5, "Channel \(channel) height too small at \(size)pt")
                XCTAssertGreaterThanOrEqual(bounds.minX, -0.5)
                XCTAssertGreaterThanOrEqual(bounds.minY, -0.5)
                XCTAssertLessThanOrEqual(bounds.maxX, size + 0.5)
                XCTAssertLessThanOrEqual(bounds.maxY, size + 0.5)
            }
        }
    }

    func testZeroRectDoesNotCrashAndReturnsEmptyPath() {
        let zero = CGRect.zero
        for provider in GoatProviderKind.allCases {
            XCTAssertTrue(GoatProviderGlyphShape(provider: provider).path(in: zero).isEmpty)
        }
        for channel in GoatChannelKind.allCases {
            XCTAssertTrue(GoatChannelGlyphShape(channel: channel).path(in: zero).isEmpty)
        }
    }

    func testSVGPathParserHandlesCompactArcFlagsSmoothCubicsAndImplicitRepeats() {
        // Mirrors Devin compact arc flag syntax (`00.592`), Discord negative-after-flag (`0-.079.037`), and Slack `s`/`S`.
        let parsed = GoatSVGPathParser.parse(
            "M2 12a5 5 0 1110 0 5 5 0 01-10 0Zm10 0a.589.589 0 00.592 0s.5.5 1 0Z"
        )
        XCTAssertTrue(parsed.issues.isEmpty, "Unexpected SVG parser issues: \(parsed.issues)")
        XCTAssertFalse(parsed.commands.isEmpty)
        let path = parsed.makePath(viewBox: CGRect(x: 0, y: 0, width: 24, height: 24), in: CGRect(x: 0, y: 0, width: 24, height: 24))
        XCTAssertFalse(path.isEmpty)
    }

    @MainActor
    func testProviderAndChannelViewsConstructCleanlyInMonochromeAndBrandModes() {
        let providerMono = GoatProviderGlyph(provider: "codex", size: 16)
        XCTAssertEqual(providerMono.kind, .codex)
        XCTAssertEqual(providerMono.renderingMode, .monochrome)
        XCTAssertTrue(providerMono.isDecorative)

        let providerBrand = GoatProviderGlyph(provider: "claudeAgent", size: 20, renderingMode: .brand, decorative: false)
        XCTAssertEqual(providerBrand.kind, .claude)
        XCTAssertEqual(providerBrand.renderingMode, .brand)
        XCTAssertFalse(providerBrand.isDecorative)
        XCTAssertEqual(providerBrand.resolvedAccessibilityLabel, "Claude")

        let channelMono = GoatChannelGlyph(channel: .telegram, size: 16)
        XCTAssertEqual(channelMono.renderingMode, .monochrome)
        XCTAssertTrue(channelMono.isDecorative)
        XCTAssertEqual(channelMono.resolvedAccessibilityLabel, "Telegram")

        let mark = ComposerProviderMark(providerLabel: "Anthropic", size: 15)
        XCTAssertEqual(mark.resolvedProvider, .claude)
    }

    func testAliasResolutionAvoidsSubstringFalsePositivesAndPrioritizesVendorOverAcp() {
        XCTAssertEqual(GoatProviderKind.resolve("api"), .generic)
        XCTAssertEqual(GoatProviderKind.resolve("prefix"), .generic)
        XCTAssertEqual(GoatProviderKind.resolve("OpenAI (Work)"), .codex)
        XCTAssertEqual(GoatProviderKind.resolve("ACP / Claude"), .claude)
        XCTAssertEqual(GoatProviderKind.resolve("ACP Custom Agent"), .acp)
    }

    func testSVGPathParserTerminatesCleanlyOnMalformedInputs() {
        let malformed = [
            "M ?",
            "M 0 0 L 10",
            "M 0 0 H",
            "M 0 0 V",
            "M 0 0 C 1 2 3",
            "M 0 0 S 1 2",
            "M 0 0 Q 1 2",
            "M 0 0 T 1",
            "M 0 0 A 5 5 0 2 0 10 10",
            "M 1e999 0",
            "X 1 2",
            "123 456",
        ]
        for input in malformed {
            let parsed = GoatSVGPathParser.parse(input)
            XCTAssertFalse(parsed.issues.isEmpty, "Malformed SVG '\(input)' should record a parse issue")
        }

        // Small-radius quarter arc must convert to a cubic Bezier rather than collapsing to a line.
        let tinyArc = GoatSVGPathParser.parse("M0 0 A0.001 0.001 0 0 1 0.001 0.001")
        XCTAssertTrue(tinyArc.issues.isEmpty)
        XCTAssertTrue(tinyArc.commands.contains { cmd in
            if case .cubic = cmd { return true }
            return false
        }, "Valid 0.001-radius quarter arc must emit a cubic curve, not collapse to a straight line")
    }

    @MainActor
    func testOptInRenderGlyphContactSheetForVisualInspection() throws {
        guard let outputPath = ProcessInfo.processInfo.environment["GOAT_WAVE7I_PREVIEW_PATH"], !outputPath.isEmpty else {
            return
        }
        #if canImport(AppKit)
        let contactSheet = HStack(alignment: .top, spacing: 24) {
            glyphColumn(title: "Light (Mono / Brand)", palette: .light, scheme: .light)
            glyphColumn(title: "Dark (Mono / Brand)", palette: .dark, scheme: .dark)
        }
        .padding(20)
        .background(GoatColorPalette.light.border.color)

        let renderer = ImageRenderer(content: contactSheet)
        renderer.scale = 2.0
        guard let cgImage = renderer.cgImage else {
            XCTFail("ImageRenderer failed to produce CGImage")
            return
        }
        let rep = NSBitmapImageRep(cgImage: cgImage)
        guard let png = rep.representation(using: .png, properties: [:]) else {
            XCTFail("Failed to encode PNG")
            return
        }
        let url = URL(fileURLWithPath: outputPath)
        try FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
        try png.write(to: url)
        #endif
    }

    @MainActor
    private func glyphColumn(title: String, palette: GoatColorPalette, scheme: ColorScheme) -> some View {
        VStack(alignment: .leading, spacing: 10) {
            Text(title)
                .font(.system(size: 13, weight: .semibold))
                .foregroundStyle(palette.foreground.color)

            ForEach(GoatProviderKind.allCases, id: \.self) { provider in
                HStack(spacing: 12) {
                    GoatProviderGlyph(kind: provider, size: 14, renderingMode: .monochrome)
                        .foregroundStyle(palette.icon.color)
                    GoatProviderGlyph(kind: provider, size: 18, renderingMode: .monochrome)
                        .foregroundStyle(palette.icon.color)
                    GoatProviderGlyph(kind: provider, size: 24, renderingMode: .brand)
                    Text(provider.displayName)
                        .font(.system(size: 13, weight: .medium))
                        .foregroundStyle(palette.foreground.color)
                    Spacer()
                }
            }

            Divider().overlay(palette.border.color)

            ForEach(GoatChannelKind.allCases, id: \.self) { channel in
                HStack(spacing: 12) {
                    GoatChannelGlyph(channel: channel, size: 14, renderingMode: .monochrome)
                        .foregroundStyle(palette.icon.color)
                    GoatChannelGlyph(channel: channel, size: 18, renderingMode: .monochrome)
                        .foregroundStyle(palette.icon.color)
                    GoatChannelGlyph(channel: channel, size: 24, renderingMode: .brand)
                    Text(channel.displayName)
                        .font(.system(size: 13, weight: .medium))
                        .foregroundStyle(palette.foreground.color)
                    Spacer()
                }
            }

            Divider().overlay(palette.border.color)

            ComposerRailPhraseView(
                phrase: ComposerRailPhrase(
                    config: ComposerConfiguration(
                        modelID: "claude-opus-4-6",
                        modelLabel: "Claude Opus 4.6",
                        effort: .high,
                        optionSelections: [ProviderOptionSelection(id: "fastMode", value: .bool(true))]
                    ),
                    descriptors: [.boolean(id: "fastMode", label: "Fast Mode", currentValue: false)],
                    supportsEffort: true,
                    providerLabel: "Anthropic"
                ),
                isExpanded: true
            )
            ComposerRailPhraseView(
                phrase: ComposerRailPhrase(
                    config: ComposerConfiguration(modelID: "gpt-6-3-astra", modelLabel: "GPT-6.3 Astra", effort: .medium),
                    supportsEffort: true,
                    providerLabel: "OpenAI"
                ),
                isExpanded: true
            )
        }
        .padding(16)
        .frame(width: 260)
        .background(palette.card.color)
        .clipShape(RoundedRectangle(cornerRadius: 14, style: .continuous))
        .environment(\.goatPalette, palette)
        .environment(\.colorScheme, scheme)
    }
}
