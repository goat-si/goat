import Foundation
import XCTest
@testable import GoatMobileiOSCore

private actor SignedURLRefreshClient: MediaStudioClientProtocol {
    struct DownloadCall: Equatable, Sendable {
        let environmentId: String
        let path: String
        let fileName: String?
        let mimeType: String?
    }

    private var currentItems: [MediaLibraryItem]
    private var resolveResponses: [String: [Result<URL, any Error>]]
    private var nextResolveCount: [String: Int] = [:]
    private(set) var resolveCallLog: [String] = []
    private(set) var downloadCalls: [DownloadCall] = []
    private var returnNonFileDownloadURL = false

    init(items: [MediaLibraryItem], resolveResponses: [String: [Result<URL, any Error>]] = [:]) {
        self.currentItems = items
        self.resolveResponses = resolveResponses
    }

    func replaceItems(_ next: [MediaLibraryItem]) {
        currentItems = next
    }

    func setResolveResponses(_ map: [String: [Result<URL, any Error>]]) {
        resolveResponses = map
        nextResolveCount.removeAll()
    }

    func setReturnNonFileDownloadURL(_ value: Bool) {
        returnNonFileDownloadURL = value
    }

    func fetchMediaCapabilities(environmentId: String) async throws -> MediaCapabilitiesResponse {
        MediaStudioPreviewFixtures.sampleCapabilities
    }

    func fetchMediaLibrary(environmentId: String, query: MediaLibraryQuery) async throws -> MediaLibraryPage {
        MediaLibraryPage(items: currentItems, nextCursor: nil, total: currentItems.count)
    }

    func updateMediaLibraryItem(environmentId: String, itemId: String, saved: Bool) async throws -> MediaLibraryItem {
        guard var item = currentItems.first(where: { $0.id == itemId }) else {
            throw MediaStudioClientError.itemNotFound(id: itemId)
        }
        item.saved = saved
        return item
    }

    func deleteMediaLibraryItem(environmentId: String, itemId: String) async throws {
        currentItems.removeAll { $0.id == itemId }
    }

    func generateMedia(environmentId: String, request: MediaGenerateRequest) async throws -> MediaGenerationResult {
        throw MediaStudioClientError.offline(reason: "Unused in test")
    }

    func uploadMediaInput(environmentId: String, data: Data, mimeType: String) async throws -> MediaInputUploadResult {
        throw MediaStudioClientError.offline(reason: "Unused in test")
    }

    func setMediaProviderEnabled(environmentId: String, provider: String, enabled: Bool) async throws -> MediaCapabilitiesResponse {
        MediaStudioPreviewFixtures.sampleCapabilities
    }

    func saveMediaProviderKey(environmentId: String, provider: String, apiKey: String) async throws -> MediaCapabilitiesResponse {
        MediaStudioPreviewFixtures.sampleCapabilities
    }

    func deleteMediaProviderKey(environmentId: String, provider: String) async throws -> MediaCapabilitiesResponse {
        MediaStudioPreviewFixtures.sampleCapabilities
    }

    func resolveMediaFileURL(environmentId: String, path: String) async throws -> URL {
        resolveCallLog.append(path)
        let idx = nextResolveCount[path, default: 0]
        nextResolveCount[path] = idx + 1
        if let queue = resolveResponses[path], !queue.isEmpty {
            let result = queue[min(idx, queue.count - 1)]
            return try result.get()
        }
        throw MediaStudioClientError.itemNotFound(id: path)
    }

    func downloadMediaFile(
        environmentId: String,
        path: String,
        fileName: String?,
        mimeType: String?
    ) async throws -> MediaDownloadedFile {
        downloadCalls.append(DownloadCall(environmentId: environmentId, path: path, fileName: fileName, mimeType: mimeType))
        if returnNonFileDownloadURL {
            return MediaDownloadedFile(
                localFileURL: URL(string: "https://private.host.local/media/secret.png")!,
                fileName: fileName ?? "secret.png",
                mimeType: mimeType
            )
        }
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent("goat-media-share-test", isDirectory: true)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        let resolvedName = fileName ?? "download.bin"
        let localURL = dir.appendingPathComponent(resolvedName)
        try Data("media-bytes-\(path)".utf8).write(to: localURL, options: .atomic)
        return MediaDownloadedFile(localFileURL: localURL, fileName: resolvedName, mimeType: mimeType)
    }
}

final class MediaStudioURLAndShareTests: XCTestCase {
    @MainActor
    func testPrepareShareFileDownloadsEveryAcceptedSchemeAndPreservesFilenameAndMime() async throws {
        let client = SignedURLRefreshClient(items: [])
        let vm = MediaStudioViewModel(environmentId: "env-studio", client: client)

        let localSeedURL = FileManager.default.temporaryDirectory.appendingPathComponent("seed-local-clip.mp4")
        try Data("local-video".utf8).write(to: localSeedURL, options: .atomic)
        defer { try? FileManager.default.removeItem(at: localSeedURL) }

        let cases: [(item: MediaLibraryItem, expectedFileName: String, expectedMime: String)] = [
            (
                MediaLibraryItem(
                    id: "rel-1", kind: .image, prompt: "Relative",
                    fileName: "sunset.webp", mimeType: "image/webp",
                    url: "/api/media-gen/file/rel-1?token=abc"
                ),
                "sunset.webp", "image/webp"
            ),
            (
                MediaLibraryItem(
                    id: "http-1", kind: .video, prompt: "Pen HTTP",
                    fileName: "clip", mimeType: "video/mp4",
                    url: "http://127.0.0.1:4190/api/media-gen/file/http-1?sig=1"
                ),
                "clip.mp4", "video/mp4"
            ),
            (
                MediaLibraryItem(
                    id: "https-1", kind: .image, prompt: "Signed HTTPS",
                    fileName: "portrait.jpg", mimeType: "image/jpeg",
                    url: "https://media.example.com/private/portrait.jpg?exp=123"
                ),
                "portrait.jpg", "image/jpeg"
            ),
            (
                MediaLibraryItem(
                    id: "file-1", kind: .video, prompt: "Local file",
                    fileName: "local.mov", mimeType: "video/quicktime",
                    url: localSeedURL.absoluteString
                ),
                "local.mov", "video/quicktime"
            ),
        ]

        for entry in cases {
            let downloaded = try await vm.prepareShareFile(for: entry.item)
            XCTAssertTrue(downloaded.localFileURL.isFileURL, "Share must always yield a local downloaded file, never a raw link")
            XCTAssertTrue(FileManager.default.fileExists(atPath: downloaded.localFileURL.path))
            XCTAssertEqual(downloaded.fileName, entry.expectedFileName)
            XCTAssertEqual(downloaded.mimeType, entry.expectedMime)
        }

        let calls = await client.downloadCalls
        XCTAssertEqual(calls.count, 4)
        XCTAssertEqual(calls.map(\.environmentId), Array(repeating: "env-studio", count: 4))
        XCTAssertEqual(calls[0].path, "/api/media-gen/file/rel-1?token=abc")
        XCTAssertEqual(calls[1].path, "http://127.0.0.1:4190/api/media-gen/file/http-1?sig=1")
        XCTAssertEqual(calls[2].path, "https://media.example.com/private/portrait.jpg?exp=123")
        XCTAssertEqual(calls[3].path, localSeedURL.absoluteString)

        // Reject unsafe schemes before reaching transport.
        let unsafeItem = MediaLibraryItem(id: "bad-1", kind: .image, prompt: "Bad", url: "javascript:alert(1)")
        do {
            _ = try await vm.prepareShareFile(for: unsafeItem)
            XCTFail("Expected unsafe URL scheme to fail")
        } catch {
            // Expected fail-closed error
        }

        // Reject non-file URLs if a buggy client returns a remote URL instead of downloading.
        await client.setReturnNonFileDownloadURL(true)
        do {
            _ = try await vm.prepareShareFile(for: cases[2].item)
            XCTFail("Expected non-file download result to be rejected")
        } catch {
            // Expected
        }
    }

    @MainActor
    func testSameItemIdRefreshedSignedURLReKeysViewerAndInvalidatesStaleCache() async throws {
        let initialSource = MediaLibraryItem(
            id: "src-1", kind: .image, prompt: "Original",
            url: "/api/media-gen/file/src-1?token=s1",
            thumbUrl: "/api/media-gen/file/src-1?thumb=1&token=s1"
        )
        let initialItem = MediaLibraryItem(
            id: "item-1", kind: .image, prompt: "Edited",
            url: "/api/media-gen/file/item-1?token=v1",
            thumbUrl: "/api/media-gen/file/item-1?thumb=1&token=v1",
            sourceItemId: "src-1"
        )
        let stablePathItem = MediaLibraryItem(
            id: "item-stable", kind: .video, prompt: "Stable path",
            url: "/api/media-gen/file/item-stable"
        )

        let client = SignedURLRefreshClient(
            items: [initialItem, initialSource, stablePathItem],
            resolveResponses: [
                "/api/media-gen/file/item-1?token=v1": [.success(URL(string: "http://127.0.0.1:4190/signed/item-1-v1")!)],
                "/api/media-gen/file/item-1?token=v2": [.success(URL(string: "http://127.0.0.1:4190/signed/item-1-v2")!)],
                "/api/media-gen/file/src-1?token=s1": [.success(URL(string: "http://127.0.0.1:4190/signed/src-1-s1")!)],
                "/api/media-gen/file/src-1?token=s2": [.success(URL(string: "http://127.0.0.1:4190/signed/src-1-s2")!)],
                "/api/media-gen/file/item-stable": [
                    .failure(MediaStudioClientError.offline(reason: "Transient token error")),
                    .success(URL(string: "http://127.0.0.1:4190/signed/stable-v2")!),
                    .success(URL(string: "http://127.0.0.1:4190/signed/stable-v3")!),
                ],
            ]
        )

        let vm = MediaStudioViewModel(environmentId: "env-studio", client: client)
        await vm.refresh()
        let gen1 = vm.mediaURLGeneration
        XCTAssertEqual(gen1, 1)

        // Viewer opens on item-1 and resolves v1 URLs.
        let key1 = MediaViewerResolutionKey.make(
            selectedId: "item-1",
            showingBefore: false,
            urlGeneration: vm.mediaURLGeneration,
            current: vm.item(withId: "item-1"),
            source: vm.item(withId: "src-1")
        )
        let resolvedV1 = await vm.resolveFileURL(path: "/api/media-gen/file/item-1?token=v1")
        XCTAssertEqual(resolvedV1?.absoluteString, "http://127.0.0.1:4190/signed/item-1-v1")

        // Transient failure on stable path is NOT permanently cached; retry succeeds.
        let transientFailure = await vm.resolveFileURL(path: "/api/media-gen/file/item-stable")
        XCTAssertNil(transientFailure)
        let recovered = await vm.resolveFileURL(path: "/api/media-gen/file/item-stable")
        XCTAssertEqual(recovered?.absoluteString, "http://127.0.0.1:4190/signed/stable-v2")

        // Library refreshes with SAME item IDs but rotated signed URL tokens.
        let refreshedSource = MediaLibraryItem(
            id: "src-1", kind: .image, prompt: "Original",
            url: "/api/media-gen/file/src-1?token=s2",
            thumbUrl: "/api/media-gen/file/src-1?thumb=1&token=s2"
        )
        let refreshedItem = MediaLibraryItem(
            id: "item-1", kind: .image, prompt: "Edited",
            url: "/api/media-gen/file/item-1?token=v2",
            thumbUrl: "/api/media-gen/file/item-1?thumb=1&token=v2",
            sourceItemId: "src-1"
        )
        await client.replaceItems([refreshedItem, refreshedSource, stablePathItem])
        await vm.refresh()
        let gen2 = vm.mediaURLGeneration
        XCTAssertEqual(gen2, 2)

        // Key for the SAME selectedId and showingBefore MUST change when current/source URLs or generation rotate.
        let key2 = MediaViewerResolutionKey.make(
            selectedId: "item-1",
            showingBefore: false,
            urlGeneration: vm.mediaURLGeneration,
            current: vm.item(withId: "item-1"),
            source: vm.item(withId: "src-1")
        )
        XCTAssertNotEqual(key1, key2)
        XCTAssertEqual(key2.currentUrl, "/api/media-gen/file/item-1?token=v2")
        XCTAssertEqual(key2.sourceUrl, "/api/media-gen/file/src-1?token=s2")

        // Even without a generation bump, rotating ONLY the source item URL changes the key.
        let keySourceOnly = MediaViewerResolutionKey.make(
            selectedId: "item-1",
            showingBefore: false,
            urlGeneration: gen1,
            current: initialItem,
            source: refreshedSource
        )
        XCTAssertNotEqual(key1, keySourceOnly)

        // New token path resolves cleanly, AND unchanged path re-resolves fresh after refresh invalidates cache.
        let resolvedV2 = await vm.resolveFileURL(path: "/api/media-gen/file/item-1?token=v2")
        XCTAssertEqual(resolvedV2?.absoluteString, "http://127.0.0.1:4190/signed/item-1-v2")
        let stableAfterRefresh = await vm.resolveFileURL(path: "/api/media-gen/file/item-stable")
        XCTAssertEqual(stableAfterRefresh?.absoluteString, "http://127.0.0.1:4190/signed/stable-v3")
    }
}
