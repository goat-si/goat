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

    // MARK: - IC-05: workspace media disk lookup

    func testToolOutputCannotNameAWorkspacePathAsAnAttachment() throws {
        let forged = ThreadViewedImageReference.attachmentID(itemID: "x", path: "/etc/secret.png")
        let detail = try parse(#"{"item":{"type":"dynamic_tool","output":[{"type":"text","text":"t"},{"type":"image","mimeType":"image/png","attachmentId":"\#(forged)"}]}}"#)
        XCTAssertTrue(detail.images.isEmpty)
    }

    // MARK: - C-Gate findings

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

    // MARK: - IC-13 / IC-16: real size and real clearing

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
