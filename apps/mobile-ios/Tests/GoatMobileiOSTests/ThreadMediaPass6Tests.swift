import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Parity pass 6 on the feed's media (P6G2-10, P6G2-11, P6G2-12).
@MainActor
final class ThreadMediaPass6Tests: XCTestCase {
    // MARK: P6G2-10: PDF and audio are previews, never the file screen

    /// RN's extension lists (packages/goat2-client/src/shared/mediaPreview.ts:59-70, lib/markdownMedia.ts:71-86).
    func testPDFAndAudioAreTheirOwnKinds() {
        XCTAssertEqual(ThreadMediaKind(path: "docs/report.PDF"), .pdf)
        for ext in ["mp3", "wav", "ogg", "oga", "flac", "aac", "m4a", "opus", "aiff", "weba"] {
            XCTAssertEqual(ThreadMediaKind(path: "media/take.\(ext)"), .audio, ext)
        }
        XCTAssertEqual(ThreadMediaKind(path: "notes.md"), .file)
        XCTAssertEqual(ThreadMediaKind(path: "shot.png"), .image)
        XCTAssertEqual(ThreadMediaKind(path: "demo.mov"), .video)
    }

    /// RN useThreadFeedMarkdown.tsx:196-206: any media kind opens its preview; only `file` uses the file screen. A link with a
    /// line is a file link (markdownMedia.ts:57). PDF and audio open the Files lane viewers (#6651).
    func testAPDFOrAudioLinkNeverOpensTheFileScreen() {
        func target(_ path: String, line: Int? = nil, file: Bool = true, media: Bool = true) -> ThreadFeedLinkTarget {
            ThreadFeedLinkTarget.resolve(path: path, line: line, canOpenFile: file, canLoadMedia: media)
        }
        XCTAssertEqual(target("docs/report.pdf"), .media(.pdf))
        XCTAssertEqual(target("media/take.m4a"), .media(.audio))
        XCTAssertEqual(target("docs/report.pdf", media: false), .inert)
        XCTAssertEqual(target("docs/report.pdf", line: 3), .file(path: "docs/report.pdf", line: 3))
        XCTAssertEqual(target("docs/shot.png"), .media(.image))
        XCTAssertEqual(target("docs/shot.png", media: false), .inert)
        XCTAssertEqual(target("docs/notes.md", line: 9), .file(path: "docs/notes.md", line: 9))
        XCTAssertEqual(target("docs/notes.md", file: false), .inert)
        // RN media kinds the native viewer cannot draw stay text too, never the file screen.
        XCTAssertEqual(ThreadMediaKind(path: "logo.svg"), .image)
        XCTAssertEqual(target("assets/logo.svg"), .inert)
        XCTAssertEqual(target("media/clip.mkv"), .inert)
        XCTAssertEqual(target("media/clip.mp4"), .media(.video))
    }

    /// RN reads the literal extension of the decoded path (mediaPreview.ts:77-84); the link's query is already gone, so a
    /// "?" left in the path is part of the file name.
    func testAnEncodedQuestionMarkStaysInTheFileName() {
        guard case .file(let path, nil) = ThreadFeedLink.classify("/Users/jun/docs/report%3Fv2.pdf") else { return XCTFail("not a file link") }
        XCTAssertEqual(path, "/Users/jun/docs/report?v2.pdf")
        XCTAssertEqual(ThreadMediaKind(path: path), .pdf)
        XCTAssertEqual(ThreadFeedLinkTarget.resolve(path: path, line: nil, canOpenFile: true, canLoadMedia: true), .media(.pdf))
        XCTAssertEqual(ThreadMediaKind(path: "shots/a?b.png"), .image)
    }

    func testAPDFLinkInProseOpensItsViewer() {
        let spans = InlineMarkdownParser.parse("see [the report](docs/report.pdf)")
        let text = ThreadInlineMarkdownRenderer.attributedString(from: spans, palette: .light, canOpenFeedFile: true, canOpenFeedMedia: true)
        XCTAssertTrue(text.runs.contains { $0.link != nil }, "the Files lane PDF viewer opens it (#6651)")
    }

    func testAnEmbeddedPDFOpensItsViewer() {
        let items = ThreadMediaItem.gallery([ThreadMarkdownImage(alt: "report", source: "docs/report.pdf")], canLoadWorkspace: true)
        XCTAssertEqual(items.map(\.kind), [.pdf], "a file row that opens the Files lane PDF viewer (#6651)")
    }

    // MARK: P6G2-11: media actions and the source caption

    private func workspace(_ path: String, kind: ThreadMediaKind = .image) -> ThreadMediaItem {
        ThreadMediaItem(id: 0, title: "a", source: .workspace(path: path), kind: kind)
    }

    /// RN state/mediaActions.ts:168-236, lib/mediaReference.ts:33-58 and markdownImages.ts:26-31,80-84.
    func testAWorkspaceImageOffersRNsActions() {
        let relative = workspace("docs/a.png")
        XCTAssertEqual(relative.actions(workspaceRoot: "/repo", canOpenFile: true), [
            .copyFullPath("/repo/docs/a.png"), .copyRelativePath("docs/a.png"), .openInFileViewer("docs/a.png"), .copyImage, .saveOrShare,
        ])
        XCTAssertEqual(relative.actions(workspaceRoot: "/repo", canOpenFile: true).map(\.title),
                       ["Copy full path", "Copy relative path", "Open in file viewer", "Copy image", "Save or share"])
        XCTAssertEqual(workspace("/repo/docs/a.png").actions(workspaceRoot: "/repo/", canOpenFile: true).first, .copyFullPath("/repo/docs/a.png"))
        XCTAssertEqual(workspace("/repo/docs/a.png").actions(workspaceRoot: "/repo/", canOpenFile: true)[1], .copyRelativePath("docs/a.png"))
        XCTAssertEqual(workspace("/tmp/x.png").actions(workspaceRoot: "/repo", canOpenFile: true),
                       [.copyFullPath("/tmp/x.png"), .openInFileViewer("/tmp/x.png"), .copyImage, .saveOrShare])
        XCTAssertEqual(workspace("/tmp/x.png").actions(workspaceRoot: "/repo", canOpenFile: false),
                       [.copyFullPath("/tmp/x.png"), .copyImage, .saveOrShare], "no file screen, no Open in file viewer")
        XCTAssertEqual(workspace("docs/clip.mp4", kind: .video).actions(workspaceRoot: "/repo", canOpenFile: false),
                       [.copyFullPath("/repo/docs/clip.mp4"), .copyRelativePath("docs/clip.mp4"), .saveOrShare])
    }

    func testWithoutAWorkspaceRootARelativePathIsCopiedAsIs() {
        XCTAssertEqual(workspace("docs/a.png").actions(workspaceRoot: nil, canOpenFile: true),
                       [.copyRelativePath("docs/a.png"), .openInFileViewer("docs/a.png"), .copyImage, .saveOrShare])
        XCTAssertEqual(workspace("docs/a.png").caption(workspaceRoot: nil), "docs/a.png")
    }

    /// A path that leaves the workspace keeps its joined full path and has no relative path (RN joinWorkspacePath then
    /// mediaFileReference, markdownImages.ts:26-31, mediaReference.ts:33-58), so it never names a different file.
    func testAPathThatLeavesTheWorkspaceHasNoRelativePath() {
        XCTAssertEqual(workspace("../secret.png").actions(workspaceRoot: "/repo", canOpenFile: true),
                       [.copyFullPath("/repo/../secret.png"), .openInFileViewer("/repo/../secret.png"), .copyImage, .saveOrShare])
        XCTAssertEqual(workspace("docs/../../secret.png").caption(workspaceRoot: "/repo"), "/repo/docs/../../secret.png")
        XCTAssertEqual(Array(workspace("docs/./a.png").actions(workspaceRoot: "/repo", canOpenFile: false).prefix(2)),
                       [.copyFullPath("/repo/docs/./a.png"), .copyRelativePath("docs/a.png")])
        XCTAssertEqual(workspace("/repo/../etc/a.png").actions(workspaceRoot: "/repo", canOpenFile: false).first, .copyFullPath("/repo/../etc/a.png"))
        XCTAssertEqual(workspace("/repo/../etc/a.png").actions(workspaceRoot: "/repo", canOpenFile: false).count, 3, "no relative path")
        XCTAssertEqual(workspace("../secret.png").actions(workspaceRoot: nil, canOpenFile: true).first, .copyRelativePath("../secret.png"))
    }

    /// RN MediaImagePreview.tsx:64 + MediaSourceCaption.tsx: the full path or the URL under the header.
    func testTheCaptionIsTheSource() {
        let web = ThreadMediaItem(id: 0, title: "", source: .web(URL(string: "https://example.com/a.png")!), kind: .image)
        XCTAssertEqual(web.caption(workspaceRoot: "/repo"), "https://example.com/a.png")
        XCTAssertEqual(web.actions(workspaceRoot: "/repo", canOpenFile: true), [.copyURL("https://example.com/a.png"), .copyImage, .saveOrShare])
        XCTAssertEqual(workspace("docs/a.png").caption(workspaceRoot: "/repo"), "/repo/docs/a.png")
    }

    /// RN shares the downloaded file (lib/attachmentDownload downloadAndShareAttachment), not the link.
    func testAWebImageIsSharedAsAFileNamedLikeIt() async throws {
        let folder = FileManager.default.temporaryDirectory.appendingPathComponent("pass6-share-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: folder) }
        let remote = folder.appendingPathComponent("served.bin")
        try Data([0x89, 0x50, 0x4E, 0x47]).write(to: remote)
        let item = ThreadMediaItem(id: 0, title: "chart", source: .web(URL(string: "https://example.com/img/chart.png?x=1")!), kind: .image)
        let shared = try await ThreadMediaShare.shareableFile(for: item, loadedURL: remote)
        XCTAssertEqual(shared.lastPathComponent, "chart.png")
        XCTAssertEqual(try Data(contentsOf: shared), Data([0x89, 0x50, 0x4E, 0x47]))
        XCTAssertNotEqual(shared, remote)
        ThreadMediaShare.discard(shared)
        XCTAssertFalse(FileManager.default.fileExists(atPath: shared.deletingLastPathComponent().path), "the share copy's folder goes away")
        ThreadMediaShare.discard(remote)
        XCTAssertTrue(FileManager.default.fileExists(atPath: remote.path), "a file the share did not make is left alone")
    }

    // MARK: P6G2-12: an exported Mermaid diagram is a local file, not a URL

    /// RN MermaidCodeBlock.tsx:194-205: no reference, so no Copy URL and no caption; shared as "Mermaid diagram.png".
    func testAnExportedDiagramOffersOnlyCopyImageAndShare() throws {
        let url = try XCTUnwrap(MermaidDiagramExport.png(Text("graph"), palette: .light, colorScheme: .light, width: 200))
        defer { try? FileManager.default.removeItem(at: url.deletingLastPathComponent()) }
        XCTAssertEqual(url.lastPathComponent, "Mermaid diagram.png")
        let item = MermaidDiagramExport.viewerItem(url)
        XCTAssertEqual(item.actions(workspaceRoot: "/repo", canOpenFile: true), [.copyImage, .saveOrShare])
        XCTAssertNil(item.caption(workspaceRoot: "/repo"))
        XCTAssertEqual(item.title, "Mermaid diagram")
        MermaidDiagramExport.discard(url)
        XCTAssertFalse(FileManager.default.fileExists(atPath: url.deletingLastPathComponent().path), "closing the viewer removes the export")
        let other = FileManager.default.temporaryDirectory.appendingPathComponent("pass6-keep-\(UUID().uuidString).png")
        try Data([1]).write(to: other)
        defer { try? FileManager.default.removeItem(at: other) }
        MermaidDiagramExport.discard(other)
        XCTAssertTrue(FileManager.default.fileExists(atPath: other.path), "only its own export folder")
    }
}
