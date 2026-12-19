package si.goat.mobile.features

import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.features.mediastudio.MAX_MEDIA_PROMPT_CHARS
import si.goat.mobile.features.mediastudio.MediaAssetKind
import si.goat.mobile.features.mediastudio.MediaAssetSource
import si.goat.mobile.features.mediastudio.MediaDeleteConfirmationState
import si.goat.mobile.features.mediastudio.MediaExportState
import si.goat.mobile.features.mediastudio.MediaJobStatus
import si.goat.mobile.features.mediastudio.MediaStudioDomainError
import si.goat.mobile.features.mediastudio.MediaStudioLoadState
import si.goat.mobile.features.mediastudio.MediaStudioViewModel
import si.goat.mobile.features.mediastudio.PreviewMediaStudioClient

private class MediaStudioTestClock(startMs: Long = 1_765_001_000_000L) {
    private var currentMs: Long = startMs

    @Synchronized
    fun now(): Long = currentMs

    @Synchronized
    fun advance(deltaMs: Long) {
        currentMs += deltaMs
    }
}

@OptIn(ExperimentalCoroutinesApi::class)
class M4BMediaStudioTests {
    // region Media Studio Tests

    @Test
    fun testMediaStudioGalleryFilteringAndPreviewSheetLifecycle() =
        runTest(UnconfinedTestDispatcher()) {
            val clock = MediaStudioTestClock()
            val client = PreviewMediaStudioClient()
            val vm = MediaStudioViewModel(client = client, nowProvider = { clock.now() })

            vm.load()
            assertEquals(MediaStudioLoadState.Loaded, vm.uiState.value.loadState)
            assertEquals(4, vm.uiState.value.assets.size)

            vm.setKindFilter(MediaAssetKind.VIDEO)
            assertEquals(listOf("asset-studio-02"), vm.filteredAssets.map { it.assetId })

            vm.setKindFilter(null)
            vm.setSourceFilter(MediaAssetSource.UPLOADED)
            assertEquals(
                listOf("asset-studio-03", "asset-studio-04"),
                vm.filteredAssets.map { it.assetId },
            )

            vm.setSearchQuery("telemetry")
            assertEquals(listOf("asset-studio-03"), vm.filteredAssets.map { it.assetId })

            vm.clearFilters()
            assertEquals(4, vm.filteredAssets.size)

            val target = vm.uiState.value.assets[0]
            vm.openPreview(target)
            assertEquals(target.assetId, vm.uiState.value.selectedAssetForPreview?.assetId)
            vm.closePreview()
            assertNull(vm.uiState.value.selectedAssetForPreview)
        }

    @Test
    fun testMediaStudioPromptAspectValidationAndMonotonicJobTransitions() =
        runTest(UnconfinedTestDispatcher()) {
            val clock = MediaStudioTestClock()
            val client = PreviewMediaStudioClient(jobs = emptyList())
            val vm = MediaStudioViewModel(client = client, nowProvider = { clock.now() })
            vm.load()

            // Empty prompt rejected
            vm.updateGenerationDraft { it.copy(prompt = "   ") }
            assertNull(vm.enqueueGeneration())
            assertTrue(
                "Expected InvalidPrompt error for empty prompt",
                vm.uiState.value.lastError is MediaStudioDomainError.InvalidPrompt,
            )

            // Prompt exceeding MAX_MEDIA_PROMPT_CHARS rejected
            vm.updateGenerationDraft { it.copy(prompt = "a".repeat(MAX_MEDIA_PROMPT_CHARS + 1)) }
            assertNull(vm.enqueueGeneration())
            assertTrue(
                "Expected InvalidPrompt error for oversized prompt",
                vm.uiState.value.lastError is MediaStudioDomainError.InvalidPrompt,
            )

            // Invalid aspect ratios rejected
            vm.updateGenerationDraft { it.copy(prompt = "Clean recessed studio enclosure") }
            for (invalidAspect in listOf("0:9", "65:1", "16x9", "16:9:1", "")) {
                vm.updateGenerationDraft { it.copy(aspectRatio = invalidAspect) }
                assertNull(vm.enqueueGeneration())
                assertEquals(
                    MediaStudioDomainError.InvalidAspectRatio(invalidAspect),
                    vm.uiState.value.lastError,
                )
            }

            // Valid enqueue + monotonic progress + terminal immutability
            vm.updateGenerationDraft { it.copy(aspectRatio = "16:9") }
            val queued = vm.enqueueGeneration()
            assertNotNull("Expected valid generation job to enqueue", queued)
            assertEquals(MediaJobStatus.QUEUED, queued!!.status)
            assertEquals(0, queued.progressPercent)
            assertEquals(clock.now(), queued.createdAtMs)

            clock.advance(1_500L)
            val running40 = vm.updateJobProgress(
                jobId = queued.jobId,
                nextStatus = MediaJobStatus.RUNNING,
                progressPercent = 40,
            )
            assertEquals(MediaJobStatus.RUNNING, running40?.status)
            assertEquals(40, running40?.progressPercent)

            // Regressive progress while running is rejected
            val regressive = vm.updateJobProgress(
                jobId = queued.jobId,
                nextStatus = MediaJobStatus.RUNNING,
                progressPercent = 25,
            )
            assertNull(regressive)
            assertEquals(MediaStudioDomainError.InvalidProgress(25), vm.uiState.value.lastError)

            // Out-of-bounds progress rejected
            val overflow = vm.updateJobProgress(
                jobId = queued.jobId,
                nextStatus = MediaJobStatus.RUNNING,
                progressPercent = 101,
            )
            assertNull(overflow)
            assertEquals(MediaStudioDomainError.InvalidProgress(101), vm.uiState.value.lastError)

            // Complete sets progress to 100 and freezes terminal state
            clock.advance(2_000L)
            val completed = vm.updateJobProgress(
                jobId = queued.jobId,
                nextStatus = MediaJobStatus.COMPLETED,
                progressPercent = 95,
                outputAssetId = "asset-new-01",
            )
            assertEquals(MediaJobStatus.COMPLETED, completed?.status)
            assertEquals(100, completed?.progressPercent)
            assertEquals("asset-new-01", completed?.outputAssetId)
            assertTrue(vm.activeJobs.isEmpty())

            // Terminal immutability: cannot transition back to running
            val illegalAfterComplete = vm.updateJobProgress(
                jobId = queued.jobId,
                nextStatus = MediaJobStatus.RUNNING,
                progressPercent = 100,
            )
            assertNull(illegalAfterComplete)
            assertEquals(
                MediaStudioDomainError.InvalidTransition(
                    jobId = queued.jobId,
                    from = MediaJobStatus.COMPLETED,
                    to = MediaJobStatus.RUNNING,
                ),
                vm.uiState.value.lastError,
            )
        }

    @Test
    fun testMediaStudioExportDeleteConfirmationCacheEvictionAndOffline() =
        runTest(UnconfinedTestDispatcher()) {
            val clock = MediaStudioTestClock()
            val client = PreviewMediaStudioClient()
            val vm = MediaStudioViewModel(client = client, nowProvider = { clock.now() })
            vm.load()

            val initialCacheCount = vm.uiState.value.cacheStats.entryCount
            val initialCacheBytes = vm.uiState.value.cacheStats.totalBytes
            assertEquals(4L, initialCacheCount)
            assertTrue(initialCacheBytes > 0L)

            val target = vm.uiState.value.assets.firstOrNull { it.assetId == "asset-studio-01" }
            assertNotNull("Missing asset-studio-01", target)
            vm.openPreview(target!!)

            // Export success
            val exported = vm.exportAsset(assetId = target.assetId, destination = "Photos Library")
            assertEquals(MediaExportState.Exported("Photos Library"), exported?.exportState)
            assertEquals(
                MediaExportState.Exported("Photos Library"),
                vm.uiState.value.selectedAssetForPreview?.exportState,
            )

            // Export failure feedback
            client.setForcedExportFailure("Disk full")
            val failedExport = vm.exportAsset(assetId = target.assetId, destination = "Files")
            assertEquals(MediaExportState.Failed("Disk full"), failedExport?.exportState)
            client.setForcedExportFailure(null)

            // Delete requires explicit confirmation; cancel preserves asset
            vm.requestDeleteConfirmation(target)
            assertEquals(target.assetId, vm.uiState.value.deleteConfirmation.pendingAsset?.assetId)
            vm.cancelDeleteConfirmation()
            assertEquals(MediaDeleteConfirmationState.None, vm.uiState.value.deleteConfirmation)
            assertTrue(vm.uiState.value.assets.any { it.assetId == target.assetId })

            // Confirm delete removes asset, closes preview, and evicts local preview cache entry
            vm.requestDeleteConfirmation(target)
            val deletePlan = vm.confirmDeleteAsset()
            assertNotNull("Expected MediaDeletePlan on confirmed delete", deletePlan)
            assertEquals(target.assetId, deletePlan!!.assetId)
            assertEquals("previews/asset-studio-01.thumb", deletePlan.evictedLocalPath)
            assertNull(vm.uiState.value.selectedAssetForPreview)
            assertFalse(vm.uiState.value.assets.any { it.assetId == target.assetId })
            assertEquals(initialCacheCount - 1L, vm.uiState.value.cacheStats.entryCount)
            assertTrue(vm.uiState.value.cacheStats.totalBytes < initialCacheBytes)

            // Offline handling
            val offlineClient = PreviewMediaStudioClient(isOffline = true)
            val offlineVM = MediaStudioViewModel(client = offlineClient, nowProvider = { clock.now() })
            offlineVM.load()
            assertTrue(offlineVM.uiState.value.loadState is MediaStudioLoadState.Offline)
            assertTrue(offlineVM.uiState.value.lastError is MediaStudioDomainError.Offline)
        }

    // endregion
}
