import CoreGraphics
import Foundation
import ImageIO
import SwiftUI
import UniformTypeIdentifiers
import XCTest
@testable import GoatMobileiOSCore

/// Build 23 lane L8: tool screenshots (IC-01, IC-02), workspace media disk lookup (IC-05), images inside text
/// paragraphs (IC-06), animated GIFs (IC-12), real cache size and clearing (IC-13, IC-16), 24 hour cleanup (IC-17) and
/// media purge when a machine is removed (IC-19).
final class Build23StorageMediaCacheTests: XCTestCase {
    private static let envID = "env-b23-l8"
    private static let otherEnvID = "env-b23-l8-other"
    private static let threadID = "thr_b23_l8"

    private final class Counter: @unchecked Sendable {
        private let lock = NSLock()
        private var stored = 0
        var value: Int { lock.withLock { stored } }
        @discardableResult func increment() -> Int { lock.withLock { stored += 1; return stored } }
    }

    private final class Box<Value: Sendable>: @unchecked Sendable {
        private let lock = NSLock()
        private var stored: Value
        init(_ value: Value) { stored = value }
        var value: Value {
            get { lock.withLock { stored } }
            set { lock.withLock { stored = newValue } }
        }
    }

    // MARK: - Harness

    private func makeClient() async throws -> (LiveGoatCoreClient, FakeNativeClientBridge) {
        let bridge = FakeNativeClientBridge()
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        store.savePairedMachines([Self.envID, Self.otherEnvID].map { env in
            PersistedPairedMachineRecord(
                environmentID: env, nodeID: "node-\(env)", displayName: env,
                remoteNoisePubB64: Data(repeating: 0x42, count: 32).base64EncodedString(),
                relays: ["https://relay.example.test"], direct: [], hostAddress: "", routeKindRaw: "pen_relay"
            )
        })
        let client = LiveGoatCoreClient(bridge: bridge, machineStore: store, enableNetworkMonitor: false)
        _ = try await client.loadWorkspaceSnapshot()
        for env in [Self.envID, Self.otherEnvID] {
            let node = "node-\(env)"
            if !bridge.openedSockets.contains(where: { $0.nodeID == node }) { _ = try await client.reconnectMachine(id: env) }
            let socket = try XCTUnwrap(bridge.openedSockets.last(where: { $0.nodeID == node })?.socketID)
            bridge.emitInboundFrame(
                environmentID: env, socketID: socket,
                rawJSON: #"{"type":"phone_hello","scopes":["orchestration:read","orchestration:operate","filesystem:read"]}"#
            )
            bridge.emitInboundFrame(
                environmentID: env, socketID: socket,
                rawJSON: #"{"type":"card_changed","card":{"id":"\#(Self.threadID)","title":"Media","workspace":{"root":"/repo"},"updatedAt":"2026-12-22T06:00:00Z"}}"#
            )
        }
        return (client, bridge)
    }

    private func scoped(_ env: String = envID) -> String { "\(env)::\(Self.threadID)" }

    private func activity(detail: String? = nil, lifecycle: ThreadFeedLifecycle = .completed) -> ThreadFeedActivity {
        ThreadFeedActivity(
            id: "item-1", createdAt: Date(timeIntervalSince1970: 0), runID: "run-1",
            kind: .dynamicTool, lifecycle: lifecycle, label: "Read", detail: detail
        )
    }

    private func parse(_ json: String) throws -> ThreadWorkItemFetchedDetail {
        try XCTUnwrap(ThreadWorkItemDetailParser.parse(rawJSON: json, activity: activity()))
    }

    // MARK: - IC-01 / IC-02: tool screenshots

    func testHostStoredAttachmentImageBlocksAreExposed() throws {
        let detail = try parse(#"""
        {"turnItem":{"id":"item-1","type":"dynamic_tool","toolName":"screenshot","output":{"content":[
          {"type":"text","text":"Captured"},
          {"type":"image","mimeType":"image/jpeg","attachmentId":"timg_0a1b2c","sizeBytes":4321}
        ]}}}
        """#)
        guard case .attachment(let image)? = detail.images.first else { return XCTFail("expected an attachment image, got \(detail.images)") }
        XCTAssertEqual(detail.images.count, 1)
        XCTAssertEqual(image.attachmentID, "timg_0a1b2c")
        XCTAssertEqual(image.mimeType, "image/jpeg")
        XCTAssertEqual(image.byteLen, 4321)
        XCTAssertEqual(detail.outputText, "Captured")
    }

    func testOmittedImageWithViewedPathIsExposedAndItsJSONIsNotShown() throws {
        let detail = try parse(#"""
        {"turnItem":{"id":"item-1","type":"dynamic_tool","toolName":"Read","output":{"viewedImagePath":"/repo/shots/a.png","content":[
          {"type":"text","text":"Read image"},
          {"type":"image_omitted","mimeType":"image/png","reason":"viewed_image_path_present","viewedImagePath":"/repo/shots/a.png"}
        ]}}}
        """#)
        XCTAssertEqual(detail.images.count, 1)
        XCTAssertEqual(detail.outputText, "Read image")
    }

    func testInlineOutputThatNamesImagesFetchesItsDetail() {
        let inline = #"{"content":[{"attachmentId":"timg_1","mimeType":"image/png","type":"image"}]}"#
        XCTAssertTrue(activity(detail: inline).needsLazyDetailFetch)
        XCTAssertFalse(activity(detail: inline, lifecycle: .inProgress).needsLazyDetailFetch)
        XCTAssertFalse(activity(detail: #"{"ok":true}"#).needsLazyDetailFetch)
        XCTAssertFalse(activity(detail: "attachmentId in plain text").needsLazyDetailFetch)
    }

    // MARK: - IC-05: workspace media disk lookup

    func testToolOutputCannotNameAWorkspacePathAsAnAttachment() throws {
        let forged = ThreadViewedImageReference.attachmentID(itemID: "x", path: "/etc/secret.png")
        let detail = try parse(#"{"item":{"type":"dynamic_tool","output":[{"type":"text","text":"t"},{"type":"image","mimeType":"image/png","attachmentId":"\#(forged)"}]}}"#)
        XCTAssertTrue(detail.images.isEmpty)
    }

    func testViewedPathOnTheItemIsUsedOnlyWithoutImageBlocks() throws {
        let alone = try parse(#"{"item":{"type":"dynamic_tool","viewedImagePath":"/repo/a:b.png","output":"done"}}"#)
        XCTAssertEqual(alone.images.map(\.id), [ThreadViewedImageReference.attachmentID(itemID: "item-1", path: "/repo/a:b.png")])
        let stored = try parse(#"{"item":{"type":"dynamic_tool","viewedImagePath":"/tmp/a.png","output":{"content":[{"type":"image","mimeType":"image/png","attachmentId":"timg_1"}]}}}"#)
        XCTAssertEqual(stored.images.map(\.id), ["timg_1"])
        let text = try parse(#"{"item":{"type":"dynamic_tool","viewedImagePath":"/repo/notes.txt","output":"done"}}"#)
        XCTAssertTrue(text.images.isEmpty)
    }

    func testOmittedImageWithoutAPathSaysSo() throws {
        let detail = try parse(#"{"item":{"type":"dynamic_tool","output":[{"type":"text","text":"t"},{"type":"image_omitted","mimeType":"image/png","reason":"not_kept"}]}}"#)
        XCTAssertTrue(detail.images.isEmpty)
        XCTAssertEqual(detail.outputText, "t\n[image not available]")
    }

    func testViewedImageLoadsThroughTheAttachmentLoader() async throws {
        let (client, bridge) = try await makeClient()
        let requested = Box("")
        bridge.rpcResponder = { method, params in
            guard method == "workspace_asset_url" else { return (true, "{}", nil) }
            requested.value = (LiveGoatCoreClientProjections.parseJSONObject(params)?["relativePath"] as? String) ?? ""
            return (true, #"{"assetUrl":{"relativeUrl":"/api/assets/tok/a.png","expiresAt":9999999999999,"fileRevision":"\#(UUID().uuidString)"}}"#, nil)
        }
        bridge.penHttpFetchHandler = { _, _ in PenHttpBinaryResponse(status: 200, data: Data([9, 8, 7])) }
        let id = ThreadViewedImageReference.attachmentID(itemID: "item:1", path: "/repo/shots/a.png")
        let data = try await client.loadSentAttachment(
            thread: GoatThreadRef(environmentId: Self.envID, threadId: scoped()),
            attachment: ThreadMessageAttachment(id: id, kind: .image, name: "screen.png", mimeType: "image/png", sizeBytes: 0)
        )
        XCTAssertEqual(data, Data([9, 8, 7]))
        XCTAssertEqual(requested.value, "shots/a.png")
    }

    // MARK: - IC-05: workspace media disk lookup

    func testWorkspaceMediaDownloadsOncePerFileRevision() async throws {
        let (client, bridge) = try await makeClient()
        let downloads = Counter()
        let revision = Box("rev-1")
        let name = "\(UUID().uuidString).png"
        bridge.rpcResponder = { method, _ in
            guard method == "workspace_asset_url" else { return (true, "{}", nil) }
            return (true, #"{"assetUrl":{"relativeUrl":"/api/assets/tok/\#(name)","expiresAt":9999999999999,"fileRevision":"\#(revision.value)"}}"#, nil)
        }
        bridge.penHttpFetchHandler = { _, _ in
            PenHttpBinaryResponse(status: 200, data: Data("bytes-\(downloads.increment())".utf8))
        }
        let first = try await client.loadWorkspaceMedia(threadID: scoped(), path: name)
        let second = try await client.loadWorkspaceMedia(threadID: scoped(), path: name)
        XCTAssertEqual(first, second)
        XCTAssertEqual(downloads.value, 1, "the same revision must come from disk")

        revision.value = "rev-2"
        let edited = try await client.loadWorkspaceMedia(threadID: scoped(), path: name)
        XCTAssertEqual(downloads.value, 2, "an edited file must be downloaded again")
        XCTAssertEqual(try Data(contentsOf: edited), Data("bytes-2".utf8))
        for url in [first, edited] { try? FileManager.default.removeItem(at: url) }
    }

    // MARK: - IC-06: images inside text paragraphs

    // MARK: - C-Gate findings

    func testOmittedImageMustBeAnImageFile() throws {
        let detail = try parse(#"{"item":{"type":"dynamic_tool","output":[{"type":"text","text":"t"},{"type":"image_omitted","viewedImagePath":"build/data.sqlite"}]}}"#)
        XCTAssertTrue(detail.images.isEmpty)
        XCTAssertEqual(detail.outputText, "t\n[image not available]")
    }

    /// The feed's own projection makes the inline text. The row shows that text when the detail has none, so an output
    /// that is only a picture must answer with empty text.
    func testPictureOnlyInlineOutputLeavesNoJSONUnderThePicture() throws {
        let output: [String: Any] = ["content": [["type": "image", "mimeType": "image/png", "attachmentId": "timg_1"]]]
        let inline = activity(detail: LiveGoatCoreClientFeedProjection.projectedTextValue(output))
        XCTAssertTrue(inline.needsLazyDetailFetch)
        let raw = LiveGoatCoreClientProjections.encodeJSON(["item": ["type": "dynamic_tool", "output": output]])
        let detail = try XCTUnwrap(ThreadWorkItemDetailParser.parse(rawJSON: raw, activity: inline))
        XCTAssertEqual(detail.images.map(\.id), ["timg_1"])
        XCTAssertEqual(detail.outputText, "")
    }

    func testCodeThatLooksLikeAnImageIsNotDrawn() {
        let code = "![a](https://example.test/x.png)"
        let text = RustRichMarkdownTextDTO(
            text: code + " b",
            runs: [
                .init(kind: .code, style: 0, linkIndex: nil, imageIndex: nil, mathIndex: nil, byteStart: 0, byteEnd: code.utf8.count),
                .init(kind: .image, style: 0, linkIndex: nil, imageIndex: 0, mathIndex: nil, byteStart: code.utf8.count + 1, byteEnd: code.utf8.count + 2),
            ],
            links: [.init(href: "https://example.test/y.png", target: .web(url: "https://example.test/y.png"))], mathRanges: []
        )
        let doc = RustRichMarkdownDocumentDTO(blocks: [.init(id: 0, nodes: [.init(parent: nil, depth: 0, kind: .paragraph(text: text))])])
        let parsed = RustRichMarkdownBridge.project(document: doc, preserveSoftBreaks: true)
        let drawn = ThreadMarkdownProseGroupBuilder.group(blocks: parsed.blocks, inlineSpansByBlockID: parsed.inlineSpansByBlockID).flatMap { segment -> [String] in
            if case .images(_, let images) = segment { return images.map(\.source) }
            return []
        }
        XCTAssertEqual(drawn, ["https://example.test/y.png"], "the real image beside the code is drawn")
    }

    func testAParagraphOfOnlyCodeThatLooksLikeAnImageIsNotDrawn() {
        let code = "![a](https://example.test/x.png)"
        let text = RustRichMarkdownTextDTO(
            text: code,
            runs: [.init(kind: .code, style: 0, linkIndex: nil, imageIndex: nil, mathIndex: nil, byteStart: 0, byteEnd: code.utf8.count)],
            links: [], mathRanges: []
        )
        let doc = RustRichMarkdownDocumentDTO(blocks: [.init(id: 0, nodes: [.init(parent: nil, depth: 0, kind: .paragraph(text: text))])])
        let parsed = RustRichMarkdownBridge.project(document: doc, preserveSoftBreaks: true)
        XCTAssertEqual(
            ThreadMarkdownProseGroupBuilder.group(blocks: parsed.blocks, inlineSpansByBlockID: parsed.inlineSpansByBlockID),
            [.proseGroup(id: "prose-b-0", entries: [.block(.paragraph(id: 0, text: code))])]
        )
    }

    func testDownloadThatEndsAfterItsMachineWasRemovedKeepsNoFile() async throws {
        let (client, bridge) = try await makeClient()
        bridge.penHttpFetchHandler = { _, _ in
            client.lock.withLock { _ = client.pairedMachines.removeValue(forKey: Self.envID) }
            return PenHttpBinaryResponse(status: 200, contentType: "image/png", data: Data([1, 2]))
        }
        do {
            let file = try await client.downloadMediaFile(
                environmentId: Self.envID, path: "/api/media-gen/file/late", fileName: "late.png", mimeType: "image/png",
                imageCache: GoatImageCache(diskCache: nil)
            )
            try? FileManager.default.removeItem(at: file.localFileURL)
            XCTFail("a removed machine's media must not be written")
        } catch {}
    }

    func testMachinePurgeEmptiesTheURLCaches() async throws {
        let (base, root) = try makeStorage()
        let responses = URLCache(memoryCapacity: 4 << 20, diskCapacity: 32 << 20, directory: root.appendingPathComponent("urlcache"))
        let request = URLRequest(url: try XCTUnwrap(URL(string: "https://example.test/thumb.png")))
        let response = try XCTUnwrap(HTTPURLResponse(url: try XCTUnwrap(request.url), statusCode: 200, httpVersion: nil, headerFields: ["Cache-Control": "max-age=9999"]))
        responses.storeCachedResponse(CachedURLResponse(response: response, data: Data([1])), for: request)
        XCTAssertNotNil(responses.cachedResponse(for: request))
        let storage = GoatClientCacheStorage(
            cachesDirectory: base.cachesDirectory, temporaryDirectory: base.temporaryDirectory, imageCache: base.imageCache,
            sentAttachmentCache: base.sentAttachmentCache, urlCaches: { [responses] }
        )
        await storage.removeMachineFiles(environmentID: Self.envID)
        for _ in 0..<200 where responses.cachedResponse(for: request) != nil {
            // discipline-allow: test-fixed-sleep bounded poll, URLCache clears in the background, no child process
            try await Task.sleep(nanoseconds: 50_000_000)
        }
        XCTAssertNil(responses.cachedResponse(for: request))
    }

    func testFileScreenAndViewerDrawTheAnimatedView() throws {
        let sources = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent()
            .deletingLastPathComponent().appendingPathComponent("Sources/Features")
        for file in ["DevTools/Files/FileScreen.swift", "Media/Viewer/ImageLightboxView.swift", "Threads/Detail/ThreadMarkdownImageSlot.swift"] {
            let source = try String(contentsOf: sources.appendingPathComponent(file), encoding: .utf8)
            XCTAssertTrue(source.contains("GoatAnimatedImageView(image:"), file)
            XCTAssertFalse(source.contains(".swiftUIImage"), file)
        }
    }

    // MARK: - IC-06: images inside text paragraphs

    private func mixedParagraph() -> RustRichMarkdownDocumentDTO {
        let text = RustRichMarkdownTextDTO(
            text: "Before shot after",
            runs: [
                .init(kind: .text, style: 0, linkIndex: nil, imageIndex: nil, mathIndex: nil, byteStart: 0, byteEnd: 7),
                .init(kind: .image, style: 0, linkIndex: nil, imageIndex: 0, mathIndex: nil, byteStart: 7, byteEnd: 11),
                .init(kind: .text, style: 0, linkIndex: nil, imageIndex: nil, mathIndex: nil, byteStart: 11, byteEnd: 17),
            ],
            links: [.init(href: "https://example.test/shot.png", target: .web(url: "https://example.test/shot.png"))],
            mathRanges: []
        )
        return RustRichMarkdownDocumentDTO(blocks: [.init(id: 4, nodes: [.init(parent: nil, depth: 0, kind: .paragraph(text: text))])])
    }

    func testMixedParagraphDrawsItsImageBetweenItsText() {
        let parsed = RustRichMarkdownBridge.project(document: mixedParagraph(), preserveSoftBreaks: true)
        let texts = parsed.blocks.map { block -> String in
            if case .paragraph(_, let text) = block { return text }
            return "other"
        }
        XCTAssertEqual(texts, ["Before", "![shot](https://example.test/shot.png)", "after"])
    }

    // MARK: - IC-13 / IC-16: real size and real clearing

    func testSplitParagraphKeepsUniqueStableIDsAndSpans() {
        let parsed = RustRichMarkdownBridge.project(document: mixedParagraph(), preserveSoftBreaks: true)
        XCTAssertEqual(parsed.blocks.map(\.id), [4, -400_001, -400_002])
        XCTAssertEqual(parsed.inlineSpansByBlockID[4], [.text("Before")])
        XCTAssertEqual(parsed.inlineSpansByBlockID[-400_002], [.text("after")])
        let segments = ThreadMarkdownProseGroupBuilder.group(blocks: parsed.blocks, inlineSpansByBlockID: parsed.inlineSpansByBlockID)
        XCTAssertEqual(segments.count, 3)
        guard case .images(_, let images) = segments[1] else { return XCTFail("the middle segment must draw the image") }
        XCTAssertEqual(images, [ThreadMarkdownImage(alt: "shot", source: "https://example.test/shot.png")])
    }

    func testUnsafeImageStaysText() {
        let text = RustRichMarkdownTextDTO(
            text: "See pic",
            runs: [
                .init(kind: .text, style: 0, linkIndex: nil, imageIndex: nil, mathIndex: nil, byteStart: 0, byteEnd: 4),
                .init(kind: .image, style: 0, linkIndex: nil, imageIndex: 0, mathIndex: nil, byteStart: 4, byteEnd: 7),
            ],
            links: [.init(href: "javascript:x", target: .blocked(isDangerous: true))], mathRanges: []
        )
        let doc = RustRichMarkdownDocumentDTO(blocks: [.init(id: 0, nodes: [.init(parent: nil, depth: 0, kind: .paragraph(text: text))])])
        XCTAssertEqual(RustRichMarkdownBridge.project(document: doc, preserveSoftBreaks: true).blocks, [.paragraph(id: 0, text: "See pic")])
    }

    // MARK: - IC-12: animated GIF

    /// 4x4, plays forever. Frame 0 is red for 0.2 s; frame 1 only sets the top left pixel to blue and gives no delay.
    private static let gif = Data(base64Encoded: "R0lGODlhBAAEAJEAAP8AAAAA/wAAAP///yH/C05FVFNDQVBFMi4wAwEAAAAh+QQEFAAAACwAAAAABAAEAAACCgQIECBAgAABAgUAIfkEBAAAAAAsAAAAAAEAAQAAAgJMAQA7")!

    private func rgb(_ image: CGImage, x: Int, y: Int) throws -> [UInt8] {
        var bytes = [UInt8](repeating: 0, count: image.width * image.height * 4)
        let context = try XCTUnwrap(CGContext(
            data: &bytes, width: image.width, height: image.height, bitsPerComponent: 8, bytesPerRow: image.width * 4,
            space: CGColorSpaceCreateDeviceRGB(), bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue
        ))
        context.draw(image, in: CGRect(x: 0, y: 0, width: image.width, height: image.height))
        let start = (y * image.width + x) * 4
        return Array(bytes[start..<(start + 3)])
    }

    func testAnimatedGIFKeepsItsFramesAndTiming() async throws {
        let cache = GoatImageCache(diskCache: nil)
        let decoded = await cache.decode(data: Self.gif)
        let animation = try XCTUnwrap(decoded?.animation)
        XCTAssertEqual(animation.frameCount, 2)
        XCTAssertEqual(animation.loopCount, 0)
        XCTAssertEqual(animation.frameDurations[0], 0.2, accuracy: 0.001)
        XCTAssertEqual(animation.frameDurations[1], 0.1, accuracy: 0.001)
        XCTAssertEqual([0, 0.1, 0.25, 0.35, 0.55].map { animation.position(at: $0).index }, [0, 0, 1, 0, 1])
        XCTAssertEqual(try XCTUnwrap(animation.position(at: 0.35).end), 0.5, accuracy: 0.001)
        let second = try XCTUnwrap(animation.frame(at: 1))
        XCTAssertEqual(try rgb(second, x: 0, y: 0), [0, 0, 255])
        XCTAssertEqual(try rgb(second, x: 3, y: 3), [255, 0, 0], "a partial frame must be drawn over the one before it")
        XCTAssertNil(animation.frame(at: 2))
    }

    #if os(macOS)
    /// 160x90, the shape of the feed's image frame. It turns from red to blue and back every 0.1 s.
    private static func wideGIF() throws -> Data {
        let data = NSMutableData()
        let destination = try XCTUnwrap(CGImageDestinationCreateWithData(data, "com.compuserve.gif" as CFString, 2, nil))
        CGImageDestinationSetProperties(destination, [kCGImagePropertyGIFDictionary: [kCGImagePropertyGIFLoopCount: 0]] as CFDictionary)
        for color in [CGColor(red: 1, green: 0, blue: 0, alpha: 1), CGColor(red: 0, green: 0, blue: 1, alpha: 1)] {
            let context = try XCTUnwrap(CGContext(
                data: nil, width: 160, height: 90, bitsPerComponent: 8, bytesPerRow: 0,
                space: CGColorSpaceCreateDeviceRGB(), bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue
            ))
            context.setFillColor(color)
            context.fill(CGRect(x: 0, y: 0, width: 160, height: 90))
            CGImageDestinationAddImage(
                destination, try XCTUnwrap(context.makeImage()),
                [kCGImagePropertyGIFDictionary: [kCGImagePropertyGIFDelayTime: 0.1]] as CFDictionary
            )
        }
        XCTAssertTrue(CGImageDestinationFinalize(destination))
        return data as Data
    }

    /// The colours a playing GIF must show. A Mac with Reduce Motion on, as CI runners can be, keeps the first frame.
    @MainActor
    private func assertPlays(_ colours: Set<[UInt8]>, line: UInt = #line) {
        if NSWorkspace.shared.accessibilityDisplayShouldReduceMotion {
            XCTAssertEqual(colours.subtracting([[0, 0], [1, 1]]), [[1, 0]], "Reduce Motion keeps the first frame", line: line)
        } else {
            XCTAssertTrue(colours.isSuperset(of: [[1, 0], [0, 1]]), "Reduce Motion is off: \(colours)", line: line)
        }
    }

    /// Shows the view in a window and returns the distinct colours of one pixel, by default near its top left corner.
    @MainActor
    private func topLeftColours(of view: some View, atCentre: Bool = false) async throws -> Set<[UInt8]> {
        let host = NSHostingView(rootView: view.frame(width: 40, height: 40))
        host.frame = CGRect(x: 0, y: 0, width: 40, height: 40)
        let window = NSWindow(contentRect: host.frame, styleMask: .borderless, backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.contentView = host
        window.orderFrontRegardless()
        defer { window.close() }
        var seen: Set<[UInt8]> = []
        for _ in 0..<60 where seen.count < 2 {
            // discipline-allow: test-fixed-sleep bounded poll of rendered pixels, no child process
            try await Task.sleep(nanoseconds: 25_000_000)
            let bitmap = try XCTUnwrap(host.bitmapImageRepForCachingDisplay(in: host.bounds))
            host.cacheDisplay(in: host.bounds, to: bitmap)
            let shown = try XCTUnwrap(bitmap.cgImage)
            let pixel = try rgb(shown, x: atCentre ? shown.width / 2 : 2, y: atCentre ? shown.height / 2 : 2)
            // Only the dominant channel matters: the window's colour space shifts pure red and blue.
            seen.insert([pixel[0] > 150 ? 1 : 0, pixel[2] > 150 ? 1 : 0])
        }
        return seen
    }

    @MainActor
    func testAnimatedImageViewPlaysAndCanBeHeld() async throws {
        let decoded = await GoatImageCache(diskCache: nil).decode(data: Self.gif)
        let image = try XCTUnwrap(decoded)
        let playing = try await topLeftColours(of: GoatAnimatedImageView(image: image))
        assertPlays(playing)
        let held = try await topLeftColours(of: GoatAnimatedImageView(image: image, isPlaying: false))
        XCTAssertEqual(held.subtracting([[0, 0], [1, 1]]), [[1, 0]])
    }

    @MainActor
    func testAnimatedGIFPlaysInTheThreadFeed() async throws {
        let decoded = await GoatImageCache(diskCache: nil).decode(data: try Self.wideGIF())
        let slot = ThreadMarkdownImageSlot(phase: .loaded(try XCTUnwrap(decoded)))
        let colours = try await topLeftColours(of: slot, atCentre: true)
        assertPlays(colours)
    }
    #endif

    func testGIFThatPlaysOnceStopsOnItsLastFrame() throws {
        var once = Self.gif
        let loop = try XCTUnwrap(once.range(of: Data([0x03, 0x01, 0x00, 0x00, 0x00])))
        once[loop.lowerBound + 2] = 1
        let animation = try XCTUnwrap(GoatImageAnimation(gifData: once, maxPixelDimension: 4))
        let plays = Double(animation.loopCount)
        XCTAssertGreaterThan(plays, 0)
        XCTAssertEqual(animation.position(at: animation.duration * plays + 1).index, 1)
        XCTAssertNil(animation.position(at: animation.duration * plays + 1).end)
    }

    // MARK: - IC-13 / IC-16: real size and real clearing

    private func makeStorage() throws -> (storage: GoatClientCacheStorage, root: URL) {
        let root = FileManager.default.temporaryDirectory.appendingPathComponent("b23-l8-\(UUID().uuidString)", isDirectory: true)
        let caches = root.appendingPathComponent("Caches", isDirectory: true)
        let tmp = root.appendingPathComponent("tmp", isDirectory: true)
        for url in [caches, tmp] { try FileManager.default.createDirectory(at: url, withIntermediateDirectories: true) }
        addTeardownBlock { try? FileManager.default.removeItem(at: root) }
        return (GoatClientCacheStorage(
            cachesDirectory: caches, temporaryDirectory: tmp, imageCache: GoatImageCache(diskCache: nil),
            sentAttachmentCache: SentAttachmentByteCache(diskDirectory: nil), urlCaches: { [] }
        ), root)
    }

    @discardableResult
    private func write(_ count: Int, to url: URL, age: TimeInterval = 0) throws -> URL {
        try FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
        try Data(repeating: 1, count: count).write(to: url)
        try FileManager.default.setAttributes([.modificationDate: Date(timeIntervalSinceNow: -age)], ofItemAtPath: url.path)
        return url
    }

    func testMeasureCountsOnlyTheAllowlistAndClearLeavesTheRest() async throws {
        let (client, _) = try await makeClient()
        let (storage, root) = try makeStorage()
        for (index, location) in GoatClientCacheStorage.Location.allCases.enumerated() {
            try write(1000 * (index + 1), to: try XCTUnwrap(storage.directory(for: location)).appendingPathComponent("sub/a.bin"))
        }
        let outside = try [
            "Caches/t3-composer-attachments/draft.png", "Caches/goat-pen-direct-hints/direct-hints-release.json", "tmp/goat-composer-picks/pick.png",
        ].map { try write(500, to: root.appendingPathComponent($0)) }
        // A link inside a cache folder must not lead the delete to its target.
        try FileManager.default.createSymbolicLink(
            at: try XCTUnwrap(storage.directory(for: .mediaShare)).appendingPathComponent("link"),
            withDestinationURL: root.appendingPathComponent("Caches/t3-composer-attachments")
        )

        let before = try await client.loadLibrarySettings(identity: .preview, cacheStorage: storage).storage
        XCTAssertEqual(before.volatileRenderCacheBytes, 5000)
        XCTAssertEqual(before.volatileMediaThumbnailBytes, 1000 + 2000 + 3000 + 4000 + 6000)
        XCTAssertEqual(LibraryStorageMapping.snapshot(from: before).payloadBytes, 21_000)
        let after = try await client.clearVolatileCache(cacheStorage: storage)
        XCTAssertEqual(after.totalVolatileBytes, 0)
        for url in outside { XCTAssertTrue(FileManager.default.fileExists(atPath: url.path), url.path) }
    }

    func testVideoPostersAreMeasuredAndCleared() async throws {
        let posters = try XCTUnwrap(FileVideoPosterCache.defaultDiskDirectory())
        let (storage, root) = try makeStorage()
        let poster = try write(1234, to: root.appendingPathComponent("Caches/\(posters.lastPathComponent)/poster.jpg"))
        XCTAssertEqual(storage.measure(), .init(renderBytes: 0, mediaBytes: 1234))
        await storage.clear()
        XCTAssertFalse(FileManager.default.fileExists(atPath: poster.path))
        XCTAssertEqual(storage.measure(), .init())
        // A poster's file name is a hash that does not name its machine, so removing any machine deletes them all.
        try write(1234, to: poster)
        await storage.removeMachineFiles(environmentID: Self.envID)
        XCTAssertFalse(FileManager.default.fileExists(atPath: poster.path))
    }

    func testClearReportsWhatCouldNotBeDeleted() async throws {
        let (client, _) = try await makeClient()
        let (storage, _) = try makeStorage()
        let directory = try XCTUnwrap(storage.directory(for: .workspaceMedia))
        try write(700, to: directory.appendingPathComponent("a.png"))
        try FileManager.default.setAttributes([.posixPermissions: 0o500], ofItemAtPath: directory.path)
        defer { try? FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: directory.path) }
        let after = try await client.clearVolatileCache(cacheStorage: storage)
        XCTAssertEqual(after.totalVolatileBytes, 700)
    }

    func testClearWaitsForURLCacheToDeleteItsFiles() async throws {
        let (base, root) = try makeStorage()
        let responses = URLCache(memoryCapacity: 0, diskCapacity: 32 << 20, directory: root.appendingPathComponent("urlcache"))
        let storage = GoatClientCacheStorage(
            cachesDirectory: base.cachesDirectory, temporaryDirectory: base.temporaryDirectory, imageCache: base.imageCache,
            sentAttachmentCache: base.sentAttachmentCache, urlCaches: { [responses] }
        )
        for index in 0..<4 {
            let url = try XCTUnwrap(URL(string: "https://example.test/\(index).png"))
            let response = try XCTUnwrap(HTTPURLResponse(url: url, statusCode: 200, httpVersion: nil, headerFields: ["Cache-Control": "max-age=9999"]))
            responses.storeCachedResponse(CachedURLResponse(response: response, data: Data(repeating: 1, count: 1_000_000)), for: URLRequest(url: url))
        }
        for _ in 0..<200 where storage.measure().renderBytes < 4_000_000 {
            // discipline-allow: test-fixed-sleep bounded poll until URLCache has written, no child process
            try await Task.sleep(nanoseconds: 50_000_000)
        }
        let stored = storage.measure().renderBytes
        XCTAssertGreaterThanOrEqual(stored, 4_000_000)
        await storage.clear()
        XCTAssertLessThan(storage.measure().renderBytes, stored)
    }

    func testStorageMeasuresAndClearsCacheFilesButKeepsStagedAttachments() async throws {
        let (client, _) = try await makeClient()
        let fm = FileManager.default
        let caches = try XCTUnwrap(fm.urls(for: .cachesDirectory, in: .userDomainMask).first)
        let name = "b23-l8-\(UUID().uuidString).bin"
        let clearable = [
            caches.appendingPathComponent("goat-sent-attachments"), fm.temporaryDirectory.appendingPathComponent("goat-workspace-media"),
            fm.temporaryDirectory.appendingPathComponent("goat-media-share"), fm.temporaryDirectory.appendingPathComponent("goat-workspace-assets"),
        ].map { $0.appendingPathComponent(name) }
        let staged = caches.appendingPathComponent("t3-composer-attachments").appendingPathComponent(name)
        for url in clearable + [staged] {
            try fm.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
            try Data(repeating: 7, count: 100_000).write(to: url)
        }
        defer { for url in clearable + [staged] { try? fm.removeItem(at: url) } }

        let before = try await client.loadLibrarySettings(identity: .preview).storage
        XCTAssertGreaterThanOrEqual(before.totalVolatileBytes, 400_000)
        let after = try await client.clearVolatileCache()
        for url in clearable { XCTAssertFalse(fm.fileExists(atPath: url.path), url.path) }
        XCTAssertTrue(fm.fileExists(atPath: staged.path), "staged composer attachments are user data")
        let measuredAgain = try await client.loadLibrarySettings(identity: .preview).storage
        XCTAssertEqual(after.totalVolatileBytes, measuredAgain.totalVolatileBytes)
    }

    // MARK: - IC-17: 24 hour cleanup

    #if canImport(GoatClientCore)
    /// Runs only in a build that links the Rust core.
    func testClearRemovesOfflineThreadsFromTheRustStoreAndKeepsDrafts() async throws {
        let (storage, root) = try makeStorage()
        let bridge = try UniFFINativeClientBridge(conversationsDBPath: root.appendingPathComponent("conversations.sqlite").path)
        for thread in ["thr_1", "thr_2"] {
            try bridge.saveThreadBaseline(
                environmentID: Self.envID, threadID: thread, seq: 3, payloadJSON: String(repeating: "x", count: 2000), essential: true
            )
        }
        _ = try bridge.setComposerDraftText(environmentID: Self.envID, scopeID: "thr_1", text: "unsent", nowMs: 1)
        let client = LiveGoatCoreClient(
            bridge: bridge, machineStore: NativePairedMachineStore(backend: InMemoryKeychainForRealHub()), enableNetworkMonitor: false
        )
        let before = try await client.loadLibrarySettings(identity: .preview, cacheStorage: storage).storage
        XCTAssertEqual(before.volatileOfflineThreadsBytes, 4000)
        let after = try await client.clearVolatileCache(cacheStorage: storage)
        XCTAssertEqual(after.volatileOfflineThreadsBytes, 0)
        XCTAssertNil(try bridge.loadThreadBaseline(environmentID: Self.envID, threadID: "thr_1"))
        XCTAssertEqual(try bridge.getComposerDraft(environmentID: Self.envID, scopeID: "thr_1")?.text, "unsent")
    }
    #endif

    // MARK: - IC-17: 24 hour cleanup

    func testSharingRemovesExportsOlderThanADay() async throws {
        let (client, bridge) = try await makeClient()
        let fm = FileManager.default
        let dir = fm.temporaryDirectory.appendingPathComponent("goat-media-share", isDirectory: true)
        try fm.createDirectory(at: dir, withIntermediateDirectories: true)
        let old = dir.appendingPathComponent("old-\(UUID().uuidString).png")
        try Data([1]).write(to: old)
        try fm.setAttributes([.modificationDate: Date(timeIntervalSinceNow: -25 * 3600)], ofItemAtPath: old.path)
        bridge.penHttpFetchHandler = { _, _ in PenHttpBinaryResponse(status: 200, contentType: "image/png", data: Data([1, 2])) }
        let shared = try await client.downloadMediaFile(
            environmentId: Self.envID, path: "/api/media-gen/file/abc", fileName: "a.png", mimeType: "image/png",
            imageCache: GoatImageCache(diskCache: nil)
        )
        defer { try? fm.removeItem(at: shared.localFileURL) }
        XCTAssertFalse(fm.fileExists(atPath: old.path))
        XCTAssertTrue(fm.fileExists(atPath: shared.localFileURL.path))
    }

    // MARK: - IC-19: machine removal

    func testTransientLimitsKeepTheNewestAndFilesInUse() throws {
        let (storage, _) = try makeStorage()
        let directory = try XCTUnwrap(storage.directory(for: .workspaceAssets))
        let files = try (0..<70).map { try write(1, to: directory.appendingPathComponent("m/\($0).html"), age: Double($0 + 11) * 60) }
        let expired = try write(1, to: directory.appendingPathComponent("m/old.html"), age: 25 * 3600)
        GoatCacheFiles.pruneTransient(directory)
        XCTAssertFalse(FileManager.default.fileExists(atPath: expired.path))
        XCTAssertEqual(files.map { FileManager.default.fileExists(atPath: $0.path) }, (0..<70).map { $0 < 64 })

        let recent = try (0..<70).map { try write(1, to: directory.appendingPathComponent("n/\($0).html"), age: 60) }
        GoatCacheFiles.pruneTransient(directory)
        XCTAssertTrue(recent.allSatisfy { FileManager.default.fileExists(atPath: $0.path) }, "a share sheet may still read these")
    }

    func testNewHTMLPreviewRemovesPreviewsOlderThanADay() async throws {
        let (client, bridge) = try await makeClient()
        let directory = try XCTUnwrap(GoatClientCacheStorage.live.directory(for: .workspaceAssets))
        let old = try write(1, to: directory.appendingPathComponent("old-\(UUID().uuidString).html"), age: 25 * 3600)
        bridge.rpcResponder = { _, _ in (true, #"{"assetUrl":{"relativeUrl":"/api/assets/tok/a.html"}}"#, nil) }
        bridge.penHttpFetchHandler = { _, _ in PenHttpBinaryResponse(status: 200, contentType: "text/html", data: Data("<p>".utf8)) }
        let url = try await client.fileAssetURL(
            scope: FilesScope(environmentId: Self.envID, threadId: nil, projectId: nil, cwd: "/repo"), path: "a.html",
            imageCache: GoatImageCache(diskCache: nil)
        )
        defer { try? FileManager.default.removeItem(at: url) }
        XCTAssertFalse(FileManager.default.fileExists(atPath: old.path))
        XCTAssertEqual(try Data(contentsOf: url), Data("<p>".utf8))
    }

    // MARK: - IC-19: machine removal

    func testMachinePurgeDeletesOnlyThatMachinesFolders() async throws {
        let (storage, _) = try makeStorage()
        var removed: [URL] = [], kept: [URL] = []
        for location in [GoatClientCacheStorage.Location.workspaceMedia, .mediaShare, .workspaceAssets] {
            let mine = try XCTUnwrap(storage.machineDirectory(for: location, environmentID: Self.envID))
            let other = try XCTUnwrap(storage.machineDirectory(for: location, environmentID: Self.otherEnvID))
            removed.append(try write(1, to: mine.appendingPathComponent("a.bin")))
            removed.append(try write(1, to: try XCTUnwrap(storage.directory(for: location)).appendingPathComponent("from-build-22.bin")))
            kept.append(try write(1, to: other.appendingPathComponent("a.bin")))
        }
        removed.append(try write(1, to: try XCTUnwrap(storage.directory(for: .sentAttachments)).appendingPathComponent("hash.bin")))
        await storage.removeMachineFiles(environmentID: Self.envID)
        for url in removed { XCTAssertFalse(FileManager.default.fileExists(atPath: url.path), url.path) }
        for url in kept { XCTAssertTrue(FileManager.default.fileExists(atPath: url.path), url.path) }
    }

    func testRemovingAMachineDeletesItsWorkspaceMediaOnly() async throws {
        let (client, bridge) = try await makeClient()
        let name = "\(UUID().uuidString).png"
        bridge.rpcResponder = { method, _ in
            guard method == "workspace_asset_url" else { return (true, "{}", nil) }
            return (true, #"{"assetUrl":{"relativeUrl":"/api/assets/tok/\#(name)","expiresAt":9999999999999,"fileRevision":"r"}}"#, nil)
        }
        bridge.penHttpFetchHandler = { _, _ in PenHttpBinaryResponse(status: 200, data: Data([1, 2, 3])) }
        let removed = try await client.loadWorkspaceMedia(threadID: scoped(), path: name)
        let kept = try await client.loadWorkspaceMedia(threadID: scoped(Self.otherEnvID), path: name)
        defer { try? FileManager.default.removeItem(at: kept) }
        _ = try await client.removeMachine(id: Self.envID)
        XCTAssertFalse(FileManager.default.fileExists(atPath: removed.path))
        XCTAssertTrue(FileManager.default.fileExists(atPath: kept.path))
    }
}
