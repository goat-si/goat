import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// PDF and audio in the feed open the Files lane's viewers (#6651): RN previews them in the app
/// (lib/markdownMedia.ts:26-36,71-120, thread-feed/useThreadFeedMarkdown.tsx:196-239).
@MainActor
final class ThreadFeedPass9Tests: XCTestCase {
    func testPDFAndAudioHaveAViewer() {
        XCTAssertTrue(ThreadMediaKind.hasNativePreview(path: "docs/report.pdf"))
        XCTAssertTrue(ThreadMediaKind.hasNativePreview(path: "media/standup.m4a"))
        XCTAssertFalse(ThreadMediaKind.hasNativePreview(path: "docs/budget.xlsx"), "a workspace document is a file (RN markdownMedia.ts:79-86)")
    }

    func testWorkspacePDFAndAudioLinksOpenTheViewer() {
        func target(_ path: String, media: Bool = true) -> ThreadFeedLinkTarget {
            ThreadFeedLinkTarget.resolve(path: path, line: nil, canOpenFile: true, canLoadMedia: media)
        }
        XCTAssertEqual(target("docs/report.pdf"), .media(.pdf))
        XCTAssertEqual(target("media/standup.m4a"), .media(.audio))
        XCTAssertEqual(target("docs/report.pdf", media: false), .inert, "no loader: text, never the file screen")
    }

    func testWebPDFAudioAndDocumentsOpenTheViewer() {
        XCTAssertEqual(ThreadFeedLinkTarget.web(URL(string: "https://x.dev/report.pdf")!), .media(.pdf))
        XCTAssertEqual(ThreadFeedLinkTarget.web(URL(string: "https://x.dev/take.mp3")!), .media(.audio))
        XCTAssertEqual(ThreadFeedLinkTarget.web(URL(string: "https://x.dev/budget.xlsx")!), .media(.document), "P9O2-04")
        XCTAssertEqual(ThreadFeedLinkTarget.web(URL(string: "http://localhost:3000/report.pdf")!), .inert)
        XCTAssertEqual(ThreadMediaItem.webPreview(for: URL(string: "https://x.dev/report.pdf")!)?.kind, .pdf)
    }

    /// An embedded PDF or audio file is a tappable file row that opens its viewer alone, not an image thumbnail.
    func testEmbeddedPDFAndAudioOpenAlone() throws {
        let images = [
            ThreadMarkdownImage(alt: "chart", source: "https://x.dev/chart.png"),
            ThreadMarkdownImage(alt: "report", source: "docs/report.pdf"),
            ThreadMarkdownImage(alt: "stand-up", source: "media/standup.m4a"),
        ]
        let items = ThreadMediaItem.gallery(images, canLoadWorkspace: true)
        XCTAssertEqual(items.map(\.kind), [.image, .pdf, .audio])
        XCTAssertTrue(items[1].drawsAsFileRow)
        XCTAssertFalse(items[0].drawsAsFileRow)
        let gallery = try XCTUnwrap(ThreadMediaItem.viewerGallery(selected: images[1], group: images, canLoadWorkspace: true))
        XCTAssertEqual(gallery.items.map(\.kind), [.pdf])
    }

    func testTheLinkMenuOpensAPDF() throws {
        let menu = try XCTUnwrap(ThreadFeedLinkMenu.menu(href: "docs/report.pdf", label: "r", workspaceRoot: "/repo", canOpenFile: true, canLoadMedia: true))
        XCTAssertEqual(menu.actions.last, .open(href: "docs/report.pdf"))
    }

    /// The demo client serves a real PDF and audio file, so the viewers work in demo mode.
    func testThePreviewClientServesPDFAndAudio() async throws {
        let client = PreviewGoatCoreClient()
        let pdf = try await client.loadWorkspaceMedia(threadID: "thr-ios-scaffold", path: "docs/report.pdf")
        XCTAssertTrue(try Data(contentsOf: pdf).starts(with: Data("%PDF-".utf8)))
        let audio = try await client.loadWorkspaceMedia(threadID: "thr-ios-scaffold", path: "media/standup.m4a")
        XCTAssertTrue(try Data(contentsOf: audio).starts(with: Data("RIFF".utf8)))
    }
}
