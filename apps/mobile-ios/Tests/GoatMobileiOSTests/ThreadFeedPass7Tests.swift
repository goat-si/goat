import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Parity follow-ups: P5B1-07 (Tap to retry), P5B1-08 (link menus) and temporary-file cleanup on failure.
@MainActor
final class ThreadFeedPass7Tests: XCTestCase {
    private func navigator(registering names: [GoatRouteName]) -> GoatNavigator {
        let registry = GoatDestinationRegistry()
        for name in names { registry.register(name) { _ in Text(name.rawValue) } }
        return GoatNavigator(registry: registry, effects: GoatNavigatorEffects(dismissKeyboard: {}, selectionHaptic: {}), onUnregisteredRoute: { _ in })
    }

    // MARK: P7T1b-01, P7T1b-07: artifact chips

    private let chip = GoatTurnArtifactItem(
        id: "a1", artifactId: "art_1", title: "Plan", kind: .code, version: 2, latestVersion: 2, machineName: nil,
        changeStatus: .saved, threadId: "t", pendingSourceItemId: nil
    )

    /// RN TurnArtifactChip.tsx:20-23 always knows the environment; native hides the chip when it does not, so it never taps
    /// into a route the viewer rejects.
    func testAnArtifactChipNeedsAnEnvironment() {
        let nav = navigator(registering: [.artifactViewer])
        XCTAssertNil(ThreadFeedNavigation.openArtifact(caller: nil, navigator: nav, environmentID: nil, machineLabel: "Mac"))
        XCTAssertNil(ThreadFeedNavigation.openArtifact(caller: nil, navigator: nav, environmentID: "", machineLabel: "Mac"))
        XCTAssertNil(ThreadFeedNavigation.openArtifact(caller: nil, navigator: navigator(registering: []), environmentID: "mac-studio", machineLabel: "Mac"))
    }

    /// RN passes the machine label, "Machine" when it is unknown (TurnArtifactChip.tsx:20-23).
    func testAnArtifactChipOpensTheViewerWithRNsParams() throws {
        let nav = navigator(registering: [.artifactViewer])
        let open = try XCTUnwrap(ThreadFeedNavigation.openArtifact(caller: nil, navigator: nav, environmentID: "mac-studio", machineLabel: "Mac Studio"))
        open(chip)
        XCTAssertEqual(nav.path.last, .artifactViewer(GoatRouteParams(["environmentId": "mac-studio", "machineLabel": "Mac Studio", "artifactId": "art_1", "version": "2"])))
        let unnamed = try XCTUnwrap(ThreadFeedNavigation.openArtifact(caller: nil, navigator: nav, environmentID: "mac-studio", machineLabel: " "))
        unnamed(chip)
        XCTAssertEqual(nav.path.last, .artifactViewer(GoatRouteParams(["environmentId": "mac-studio", "machineLabel": "Machine", "artifactId": "art_1", "version": "2"])))
    }

    // MARK: P5B1-08: long-press menus on thread and file links

    // MARK: P7C-01: direct web media links

    /// RN resolveMarkdownMediaPreview (lib/markdownMedia.ts:58-120,158-185) previews a direct image or video URL in the app
    /// (SVG through the Files lane's web view since P9O2-04); a page stays a normal web link.
    func testADirectImageOrVideoLinkOpensTheViewer() {
        let image = ThreadMediaItem.webPreview(for: URL(string: "https://x.dev/shots/a.png?v=2")!)
        XCTAssertEqual(image?.source, .web(URL(string: "https://x.dev/shots/a.png?v=2")!))
        XCTAssertEqual(image?.kind, .image)
        XCTAssertEqual(image?.title, "a.png")
        XCTAssertEqual(ThreadMediaItem.webPreview(for: URL(string: "https://x.dev/demo.MP4")!)?.kind, .video)
        XCTAssertEqual(ThreadMediaItem.webPreview(for: URL(string: "https://x.dev/report.pdf")!)?.kind, .pdf, "#6651 viewers")
        XCTAssertEqual(ThreadMediaItem.webPreview(for: URL(string: "https://x.dev/take.mp3")!)?.kind, .audio)
        XCTAssertEqual(ThreadMediaItem.webPreview(for: URL(string: "https://x.dev/logo.svg")!)?.page, .svg, "never a page that runs scripts")
        XCTAssertNil(ThreadMediaItem.webPreview(for: URL(string: "https://x.dev/docs/page")!))
        XCTAssertNil(ThreadMediaItem.webPreview(for: URL(string: "mailto:a@b.c")!))
    }

    // MARK: P7C-05: actions while the image is not loaded, and .webm-audio

    func testWebmAudioIsAudio() {
        XCTAssertEqual(ThreadMediaKind(path: "media/take.webm-audio"), .audio, "RN mediaPreview.ts:68")
    }

    /// RN useThreadFeedMarkdown.tsx:313-324: a thread link offers Open thread and Copy link, titled by the thread.
    func testAThreadLinkOffersOpenAndCopyLink() throws {
        let menu = try XCTUnwrap(ThreadFeedLinkMenu.menu(href: "goat-thread://v1/thr_abc", label: "Release notes", workspaceRoot: nil, canOpenFile: true))
        XCTAssertEqual(menu.title, "Release notes")
        XCTAssertEqual(menu.actions, [.openThread(URL(string: "goat-thread://v1/thr_abc")!), .copyLink("goat-thread://v1/thr_abc")])
        XCTAssertEqual(menu.actions.map(\.title), ["Open thread", "Copy link"])
        XCTAssertEqual(ThreadFeedLinkMenu.menu(href: "goat-thread://v1/thr_abc", label: " ", workspaceRoot: nil, canOpenFile: true)?.title, "Thread")
    }

    /// RN fileChipMenu.ts:28-47,70-87: title is the full path, then Copy full path, Copy relative path, Open in file viewer.
    func testAFileLinkOffersRNsFileMenu() throws {
        let relative = try XCTUnwrap(ThreadFeedLinkMenu.menu(href: "docs/notes.md:12", label: "notes", workspaceRoot: "/repo", canOpenFile: true))
        XCTAssertEqual(relative.title, "/repo/docs/notes.md")
        XCTAssertEqual(relative.actions, [.copyFullPath("/repo/docs/notes.md"), .copyRelativePath("docs/notes.md"), .open(href: "docs/notes.md:12")])
        XCTAssertEqual(relative.actions.map(\.title), ["Copy full path", "Copy relative path", "Open in file viewer"])
        let outside = try XCTUnwrap(ThreadFeedLinkMenu.menu(href: "/Users/jun/other/a.swift", label: "a", workspaceRoot: "/repo", canOpenFile: false))
        XCTAssertEqual(outside.actions, [.copyFullPath("/Users/jun/other/a.swift")], "no file screen, no Open in file viewer")
        let noRoot = try XCTUnwrap(ThreadFeedLinkMenu.menu(href: "docs/notes.md", label: "notes", workspaceRoot: nil, canOpenFile: true))
        XCTAssertEqual(noRoot.title, "docs/notes.md")
        XCTAssertEqual(noRoot.actions, [.copyRelativePath("docs/notes.md"), .open(href: "docs/notes.md")])
    }

    func testOtherLinksHaveNoMenu() {
        XCTAssertNil(ThreadFeedLinkMenu.menu(href: "https://example.com", label: "site", workspaceRoot: "/repo", canOpenFile: true))
        XCTAssertNil(ThreadFeedLinkMenu.menu(href: "mailto:a@b.c", label: "mail", workspaceRoot: "/repo", canOpenFile: true))
    }

    /// The menus of one paragraph, one per link in order, each link once.
    func testAParagraphCollectsItsLinkMenus() {
        let spans = InlineMarkdownParser.parse("See [notes](docs/notes.md), [the site](https://example.com) and [notes again](docs/notes.md).")
        let menus = ThreadFeedLinkMenu.menus(in: spans, workspaceRoot: "/repo", canOpenFile: true)
        XCTAssertEqual(menus.map(\.title), ["/repo/docs/notes.md"])
    }

    // MARK: P5B1-07: Tap to retry

    /// RN MarkdownImage.tsx:204-238: a failed image reads "Image unavailable · Tap to retry", "Retrying image…" meanwhile.
    func testTheFailedImageLabel() {
        XCTAssertEqual(ThreadMediaLoader.unavailableLabel(retrying: false), "Image unavailable · Tap to retry")
        XCTAssertEqual(ThreadMediaLoader.unavailableLabel(retrying: true), "Retrying image…")
    }

    /// RN MarkdownImage.tsx:171-177: a web retry adds a cache-busting query, keeping any fragment; other URLs stay as they are.
    func testAWebRetryBustsTheCache() {
        XCTAssertEqual(ThreadMediaLoader.retryURL(URL(string: "https://x.dev/a.png")!, revision: 1, stamp: 7).absoluteString, "https://x.dev/a.png?retry=7-1")
        XCTAssertEqual(ThreadMediaLoader.retryURL(URL(string: "https://x.dev/a.png?s=2#top")!, revision: 2, stamp: 7).absoluteString, "https://x.dev/a.png?s=2&retry=7-2#top")
        XCTAssertEqual(ThreadMediaLoader.retryURL(URL(fileURLWithPath: "/tmp/a.png"), revision: 1, stamp: 7), URL(fileURLWithPath: "/tmp/a.png"))
    }

    func testRetryingAFailedWorkspaceImageLoadsItAgain() async {
        var calls = 0
        let loader = ThreadMediaLoader(loadWorkspace: { path in
            calls += 1
            if calls == 1 { throw GoatCoreError.rpcFailure(message: "offline") }
            return URL(fileURLWithPath: "/tmp/\(path)")
        })
        let item = ThreadMediaItem(id: 0, title: "a", source: .workspace(path: "docs/a.png"), kind: .image)
        await loader.load(item)
        XCTAssertTrue(loader.hasFailed(item))
        await loader.load(item)
        XCTAssertEqual(calls, 1, "a plain load does not retry by itself")
        await loader.retry(item)
        XCTAssertEqual(calls, 2)
        XCTAssertFalse(loader.hasFailed(item))
        XCTAssertEqual(loader.url(for: item), URL(fileURLWithPath: "/tmp/docs/a.png"))
    }

    func testRetryingAFailedWebImageChangesItsURL() async {
        let loader = ThreadMediaLoader(loadWorkspace: nil)
        let item = ThreadMediaItem(id: 0, title: "a", source: .web(URL(string: "https://x.dev/a.png")!), kind: .image)
        loader.markFailed(item)
        XCTAssertTrue(loader.hasFailed(item))
        await loader.retry(item)
        XCTAssertFalse(loader.hasFailed(item))
        XCTAssertNotEqual(loader.url(for: item), URL(string: "https://x.dev/a.png")!)
        XCTAssertTrue(loader.url(for: item)?.absoluteString.contains("retry=") == true)
    }

    // MARK: Temporary files on failure

    /// P5A1-02 end to end: the diff stat selects its turn and the review screen opens at that section (RN ThreadFeed.tsx:159-170,
    /// reviewModel.ts:506-510). Without the selection the review opens at its default section.
    func testTheDiffStatOpensTheReviewAtItsTurn() async throws {
        let thread = GoatThreadRef(environmentId: "mac-studio", threadId: "thr-pass7-review")
        let open = try XCTUnwrap(ThreadFeedNavigation.openTurnDiff(caller: nil, navigator: navigator(registering: [.threadReview]), thread: thread))
        let unselected = ThreadReviewViewModel(thread: thread, client: PreviewGoatCoreClient())
        await unselected.load()
        XCTAssertNotEqual(unselected.selectedSectionID, "turn:2")
        open(ThreadFeedCheckpoint(runID: "r2", fileCount: 1, additions: 2, deletions: 0, turnCount: 2))
        let review = ThreadReviewViewModel(thread: thread, client: PreviewGoatCoreClient())
        await review.load()
        XCTAssertEqual(review.selectedSectionID, "turn:2")
    }

    private func shareFolders() -> Set<String> {
        let names = (try? FileManager.default.contentsOfDirectory(atPath: FileManager.default.temporaryDirectory.path)) ?? []
        return Set(names.filter { $0.hasPrefix("goat-share-") })
    }

    func testAFailedShareLeavesNoFolder() async {
        let before = shareFolders()
        let item = ThreadMediaItem(id: 0, title: "a", source: .workspace(path: "docs/a.png"), kind: .image)
        do {
            _ = try await ThreadMediaShare.shareableFile(for: item, loadedURL: URL(fileURLWithPath: "/nonexistent-\(UUID().uuidString)/a.png"))
            XCTFail("copying a missing file throws")
        } catch {}
        XCTAssertEqual(shareFolders(), before)
    }
}
