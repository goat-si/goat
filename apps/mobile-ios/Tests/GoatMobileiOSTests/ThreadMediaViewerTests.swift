import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// P5B1-04/05/06: images and video open the media viewer, never the file screen; the viewer keeps the gallery and RN's
/// media actions (RN useThreadFeedMarkdown.tsx:196-206, MediaImagePreview.tsx, state/mediaActions.ts:168-236).
@MainActor
final class ThreadMediaViewerTests: XCTestCase {
    private let images = [
        ThreadMarkdownImage(alt: "chart", source: "https://example.com/chart.png"),
        ThreadMarkdownImage(alt: "shot", source: "docs/shot.png"),
        ThreadMarkdownImage(alt: "clip", source: "docs/demo.mp4"),
    ]

    func testAWorkspaceImageOpensTheViewerOnlyWhenTheClientCanLoadIt() {
        let withLoader = ThreadMediaItem.gallery(images, canLoadWorkspace: true)
        XCTAssertEqual(withLoader.map(\.source), [.web(URL(string: "https://example.com/chart.png")!), .workspace(path: "docs/shot.png"), .workspace(path: "docs/demo.mp4")])
        XCTAssertEqual(withLoader.map(\.kind), [.image, .image, .video])
        let without = ThreadMediaItem.gallery(images, canLoadWorkspace: false)
        XCTAssertEqual(without.map(\.id), [0], "without a loader the workspace images draw their alt text, with no tap")
    }

    func testAMediaFileLinkNeverUsesTheFileScreen() {
        func linked(_ href: String, file: Bool, media: Bool) -> Bool {
            let spans = InlineMarkdownParser.parse("see [it](\(href))")
            let text = ThreadInlineMarkdownRenderer.attributedString(from: spans, palette: .light, canOpenFeedFile: file, canOpenFeedMedia: media)
            return text.runs.contains { $0.link != nil }
        }
        XCTAssertFalse(linked("docs/shot.png", file: true, media: false), "a registered file screen does not take an image")
        XCTAssertTrue(linked("docs/shot.png", file: false, media: true))
        XCTAssertTrue(linked("docs/notes.md", file: true, media: false))
        XCTAssertFalse(linked("docs/notes.md", file: false, media: true))
    }

    func testTheViewerOffersRNsMediaActions() {
        let web = ThreadMediaItem(id: 0, title: "", source: .web(URL(string: "https://example.com/a.png")!), kind: .image)
        let workspaceVideo = ThreadMediaItem(id: 1, title: "", source: .workspace(path: "docs/a.mp4"), kind: .video)
        XCTAssertEqual(web.actions(workspaceRoot: nil, canOpenFile: false).map(\.title), ["Copy URL", "Copy image", "Save or share"])
        XCTAssertEqual(workspaceVideo.actions(workspaceRoot: nil, canOpenFile: false).map(\.title), ["Copy relative path", "Save or share"])
    }

    func testOnlyAClientThatServesMediaGetsALoader() async throws {
        XCTAssertNil(ThreadFeedNavigation.workspaceMediaLoader(client: UnconfiguredGoatCoreClient(), threadID: "t"))
        let load = try XCTUnwrap(ThreadFeedNavigation.workspaceMediaLoader(client: PreviewGoatCoreClient(), threadID: "thr-ios-scaffold"))
        let url = try await load("docs/shot.png")
        XCTAssertTrue(FileManager.default.fileExists(atPath: url.path))
    }

    func testMediaKindsFollowTheExtension() {
        XCTAssertEqual(ThreadMediaKind(path: "a/b.PNG"), .image)
        XCTAssertEqual(ThreadMediaKind(path: "clip.MOV"), .video)
        XCTAssertEqual(ThreadMediaKind(path: "notes.md"), .file)
    }

    /// RN `markdownImageSources` (lib/markdownImageSources.ts:3-25): every image of the message, each source once; code is
    /// not markdown.
    func testAMessagesImagesSkipCodeAndRepeats() {
        let body = """
        ![one](https://example.com/1.png)

        Text, then ![two](docs/2.png) inline.

        \u{60}\u{60}\u{60}markdown
        ![not an image](docs/code.png)
        \u{60}\u{60}\u{60}

        ![one again](https://example.com/1.png) ![three](docs/3.png)
        """
        XCTAssertEqual(ThreadMarkdownImage.all(in: body).map(\.source), ["https://example.com/1.png", "docs/2.png", "docs/3.png"])
        XCTAssertEqual(ThreadMarkdownImage.all(in: "no images here"), [])
    }

    /// RN `MessageImageGalleryScope` + `filePreviewGallery` (MessageImageGalleryScope.tsx:17-40, lib/filePreviewGallery.ts:38-51):
    /// the viewer pages every image of the message, not only the tapped paragraph's; videos stay out of the gallery; the
    /// tapped image is always in it.
    func testTheViewerPagesTheWholeMessage() throws {
        let group = [
            ThreadMarkdownImage(alt: "a", source: "https://example.com/a.png"),
            ThreadMarkdownImage(alt: "clip", source: "docs/demo.mp4"),
            ThreadMarkdownImage(alt: "b", source: "docs/b.png"),
            ThreadMarkdownImage(alt: "c", source: "https://example.com/c.png"),
        ]
        let fromB = try XCTUnwrap(ThreadMediaItem.viewerGallery(selected: group[2], group: group, canLoadWorkspace: true))
        XCTAssertEqual(fromB.items.map(\.title), ["a", "b", "c"])
        XCTAssertEqual(fromB.items.map(\.id), [0, 1, 2])
        XCTAssertEqual(fromB.index, 1)

        let outside = ThreadMarkdownImage(alt: "z", source: "https://example.com/z.png")
        let fromZ = try XCTUnwrap(ThreadMediaItem.viewerGallery(selected: outside, group: group, canLoadWorkspace: true))
        XCTAssertEqual(fromZ.items.map(\.title), ["z", "a", "b", "c"])
        XCTAssertEqual(fromZ.index, 0)

        let video = try XCTUnwrap(ThreadMediaItem.viewerGallery(selected: group[1], group: group, canLoadWorkspace: true))
        XCTAssertEqual(video.items.map(\.title), ["clip"], "a video opens alone")

        let noLoader = try XCTUnwrap(ThreadMediaItem.viewerGallery(selected: group[0], group: group, canLoadWorkspace: false))
        XCTAssertEqual(noLoader.items.map(\.title), ["a", "c"], "workspace images the client cannot load stay out")
        XCTAssertNil(ThreadMediaItem.viewerGallery(selected: group[2], group: group, canLoadWorkspace: false))
    }

    /// The viewer and the thumbnails share one loader; a workspace image loads once whatever its position in each gallery.
    func testTheLoaderKeysBySource() async {
        var calls = 0
        let loader = ThreadMediaLoader(loadWorkspace: { path in
            calls += 1
            return URL(fileURLWithPath: "/tmp/\(path)")
        })
        let thumbnail = ThreadMediaItem(id: 0, title: "b", source: .workspace(path: "docs/b.png"), kind: .image)
        let page = ThreadMediaItem(id: 3, title: "b", source: .workspace(path: "docs/b.png"), kind: .image)
        await loader.load(thumbnail)
        await loader.load(page)
        XCTAssertEqual(calls, 1)
        XCTAssertEqual(loader.url(for: page), URL(fileURLWithPath: "/tmp/docs/b.png"))
    }

    /// A thumbnail and a viewer page asking at once share one request.
    func testOverlappingLoadsShareOneRequest() async {
        var calls = 0
        var waiting: [CheckedContinuation<Void, Never>] = []
        let loader = ThreadMediaLoader(loadWorkspace: { path in
            calls += 1
            await withCheckedContinuation { waiting.append($0) }
            return URL(fileURLWithPath: "/tmp/\(path)")
        })
        let thumbnail = ThreadMediaItem(id: 0, title: "b", source: .workspace(path: "docs/b.png"), kind: .image)
        let page = ThreadMediaItem(id: 2, title: "b", source: .workspace(path: "docs/b.png"), kind: .image)
        let first = Task { await loader.load(thumbnail) }
        let second = Task { await loader.load(page) }
        // Hold the request open until it has arrived (bounded by wall time, not scheduler turns, so a loaded machine cannot
        // end the wait early and leave the loads hanging), let the second load ask too, then release every request made.
        let deadline = ContinuousClock.now + .seconds(10)
        while waiting.isEmpty, ContinuousClock.now < deadline {
            // discipline-allow: test-fixed-sleep polls for the request with a deadline; it never reads a result after a fixed wait
            try? await Task.sleep(for: .milliseconds(5))
        }
        XCTAssertFalse(waiting.isEmpty, "the first load asked the client")
        for _ in 0..<50 { await Task.yield() }
        XCTAssertEqual(calls, 1)
        waiting.forEach { $0.resume() }
        waiting.removeAll()
        await first.value
        await second.value
        XCTAssertEqual(calls, 1)
        XCTAssertEqual(loader.url(for: page), URL(fileURLWithPath: "/tmp/docs/b.png"))
    }
}
