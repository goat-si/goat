import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

final class Wave3CTermFilesArtifactsParityTests: XCTestCase {
    // MARK: - Terminal Header Subtitle (Screenshots 1 & 2)

    func testTerminalHeaderSubtitlePrefersProjectTitleAndFallsBackToCwdBasename() {
        XCTAssertEqual(
            terminalHeaderSubtitle(projectTitle: "goat-mobile-demo", cwd: "/Users/jun/Developer/other"),
            "goat-mobile-demo"
        )
        XCTAssertEqual(
            terminalHeaderSubtitle(projectTitle: nil, cwd: "/Users/jun/Developer/goat-mobile-demo"),
            "goat-mobile-demo"
        )
        XCTAssertEqual(
            terminalHeaderSubtitle(projectTitle: "   ", cwd: "C:\\Users\\jun\\goat-mobile-demo"),
            "goat-mobile-demo"
        )
        XCTAssertEqual(terminalHeaderSubtitle(projectTitle: nil, cwd: "/"), "/")
        XCTAssertNil(terminalHeaderSubtitle(projectTitle: nil, cwd: nil))
        XCTAssertNil(terminalHeaderSubtitle(projectTitle: " ", cwd: " "))
    }

    // MARK: - File Header Subtitle & Markdown Frontmatter (Screenshots 5 & 6)

    func testFileHeaderSubtitleMatchesRNFilePathContract() {
        XCTAssertEqual(
            FilePresentation.headerSubtitle(projectName: "goat-mobile-demo", relativePath: "README.md"),
            "goat-mobile-demo"
        )
        XCTAssertEqual(
            FilePresentation.headerSubtitle(projectName: "goat-mobile-demo", relativePath: "src/pairing.ts"),
            "goat-mobile-demo · src"
        )
        XCTAssertEqual(
            FilePresentation.headerSubtitle(projectName: "goat-mobile-demo", relativePath: "src/features/files/tree.ts"),
            "goat-mobile-demo · src/features/files"
        )
        XCTAssertEqual(
            FilePresentation.headerSubtitle(projectName: nil, relativePath: "src/pairing.ts"),
            "src"
        )
        XCTAssertEqual(
            FilePresentation.headerSubtitle(projectName: "goat-mobile-demo", relativePath: "/etc/hosts"),
            "/etc"
        )
        XCTAssertEqual(
            FilePresentation.headerSubtitle(projectName: "goat-mobile-demo", relativePath: "C:\\repo\\src\\app.ts"),
            "C:\\repo\\src"
        )
    }

    func testMaskMarkdownFrontmatterStripsClosedYamlHeaderOnly() {
        let withFrontmatter = "---\ntitle: Demo\ntags: [ios]\n---\n# goat-mobile-demo\n\nFixture body."
        XCTAssertEqual(
            FilePresentation.maskMarkdownFrontmatter(withFrontmatter),
            "# goat-mobile-demo\n\nFixture body."
        )
        let crlfFrontmatter = "---\r\ntitle: Demo\r\n...\r\n# Heading"
        XCTAssertEqual(FilePresentation.maskMarkdownFrontmatter(crlfFrontmatter), "# Heading")

        let plainMarkdown = "# goat-mobile-demo\n\n---\n\nSection two"
        XCTAssertEqual(FilePresentation.maskMarkdownFrontmatter(plainMarkdown), plainMarkdown)

        let unclosed = "---\nnot frontmatter"
        XCTAssertEqual(FilePresentation.maskMarkdownFrontmatter(unclosed), unclosed)

        let bomAndTrailingSpaces = "\u{FEFF}---  \t\ntitle: BOM\n---\n# After BOM"
        XCTAssertEqual(FilePresentation.maskMarkdownFrontmatter(bomAndTrailingSpaces), "# After BOM")
    }

    @MainActor
    func testFilesAndFileViewModelHeaderSubtitlesResolveProjectAndCwdBasename() {
        let context = GoatFilesContext(
            environmentId: "mac",
            threadId: "t1",
            cwd: "/Users/jun/goat-mobile-demo",
            projectName: "goat-mobile-demo"
        )
        let browser = FilesBrowserViewModel(context: context, client: PreviewGoatCoreClient())
        XCTAssertEqual(browser.headerSubtitle, "goat-mobile-demo")

        let browserFromCwd = FilesBrowserViewModel(
            scope: FilesScope(environmentId: "mac", cwd: "/Users/jun/goat-mobile-demo"),
            client: PreviewGoatCoreClient()
        )
        XCTAssertEqual(browserFromCwd.headerSubtitle, "goat-mobile-demo")

        let readme = FileScreenViewModel(
            scope: FilesScope(environmentId: "mac", threadId: "t1", cwd: "/Users/jun/goat-mobile-demo"),
            client: PreviewGoatCoreClient(),
            path: "README.md",
            line: nil,
            context: context
        )
        XCTAssertEqual(readme.headerSubtitle, "goat-mobile-demo")

        let pairing = FileScreenViewModel(
            scope: FilesScope(environmentId: "mac", threadId: "t1", cwd: "/Users/jun/goat-mobile-demo"),
            client: PreviewGoatCoreClient(),
            path: "src/pairing.ts",
            line: nil,
            context: context
        )
        XCTAssertEqual(pairing.headerSubtitle, "goat-mobile-demo · src")
    }

    // MARK: - Syntax Highlighting (Screenshot 6)

    func testSyntaxHighlighterTokenizesTypeScriptScreenshotSnippet() {
        let source = "export const RETRY_WINDOW_MS = 2_000;\n"
        let lang = SourceSyntaxLanguage.detect(path: "src/pairing.ts")
        XCTAssertEqual(lang, .typescript)

        let lines = SourceCodeSyntaxHighlighter.tokenizeLines(source, language: lang)
        XCTAssertEqual(lines.count, 2)
        let nonWhitespace = lines[0].filter { !$0.text.trimmingCharacters(in: .whitespaces).isEmpty }
        XCTAssertEqual(nonWhitespace, [
            SourceSyntaxToken(text: "export", kind: .keyword),
            SourceSyntaxToken(text: "const", kind: .keyword),
            SourceSyntaxToken(text: "RETRY_WINDOW_MS", kind: .constant),
            SourceSyntaxToken(text: "=", kind: .operator),
            SourceSyntaxToken(text: "2_000", kind: .number),
            SourceSyntaxToken(text: ";", kind: .punctuation),
        ])
        XCTAssertTrue(lines[1].isEmpty)

        // Ensure AttributedString generation works in both Light and Dark palettes.
        let lightAttr = SourceCodeSyntaxHighlighter.attributedLine(lines[0], palette: .light, isDark: false)
        let darkAttr = SourceCodeSyntaxHighlighter.attributedLine(lines[0], palette: .dark, isDark: true)
        XCTAssertEqual(String(lightAttr.characters), "export const RETRY_WINDOW_MS = 2_000;")
        XCTAssertEqual(String(darkAttr.characters), "export const RETRY_WINDOW_MS = 2_000;")
    }

    func testSyntaxHighlighterHandlesMultiLineBlockCommentsJsonAndSwift() {
        let multiLineComment = "/* start\n   middle */\nlet count = 42"
        let swiftLines = SourceCodeSyntaxHighlighter.tokenizeLines(multiLineComment, language: .swift)
        XCTAssertEqual(swiftLines[0], [SourceSyntaxToken(text: "/* start", kind: .comment)])
        XCTAssertEqual(swiftLines[1], [SourceSyntaxToken(text: "   middle */", kind: .comment)])
        XCTAssertTrue(swiftLines[2].contains(SourceSyntaxToken(text: "let", kind: .keyword)))
        XCTAssertTrue(swiftLines[2].contains(SourceSyntaxToken(text: "42", kind: .number)))

        let json = "{\"name\": \"goat\", \"ok\": true}"
        let jsonLines = SourceCodeSyntaxHighlighter.tokenizeLines(json, language: .json)
        XCTAssertTrue(jsonLines[0].contains(SourceSyntaxToken(text: "\"name\"", kind: .property)))
        XCTAssertTrue(jsonLines[0].contains(SourceSyntaxToken(text: "\"goat\"", kind: .string)))
        XCTAssertTrue(jsonLines[0].contains(SourceSyntaxToken(text: "true", kind: .keyword)))
    }

    func testSyntaxHighlighterFallsBackCleanlyPastSizeLimit() {
        let huge = String(repeating: "const x = 1;\n", count: SourceCodeSyntaxHighlighter.maxHighlightedLines + 5)
        let lines = SourceCodeSyntaxHighlighter.tokenizeLines(huge, language: .typescript)
        XCTAssertGreaterThan(lines.count, SourceCodeSyntaxHighlighter.maxHighlightedLines)
        XCTAssertEqual(lines.first?.first?.kind, .plain)
    }

    // MARK: - Branded File Entry Icons (Screenshots 3 & 4)

    func testFileEntryGlyphResolvesBrandedMarkdownAndDirectoryIcons() {
        XCTAssertEqual(GoatFileEntryKind.resolve(path: "README.md", kind: .file), .markdown)
        XCTAssertEqual(GoatFileEntryKind.resolve(path: "src", kind: .directory), .directory)
        XCTAssertEqual(GoatFileEntryKind.resolve(path: "src/pairing.ts", kind: .file), .typescript)
    }

    // MARK: - C-Gate Regression Guards

    func testSyntaxHighlighterWCAGAAContrastAndRustLifetimesAndChartJson() {
        let allKinds: [SourceSyntaxTokenKind] = [
            .plain, .keyword, .type, .constant, .function, .string,
            .number, .comment, .operator, .property, .tag, .punctuation,
        ]
        for kind in allKinds {
            let lightColor = SourceCodeSyntaxHighlighter.hexColor(for: kind, palette: .light, isDark: false)
            let lightRatio = lightColor.contrastRatio(against: GoatColorPalette.light.sheet)
            XCTAssertGreaterThanOrEqual(lightRatio, 4.5, "Light token \(kind) failed WCAG AA (\(lightRatio))")

            let darkColor = SourceCodeSyntaxHighlighter.hexColor(for: kind, palette: .dark, isDark: true)
            let darkRatio = darkColor.contrastRatio(against: GoatColorPalette.dark.sheet)
            XCTAssertGreaterThanOrEqual(darkRatio, 4.5, "Dark token \(kind) failed WCAG AA (\(darkRatio))")
        }

        XCTAssertEqual(SourceSyntaxLanguage.detect(languageTag: "chart_json"), .json)

        let rustCode = "fn f<'a>(x: &'a str) -> char { 'x' }"
        let rustTokens = SourceCodeSyntaxHighlighter.tokenizeLines(rustCode, language: .rust)[0]
        XCTAssertTrue(rustTokens.contains(SourceSyntaxToken(text: "'a", kind: .type)))
        XCTAssertTrue(rustTokens.contains(SourceSyntaxToken(text: "'x'", kind: .string)))
        XCTAssertTrue(rustTokens.contains(SourceSyntaxToken(text: "fn", kind: .keyword)))
    }

    @MainActor
    func testFileScreenRefreshPreservesLoadedContentAndCachesTokens() async {
        let client = PreviewGoatCoreClient()
        let model = FileScreenViewModel(
            scope: .thread("t1"),
            client: client,
            path: "README.md",
            line: nil
        )
        await model.load()
        guard case .content(let loaded) = model.state else {
            return XCTFail("Expected initial content")
        }
        XCTAssertFalse(model.cachedSourceTokens.isEmpty)

        // Refresh failure keeps existing content mounted instead of flashing an error screen.
        client.forcedError = .rpcFailure(message: "transient network error")
        await model.refresh()
        if case .content(let preserved) = model.state {
            XCTAssertEqual(preserved.contents, loaded.contents)
        } else {
            XCTFail("Pull-to-refresh must preserve loaded content on failure")
        }

        // Recovery succeeds cleanly.
        client.forcedError = nil
        await model.refresh()
        guard case .content = model.state else {
            return XCTFail("Expected content after recovery refresh")
        }
    }
}
