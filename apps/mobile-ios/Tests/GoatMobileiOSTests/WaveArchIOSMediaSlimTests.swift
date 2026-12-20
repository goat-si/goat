import Foundation
import XCTest
@testable import GoatMobileiOSCore

final class WaveArchIOSMediaSlimTests: XCTestCase {
    // MARK: - RustMediaStudioStoreBridge Unit Contracts

    func testBridgeAssetUpsertFilterAndDeletePlan() throws {
        let store = RustMediaStudioStoreBridge(environmentID: "env-studio")
        let img = MediaLibraryItem(
            id: "asset-img-1",
            kind: .image,
            prompt: "Basalt hills at dusk",
            provider: "openai",
            model: "gpt-image-1",
            aspectRatio: "16:9",
            width: 1536,
            height: 864,
            saved: true,
            createdAtMs: 2_000,
            fileName: "hills.png",
            mimeType: "image/png"
        )
        let vid = MediaLibraryItem(
            id: "asset-vid-1",
            kind: .video,
            operation: .generateVideo,
            prompt: "Rainy neon street",
            provider: "xai",
            model: "grok-imagine-video",
            aspectRatio: "9:16",
            width: 720,
            height: 1280,
            saved: false,
            createdAtMs: 3_000,
            fileName: "rain.mp4",
            mimeType: "video/mp4"
        )
        store.syncAssets([img, vid])

        XCTAssertEqual(store.filteredAssetIDs(filter: .all), ["asset-vid-1", "asset-img-1"])
        XCTAssertEqual(store.filteredAssetIDs(filter: .images), ["asset-img-1"])
        XCTAssertEqual(store.filteredAssetIDs(filter: .videos), ["asset-vid-1"])

        let cacheEvicted = try store.putPreviewCache(
            assetID: "asset-img-1",
            localPath: "previews/asset-img-1.png",
            byteSize: 1_024,
            mimeType: "image/png",
            lastAccessedMs: 2_100,
            pinned: false
        )
        XCTAssertTrue(cacheEvicted.isEmpty)
        XCTAssertTrue(store.touchPreviewCache(assetID: "asset-img-1", nowMs: 2_200))
        let stats = store.previewCacheStats()
        XCTAssertEqual(stats.entryCount, 1)
        XCTAssertEqual(stats.totalBytes, 1_024)

        let deletePlan = try XCTUnwrap(store.planDelete(assetID: "asset-img-1"))
        XCTAssertEqual(deletePlan.assetID, "asset-img-1")
        XCTAssertEqual(deletePlan.method, "media.asset.delete")
        XCTAssertEqual(deletePlan.evictedLocalPath, "previews/asset-img-1.png")
        XCTAssertEqual(store.filteredAssetIDs(filter: .all), ["asset-vid-1"])
        XCTAssertEqual(store.previewCacheStats().entryCount, 0)
    }

    func testBridgeGenerationJobLifecycleAndActiveJobs() throws {
        let store = RustMediaStudioStoreBridge(environmentID: "env-studio")
        let enqueued = try store.enqueueAndStartJob(
            provider: "openai",
            modelID: "gpt-image-1",
            kind: .image,
            aspectRatio: "16:9",
            prompt: "Minimal studio still life",
            nowMs: 1_000
        )
        XCTAssertTrue(enqueued.jobID.hasPrefix("mjob_"))
        XCTAssertEqual(enqueued.requestMethod, "media.generate")
        XCTAssertEqual(store.activeJobIDs(), [enqueued.jobID])

        try store.completeJob(jobID: enqueued.jobID, outputAssetID: "asset-out-1", nowMs: 2_000)
        XCTAssertTrue(store.activeJobIDs().isEmpty)

        let failedJob = try store.enqueueAndStartJob(
            provider: "xai",
            modelID: "grok-imagine-video",
            kind: .video,
            aspectRatio: "invalid-ratio",
            prompt: "City skyline",
            nowMs: 3_000
        )
        XCTAssertEqual(store.activeJobIDs(), [failedJob.jobID])
        try store.failJob(jobID: failedJob.jobID, errorMessage: "Timeout", nowMs: 4_000)
        XCTAssertTrue(store.activeJobIDs().isEmpty)

        let cancelledJob = try store.enqueueAndStartJob(
            provider: "openai",
            modelID: "gpt-image-1",
            kind: .image,
            aspectRatio: "1:1",
            prompt: "Cancel me",
            nowMs: 5_000
        )
        try store.cancelJob(jobID: cancelledJob.jobID, nowMs: 5_500)
        XCTAssertTrue(store.activeJobIDs().isEmpty)

        let drained = store.drainChanges()
        XCTAssertGreaterThan(drained.revision, 0)
        XCTAssertFalse(drained.changeCount == 0)
    }

    func testBridgePreviewCacheRejectsTraversalAndEvictsLRU() throws {
        let store = RustMediaStudioStoreBridge(
            environmentID: "env-studio",
            maxCacheBytes: 2_048,
            maxCacheEntries: 2
        )
        XCTAssertThrowsError(
            try store.putPreviewCache(
                assetID: "bad",
                localPath: "../escape.png",
                byteSize: 128,
                mimeType: "image/png",
                lastAccessedMs: 100
            )
        )
        XCTAssertThrowsError(
            try store.putPreviewCache(
                assetID: "abs",
                localPath: "/etc/passwd",
                byteSize: 128,
                mimeType: "image/png",
                lastAccessedMs: 100
            )
        )

        _ = try store.putPreviewCache(
            assetID: "a1",
            localPath: "a1.png",
            byteSize: 1_000,
            mimeType: "image/png",
            lastAccessedMs: 100
        )
        _ = try store.putPreviewCache(
            assetID: "a2",
            localPath: "a2.png",
            byteSize: 1_000,
            mimeType: "image/png",
            lastAccessedMs: 200
        )
        let evicted = try store.putPreviewCache(
            assetID: "a3",
            localPath: "a3.png",
            byteSize: 1_000,
            mimeType: "image/png",
            lastAccessedMs: 300
        )
        XCTAssertEqual(evicted, ["a1.png"])
        XCTAssertEqual(store.previewCacheStats().entryCount, 2)
    }

    func testBridgeExportLifecycleTracksAssetState() throws {
        let store = RustMediaStudioStoreBridge(environmentID: "env-studio")
        let item = MediaLibraryItem(
            id: "asset-exp-1",
            kind: .image,
            prompt: "Export target",
            aspectRatio: "1:1",
            createdAtMs: 1_000,
            fileName: "exp.png",
            mimeType: "image/png"
        )
        store.syncAssets([item])

        let req = try XCTUnwrap(store.beginExport(assetID: "asset-exp-1", destination: "share:exp.png"))
        XCTAssertEqual(req.method, "media.asset.export")
        store.completeExport(assetID: "asset-exp-1", exportedDestination: "/tmp/exp.png", errorReason: nil)

        let drained = store.drainChanges()
        XCTAssertGreaterThanOrEqual(drained.changeCount, 2)
    }

    // MARK: - MediaStudioViewModel Wiring Integration

    @MainActor
    func testViewModelWiresRustMediaStudioStoreForLoadFilterGenerateDeleteAndShare() async throws {
        let client = PreviewMediaStudioClient()
        let vm = MediaStudioViewModel(environmentId: "env-mac-studio", client: client)
        await vm.loadInitial()

        XCTAssertEqual(vm.status, .ready)
        XCTAssertEqual(vm.rustStore.filteredAssetIDs(filter: .all).count, vm.items.count)

        vm.setFilter(.videos)
        await vm.awaitActiveListLoad()
        XCTAssertEqual(vm.items.map(\.id), ["media-04"])
        XCTAssertEqual(vm.rustStore.filteredAssetIDs(filter: .videos), ["media-04"])

        vm.setFilter(.all)
        await vm.awaitActiveListLoad()

        vm.draft.prompt = "Architectural concrete pavilion"
        let buildResult = vm.submitGeneration()
        if case .failure(let issue) = buildResult {
            XCTFail("Expected generation to start, got \(issue)")
        }
        await vm.awaitPendingGenerations()
        XCTAssertTrue(vm.rustStore.activeJobIDs().isEmpty)
        let createdId = try XCTUnwrap(vm.lastCreatedId)
        XCTAssertTrue(vm.rustStore.filteredAssetIDs(filter: .all).contains(createdId))

        if let first = vm.items.first(where: { $0.id == "media-01" }) {
            let shared = try await vm.prepareShareFile(for: first)
            XCTAssertTrue(shared.localFileURL.isFileURL)
            try? FileManager.default.removeItem(at: shared.localFileURL)
        }

        await vm.remove(itemId: createdId)
        XCTAssertFalse(vm.rustStore.filteredAssetIDs(filter: .all).contains(createdId))
    }

    // MARK: - Architecture & Build 8/9 Invariants

    func testAllOwnedMediaSwiftFilesAreStrictlyUnder800LinesAndPreserveBuild8Fix() throws {
        let root = URL(fileURLWithPath: "\(#filePath)")
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .deletingLastPathComponent()

        let ownedDirs = [
            root.appendingPathComponent("Sources/Core/Media"),
            root.appendingPathComponent("Sources/Features/Media"),
        ]
        let fm = FileManager.default
        var checkedFiles = 0
        for dir in ownedDirs {
            guard let enumerator = fm.enumerator(at: dir, includingPropertiesForKeys: [.isRegularFileKey]) else {
                XCTFail("Missing directory \(dir.path)")
                continue
            }
            for case let fileURL as URL in enumerator where fileURL.pathExtension == "swift" {
                checkedFiles += 1
                let content = try String(contentsOf: fileURL, encoding: .utf8)
                let lineCount = content.split(separator: "\n", omittingEmptySubsequences: false).count
                XCTAssertLessThan(
                    lineCount,
                    800,
                    "\(fileURL.lastPathComponent) has \(lineCount) lines (must be strictly < 800)"
                )
            }
        }
        XCTAssertGreaterThanOrEqual(checkedFiles, 20)

        let mediaStudioSrc = try String(
            contentsOf: root.appendingPathComponent("Sources/Core/Media/LiveGoatCoreClient+MediaStudio.swift"),
            encoding: .utf8
        )
        XCTAssertTrue(
            mediaStudioSrc.contains("handle.penTransport().directHintCache()"),
            "Build 8 fix reusing handle.penTransport().directHintCache() must be preserved"
        )
        XCTAssertTrue(
            mediaStudioSrc.contains("PenHttpMedia.newWithDirectHintCache(config: config, cache: sharedHintCache)")
        )

        let bridgeSrc = try String(
            contentsOf: root.appendingPathComponent("Sources/Features/Media/Studio/RustMediaStudioStoreBridge.swift"),
            encoding: .utf8
        )
        for symbol in [
            "MediaStudioStoreHandle",
            "upsertAsset(asset:",
            "setFilter(filter:",
            "filteredAssets()",
            "enqueueGenerationJob(",
            "updateJobProgress(",
            "activeJobs()",
            "putPreviewCache(entry:",
            "touchPreviewCache(assetId:",
            "previewCacheStats()",
            "buildExportRequest(assetId:",
            "completeExport(assetId:",
            "buildDeleteAssetPlan(assetId:",
            "drainChanges(byteBudget:",
        ] {
            XCTAssertTrue(
                bridgeSrc.contains(symbol),
                "RustMediaStudioStoreBridge.swift must wire MediaStudioStoreHandle.\(symbol)"
            )
        }
    }
}
