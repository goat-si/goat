import Foundation
import XCTest
@testable import GoatMobileiOSCore

// MARK: - Deterministic Concurrency Helpers

private final class Wave7GClock: @unchecked Sendable {
    private let lock = NSLock()
    private var currentMs: UInt64

    init(startMs: UInt64 = 1_767_000_000_000) {
        self.currentMs = startMs
    }

    func now() -> UInt64 {
        lock.withLock { currentMs }
    }

    func advance(by deltaMs: UInt64) {
        lock.withLock { currentMs &+= deltaMs }
    }
}

private actor AsyncGate {
    private var enteredWaiter: CheckedContinuation<Void, Never>?
    private var releaseWaiter: CheckedContinuation<Void, Never>?
    private var hasEntered = false
    private var isReleased = false

    func arriveAndWait() async {
        hasEntered = true
        if let enteredWaiter {
            self.enteredWaiter = nil
            enteredWaiter.resume()
        }
        if isReleased { return }
        await withCheckedContinuation { cont in
            releaseWaiter = cont
        }
    }

    func waitUntilArrived() async {
        if hasEntered { return }
        await withCheckedContinuation { cont in
            enteredWaiter = cont
        }
    }

    func release() {
        isReleased = true
        if let releaseWaiter {
            self.releaseWaiter = nil
            releaseWaiter.resume()
        }
    }
}


// MARK: - MediaStudio Spy & Race Client

private actor SpyMediaStudioClient: MediaStudioClientProtocol {
    private let inner: PreviewMediaStudioClient
    private var gatesByFilter: [MediaLibraryFilter: AsyncGate] = [:]
    private var cancelNextLoad = false
    private var failNextDelete = false
    private(set) var deletedItemIds: [String] = []

    init(items: [MediaLibraryItem] = MediaStudioPreviewFixtures.sampleItems) {
        self.inner = PreviewMediaStudioClient(items: items)
    }

    func setGate(_ gate: AsyncGate, forFilter filter: MediaLibraryFilter) {
        gatesByFilter[filter] = gate
    }

    func setCancelNextLoad(_ cancel: Bool) {
        cancelNextLoad = cancel
    }

    func setFailNextDelete(_ fail: Bool) {
        failNextDelete = fail
    }

    func fetchMediaCapabilities(environmentId: String) async throws -> MediaCapabilitiesResponse {
        try await inner.fetchMediaCapabilities(environmentId: environmentId)
    }

    func fetchMediaLibrary(environmentId: String, query: MediaLibraryQuery) async throws -> MediaLibraryPage {
        if cancelNextLoad {
            cancelNextLoad = false
            throw CancellationError()
        }
        if let gate = gatesByFilter.removeValue(forKey: query.filter) {
            await gate.arriveAndWait()
        }
        return try await inner.fetchMediaLibrary(environmentId: environmentId, query: query)
    }

    func updateMediaLibraryItem(environmentId: String, itemId: String, saved: Bool) async throws -> MediaLibraryItem {
        try await inner.updateMediaLibraryItem(environmentId: environmentId, itemId: itemId, saved: saved)
    }

    func deleteMediaLibraryItem(environmentId: String, itemId: String) async throws {
        if failNextDelete {
            failNextDelete = false
            throw MediaStudioClientError.offline(reason: "Delete failed")
        }
        deletedItemIds.append(itemId)
        try await inner.deleteMediaLibraryItem(environmentId: environmentId, itemId: itemId)
    }

    func generateMedia(environmentId: String, request: MediaGenerateRequest) async throws -> MediaGenerationResult {
        try await inner.generateMedia(environmentId: environmentId, request: request)
    }

    func uploadMediaInput(environmentId: String, data: Data, mimeType: String) async throws -> MediaInputUploadResult {
        try await inner.uploadMediaInput(environmentId: environmentId, data: data, mimeType: mimeType)
    }

    func setMediaProviderEnabled(environmentId: String, provider: String, enabled: Bool) async throws -> MediaCapabilitiesResponse {
        try await inner.setMediaProviderEnabled(environmentId: environmentId, provider: provider, enabled: enabled)
    }

    func saveMediaProviderKey(environmentId: String, provider: String, apiKey: String) async throws -> MediaCapabilitiesResponse {
        try await inner.saveMediaProviderKey(environmentId: environmentId, provider: provider, apiKey: apiKey)
    }

    func deleteMediaProviderKey(environmentId: String, provider: String) async throws -> MediaCapabilitiesResponse {
        try await inner.deleteMediaProviderKey(environmentId: environmentId, provider: provider)
    }

    func resolveMediaFileURL(environmentId: String, path: String) async throws -> URL {
        try await inner.resolveMediaFileURL(environmentId: environmentId, path: path)
    }

    func downloadMediaFile(
        environmentId: String,
        path: String,
        fileName: String?,
        mimeType: String?
    ) async throws -> MediaDownloadedFile {
        try await inner.downloadMediaFile(
            environmentId: environmentId,
            path: path,
            fileName: fileName,
            mimeType: mimeType
        )
    }
}

// MARK: - Wave 7G-iOS M4-B Domain Surfaces Quality Tests (Media Studio after #6596 removed Git write, Notes and Memory)

final class Wave7GM4BDomainSurfacesQualityTests: XCTestCase {

    @MainActor
    func testMediaStudioDeleteFailureRollsBackOptimisticRemoval() async {
        let client = SpyMediaStudioClient()
        let vm = MediaStudioViewModel(client: client)
        await vm.loadInitial()
        guard let target = vm.items.first(where: { $0.id == "media-01" }) else {
            return XCTFail("Expected preview media item")
        }

        await client.setFailNextDelete(true)
        await vm.remove(itemId: target.id)
        XCTAssertNotNil(vm.item(withId: target.id), "Failed delete must roll back the removed item")
        XCTAssertNotNil(vm.errorMessage)
        let deletedIds = await client.deletedItemIds
        XCTAssertTrue(deletedIds.isEmpty)
    }

    @MainActor
    func testMediaStudioFilterRaceDropsStaleInFlightLoad() async {
        let client = SpyMediaStudioClient()
        let vm = MediaStudioViewModel(client: client)
        await vm.loadInitial()

        let slowImagesGate = AsyncGate()
        await client.setGate(slowImagesGate, forFilter: .images)

        // Start slow `.images` filter first.
        vm.setFilter(.images)
        await slowImagesGate.waitUntilArrived()

        // Newer `.videos` filter runs and finishes first.
        vm.setFilter(.videos)
        await vm.refresh()
        XCTAssertEqual(vm.items.map(\.id), ["media-04"])

        // Resume older slow `.images` load -> its stale response MUST be dropped!
        await slowImagesGate.release()
        for _ in 0..<10 { await Task.yield() }
        XCTAssertEqual(
            vm.items.map(\.id),
            ["media-04"],
            "Stale filter load must not overwrite newer filter results"
        )
    }

    @MainActor
    func testMediaStudioCancellationErrorDoesNotFailLoad() async {
        let client = SpyMediaStudioClient()
        let vm = MediaStudioViewModel(client: client)
        await vm.loadInitial()
        XCTAssertEqual(vm.status, .ready)

        await client.setCancelNextLoad(true)
        await vm.refresh()
        XCTAssertEqual(vm.status, .ready, "Cancelled refresh must preserve previous .ready state")
    }

    // MARK: - C-Gate R1 Hardening Regression Proofs

    @MainActor
    func testMediaStudioOptimisticDeleteRemovesItemAndRecordsTheCall() async {
        let mediaClient = SpyMediaStudioClient()
        let mediaVM = MediaStudioViewModel(client: mediaClient)
        await mediaVM.loadInitial()
        guard let item = mediaVM.items.first else { return XCTFail("Missing item") }
        await mediaVM.remove(itemId: item.id)
        XCTAssertNil(mediaVM.item(withId: item.id))
        let deleted = await mediaClient.deletedItemIds
        XCTAssertEqual(deleted, [item.id])
    }

    @MainActor
    func testMediaStudioUnsavingOnTheSavedFilterRemovesTheItem() async {
        let mediaClient = SpyMediaStudioClient()
        let mediaVM = MediaStudioViewModel(client: mediaClient)
        await mediaVM.loadInitial()
        mediaVM.setFilter(.saved)
        await mediaVM.refresh()
        guard let savedItem = mediaVM.items.first else {
            return XCTFail("Expected saved media item")
        }
        await mediaVM.setSaved(itemId: savedItem.id, saved: false)
        XCTAssertNil(mediaVM.item(withId: savedItem.id), "Unsaving in Saved filter must remove item from list")
    }

    @MainActor
    func testMediaStudioDisablingTheActiveProviderRequiresAnExplicitModel() async {
        let mediaClient = SpyMediaStudioClient()
        let mediaVM = MediaStudioViewModel(client: mediaClient)
        await mediaVM.loadInitial()
        XCTAssertEqual(mediaVM.resolvedModel?.provider, "codex_cli")
        await mediaVM.toggleProvider("codex_cli", enabled: false)
        XCTAssertNil(mediaVM.resolvedModel, "Disabling active provider must require explicit model choice")
        XCTAssertFalse(mediaVM.canGenerate)
    }
}
