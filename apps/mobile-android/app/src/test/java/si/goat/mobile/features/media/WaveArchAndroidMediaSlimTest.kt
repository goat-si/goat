package si.goat.mobile.features.media

import java.io.File
import java.nio.file.Files
import java.util.concurrent.atomic.AtomicInteger
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.advanceUntilIdle
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.core.media.MediaCapabilitiesResponse
import si.goat.mobile.core.media.MediaGenerateImageArgs
import si.goat.mobile.core.media.MediaGenerationResult
import si.goat.mobile.core.media.MediaHostCalls
import si.goat.mobile.core.media.MediaKind
import si.goat.mobile.core.media.MediaLibraryFilter
import si.goat.mobile.core.media.MediaLibraryItem
import si.goat.mobile.core.media.MediaLibraryPage
import si.goat.mobile.core.media.MediaLibraryQuery
import si.goat.mobile.core.media.MediaModelCapability
import si.goat.mobile.core.media.MediaOperation
import si.goat.mobile.core.media.MediaProviderStatus
import si.goat.mobile.core.media.MediaRouteKind
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.media.studio.FfiMediaAsset
import si.goat.mobile.features.media.studio.FfiMediaAssetKind
import si.goat.mobile.features.media.studio.FfiMediaAssetSource
import si.goat.mobile.features.media.studio.FfiMediaExportState
import si.goat.mobile.features.media.studio.FfiMediaGalleryFilter
import si.goat.mobile.features.media.studio.FfiMediaJobStatus
import si.goat.mobile.features.media.studio.FfiMediaPreviewCacheEntry
import si.goat.mobile.features.media.studio.FfiMediaStudioChange
import si.goat.mobile.features.media.studio.MAX_MEDIA_PROMPT_CHARS
import si.goat.mobile.features.media.studio.MediaGenerateOutcome
import si.goat.mobile.features.media.studio.MediaStudioController
import si.goat.mobile.features.media.studio.MediaStudioDraftRegistry
import si.goat.mobile.features.media.studio.PenMediaCacheKind
import si.goat.mobile.features.media.studio.PenMediaDiskCacheBackend
import si.goat.mobile.features.media.studio.PenMediaDiskCacheConfig
import si.goat.mobile.features.media.studio.PenMediaDiskCacheEntry
import si.goat.mobile.features.media.studio.PenMediaDiskCacheReservation
import si.goat.mobile.features.media.studio.PenMediaDiskCacheStats
import si.goat.mobile.features.media.studio.RustMediaStudioStoreAdapter
import si.goat.mobile.features.media.studio.UnifiedMediaStore

@OptIn(ExperimentalCoroutinesApi::class)
class WaveArchAndroidMediaSlimTest {

    private fun sampleAsset(
        id: String,
        envId: String = "env-1",
        kind: FfiMediaAssetKind = FfiMediaAssetKind.IMAGE,
        source: FfiMediaAssetSource = FfiMediaAssetSource.GENERATED,
        aspectRatio: String = "16:9",
        prompt: String? = "alpine ridge",
        modelId: String? = "gpt-image-1.5",
        createdAtMs: Long = 1_000L,
    ) = FfiMediaAsset(
        assetId = id,
        environmentId = envId,
        kind = kind,
        source = source,
        modelId = modelId,
        aspectRatio = aspectRatio,
        mimeType = if (kind == FfiMediaAssetKind.VIDEO) "video/mp4" else "image/png",
        width = 1024,
        height = 576,
        byteSize = 4_096L,
        prompt = prompt,
        createdAtMs = createdAtMs,
        jobId = null,
        exportState = FfiMediaExportState.Idle,
    )

    @Test
    fun rustMediaStudioStore_enforcesEnvironmentAspectRatioAndFilterSorting() {
        val store = RustMediaStudioStoreAdapter.create("env-1")

        assertTrue(store.upsertAsset(sampleAsset("a-foreign", envId = "env-other")).isFailure)
        assertTrue(store.upsertAsset(sampleAsset("a-bad-aspect-zero", aspectRatio = "0:9")).isFailure)
        assertTrue(store.upsertAsset(sampleAsset("a-bad-aspect-max", aspectRatio = "65:1")).isFailure)
        assertTrue(store.upsertAsset(sampleAsset("a-bad-aspect-fmt", aspectRatio = "square")).isFailure)

        assertTrue(store.upsertAsset(sampleAsset("a-2", createdAtMs = 2_000L, prompt = "Ceramic vase")).isSuccess)
        assertTrue(store.upsertAsset(sampleAsset("a-1", createdAtMs = 2_000L, prompt = "Ceramic bowl")).isSuccess)
        assertTrue(
            store.upsertAsset(
                sampleAsset(
                    id = "v-1",
                    kind = FfiMediaAssetKind.VIDEO,
                    source = FfiMediaAssetSource.UPLOADED,
                    createdAtMs = 3_000L,
                    prompt = "Rain ripples",
                    modelId = "grok-video",
                ),
            ).isSuccess,
        )

        // Newest-first, tie-break assetId asc.
        assertEquals(listOf("v-1", "a-1", "a-2"), store.filteredAssets().getOrThrow().map { it.assetId })

        assertTrue(store.setFilter(FfiMediaGalleryFilter(kind = FfiMediaAssetKind.IMAGE, query = "CERAMIC")).isSuccess)
        assertEquals(listOf("a-1", "a-2"), store.filteredAssets().getOrThrow().map { it.assetId })

        assertTrue(store.setFilter(FfiMediaGalleryFilter(source = FfiMediaAssetSource.UPLOADED, query = "grok")).isSuccess)
        assertEquals(listOf("v-1"), store.filteredAssets().getOrThrow().map { it.assetId })
    }

    @Test
    fun rustMediaStudioStore_enforcesJobLifecycleAndPromptValidation() {
        val store = RustMediaStudioStoreAdapter.create("env-jobs")

        assertTrue(store.enqueueGenerationJob("openai", "gpt-image-1.5", FfiMediaAssetKind.IMAGE, "1:1", "   ", 10L).isFailure)
        assertTrue(
            store.enqueueGenerationJob(
                "openai",
                "gpt-image-1.5",
                FfiMediaAssetKind.IMAGE,
                "1:1",
                "x".repeat(MAX_MEDIA_PROMPT_CHARS + 1),
                10L,
            ).isFailure,
        )
        assertTrue(store.enqueueGenerationJob("", "gpt-image-1.5", FfiMediaAssetKind.IMAGE, "1:1", "ok", 10L).isFailure)
        assertTrue(store.enqueueGenerationJob("openai", "gpt-image-1.5", FfiMediaAssetKind.IMAGE, "99:1", "ok", 10L).isFailure)

        val enqueued = store.enqueueGenerationJob("openai", "gpt-image-1.5", FfiMediaAssetKind.IMAGE, "16:9", "  Mist  ", 100L).getOrThrow()
        assertEquals("mjob_000001", enqueued.job.jobId)
        assertEquals("Mist", enqueued.job.prompt)
        assertEquals(FfiMediaJobStatus.QUEUED, enqueued.job.status)
        assertEquals("media.generate", enqueued.request.method)
        assertEquals(1, store.activeJobs().getOrThrow().size)

        // Cannot jump directly Queued -> Completed.
        assertTrue(store.updateJobProgress(enqueued.job.jobId, FfiMediaJobStatus.COMPLETED, 100, "a1", null, 110L).isFailure)
        // Queued -> Running (40%).
        val running = store.updateJobProgress(enqueued.job.jobId, FfiMediaJobStatus.RUNNING, 40, null, null, 120L).getOrThrow()
        assertEquals(40, running.progressPercent)
        // Progress cannot regress while Running, be negative, or exceed 100 (including UByte wraparound 256).
        assertTrue(store.updateJobProgress(enqueued.job.jobId, FfiMediaJobStatus.RUNNING, 30, null, null, 130L).isFailure)
        assertTrue(store.updateJobProgress(enqueued.job.jobId, FfiMediaJobStatus.RUNNING, -1, null, null, 130L).isFailure)
        assertTrue(store.updateJobProgress(enqueued.job.jobId, FfiMediaJobStatus.RUNNING, 101, null, null, 130L).isFailure)
        assertTrue(store.updateJobProgress(enqueued.job.jobId, FfiMediaJobStatus.RUNNING, 256, null, null, 130L).isFailure)
        // Running -> Completed forces progress = 100 and removes from activeJobs.
        val done = store.updateJobProgress(enqueued.job.jobId, FfiMediaJobStatus.COMPLETED, 80, "asset-9", null, 140L).getOrThrow()
        assertEquals(100, done.progressPercent)
        assertEquals("asset-9", done.outputAssetId)
        assertTrue(store.activeJobs().getOrThrow().isEmpty())
        // Terminal job cannot transition further.
        assertTrue(store.updateJobProgress(enqueued.job.jobId, FfiMediaJobStatus.FAILED, 100, null, "late", 150L).isFailure)
    }

    @Test
    fun rustMediaStudioStore_enforcesAtomicPreviewCacheLruPathValidationAndSharedPaths() {
        val store = RustMediaStudioStoreAdapter.create("env-cache", maxCacheBytes = 100L, maxCacheEntries = 2)

        // Reject hostile paths and negative byte sizes matching Rust validation.rs.
        assertTrue(
            store.putPreviewCache(FfiMediaPreviewCacheEntry("neg-bytes", "thumbs/neg.png", -1L, "image/png", 1L, false)).isFailure,
        )
        listOf("", " lead", "/abs.png", "a\\b.png", "C:/win.png", "../escape.png", "a/./b.png", "a//b.png", "bad\u0000.png").forEach { bad ->
            assertTrue(
                "Expected path '$bad' to be rejected",
                store.putPreviewCache(FfiMediaPreviewCacheEntry("a0", bad, 10L, "image/png", 1L, false)).isFailure,
            )
        }

        // Insert pinned (60B) + unpinned (40B) = 100B.
        assertEquals(
            emptyList<String>(),
            store.putPreviewCache(FfiMediaPreviewCacheEntry("pinned", "thumbs/p.png", 60L, "image/png", 10L, pinned = true)).getOrThrow(),
        )
        assertEquals(
            emptyList<String>(),
            store.putPreviewCache(FfiMediaPreviewCacheEntry("old", "thumbs/old.png", 40L, "image/png", 20L, pinned = false)).getOrThrow(),
        )
        // Inserting 50B cannot fit alongside pinned 60B -> fails atomically without evicting "old".
        assertTrue(store.putPreviewCache(FfiMediaPreviewCacheEntry("too-big", "thumbs/big.png", 50L, "image/png", 30L, false)).isFailure)
        assertEquals(2L, store.previewCacheStats().getOrThrow().entryCount)
        assertEquals(100L, store.previewCacheStats().getOrThrow().totalBytes)

        // Inserting 35B evicts "old" (40B) while keeping "pinned".
        val evicted = store.putPreviewCache(FfiMediaPreviewCacheEntry("fresh", "thumbs/fresh.png", 35L, "image/png", 40L, false)).getOrThrow()
        assertEquals(listOf("thumbs/old.png"), evicted)
        assertTrue(store.touchPreviewCache("fresh", 50L).getOrThrow())
        assertFalse(store.touchPreviewCache("old", 50L).getOrThrow())

        // Delete asset plan evicts cache entry & emits media.asset.delete RPC.
        store.upsertAsset(sampleAsset("fresh", envId = "env-cache")).getOrThrow()
        val exportSpec = store.buildExportRequest("fresh", "share-sheet").getOrThrow()
        assertEquals("media.asset.export", exportSpec.method)
        assertTrue(store.buildExportRequest("fresh", "bad\u0000dest").isFailure)
        store.completeExport("fresh", exportedDestination = "content://share/fresh", errorReason = null).getOrThrow()

        val deletePlan = store.buildDeleteAssetPlan("fresh").getOrThrow()
        assertEquals("media.asset.delete", deletePlan.request.method)
        assertEquals("thumbs/fresh.png", deletePlan.evictedLocalPath)

        // Drain changes verifies revision progression and emitted events.
        val batch = store.drainChanges(byteBudget = 0L).getOrThrow()
        assertTrue(batch.revision > batch.fromRevision)
        assertTrue(batch.changes.any { it is FfiMediaStudioChange.AssetDeleted })
        assertTrue(batch.changes.any { it is FfiMediaStudioChange.ExportUpdated })
    }

    @Test
    fun mediaStudioController_wiresRustStoreAcrossRefreshGenerateCancelDeleteAndRollback() = runTest(UnconfinedTestDispatcher()) {
        val envId = "env-wire-ctrl"
        MediaStudioDraftRegistry.resetForTest(envId)
        val genGate = CompletableDeferred<CoreValueResult<MediaGenerationResult>>()
        var failDelete = false
        val items = mutableListOf(
            MediaLibraryItem(
                id = "m-1",
                kind = MediaKind.IMAGE,
                operation = MediaOperation.GENERATE_IMAGE,
                prompt = "Sunlit courtyard",
                provider = "codex_cli",
                model = "codex-cli-image",
                aspectRatio = "4:5",
                width = 800,
                height = 1000,
                createdAtMs = 5_000L,
                fileName = "m-1.png",
                mimeType = "image/png",
                inputPath = "library/m-1.png",
                url = "/api/media-gen/file/m-1",
                saved = true,
            ),
        )
        val fakeHost = object : MediaHostCalls {
            override suspend fun fetchMediaLibrary(environmentId: String, query: MediaLibraryQuery) =
                CoreValueResult.Success(MediaLibraryPage(items.toList(), items.size))

            override suspend fun fetchMediaCapabilities(environmentId: String) = CoreValueResult.Success(
                MediaCapabilitiesResponse(
                    providers = listOf(MediaProviderStatus("codex_cli", "Codex", MediaRouteKind.BYOS_CLI, detected = true, enabled = true, ready = true)),
                    models = listOf(
                        MediaModelCapability(
                            provider = "codex_cli",
                            modelId = "codex-cli-image",
                            displayName = "Codex Image",
                            kind = MediaKind.IMAGE,
                            operations = listOf(MediaOperation.GENERATE_IMAGE),
                            configured = true,
                            routeKind = MediaRouteKind.BYOS_CLI,
                            aspectRatios = listOf("1:1", "4:5"),
                        ),
                    ),
                ),
            )

            override suspend fun generateMediaImage(environmentId: String, args: MediaGenerateImageArgs) = genGate.await()

            override suspend fun deleteMediaItem(environmentId: String, itemId: String): CoreValueResult<Unit> =
                if (failDelete) CoreValueResult.Failure("offline") else {
                    items.removeAll { it.id == itemId }
                    CoreValueResult.Success(Unit)
                }
        }

        val controller = MediaStudioController(envId, fakeHost, backgroundScope)
        controller.loadCapabilities()
        controller.refresh()
        advanceUntilIdle()

        // Rust store hydrated from library refresh.
        assertEquals(listOf("m-1"), controller.rustStore.filteredAssets().getOrThrow().map { it.assetId })

        // Preview cache manifest + export tracking delegate to Rust store.
        assertTrue(controller.recordPreviewCached("m-1", "thumbs/m-1.png", 512L, "image/png").isSuccess)
        assertEquals(1L, controller.rustStore.previewCacheStats().getOrThrow().entryCount)
        assertEquals("media.asset.export", controller.beginExport("m-1", "share").getOrThrow().method)
        assertTrue(controller.finishExport("m-1", "content://share/m-1", null).isSuccess)

        // Generation enqueues and runs in Rust store; cancel transitions job to Cancelled.
        controller.setDraft { it.copy(prompt = "Paper temple") }
        val outcome = controller.generate()
        assertTrue(outcome is MediaGenerateOutcome.Ok)
        val uiJobId = (outcome as MediaGenerateOutcome.Ok).jobIds.single()
        assertEquals(1, controller.rustStore.activeJobs().getOrThrow().size)
        controller.cancel(uiJobId)
        assertTrue(controller.rustStore.activeJobs().getOrThrow().isEmpty())

        // Failed delete rolls back asset in both UI state and Rust store.
        failDelete = true
        controller.remove("m-1")
        advanceUntilIdle()
        assertEquals(listOf("m-1"), controller.state.value.items.map { it.id })
        assertEquals(listOf("m-1"), controller.rustStore.filteredAssets().getOrThrow().map { it.assetId })

        // Successful delete removes from UI state and Rust store.
        failDelete = false
        controller.remove("m-1")
        advanceUntilIdle()
        assertTrue(controller.state.value.items.isEmpty())
        assertTrue(controller.rustStore.filteredAssets().getOrThrow().isEmpty())
    }

    @Test
    fun rs4DirectBindingHookTakesPrecedenceWithoutReflection() {
        val dir = Files.createTempDirectory("wave-arch-media-direct-rs4").toFile()
        val prevHook = PenMediaDiskCacheBackend.directBindingFactory
        val calls = AtomicInteger(0)
        try {
            val stubBackend = object : PenMediaDiskCacheBackend {
                override fun config() = PenMediaDiskCacheConfig(dir.absolutePath)
                override fun cacheKey(environmentId: String, path: String, kind: PenMediaCacheKind) = "$environmentId:$path"
                override fun preparePartPath(environmentId: String, path: String, kind: PenMediaCacheKind) =
                    PenMediaDiskCacheReservation("k", File(dir, "d.part").absolutePath, File(dir, "d.bin").absolutePath)
                override fun publishPart(
                    environmentId: String,
                    path: String,
                    kind: PenMediaCacheKind,
                    partPath: String,
                    contentType: String,
                    nowMs: Long,
                ) = PenMediaDiskCacheEntry("k", environmentId, path, kind, partPath, contentType, 4L, nowMs, nowMs, nowMs + 1000L)
                override fun lookup(environmentId: String, path: String, kind: PenMediaCacheKind, nowMs: Long): PenMediaDiskCacheEntry? = null
                override fun abortPart(partPath: String) = true
                override fun purgeEnvironment(environmentId: String) = 0
                override fun prune(nowMs: Long) = PenMediaDiskCacheStats()
                override fun stats(nowMs: Long) = PenMediaDiskCacheStats()
                override fun clear() = 0
            }
            PenMediaDiskCacheBackend.directBindingFactory = {
                calls.incrementAndGet()
                stubBackend
            }
            val store = UnifiedMediaStore(initialDiskDir = dir)
            assertNotNull(store.diskCacheStats())
            assertEquals(1, calls.get())
        } finally {
            PenMediaDiskCacheBackend.directBindingFactory = prevHook
            dir.deleteRecursively()
        }
    }

    @Test
    fun structuralGuards_allOwnedMediaFilesUnder800LinesAndZeroReflectionInNewAndDecomposedFiles() {
        val roots = listOf(
            File("src/main/java/si/goat/mobile/core/media"),
            File("src/main/java/si/goat/mobile/features/media"),
        ).filter { it.isDirectory }
        assertEquals("Expected Android media source roots under app/", 2, roots.size)

        val allKt = roots.flatMap { root -> root.walkTopDown().filter { it.isFile && it.extension == "kt" }.toList() }
        assertTrue("Expected media Kotlin files", allKt.isNotEmpty())
        allKt.forEach { file ->
            val lines = file.readLines().size
            assertTrue("${file.path} has $lines lines (ceiling < 800)", lines < 800)
        }

        val zeroReflectionFiles = listOf(
            File("src/main/java/si/goat/mobile/features/media/studio/RustMediaStudioStoreAdapter.kt"),
            File("src/main/java/si/goat/mobile/features/media/studio/MediaBitmapCache.kt"),
            File("src/main/java/si/goat/mobile/features/media/studio/PenMediaDiskCache.kt"),
            File("src/main/java/si/goat/mobile/core/media/LiveGoatRichContentHost.kt"),
            File("src/main/java/si/goat/mobile/core/media/LiveGoatRichContentArtifacts.kt"),
            File("src/main/java/si/goat/mobile/core/media/LiveGoatMcpAppBridge.kt"),
            File("src/main/java/si/goat/mobile/features/media/viewer/ImageLightboxView.kt"),
            File("src/main/java/si/goat/mobile/features/media/viewer/ImageLightboxModels.kt"),
        )
        zeroReflectionFiles.forEach { file ->
            assertTrue("Expected ${file.path} to exist", file.isFile)
            val text = file.readText()
            assertFalse("java.lang.reflect forbidden in ${file.name}", "java.lang.reflect" in text)
            assertFalse("Class.forName forbidden in ${file.name}", "Class.forName" in text)
        }

        val adapterText = File("src/main/java/si/goat/mobile/features/media/studio/RustMediaStudioStoreAdapter.kt").readText()
        assertFalse("Must not leave stale BETA7_DIRECT_UNIFFI_BIND placeholder in RustMediaStudioStoreAdapter.kt", "BETA7_DIRECT_UNIFFI_BIND" in adapterText)
        assertTrue("Expected Wave3DirectMediaUniFfi wiring in RustMediaStudioStoreAdapter.kt", "Wave3DirectMediaUniFfi" in adapterText)
        assertFalse("UniFFIReflectionSupport forbidden in RustMediaStudioStoreAdapter.kt", "UniFFIReflectionSupport" in adapterText)

        val diskCacheText = File("src/main/java/si/goat/mobile/features/media/studio/PenMediaDiskCache.kt").readText()
        assertFalse("Must not leave stale BETA7_DIRECT_UNIFFI_BIND placeholder in PenMediaDiskCache.kt", "BETA7_DIRECT_UNIFFI_BIND" in diskCacheText)
        assertTrue("Expected Wave3DirectMediaUniFfi wiring in PenMediaDiskCache.kt", "Wave3DirectMediaUniFfi" in diskCacheText)
        assertFalse("UniFFIReflectionSupport forbidden in PenMediaDiskCache.kt", "UniFFIReflectionSupport" in diskCacheText)
    }
}
