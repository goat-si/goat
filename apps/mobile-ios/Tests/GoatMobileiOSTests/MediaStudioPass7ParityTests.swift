import CoreGraphics
import Foundation
import XCTest
@testable import GoatMobileiOSCore

private actor GatedUploadMediaClient: MediaStudioClientProtocol {
    private let inner = PreviewMediaStudioClient()
    private var uploadWaiters: [CheckedContinuation<Void, Never>] = []
    private var arriveWaiters: [CheckedContinuation<Void, Never>] = []
    private var gateUploads = false
    private(set) var uploadCallCount = 0

    func setGateUploads(_ enabled: Bool) {
        gateUploads = enabled
    }

    func waitForUploadCalls(_ expected: Int) async {
        while uploadCallCount < expected {
            await withCheckedContinuation { continuation in
                arriveWaiters.append(continuation)
            }
        }
    }

    func releaseNextUpload() {
        if !uploadWaiters.isEmpty {
            uploadWaiters.removeFirst().resume()
        }
    }

    func releaseAllUploads() {
        let pending = uploadWaiters
        uploadWaiters.removeAll()
        for waiter in pending { waiter.resume() }
    }

    func fetchMediaCapabilities(environmentId: String) async throws -> MediaCapabilitiesResponse {
        try await inner.fetchMediaCapabilities(environmentId: environmentId)
    }

    func fetchMediaLibrary(environmentId: String, query: MediaLibraryQuery) async throws -> MediaLibraryPage {
        try await inner.fetchMediaLibrary(environmentId: environmentId, query: query)
    }

    func updateMediaLibraryItem(environmentId: String, itemId: String, saved: Bool) async throws -> MediaLibraryItem {
        try await inner.updateMediaLibraryItem(environmentId: environmentId, itemId: itemId, saved: saved)
    }

    func deleteMediaLibraryItem(environmentId: String, itemId: String) async throws {
        try await inner.deleteMediaLibraryItem(environmentId: environmentId, itemId: itemId)
    }

    func generateMedia(environmentId: String, request: MediaGenerateRequest) async throws -> MediaGenerationResult {
        try await inner.generateMedia(environmentId: environmentId, request: request)
    }

    func uploadMediaInput(environmentId: String, data: Data, mimeType: String) async throws -> MediaInputUploadResult {
        uploadCallCount += 1
        let arrivals = arriveWaiters
        arriveWaiters.removeAll()
        for waiter in arrivals { waiter.resume() }

        if gateUploads {
            await withCheckedContinuation { continuation in
                uploadWaiters.append(continuation)
            }
            try Task.checkCancellation()
        }
        return try await inner.uploadMediaInput(environmentId: environmentId, data: data, mimeType: mimeType)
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
        try await inner.downloadMediaFile(environmentId: environmentId, path: path, fileName: fileName, mimeType: mimeType)
    }
}

final class MediaStudioPass7ParityTests: XCTestCase {
    @MainActor
    func testP7T2a12MultiSelectPhotoUploadAndInlineWrapLayout() async throws {
        let client = PreviewMediaStudioClient()
        let vm = MediaStudioViewModel(environmentId: "env-mac-studio", client: client)
        let png = try XCTUnwrap(MediaStudioPreviewFixtures.makeStudioArtworkPNG(seed: 1, aspectRatio: "1:1"))

        XCTAssertEqual(MediaStudioViewModel.maxPhotoPickerReferences, 100)
        XCTAssertEqual(vm.remainingPhotoPickerSlots, 100)

        let allOk = await vm.uploadReferences([
            MediaStudioPickedImage(data: png, mimeType: "image/png"),
            MediaStudioPickedImage(data: png, mimeType: "image/jpeg"),
        ])
        XCTAssertTrue(allOk)
        XCTAssertEqual(vm.draft.references.count, 2)
        XCTAssertEqual(vm.remainingPhotoPickerSlots, 98)
        XCTAssertNil(vm.capsuleHint)

        // Partial failure sets `"Could not add image"` while still uploading subsequent valid items.
        let partialOk = await vm.uploadReferences([
            MediaStudioPickedImage(data: png, mimeType: "image/svg+xml"),
            MediaStudioPickedImage(data: png, mimeType: "image/webp"),
        ])
        XCTAssertFalse(partialOk)
        XCTAssertEqual(vm.draft.references.count, 3)
        XCTAssertEqual(vm.capsuleHint, "Could not add image")

        // With 1 slot left (99 existing), an early invalid item must NOT starve a trailing valid item.
        vm.capsuleHint = nil
        vm.draft.references = (0..<99).map { MediaStudioReference(path: ".goat/media/inputs/ref-\($0).png") }
        XCTAssertEqual(vm.remainingPhotoPickerSlots, 1)
        let recoveredSlot = await vm.uploadReferences([
            MediaStudioPickedImage(data: png, mimeType: "image/svg+xml"),
            MediaStudioPickedImage(data: png, mimeType: "image/png"),
        ])
        XCTAssertFalse(recoveredSlot)
        XCTAssertEqual(vm.draft.references.count, 100)
        XCTAssertEqual(vm.remainingPhotoPickerSlots, 0)
        XCTAssertEqual(vm.capsuleHint, "Could not add image")

        // When already at 100, further uploads refuse cleanly.
        vm.capsuleHint = nil
        let blocked = await vm.uploadReferences([MediaStudioPickedImage(data: png, mimeType: "image/png")])
        XCTAssertFalse(blocked)
        XCTAssertEqual(vm.draft.references.count, 100)
        XCTAssertEqual(vm.capsuleHint, "Could not add image")

        // Inline wrap geometry (`MobileMediaPromptCapsule.tsx:160-200`).
        let inlineFit = MediaStudioPromptInlineWrap.layout(
            fixedItemSizes: [CGSize(width: 68, height: 40), CGSize(width: 40, height: 40)],
            trailingSizeForWidth: { width in CGSize(width: width ?? 180, height: 36) },
            containerWidth: 350,
            spacing: 4,
            trailingMinWidth: 120
        )
        XCTAssertEqual(inlineFit.frames.count, 3)
        XCTAssertEqual(inlineFit.frames[0].minY, 0, accuracy: 0.5)
        XCTAssertEqual(inlineFit.frames[1].minY, 0, accuracy: 0.5)
        XCTAssertEqual(inlineFit.frames[2].minX, 116, accuracy: 0.5)
        XCTAssertEqual(inlineFit.frames[2].width, 234, accuracy: 0.5)
        XCTAssertEqual(inlineFit.totalSize.height, 40, accuracy: 0.5)

        let wrappedPrompt = MediaStudioPromptInlineWrap.layout(
            fixedItemSizes: [
                CGSize(width: 68, height: 40),
                CGSize(width: 68, height: 40),
                CGSize(width: 68, height: 40),
                CGSize(width: 40, height: 40),
            ],
            trailingSizeForWidth: { width in CGSize(width: width ?? 180, height: 36) },
            containerWidth: 350,
            spacing: 4,
            trailingMinWidth: 120
        )
        XCTAssertEqual(wrappedPrompt.frames.count, 5)
        XCTAssertEqual(wrappedPrompt.frames[3].minY, 0, accuracy: 0.5)
        XCTAssertEqual(wrappedPrompt.frames[4].minX, 0, accuracy: 0.5)
        XCTAssertEqual(wrappedPrompt.frames[4].minY, 44, accuracy: 0.5)
        XCTAssertEqual(wrappedPrompt.frames[4].width, 350, accuracy: 0.5)
        XCTAssertEqual(wrappedPrompt.totalSize.height, 80, accuracy: 0.5)

        // Multi-select PhotosPicker guard.
        let capsuleURL = URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .appendingPathComponent("Sources/Features/Media/Studio/MediaStudioPromptCapsule.swift")
        let capsuleSource = try String(contentsOf: capsuleURL, encoding: .utf8)
        XCTAssertTrue(capsuleSource.contains("[PhotosPickerItem]"))
        XCTAssertTrue(capsuleSource.contains("maxSelectionCount:"))
        XCTAssertFalse(capsuleSource.contains("PhotosPickerItem?"))
    }

    func testP7T2a12InlineWrapLayoutHandlesZeroNegativeInfinityNaNNarrowAndMultiline() {
        var probedWidths: [CGFloat?] = []

        // 1. Zero and negative widths clamp to 0 (never ~1.8e308).
        for width in [CGFloat(0), CGFloat(-10)] {
            probedWidths.removeAll()
            let res = MediaStudioPromptInlineWrap.layout(
                fixedItemSizes: [CGSize(width: 68, height: 40), CGSize(width: 40, height: 40)],
                trailingSizeForWidth: { w in probedWidths.append(w); return CGSize(width: w ?? 120, height: 36) },
                containerWidth: width,
                spacing: 4,
                trailingMinWidth: 120
            )
            XCTAssertEqual(probedWidths, [0])
            XCTAssertEqual(res.totalSize.width, 0)
            XCTAssertTrue(res.frames.allSatisfy { $0.width == 0 && $0.width.isFinite })
        }

        // 2. Unbounded (.infinity and .nan) probes trailing with nil and returns finite widestRow.
        for width in [CGFloat.infinity, CGFloat.nan] {
            probedWidths.removeAll()
            let res = MediaStudioPromptInlineWrap.layout(
                fixedItemSizes: [CGSize(width: 68, height: 40), CGSize(width: 40, height: 40)],
                trailingSizeForWidth: { w in probedWidths.append(w); return CGSize(width: 180, height: 36) },
                containerWidth: width,
                spacing: 4,
                trailingMinWidth: 120
            )
            XCTAssertEqual(probedWidths, [nil])
            XCTAssertTrue(res.totalSize.width.isFinite)
            XCTAssertEqual(res.totalSize.width, 68 + 4 + 40 + 4 + 180, accuracy: 0.5)
            XCTAssertEqual(res.frames[2].width, 180, accuracy: 0.5)
        }

        // 3. Narrow width (< trailingMinWidth): clamps cleanly without overflow.
        let narrow = MediaStudioPromptInlineWrap.layout(
            fixedItemSizes: [CGSize(width: 40, height: 40)],
            trailingSizeForWidth: { w in CGSize(width: w ?? 120, height: 36) },
            containerWidth: 80,
            spacing: 4,
            trailingMinWidth: 120
        )
        XCTAssertEqual(narrow.totalSize.width, 80, accuracy: 0.5)
        XCTAssertEqual(narrow.frames[1].minX, 0, accuracy: 0.5)
        XCTAssertEqual(narrow.frames[1].width, 80, accuracy: 0.5)

        // 4. Empty fixed items + multiline trailing height centers fixed items when taller.
        let emptyFixed = MediaStudioPromptInlineWrap.layout(
            fixedItemSizes: [],
            trailingSizeForWidth: { w in CGSize(width: w ?? 120, height: 72) },
            containerWidth: 300,
            spacing: 4,
            trailingMinWidth: 120
        )
        XCTAssertEqual(emptyFixed.frames.count, 1)
        XCTAssertEqual(emptyFixed.frames[0], CGRect(x: 0, y: 0, width: 300, height: 72))
        XCTAssertEqual(emptyFixed.totalSize, CGSize(width: 300, height: 72))

        let multilineWithChip = MediaStudioPromptInlineWrap.layout(
            fixedItemSizes: [CGSize(width: 40, height: 40)],
            trailingSizeForWidth: { w in CGSize(width: w ?? 120, height: 72) },
            containerWidth: 300,
            spacing: 4,
            trailingMinWidth: 120
        )
        XCTAssertEqual(multilineWithChip.totalSize.height, 72, accuracy: 0.5)
        XCTAssertEqual(multilineWithChip.frames[0].minY, 16, accuracy: 0.5)
        XCTAssertEqual(multilineWithChip.frames[1].minY, 0, accuracy: 0.5)
    }

    @MainActor
    func testP7T2a12ConcurrentUploadReservationAndDisposeCancellation() async throws {
        let png = try XCTUnwrap(MediaStudioPreviewFixtures.makeStudioArtworkPNG(seed: 2, aspectRatio: "1:1"))

        // 1. Overlapping uploads at 99 references must never exceed 100 (slot reservation prevents TOCTOU race).
        let gatedClient = GatedUploadMediaClient()
        await gatedClient.setGateUploads(true)
        let vm = MediaStudioViewModel(environmentId: "env-mac-studio", client: gatedClient)
        vm.draft.references = (0..<99).map { MediaStudioReference(path: ".goat/media/inputs/existing-\($0).png") }

        let firstBatch = vm.enqueueReferenceUploads([MediaStudioPickedImage(data: png, mimeType: "image/png")]) { $0 }
        await gatedClient.waitForUploadCalls(1)
        XCTAssertEqual(vm.remainingPhotoPickerSlots, 0, "In-flight upload must reserve the last slot")

        let secondBatch = vm.enqueueReferenceUploads([MediaStudioPickedImage(data: png, mimeType: "image/png")]) { $0 }
        let secondResult = await secondBatch.value
        XCTAssertFalse(secondResult)
        XCTAssertEqual(vm.capsuleHint, "Could not add image")

        await gatedClient.releaseAllUploads()
        let firstResult = await firstBatch.value
        XCTAssertTrue(firstResult)
        XCTAssertEqual(vm.draft.references.count, 100)
        let callCount = await gatedClient.uploadCallCount
        XCTAssertEqual(callCount, 1, "Second concurrent upload must not hit host when last slot is reserved")

        // 2. Disposing the view model mid-batch cancels tracked uploads silently with no further host calls or error hint.
        let disposeClient = GatedUploadMediaClient()
        await disposeClient.setGateUploads(true)
        let disposableVM = MediaStudioViewModel(environmentId: "env-mac-studio", client: disposeClient)
        let multiTask = disposableVM.enqueueReferenceUploads([
            MediaStudioPickedImage(data: png, mimeType: "image/png"),
            MediaStudioPickedImage(data: png, mimeType: "image/png"),
            MediaStudioPickedImage(data: png, mimeType: "image/png"),
        ]) { $0 }

        await disposeClient.waitForUploadCalls(1)
        disposableVM.dispose()
        await disposeClient.releaseAllUploads()
        let disposedOutcome = await multiTask.value
        XCTAssertFalse(disposedOutcome)
        XCTAssertNil(disposableVM.capsuleHint, "Dispose/cancel must not surface a spurious 'Could not add image' hint")
        XCTAssertEqual(disposableVM.draft.references.count, 0)
        let disposeCalls = await disposeClient.uploadCallCount
        XCTAssertEqual(disposeCalls, 1, "Cancelled batch must stop after the in-flight item without uploading remaining items")
    }

    @MainActor
    func testP7T2a13DeleteFromViewerDismissesEvenWithMultipleItems() async throws {
        let client = PreviewMediaStudioClient()
        let vm = MediaStudioViewModel(environmentId: "env-mac-studio", client: client)
        await vm.loadInitial()
        XCTAssertGreaterThan(vm.items.count, 1)

        let target = try XCTUnwrap(vm.items.first)
        vm.handleTileTap(target)
        XCTAssertEqual(vm.viewerItemId, target.id)

        let deleteTask = vm.deleteFromViewer(target)
        XCTAssertNil(vm.viewerItemId, "Confirming delete in viewer must dismiss the viewer even when >1 items remain")
        await deleteTask.value
        XCTAssertFalse(vm.items.contains(where: { $0.id == target.id }))
        XCTAssertGreaterThan(vm.items.count, 0)

        let mediaStudioDir = URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .appendingPathComponent("Sources/Features/Media/Studio")
        let screenSource = try String(contentsOf: mediaStudioDir.appendingPathComponent("MediaStudioScreen.swift"), encoding: .utf8)
        let viewerSource = try String(contentsOf: mediaStudioDir.appendingPathComponent("MediaStudioViewer.swift"), encoding: .utf8)
        XCTAssertTrue(screenSource.contains("deleteFromViewer("))
        XCTAssertFalse(viewerSource.contains("if let nextItem { selectedId = nextItem.id }"))
    }
}
