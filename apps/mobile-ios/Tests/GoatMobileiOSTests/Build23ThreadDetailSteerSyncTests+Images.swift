import CoreGraphics
import ImageIO
import Network
import SwiftUI
import UniformTypeIdentifiers
import WebKit
import XCTest
#if canImport(AppKit)
import AppKit
#endif
@testable import GoatMobileiOSCore

/// Tool screenshots and markdown images in the thread feed (Build 23 lane L5).
@MainActor
final class Build23ThreadDetailSteerSyncImagesTests: XCTestCase {
    private nonisolated static let thread = GoatThreadRef(environmentId: "env-img", threadId: "thr_img")

    // MARK: - Fixtures

    private static func png(width: Int, height: Int) throws -> Data {
        let context = try XCTUnwrap(CGContext(
            data: nil, width: width, height: height, bitsPerComponent: 8, bytesPerRow: 0,
            space: CGColorSpaceCreateDeviceRGB(), bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue
        ))
        context.setFillColor(CGColor(red: 0.2, green: 0.4, blue: 0.6, alpha: 1))
        context.fill(CGRect(x: 0, y: 0, width: width, height: height))
        let image = try XCTUnwrap(context.makeImage())
        let data = NSMutableData()
        let destination = try XCTUnwrap(CGImageDestinationCreateWithData(data, UTType.png.identifier as CFString, 1, nil))
        CGImageDestinationAddImage(destination, image, nil)
        XCTAssertTrue(CGImageDestinationFinalize(destination))
        return data as Data
    }

    /// The block the host writes for a kept screenshot (`core/tool_images.rs`).
    private static func kept(_ id: String, mime: String = "image/png") -> [String: Any] {
        ["type": "image", "mimeType": mime, "attachmentId": id, "sizeBytes": 68]
    }

    private func attachmentIDs(_ images: [ThreadToolImage]) -> [String] {
        images.compactMap { if case .attachment(let image) = $0 { image.attachmentID } else { nil } }
    }

    private func paths(_ images: [ThreadToolImage]) -> [String] {
        images.compactMap { if case .workspace(let path) = $0 { path } else { nil } }
    }

    // MARK: - Wire shapes

    func testKeptScreenshotsParseFromEveryOutputShape() throws {
        let blocks: [Any] = [Self.kept("timg_a"), ["type": "text", "text": "captured"], Self.kept("timg_b", mime: "image/jpeg")]
        for output in [blocks as Any, ["content": blocks] as [String: Any]] {
            let parsed = try XCTUnwrap(ThreadToolImageParser.output(output))
            XCTAssertEqual(attachmentIDs(parsed.images), ["timg_a", "timg_b"])
            XCTAssertEqual(parsed.text, "captured", "the image blocks leave no JSON in the output text")
        }
        let single = try XCTUnwrap(ThreadToolImageParser.output(Self.kept("timg_c")))
        XCTAssertEqual(attachmentIDs(single.images), ["timg_c"])
        XCTAssertNil(single.text)
        let structured = try XCTUnwrap(ThreadToolImageParser.output(["content": [Self.kept("timg_d")], "structuredContent": ["ok": true]]))
        XCTAssertEqual(attachmentIDs(structured.images), ["timg_d"])
        XCTAssertTrue(structured.text?.contains("ok") == true)
        XCTAssertFalse(structured.text?.contains("timg_d") == true)
        XCTAssertNil(ThreadToolImageParser.output(["content": [["type": "text", "text": "plain"]]]), "no image, no change")
    }

    func testViewedImagePathsParseInBothSpellingsAtTheTopAndInsideABlock() throws {
        let omitted: [String: Any] = ["type": "image_omitted", "mimeType": "image/png", "reason": "viewed_image_path_present", "viewedImagePath": "shots/page.png"]
        let top = try XCTUnwrap(ThreadToolImageParser.output(["viewedImagePath": "shots/page.png", "content": [omitted, ["type": "text", "text": "seen"]]]))
        XCTAssertEqual(paths(top.images), ["shots/page.png"], "one file, named twice, is drawn once")
        XCTAssertEqual(top.text, "seen")
        let block = try XCTUnwrap(ThreadToolImageParser.output(["content": [["type": "image_omitted", "viewed_image_path": " /repo/b.jpg "]]]))
        XCTAssertEqual(paths(block.images), ["/repo/b.jpg"])
        let onlyTop = try XCTUnwrap(ThreadToolImageParser.output(["viewed_image_path": "a.webp", "content": [["type": "text", "text": "read"]]]))
        XCTAssertEqual(paths(onlyTop.images), ["a.webp"])
        XCTAssertEqual(onlyTop.text, "read")
        let item = try XCTUnwrap(ThreadToolImageParser.output("Viewed image file.", itemViewedImagePath: "out/c.gif"))
        XCTAssertEqual(paths(item.images), ["out/c.gif"])
        XCTAssertEqual(item.text, "Viewed image file.")
        // The host keeps the bytes when it cannot serve the path, so the path is not drawn beside them.
        let unserveable = try XCTUnwrap(ThreadToolImageParser.output(["viewedImagePath": "/tmp/x.png", "content": [Self.kept("timg_x")]]))
        XCTAssertEqual(attachmentIDs(unserveable.images), ["timg_x"])
        XCTAssertEqual(paths(unserveable.images), [])
        for bad in ["notes.md", "a.png\nb.png", "", "https://x.dev/a.png"] {
            XCTAssertNil(ThreadToolImageParser.output(["viewedImagePath": bad]), bad)
        }
    }

    func testInlineBytesAreBoundedAndBadOnesAreDropped() throws {
        let png = try Self.png(width: 4, height: 4).base64EncodedString()
        let huge = String(repeating: "A", count: ThreadToolImageParser.maxInlineBase64Length + 4)
        let parsed = try XCTUnwrap(ThreadToolImageParser.output([
            ["type": "image", "mimeType": "image/png", "data": png],
            ["type": "image", "mimeType": "image/png", "data": huge],
            ["type": "image", "mimeType": "image/png", "data": "not base64!"],
            ["type": "image", "source": ["type": "base64", "media_type": "image/png", "data": png]],
        ]))
        XCTAssertEqual(parsed.images.count, 2)
        XCTAssertFalse(parsed.text?.contains(png) == true)
        XCTAssertFalse(parsed.text?.contains("AAAAAAAA") == true, "a refused payload is not printed either")
    }

    func testTheFeedProjectionCarriesInlineAndItemLevelScreenshots() throws {
        let lines: [[String: Any]] = [
            ["seq": 1, "type": "run.started", "runId": "run-1", "at": "2026-12-22T01:00:00.000Z"],
            ["seq": 2, "type": "item.completed", "runId": "run-1", "at": "2026-12-22T01:00:01.000Z", "item": [
                "id": "tool-1", "type": "dynamic_tool", "toolName": "view_image", "status": "completed", "input": ["path": "a.png"],
                "output": [Self.kept("timg_feed")],
            ]],
            ["seq": 3, "type": "item.completed", "runId": "run-1", "at": "2026-12-22T01:00:02.000Z", "item": [
                "id": "tool-2", "type": "dynamic_tool", "toolName": "read", "status": "completed", "input": ["path": "b.png"],
                "viewedImagePath": "shots/b.png",
            ]],
        ]
        let feed = try XCTUnwrap(LiveGoatCoreClientFeedProjection.projectFeedSource(
            lines: lines, foldedTurns: nil, messages: [], isStreamingActive: false, threadID: "t"
        ))
        let activities = feed.entries.compactMap { entry -> ThreadFeedActivity? in
            if case .activity(let activity) = entry { activity } else { nil }
        }
        let first = try XCTUnwrap(activities.first { $0.id == "tool-1" })
        XCTAssertTrue(first.canExpand)
        XCTAssertEqual(attachmentIDs(ThreadToolImageParser.output(detailText: first.detail)?.images ?? []), ["timg_feed"])
        let second = try XCTUnwrap(activities.first { $0.id == "tool-2" })
        XCTAssertTrue(second.canExpand, "a read that only names its file still opens")
        XCTAssertEqual(paths(ThreadToolImageParser.output(detailText: second.detail)?.images ?? []), ["shots/b.png"])
    }

    func testAFetchedOutputKeepsItsScreenshots() async throws {
        let cache = ThreadWorkItemDetailCache(maxEntries: 4)
        let activity = ThreadFeedActivity(id: "tool-3", createdAt: Date(), runID: "run-1", kind: .dynamicTool, lifecycle: .completed, outputOmitted: true)
        let raw = LiveGoatCoreClientProjections.encodeJSON(["turnItem": [
            "type": "dynamic_tool", "toolName": "shot",
            "output": ["content": [Self.kept("timg_lazy"), ["type": "image_omitted", "viewedImagePath": "shots/c.png"]]],
        ] as [String: Any]])
        let state = await cache.load(key: "k", activity: activity) { _, _ in raw }
        guard case .loaded(let detail) = state else { return XCTFail("\(state)") }
        XCTAssertEqual(detail.images.map(\.id), ["timg_lazy"])
        XCTAssertFalse(detail.outputText?.contains("attachmentId") == true, detail.outputText ?? "")
        XCTAssertEqual(attachmentIDs(cache.toolImages(forKey: "k")), ["timg_lazy"])
        XCTAssertEqual(paths(cache.toolImages(forKey: "k")), ["shots/c.png"])
    }

    // MARK: - Viewer

    private struct FixedLoader: SentAttachmentLoading {
        let data: Data
        func loadSentAttachment(thread: GoatThreadRef, attachment: ThreadMessageAttachment) async throws -> Data { data }
    }

    func testScreenshotsOpenOneViewerWithCopyAndShare() async throws {
        let bytes = try Self.png(width: 8, height: 6)
        let items = ThreadToolImageMedia.items(
            [.attachment(ThreadScreenCellImage(attachmentID: "timg_v")), .workspace(path: "shots/d.png")],
            loader: FixedLoader(data: bytes), thread: Self.thread
        )
        XCTAssertEqual(items.map(\.id), [0, 1])
        XCTAssertEqual(items.map(\.page), [.image, .image])
        XCTAssertEqual(items.last?.source, .workspace(path: "shots/d.png"))
        let first = try XCTUnwrap(items.first)
        XCTAssertEqual(first.actions(workspaceRoot: "/repo", canOpenFile: true), [.copyImage, .saveOrShare])
        let loader = ThreadMediaLoader(loadWorkspace: nil)
        await loader.load(first)
        let url = try XCTUnwrap(loader.actionURL(for: first))
        XCTAssertTrue(url.isFileURL)
        XCTAssertEqual(try Data(contentsOf: url), bytes)
    }

    func testScreenshotsDecodeOffTheMainThreadWithAPixelCap() async throws {
        let data = try Self.png(width: 3000, height: 2000)
        let before = GoatImageCache.shared.stats.decodedOffMainThreadCount
        let image = await ThreadWorkItemImageDecoder.decode(data)
        let size = try XCTUnwrap(image).pixelSize
        XCTAssertLessThanOrEqual(max(size.width, size.height), CGFloat(ThreadWorkItemImageDecoder.maxPixelDimension))
        XCTAssertGreaterThan(GoatImageCache.shared.stats.decodedOffMainThreadCount, before)
    }

    // MARK: - Markdown images

    private func shape(_ markdown: String) -> [String] {
        ThreadMarkdownProseGroupBuilder.group(blocks: MarkdownBlockParser.parse(markdown)).map { segment in
            switch segment {
            case .proseGroup(_, let entries):
                "text:" + entries.map { entry in
                    switch entry {
                    case .syntheticParagraph(_, let text): text
                    case .block(.paragraph(_, let text)): text
                    case .block: "block"
                    }
                }.joined(separator: "+")
            case .images(_, let images): "images:" + images.map(\.source).joined(separator: ",")
            case .block: "block"
            case .artifactTemplate: "template"
            }
        }
    }

    func testImagesInsideAParagraphKeepTheReadingOrder() {
        XCTAssertEqual(shape("Before ![a](a.png) middle ![b](b.png) ![c](c.png) after"), [
            "text:Before", "images:a.png", "text:middle", "images:b.png,c.png", "text:after",
        ])
        XCTAssertEqual(shape("![a](a.png)\nThe caption"), ["images:a.png", "text:The caption"])
        let segments = ThreadMarkdownProseGroupBuilder.group(blocks: MarkdownBlockParser.parse("Lead\n\nSee ![a](a.png) now"))
        XCTAssertEqual(segments.map(\.id).count, Set(segments.map(\.id)).count, "segment ids stay unique")
    }

    func testImageSyntaxInCodeLinksAndEscapesStaysText() {
        for markdown in ["Write `![alt](a.png)` here", "A [![badge](b.png)](https://x.dev) link", "Literal \\![a](a.png) text"] {
            XCTAssertEqual(shape(markdown), ["text:" + markdown], markdown)
        }
        XCTAssertEqual(shape("`x` then ![a](a.png)"), ["text:`x` then", "images:a.png"])
    }

    #if canImport(AppKit)
    private func size(_ phase: ThreadMarkdownImageSlot.Phase, width: CGFloat) -> CGSize {
        NSHostingController(rootView: ThreadMarkdownImageSlot(phase: phase)).sizeThatFits(in: CGSize(width: width, height: 10_000))
    }

    func testTheImageFrameKeepsOneSizeInEveryState() async throws {
        let tallData = try Self.png(width: 100, height: 900)
        let decoded = await ThreadWorkItemImageDecoder.decode(tallData)
        let tall = try XCTUnwrap(decoded)
        let phases: [ThreadMarkdownImageSlot.Phase] = [
            .loading, .loaded(tall), .failed, .retrying, .svg(URL(fileURLWithPath: "/nonexistent.svg")),
        ]
        for (width, expected) in [(CGFloat(320), CGSize(width: 320, height: 180)), (900, CGSize(width: 480, height: 270))] {
            for phase in phases {
                let measured = size(phase, width: width)
                XCTAssertEqual(measured.width, expected.width, accuracy: 1, "\(phase)")
                XCTAssertEqual(measured.height, expected.height, accuracy: 1, "\(phase)")
            }
        }
    }
    #endif

    // MARK: - Data URLs

    private static let svg = "<svg xmlns='http://www.w3.org/2000/svg' width='10' height='10'><rect width='10' height='10'/></svg>"

    private func dataItems(_ source: String) -> [ThreadMediaItem] {
        ThreadMediaItem.gallery([ThreadMarkdownImage(alt: "", source: source)], canLoadWorkspace: false)
    }

    func testDataImagesAreBoundedAndMalformedOnesAreRefused() throws {
        let png = try Self.png(width: 4, height: 4)
        let encoded = try XCTUnwrap(Self.svg.addingPercentEncoding(withAllowedCharacters: .alphanumerics))
        for good in [
            "data:image/png;base64," + png.base64EncodedString(),
            "DATA:image/PNG;base64," + png.base64EncodedString(),
            "data:image/svg+xml;base64," + Data(Self.svg.utf8).base64EncodedString(),
            "data:image/svg+xml;utf8," + encoded,
        ] {
            XCTAssertNoThrow(try ThreadDataImage.decode(good), good)
            XCTAssertEqual(dataItems(good).count, 1, good)
        }
        XCTAssertEqual(try ThreadDataImage.decode("data:image/png;base64," + png.base64EncodedString()).data, png)
        let oversized = "data:image/png;base64," + String(repeating: "A", count: ThreadDataImage.maxSourceLength)
        for bad in [
            "data:text/html;base64,PGI+", "data:image/png,rawbytes", "data:image/png;base64,", "data:image/png;base64",
            "data:image/png;base64,@@@@", "data:image/png;base64," + Data("not a png".utf8).base64EncodedString(),
            "data:image/svg+xml;utf8,hello", oversized,
        ] {
            XCTAssertThrowsError(try ThreadDataImage.decode(bad), String(bad.prefix(60)))
        }
        XCTAssertEqual(dataItems(oversized).count, 0)
        XCTAssertEqual(dataItems("data:text/html;base64,PGI+").count, 0)
        let label = ThreadMarkdownImage(alt: "", source: oversized).fallbackLabel
        XCTAssertLessThan(label.count, 80, "a refused data URL is never printed")
    }

    func testADataImageLoadsThroughTheViewerLoader() async throws {
        let png = try Self.png(width: 4, height: 4)
        let good = try XCTUnwrap(dataItems("data:image/png;base64," + png.base64EncodedString()).first)
        let bad = try XCTUnwrap(dataItems("data:image/png;base64,QUJD").first)
        let loader = ThreadMediaLoader(loadWorkspace: nil)
        await loader.load(good)
        await loader.load(bad)
        XCTAssertEqual(try Data(contentsOf: XCTUnwrap(loader.url(for: good))), png)
        XCTAssertNil(loader.url(for: bad))
        XCTAssertTrue(loader.hasFailed(bad))
    }

    // MARK: - SVG

    func testAWorkspaceSVGDrawsAsAnImageOnTheSafePage() throws {
        let item = try XCTUnwrap(ThreadMediaItem.gallery([ThreadMarkdownImage(alt: "d", source: "docs/diagram.svg")], canLoadWorkspace: true).first)
        XCTAssertEqual(item.page, .svg)
        XCTAssertFalse(item.drawsAsFileRow)
        XCTAssertFalse(item.actions(workspaceRoot: "/repo", canOpenFile: true).contains(.copyImage))
        XCTAssertEqual(ThreadMediaItem.webPreview(for: URL(string: "https://x.dev/logo.svg")!)?.page, .webView)
    }

    func testTheSVGDocumentAllowsNoScriptAndNoLoads() {
        let hostile = "<svg xmlns='http://www.w3.org/2000/svg'><script>alert(1)</script></svg>"
        let document = ThreadSafeSVG.document(Data(hostile.utf8))
        XCTAssertTrue(document.contains("default-src 'none'"))
        XCTAssertTrue(document.contains("<img"))
        XCTAssertFalse(document.contains("<script"), "the file is only ever an image source")
        let configuration = ThreadSafeSVG.makeConfiguration()
        XCTAssertFalse(configuration.defaultWebpagePreferences.allowsContentJavaScript)
        XCTAssertFalse(configuration.websiteDataStore.isPersistent)
        XCTAssertTrue(ThreadSafeSVG.allows(URL(string: "about:blank")))
        XCTAssertFalse(ThreadSafeSVG.allows(URL(string: "https://x.dev/")))
        XCTAssertFalse(ThreadSafeSVG.allows(URL(string: "file:///etc/hosts")))
    }

    private final class RequestCounter: @unchecked Sendable {
        private let lock = NSLock()
        private var value = 0
        var count: Int { lock.withLock { value } }
        func add() { lock.withLock { value += 1 } }
    }

    private func waitUntil(_ condition: () -> Bool, seconds: Double = 10) async {
        let deadline = Date().addingTimeInterval(seconds)
        while !condition(), Date() < deadline {
            try? await Task.sleep(for: .milliseconds(20))  // discipline-allow: test-fixed-sleep bounded poll
        }
    }

    /// Counts every TCP connection, and apart from that every connection that sends a request.
    private func countingServer(
        _ connections: RequestCounter, requests: RequestCounter? = nil
    ) async throws -> (listener: NWListener, base: String) {
        let listener = try NWListener(using: .tcp, on: .any)
        listener.newConnectionHandler = { connection in
            connections.add()
            guard let requests else { return connection.cancel() }
            connection.start(queue: .global())
            connection.receive(minimumIncompleteLength: 1, maximumLength: 1024) { data, _, _, _ in
                if data?.isEmpty == false { requests.add() }
                connection.cancel()
            }
        }
        listener.start(queue: .global())
        await waitUntil { (listener.port?.rawValue ?? 0) != 0 }
        return (listener, "http://127.0.0.1:\(try XCTUnwrap(listener.port?.rawValue))")
    }

    /// Local listeners count connections. A plain web view reaches its own one first, so a zero for the safe view means
    /// something.
    func testAHostileSVGReachesNoServer() async throws {
        let controlRequests = RequestCounter()
        let connections = RequestCounter()
        let requests = RequestCounter()
        let controlServer = try await countingServer(controlRequests)
        let server = try await countingServer(connections, requests: requests)
        defer {
            controlServer.listener.cancel()
            server.listener.cancel()
        }
        let base = server.base
        let hostile = """
        <svg xmlns='http://www.w3.org/2000/svg' xmlns:xlink='http://www.w3.org/1999/xlink' width='20' height='20'>
        <style>@import url('\(base)/style.css'); rect { fill: url('\(base)/fill.svg#a'); }</style>
        <image href='\(base)/image.png' width='10' height='10'/>
        <image xlink:href='\(base)/xlink.png' width='10' height='10'/>
        <rect width='10' height='10'/><script>new Image().src='\(base)/script.png'</script></svg>
        """
        let control = WKWebView(frame: CGRect(x: 0, y: 0, width: 100, height: 100))
        control.loadHTMLString("<img src='\(controlServer.base)/control.png'>", baseURL: nil)
        await waitUntil { controlRequests.count > 0 }
        XCTAssertGreaterThan(controlRequests.count, 0, "the control request arrives")
        control.stopLoading()

        let view = ThreadSafeSVG.makeWebView()
        view.frame = CGRect(x: 0, y: 0, width: 100, height: 100)
        view.loadHTMLString(ThreadSafeSVG.document(Data(hostile.utf8)), baseURL: nil)
        await waitUntil { !view.isLoading }
        try await Task.sleep(for: .seconds(1))  // discipline-allow: test-fixed-sleep a set time in which nothing may happen
        XCTAssertEqual(connections.count, 0, "the SVG loaded something over the network")

        view.load(URLRequest(url: try XCTUnwrap(URL(string: base + "/navigate"))))
        try await Task.sleep(for: .seconds(1))  // discipline-allow: test-fixed-sleep a set time in which nothing may happen
        // WebKit may open the connection before it asks the policy; no request may follow.
        XCTAssertEqual(requests.count, 0, "the view navigated away from its own document")
    }
}
