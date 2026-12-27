import CoreGraphics
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore
#if canImport(UIKit)
import UIKit
#elseif canImport(AppKit)
import AppKit
#endif

@MainActor
final class Build18InlineLinkFileIconsTests: XCTestCase {
    override func setUp() async throws {
        try await super.setUp()
        ThreadMarkdownProseGroupBuilder.resetCacheForTesting()
        ThreadInlineMarkdownRenderer.resetAttributedCacheForTesting()
        ThreadMarkdownLinkIcons.resetCacheForTesting()
    }

    // MARK: - 1. All 63 Bundled PNG Resources Load Cleanly

    func testAll63LinkAndFileIconsLoadFromBundle() throws {
        XCTAssertEqual(ThreadMarkdownSourceControlIconKind.allCases.count, 7)
        XCTAssertEqual(ThreadMarkdownFileIconKind.allCases.count, 56)

        for kind in ThreadMarkdownSourceControlIconKind.allCases {
            let url = ThreadMarkdownLinkIcons.resourceURL(
                subdirectory: ThreadMarkdownLinkIcons.linkIconsSubdirectory,
                resourceName: kind.resourceName
            )
            XCTAssertNotNil(url, "Missing bundled link icon: \(kind.resourceName).png")
            let image = ThreadMarkdownLinkIcons.platformImage(
                for: ThreadMarkdownSourceControlLinkIcon(kind: kind),
                tintHex: GoatColorPalette.light.focus,
                pointSize: 14
            )
            XCTAssertNotNil(image, "Failed to decode link icon: \(kind.resourceName).png")
        }

        for kind in ThreadMarkdownFileIconKind.allCases {
            let url = ThreadMarkdownLinkIcons.resourceURL(
                subdirectory: ThreadMarkdownLinkIcons.fileIconsSubdirectory,
                resourceName: kind.resourceName
            )
            XCTAssertNotNil(url, "Missing bundled file icon: \(kind.resourceName).png")
            let image = ThreadMarkdownLinkIcons.platformImage(for: kind, pointSize: 14)
            XCTAssertNotNil(image, "Failed to decode file icon: \(kind.resourceName).png")
        }
    }

    // MARK: - 2. Source-Control Host Resolution & Tinting Rules (RN 1:1)

    func testSourceControlHostResolutionAndTintingRules() {
        let expectedMatches: [(host: String, kind: ThreadMarkdownSourceControlIconKind, tints: Bool)] = [
            ("github.com", .github, true),
            ("GIST.GITHUB.COM", .github, true),
            ("raw.github.com", .github, true),
            ("gitlab.com", .gitlab, false),
            ("about.gitlab.com", .gitlab, false),
            ("bitbucket.org", .bitbucket, false),
            ("api.bitbucket.org", .bitbucket, false),
            ("git.cafe", .gitcafe, false),
            ("sub.git.cafe", .gitcafe, false),
            ("codeberg.org", .forgejo, false),
            ("forgejo.org", .forgejo, false),
            ("git.forgejo.example.com", .forgejo, false),
            ("gitea.internal.org", .forgejo, false),
            ("dev.azure.com", .azureDevOps, false),
            ("ssh.dev.azure.com", .azureDevOps, false),
            ("contoso.visualstudio.com", .azureDevOps, false),
            ("origin.cursor.com", .cursorOrigin, true),
            ("cursor.com", .cursorOrigin, true),
            ("docs.cursor.com", .cursorOrigin, true),
        ]

        for item in expectedMatches {
            let resolved = ThreadMarkdownLinkIcons.resolveLinkIcon(forHost: item.host)
            XCTAssertEqual(resolved?.kind, item.kind, "host: \(item.host)")
            XCTAssertEqual(resolved?.tints, item.tints, "tints for host: \(item.host)")
        }

        let nonMatches = [
            "example.com",
            "goat.si",
            "evilgithub.com",
            "notgitlab.com",
            "mybitbucket.org",
            "visualstudio.com",
            "apple.com",
            "",
        ]
        for host in nonMatches {
            XCTAssertNil(ThreadMarkdownLinkIcons.resolveLinkIcon(forHost: host), "Should not match \(host)")
        }
    }

    // MARK: - 3. File Icon Resolution (RN 1:1)

    func testFileIconResolutionMatchesRN() {
        let cases: [(path: String, expected: ThreadMarkdownFileIconKind)] = [
            ("Sources/App/Foo.swift", .swift),
            ("apps/mobile/src/bar.ts:10", .typescript),
            ("tsconfig.app.json", .typescript),
            ("crates/goat2-host/src/main.rs", .rust),
            ("AGENTS.md", .agents),
            ("CLAUDE.md", .claude),
            ("Dockerfile", .docker),
            ("Dockerfile:8", .docker),
            ("docker-compose.yml", .docker),
            ("package.json", .npm),
            ("pnpm-lock.yaml", .pnpm),
            (".gitignore", .git),
            ("src/App.tsx", .react),
            ("docs/Guide.mdx.tsx", .markdown),
            ("config/.env.local", .text),
            ("scripts/build.cjs", .javascript),
            ("media/demo.mp4", .video),
            ("media/Recording.MOV", .video),
            ("assets/shot.png", .image),
            ("foo.kt:42", .default),
            ("unknown/archive.customext", .default),
            ("src/", .default),
        ]

        for item in cases {
            XCTAssertEqual(
                ThreadMarkdownLinkIcons.resolveFileIcon(for: item.path),
                item.expected,
                "path: \(item.path)"
            )
        }
    }

    // MARK: - 4. Prose Attributed Builder: GitHub/Forge Icons (Light & Dark)

    func testGitHubPRAndIssueLinksProduceTintedInlineAttachmentInLightAndDark() throws {
        let markdown = "Check [PR #6962](https://github.com/goat-si/goat/pull/6962) and https://github.com/goat-si/goat/issues/42."
        let entries = ThreadMarkdownProseGroupBuilder.group(blocks: MarkdownBlockParser.parse(markdown))
            .compactMap { segment -> [ThreadMarkdownProseEntry]? in
                if case .proseGroup(_, let items) = segment { return items }
                return nil
            }
            .flatMap { $0 }

        let lightBuilt = ThreadMarkdownProseGroupBuilder.buildProseResult(
            entries: entries,
            rustDoc: nil,
            palette: .light,
            isMutedProse: false,
            insideBorderedSurface: false
        )
        let darkBuilt = ThreadMarkdownProseGroupBuilder.buildProseResult(
            entries: entries,
            rustDoc: nil,
            palette: .dark,
            isMutedProse: false,
            insideBorderedSurface: false
        )

        let lightAttachments = extractAttachments(from: lightBuilt.attributedString)
        let darkAttachments = extractAttachments(from: darkBuilt.attributedString)

        XCTAssertEqual(lightAttachments.count, 2, "Both GitHub PR and Issue links must prepend an inline attachment")
        XCTAssertEqual(darkAttachments.count, 2, "Dark mode must also attach GitHub icons")
        guard lightAttachments.count == 2, darkAttachments.count == 2 else { return }

        XCTAssertEqual(lightAttachments[0].link?.absoluteString, "https://github.com/goat-si/goat/pull/6962")
        XCTAssertEqual(lightAttachments[1].link?.absoluteString, "https://github.com/goat-si/goat/issues/42")

        // Verify monochrome GitHub octocat actually tints to palette.focus (light #115EA6 vs dark #339CFF — never black-on-black!)
        let lightSample = try XCTUnwrap(dominantOpaqueRGB(of: try XCTUnwrap(lightAttachments[0].image)))
        let darkSample = try XCTUnwrap(dominantOpaqueRGB(of: try XCTUnwrap(darkAttachments[0].image)))

        XCTAssertEqual(Int(lightSample.r), Int(GoatColorPalette.light.focus.red), accuracy: 8)
        XCTAssertEqual(Int(lightSample.g), Int(GoatColorPalette.light.focus.green), accuracy: 8)
        XCTAssertEqual(Int(lightSample.b), Int(GoatColorPalette.light.focus.blue), accuracy: 8)

        XCTAssertEqual(Int(darkSample.r), Int(GoatColorPalette.dark.focus.red), accuracy: 8)
        XCTAssertEqual(Int(darkSample.g), Int(GoatColorPalette.dark.focus.green), accuracy: 8)
        XCTAssertEqual(Int(darkSample.b), Int(GoatColorPalette.dark.focus.blue), accuracy: 8)
        XCTAssertGreaterThan(Int(darkSample.b), 200, "Dark mode GitHub icon must be bright & visible, never black-on-black")
    }

    func testBrandedForgeLinksPreserveOriginalColorsAcrossLightAndDark() throws {
        let markdown = """
        [GL](https://gitlab.com/org/repo/-/merge_requests/1) \
        [BB](https://bitbucket.org/org/repo/pull-requests/2) \
        [GC](https://git.cafe/org/repo/pull/3) \
        [FJ](https://codeberg.org/org/repo/pulls/4) \
        [AZ](https://dev.azure.com/org/proj/_git/repo/pullrequest/5)
        """
        let entries = proseEntries(for: markdown)
        let lightBuilt = ThreadMarkdownProseGroupBuilder.buildProseResult(
            entries: entries, rustDoc: nil, palette: .light, isMutedProse: false, insideBorderedSurface: false
        )
        let darkBuilt = ThreadMarkdownProseGroupBuilder.buildProseResult(
            entries: entries, rustDoc: nil, palette: .dark, isMutedProse: false, insideBorderedSurface: false
        )

        let lightAttachments = extractAttachments(from: lightBuilt.attributedString)
        let darkAttachments = extractAttachments(from: darkBuilt.attributedString)
        XCTAssertEqual(lightAttachments.count, 5, "All 5 branded forge links must emit inline attachments")
        XCTAssertEqual(darkAttachments.count, 5)
        guard lightAttachments.count == 5, darkAttachments.count == 5 else { return }

        // Branded icons (tints == false) keep identical original RGB in Light & Dark mode
        for index in 0..<5 {
            let lightRGB = try XCTUnwrap(dominantOpaqueRGB(of: try XCTUnwrap(lightAttachments[index].image)))
            let darkRGB = try XCTUnwrap(dominantOpaqueRGB(of: try XCTUnwrap(darkAttachments[index].image)))
            XCTAssertEqual(lightRGB.r, darkRGB.r, "Branded forge icon \(index) must not be re-tinted")
            XCTAssertEqual(lightRGB.g, darkRGB.g, "Branded forge icon \(index) must not be re-tinted")
            XCTAssertEqual(lightRGB.b, darkRGB.b, "Branded forge icon \(index) must not be re-tinted")
        }
    }

    // MARK: - 5. File Links Produce Inline Pierre Icon Chips & Preserve Menus

    func testFileLinksProduceInlineFileIconAttachmentsAndPreserveLinkMenus() throws {
        let markdown = """
        Inspect [foo.swift](file:///repo/Sources/foo.swift#L10), \
        [bar.ts](apps/mobile/src/bar.ts:10), \
        [main.rs](crates/host/src/main.rs), \
        [AGENTS.md](AGENTS.md), \
        [Dockerfile](Dockerfile), \
        and [foo.kt](foo.kt:42).
        """
        let entries = proseEntries(for: markdown)
        let built = ThreadMarkdownProseGroupBuilder.buildProseResult(
            entries: entries,
            rustDoc: nil,
            palette: .dark,
            isMutedProse: false,
            insideBorderedSurface: false,
            workspaceRoot: "/repo",
            canOpenFeedFile: true,
            canOpenFeedMedia: false
        )

        let attachments = extractAttachments(from: built.attributedString)
        XCTAssertEqual(attachments.count, 6, "All 6 file links must prepend inline pierre_* icon attachments")
        guard attachments.count == 6 else { return }

        let expectedHrefs = [
            "file:///repo/Sources/foo.swift#L10",
            "apps/mobile/src/bar.ts:10",
            "crates/host/src/main.rs",
            "AGENTS.md",
            "Dockerfile",
            "foo.kt:42",
        ]
        for (index, href) in expectedHrefs.enumerated() {
            XCTAssertNotNil(attachments[index].image, "Attachment \(index) (\(href)) must have an image")
            XCTAssertEqual(attachments[index].link?.absoluteString, href)
            let lookupKey = ThreadFeedLinkMenu.lookupKey(href)
            XCTAssertNotNil(built.menusByKey[lookupKey], "Long-press menu must be preserved for \(href)")
        }

        // Verify file chip text has no underline and carries link attribute
        let text = built.attributedString.string
        let swiftRange = try XCTUnwrap(text.range(of: "foo.swift"))
        let swiftLoc = NSRange(swiftRange, in: text).location
        XCTAssertEqual(
            (built.attributedString.attribute(.link, at: swiftLoc, effectiveRange: nil) as? URL)?.absoluteString,
            "file:///repo/Sources/foo.swift#L10"
        )
        XCTAssertNil(
            built.attributedString.attribute(.underlineStyle, at: swiftLoc, effectiveRange: nil),
            "RN-parity file chip links use chip styling without underline"
        )

        // Verify WCAG contrast >= 5:1 for file chip ink in both Light & Dark
        let lightContrast = ThreadMarkdownLinkIcons.fileChipHexColor(for: .light)
            .contrastRatio(against: GoatColorPalette.light.groupedCard)
        let darkContrast = ThreadMarkdownLinkIcons.fileChipHexColor(for: .dark)
            .contrastRatio(against: GoatColorPalette.dark.groupedCard)
        XCTAssertGreaterThanOrEqual(lightContrast, 5.0)
        XCTAssertGreaterThanOrEqual(darkContrast, 5.0)
    }

    // MARK: - 6. Non-Source-Control External Links & Thread Reference Chips

    func testPlainExternalLinksHaveNoIconAndThreadChipsRemainIntact() throws {
        let markdown = "Visit [Example](https://example.com/docs) and open [Release Thread](goat-thread://v1/thr_12345)."
        let entries = proseEntries(for: markdown)
        let built = ThreadMarkdownProseGroupBuilder.buildProseResult(
            entries: entries,
            rustDoc: nil,
            palette: .light,
            isMutedProse: false,
            insideBorderedSurface: false
        )

        let attachments = extractAttachments(from: built.attributedString)
        // Only the goat-thread:// reference may carry an attachment; https://example.com must NOT!
        XCTAssertFalse(
            attachments.contains { $0.link?.host == "example.com" },
            "Non-source-control external links must never get a bogus icon"
        )

        let text = built.attributedString.string
        let exampleLoc = NSRange(try XCTUnwrap(text.range(of: "Example")), in: text).location
        XCTAssertEqual(
            (built.attributedString.attribute(.link, at: exampleLoc, effectiveRange: nil) as? URL)?.absoluteString,
            "https://example.com/docs"
        )
        XCTAssertEqual(
            built.attributedString.attribute(.underlineStyle, at: exampleLoc, effectiveRange: nil) as? Int,
            NSUnderlineStyle.single.rawValue
        )

        let threadLoc = NSRange(try XCTUnwrap(text.range(of: "Release Thread")), in: text).location
        XCTAssertEqual(
            (built.attributedString.attribute(.link, at: threadLoc, effectiveRange: nil) as? URL)?.absoluteString,
            "goat-thread://v1/thr_12345"
        )
        XCTAssertNil(built.attributedString.attribute(.underlineStyle, at: threadLoc, effectiveRange: nil))
        XCTAssertNotNil(built.menusByKey["goat-thread://v1/thr_12345"])
    }

    // MARK: - 7. 120Hz Memory Cache Proof

    func testIconCacheServesRepeatedScrollLookupsWithoutRedecodingFromDisk() {
        ThreadMarkdownLinkIcons.resetCacheForTesting()
        let github = ThreadMarkdownSourceControlLinkIcon(kind: .github)

        for _ in 0..<25 {
            let img = ThreadMarkdownLinkIcons.platformImage(
                for: github,
                tintHex: GoatColorPalette.dark.focus,
                pointSize: 14
            )
            XCTAssertNotNil(img)
        }
        let stats = ThreadMarkdownLinkIcons.cacheStats()
        XCTAssertEqual(stats.rawCount, 1)
        XCTAssertEqual(stats.renderedCount, 1)
        XCTAssertEqual(stats.misses, 1)
        XCTAssertEqual(stats.hits, 24)

        ThreadMarkdownLinkIcons.trimMemory()
        let afterTrim = ThreadMarkdownLinkIcons.cacheStats()
        XCTAssertEqual(afterTrim.rawCount, 0)
        XCTAssertEqual(afterTrim.renderedCount, 0)
    }

    // MARK: - 8. Headless Light & Dark Render Verification

    func testHeadlessLightAndDarkRenderProducesVisibleDistinctBitmaps() throws {
        let markdown = "Merged [PR #6962](https://github.com/goat-si/goat/pull/6962) touching [App.swift](Sources/App.swift:12) and [AGENTS.md](AGENTS.md)."

        let lightView = ThreadMarkdownRendererView(markdown: markdown)
            .environment(\.goatPalette, .light)
            .environment(\.threadFeedStaticRendering, true)
            .environment(\.goatOpenFeedFile, { _, _ in })
            .frame(width: 340, alignment: .leading)
            .padding(12)
            .background(GoatColorPalette.light.screen.color)

        let darkView = ThreadMarkdownRendererView(markdown: markdown)
            .environment(\.goatPalette, .dark)
            .environment(\.threadFeedStaticRendering, true)
            .environment(\.goatOpenFeedFile, { _, _ in })
            .frame(width: 340, alignment: .leading)
            .padding(12)
            .background(GoatColorPalette.dark.screen.color)

        let lightRenderer = ImageRenderer(content: lightView)
        lightRenderer.scale = 2.0
        let darkRenderer = ImageRenderer(content: darkView)
        darkRenderer.scale = 2.0

        let lightCG = try XCTUnwrap(lightRenderer.cgImage, "Light mode headless render must produce CGImage")
        let darkCG = try XCTUnwrap(darkRenderer.cgImage, "Dark mode headless render must produce CGImage")

        XCTAssertGreaterThan(lightCG.width, 200)
        XCTAssertGreaterThan(lightCG.height, 40)
        XCTAssertGreaterThan(darkCG.width, 200)
        XCTAssertGreaterThan(darkCG.height, 40)

        let lightAvg = try XCTUnwrap(averageLuminance(of: lightCG))
        let darkAvg = try XCTUnwrap(averageLuminance(of: darkCG))
        XCTAssertGreaterThan(lightAvg, 0.70, "Light render should have bright porcelain background")
        XCTAssertLessThan(darkAvg, 0.30, "Dark render should have dark obsidian background")
    }

    // MARK: - 9. Edge Cases: Raw file:// Compaction, Protocol-Relative Links, Bold Links, SwiftUI Icon Gate, All 12 Palettes

    func testRawFileLabelCompactionBoldAndProtocolRelativeLinksAndAllThemePalettes() throws {
        // Raw file:// authored label compacts to RN `basename · L<line>`; authored friendly label stays intact
        XCTAssertEqual(
            ThreadMarkdownLinkIcons.fileDisplayLabel(
                authoredLabel: "file:///Users/alex/repo/src/main.ts#L42",
                path: "/Users/alex/repo/src/main.ts",
                line: 42
            ),
            "main.ts · L42"
        )
        XCTAssertEqual(
            ThreadMarkdownLinkIcons.fileDisplayLabel(
                authoredLabel: "main.ts",
                path: "/Users/alex/repo/src/main.ts",
                line: 42
            ),
            "main.ts"
        )

        // Bold GitHub link & protocol-relative GitHub link (via precomputed Rust spans) both emit tinted inline attachments
        let block = MarkdownBlock.paragraph(id: 0, text: "PR #9 and PR #10")
        let rustDoc = RustRichMarkdownParsedDocument(
            blocks: [block],
            tableAlignmentsByBlockID: [:],
            inlineSpansByBlockID: [
                0: [
                    .boldLink(label: "PR #9", urlString: "https://github.com/goat-si/goat/pull/9"),
                    .text(" and "),
                    .link(label: "PR #10", urlString: "//github.com/goat-si/goat/pull/10"),
                ],
            ],
            listItemSpansByBlockID: [:],
            listItemMarkersByBlockID: [:],
            tableCellSpansByBlockID: [:],
            detailsChildBlocksByBlockID: [:],
            blockquoteAlertByBlockID: [:],
            trailingFenceOpen: false
        )
        let built = ThreadMarkdownProseGroupBuilder.buildProseResult(
            entries: [.block(block)],
            rustDoc: rustDoc,
            palette: .dark,
            isMutedProse: false,
            insideBorderedSurface: false
        )
        let attachments = extractAttachments(from: built.attributedString)
        XCTAssertEqual(attachments.count, 2)
        guard attachments.count == 2 else { return }
        XCTAssertEqual(attachments[0].link?.absoluteString, "https://github.com/goat-si/goat/pull/9")
        XCTAssertEqual(attachments[1].link?.absoluteString, "https://github.com/goat-si/goat/pull/10")

        // SwiftUI icon gate triggers only for thread refs, recognized forge links, and live file links
        XCTAssertTrue(
            ThreadMarkdownInlineAttachments.spansRequireInlineSwiftUIIcons(
                [.link(label: "PR", urlString: "https://github.com/goat-si/goat/pull/1")],
                canOpenFeedFile: false,
                canOpenFeedMedia: false
            )
        )
        XCTAssertTrue(
            ThreadMarkdownInlineAttachments.spansRequireInlineSwiftUIIcons(
                [.link(label: "App.swift", urlString: "Sources/App.swift")],
                canOpenFeedFile: true,
                canOpenFeedMedia: false
            )
        )
        XCTAssertFalse(
            ThreadMarkdownInlineAttachments.spansRequireInlineSwiftUIIcons(
                [.link(label: "App.swift", urlString: "Sources/App.swift")],
                canOpenFeedFile: false,
                canOpenFeedMedia: false
            )
        )
        XCTAssertFalse(
            ThreadMarkdownInlineAttachments.spansRequireInlineSwiftUIIcons(
                [.link(label: "Example", urlString: "https://example.com")],
                canOpenFeedFile: true,
                canOpenFeedMedia: true
            )
        )

        // Contrast check across all 6 GOAT themes in both Light & Dark modes (12 palettes)
        for theme in GoatThemePaletteID.allCases {
            for isDark in [false, true] {
                let palette = GoatThemePaletteBridge.palette(for: theme, isDark: isDark)
                let fileInk = ThreadMarkdownLinkIcons.fileChipHexColor(for: palette)
                XCTAssertGreaterThanOrEqual(
                    fileInk.contrastRatio(against: palette.groupedCard),
                    4.5,
                    "File chip ink must meet WCAG AA in \(theme.rawValue) isDark=\(isDark)"
                )
            }
        }
    }

    // MARK: - Helpers

    private struct ExtractedAttachment {
        let image: ThreadMarkdownPlatformImage?
        let link: URL?
        let bounds: CGRect
    }

    private func proseEntries(for markdown: String) -> [ThreadMarkdownProseEntry] {
        ThreadMarkdownProseGroupBuilder.group(blocks: MarkdownBlockParser.parse(markdown))
            .compactMap { segment -> [ThreadMarkdownProseEntry]? in
                if case .proseGroup(_, let items) = segment { return items }
                return nil
            }
            .flatMap { $0 }
    }

    private func extractAttachments(from attributed: NSAttributedString) -> [ExtractedAttachment] {
        var found: [ExtractedAttachment] = []
        attributed.enumerateAttribute(
            .attachment,
            in: NSRange(location: 0, length: attributed.length),
            options: []
        ) { value, range, _ in
            guard let attachment = value as? NSTextAttachment else { return }
            XCTAssertNil(attributed.attribute(.link, at: range.location, effectiveRange: nil), "UIKit cannot lift a link with an icon in it")
            found.append(ExtractedAttachment(image: attachment.image, link: (attachment as? LinkIconTextAttachment)?.linkURL, bounds: attachment.bounds))
        }
        return found
    }

    private func cgImage(from image: ThreadMarkdownPlatformImage) -> CGImage? {
        #if canImport(UIKit)
        return image.cgImage
        #elseif canImport(AppKit)
        var rect = CGRect(origin: .zero, size: image.size)
        return image.cgImage(forProposedRect: &rect, context: nil, hints: nil)
        #endif
    }

    private func dominantOpaqueRGB(of image: ThreadMarkdownPlatformImage) -> (r: UInt8, g: UInt8, b: UInt8)? {
        guard let cg = cgImage(from: image) else { return nil }
        let width = cg.width
        let height = cg.height
        var pixels = [UInt8](repeating: 0, count: width * height * 4)
        let colorSpace = CGColorSpaceCreateDeviceRGB()
        guard let ctx = CGContext(
            data: &pixels,
            width: width,
            height: height,
            bitsPerComponent: 8,
            bytesPerRow: width * 4,
            space: colorSpace,
            bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue
        ) else {
            return nil
        }
        ctx.draw(cg, in: CGRect(x: 0, y: 0, width: width, height: height))

        var sumR = 0
        var sumG = 0
        var sumB = 0
        var count = 0
        for i in stride(from: 0, to: pixels.count, by: 4) {
            let a = pixels[i + 3]
            if a >= 200 {
                let unpremulR = min(255, Int(pixels[i]) * 255 / Int(a))
                let unpremulG = min(255, Int(pixels[i + 1]) * 255 / Int(a))
                let unpremulB = min(255, Int(pixels[i + 2]) * 255 / Int(a))
                sumR += unpremulR
                sumG += unpremulG
                sumB += unpremulB
                count += 1
            }
        }
        guard count > 0 else { return nil }
        return (UInt8(sumR / count), UInt8(sumG / count), UInt8(sumB / count))
    }

    private func averageLuminance(of cg: CGImage) -> Double? {
        let width = cg.width
        let height = cg.height
        var pixels = [UInt8](repeating: 0, count: width * height * 4)
        let colorSpace = CGColorSpaceCreateDeviceRGB()
        guard let ctx = CGContext(
            data: &pixels,
            width: width,
            height: height,
            bitsPerComponent: 8,
            bytesPerRow: width * 4,
            space: colorSpace,
            bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue
        ) else {
            return nil
        }
        ctx.draw(cg, in: CGRect(x: 0, y: 0, width: width, height: height))
        var total = 0.0
        let pixelCount = width * height
        guard pixelCount > 0 else { return nil }
        for i in stride(from: 0, to: pixels.count, by: 4) {
            let r = Double(pixels[i]) / 255.0
            let g = Double(pixels[i + 1]) / 255.0
            let b = Double(pixels[i + 2]) / 255.0
            total += 0.2126 * r + 0.7152 * g + 0.0722 * b
        }
        return total / Double(pixelCount)
    }
}
