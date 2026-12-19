import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Parity pass 9, appendix O2 rows for the feed: P9O2-04 (direct document and SVG links preview in the app),
/// P9O2-05 (copy-path menus on workspace media links in selectable text), P9O2-06 (headings keep per-link menus),
/// P9O2-07 (home, drive and UNC paths in link and media menus).
@MainActor
final class ThreadFeedPass9AuditTests: XCTestCase {
    private func web(_ text: String) -> URL { URL(string: text)! }

    // MARK: P9O2-04, RN lib/markdownMedia.ts:26-36,71-120,158-185

    /// RN previews a direct CSV, TSV or Office document in the app; native opens the viewer with the Files lane's table or
    /// web view.
    func testDirectDocumentLinksOpenTheViewer() {
        for name in ["data.csv", "data.tsv", "memo.doc", "memo.docx", "budget.xls", "budget.xlsx", "deck.ppt", "deck.pptx"] {
            XCTAssertEqual(ThreadFeedLinkTarget.web(web("https://x.dev/files/" + name)), .media(.document), name)
        }
        XCTAssertEqual(ThreadFeedLinkTarget.web(web("http://localhost:8000/data.csv")), .inert, "loopback stays text")
        XCTAssertEqual(ThreadFeedLinkTarget.web(web("https://x.dev/notes.txt")), .link, "not an RN document type")
    }

    /// SVG and ICO are images in RN; native draws them in the Files lane's web view.
    func testDirectSVGLinksOpenTheViewer() {
        XCTAssertEqual(ThreadFeedLinkTarget.web(web("https://x.dev/logo.svg")), .media(.image))
        XCTAssertEqual(ThreadFeedLinkTarget.web(web("https://x.dev/favicon.ico")), .media(.image))
        XCTAssertEqual(ThreadFeedLinkTarget.web(web("https://x.dev/clip.mkv")), .inert, "no native player for MKV")
    }

    func testEachDocumentKindGetsItsFilesLaneView() throws {
        func page(_ text: String) throws -> ThreadMediaItem.Page { try XCTUnwrap(ThreadMediaItem.webPreview(for: web(text))).page }
        XCTAssertEqual(try page("https://x.dev/data.csv"), .table(delimiter: ","))
        XCTAssertEqual(try page("https://x.dev/data.tsv"), .table(delimiter: "\t"))
        XCTAssertEqual(try page("https://x.dev/memo.docx"), .webView)
        XCTAssertEqual(try page("https://x.dev/logo.svg"), .webView)
        XCTAssertEqual(try page("https://x.dev/report.pdf"), .pdf)
        XCTAssertEqual(try page("https://x.dev/take.mp3"), .audio)
        XCTAssertEqual(try page("https://x.dev/chart.png"), .image)
    }

    /// RN's copy-image rule skips SVG (state/mediaActions.ts:31); a web view never reports an image load, so its actions do
    /// not wait for one.
    func testSVGActionsSkipCopyImageAndDoNotWaitForADecode() throws {
        let svg = try XCTUnwrap(ThreadMediaItem.webPreview(for: web("https://x.dev/logo.svg")))
        XCTAssertEqual(svg.actions(workspaceRoot: nil, canOpenFile: true), [.copyURL("https://x.dev/logo.svg"), .saveOrShare])
        let loader = ThreadMediaLoader(loadWorkspace: nil)
        XCTAssertEqual(loader.actionURL(for: svg), web("https://x.dev/logo.svg"))
        let csv = try XCTUnwrap(ThreadMediaItem.webPreview(for: web("https://x.dev/data.csv")))
        XCTAssertEqual(loader.actionURL(for: csv), web("https://x.dev/data.csv"))
    }

    /// RN markdownFileEmbedLabel: an embedded document is a file row; native draws an embedded SVG as a row too (the
    /// thumbnail cannot decode it).
    func testEmbeddedDocumentsAndSVGAreFileRows() {
        let images = [
            ThreadMarkdownImage(alt: "data", source: "https://x.dev/data.csv"),
            ThreadMarkdownImage(alt: "logo", source: "https://x.dev/logo.svg"),
            ThreadMarkdownImage(alt: "chart", source: "https://x.dev/chart.png"),
        ]
        let items = ThreadMediaItem.gallery(images, canLoadWorkspace: false)
        XCTAssertEqual(items.map(\.kind), [.document, .image, .image])
        XCTAssertEqual(items.map(\.drawsAsFileRow), [true, true, false])
    }

    /// A workspace document is a plain file in RN (markdownMedia.ts:79-86 kind "file"), so it keeps the file screen.
    func testWorkspaceDocumentsKeepTheFileScreen() {
        XCTAssertEqual(
            ThreadFeedLinkTarget.resolve(path: "data/a.csv", line: nil, canOpenFile: true, canLoadMedia: true),
            .file(path: "data/a.csv", line: nil)
        )
    }

    // MARK: P9O2-05, RN useThreadFeedMarkdown.tsx:328-329

    /// A workspace PDF or audio link is live with a loader; without one it stays plain text but keeps its copy-path menu.
    func testWorkspaceMediaLinksKeepTheirMenuInSelectableText() {
        func style(_ href: String, media: Bool, menu: Bool = true) -> ThreadSelectableLinkStyle {
            ThreadInlineMarkdownRenderer.selectableLinkStyle(href: href, hasMenu: menu, canOpenFeedFile: true, canOpenFeedMedia: media)
        }
        XCTAssertEqual(style("docs/report.pdf", media: true), .live)
        XCTAssertEqual(style("media/standup.m4a", media: true), .live)
        XCTAssertEqual(style("docs/report.pdf", media: false), .menuOnly)
        XCTAssertEqual(style("https://x.dev/clip.mkv", media: true, menu: false), .plain)
        XCTAssertEqual(style("src/a.swift", media: false), .live)
    }

    // MARK: P9O2-06, RN AssistantMarkdownBlocks.tsx:214-247

    /// Headings use the selectable text view too, in their own size and weight.
    func testHeadingsUseTheSelectableTextView() {
        XCTAssertEqual(ThreadInlineMarkdownRenderer.selectableFontSpec(for: ThreadRNFeedStyle.bodyFont), .init(size: 16, bold: false))
        XCTAssertEqual(ThreadInlineMarkdownRenderer.selectableFontSpec(for: ThreadInlineMarkdownRenderer.headingFont(for: 1)), .init(size: 21, bold: true))
        XCTAssertEqual(ThreadInlineMarkdownRenderer.selectableFontSpec(for: ThreadInlineMarkdownRenderer.headingFont(for: 2)), .init(size: 19, bold: true))
        XCTAssertEqual(ThreadInlineMarkdownRenderer.selectableFontSpec(for: ThreadInlineMarkdownRenderer.headingFont(for: 6)), .init(size: 15, bold: true))
        XCTAssertNil(ThreadInlineMarkdownRenderer.selectableFontSpec(for: GoatTokens.Typography.caption))
    }

    // MARK: P9O2-07, RN features/files/filePath.ts:37-46,68-117, goat2-client mediaPath.ts:38-67

    func testHomePathsExpandFromTheWorkspaceRoot() {
        XCTAssertEqual(pair(ThreadWorkspacePath.resolve("~/notes/a.md", root: "/Users/jun/repo")), ["/Users/jun/notes/a.md", nil])
        XCTAssertEqual(pair(ThreadWorkspacePath.resolve("~/repo/src/a.swift", root: "/Users/jun/repo")), ["/Users/jun/repo/src/a.swift", "src/a.swift"])
        XCTAssertEqual(pair(ThreadWorkspacePath.resolve("~/a.md", root: "/home/dev/repo")), ["/home/dev/a.md", nil])
        XCTAssertEqual(pair(ThreadWorkspacePath.resolve("~/a.md", root: "C:\\Users\\jun\\repo")), ["C:\\Users\\jun\\a.md", nil])
        XCTAssertEqual(pair(ThreadWorkspacePath.resolve("~/a.md", root: "/srv/repo")), ["~/a.md", nil], "home unknown: the written path, for the host to expand (mediaReference.ts)")
        XCTAssertNil(ThreadFeedLinkMenu.menu(href: "~/a.md", label: "a", workspaceRoot: "/srv/repo", canOpenFile: false))
    }

    func testWindowsDriveAndUNCPathsAreAbsolute() {
        XCTAssertEqual(pair(ThreadWorkspacePath.resolve("C:\\repo\\src\\a.ts", root: "C:\\repo")), ["C:\\repo\\src\\a.ts", "src/a.ts"])
        XCTAssertEqual(pair(ThreadWorkspacePath.resolve("c:/REPO/src/a.ts", root: "C:\\repo\\")), ["c:/REPO/src/a.ts", "src/a.ts"], "drive paths compare without case")
        XCTAssertEqual(pair(ThreadWorkspacePath.resolve("src/a.ts", root: "C:\\repo\\")), ["C:\\repo\\src\\a.ts", "src/a.ts"])
        XCTAssertEqual(pair(ThreadWorkspacePath.resolve("D:\\other\\a.ts", root: "C:\\repo")), ["D:\\other\\a.ts", nil])
        XCTAssertEqual(pair(ThreadWorkspacePath.resolve("\\\\server\\share\\a.txt", root: "/repo")), ["\\\\server\\share\\a.txt", nil])
        XCTAssertEqual(pair(ThreadWorkspacePath.resolve("/repo/src/a.ts", root: "/repo")), ["/repo/src/a.ts", "src/a.ts"], "POSIX unchanged")
        XCTAssertEqual(pair(ThreadWorkspacePath.resolve("docs/a.md", root: "/repo/")), ["/repo/docs/a.md", "docs/a.md"], "POSIX unchanged")
    }

    private func pair(_ value: (fullPath: String?, relativePath: String?)) -> [String?] { [value.fullPath, value.relativePath] }
}
