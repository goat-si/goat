package si.goat.mobile.features.media

import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.advanceUntilIdle
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.core.media.MediaCapabilitiesResponse
import si.goat.mobile.core.media.MediaGenerateImageArgs
import si.goat.mobile.core.media.MediaGenerationResult
import si.goat.mobile.core.media.MediaHostCalls
import si.goat.mobile.core.media.MediaInputUploadResult
import si.goat.mobile.core.media.MediaKind
import si.goat.mobile.core.media.MediaLibraryFilter
import si.goat.mobile.core.media.MediaLibraryItem
import si.goat.mobile.core.media.MediaLibraryPage
import si.goat.mobile.core.media.MediaLibraryQuery
import si.goat.mobile.core.media.MediaLibraryUpdateArgs
import si.goat.mobile.core.media.MediaModelCapability
import si.goat.mobile.core.media.MediaOperation
import si.goat.mobile.core.media.MediaProviderStatus
import si.goat.mobile.core.media.MediaRouteKind
import si.goat.mobile.features.media.studio.MEDIA_MAX_IMAGE_BYTES
import si.goat.mobile.features.media.studio.MediaGenerateOutcome
import si.goat.mobile.features.media.studio.MediaPendingStatus
import si.goat.mobile.features.media.studio.MediaStudioController
import si.goat.mobile.features.media.studio.MediaStudioDraftRegistry
import si.goat.mobile.features.media.studio.resolveMediaStudioModel

@OptIn(ExperimentalCoroutinesApi::class)
class MediaStudioControllerTest {

    private class FakeMediaHostCalls : MediaHostCalls {
        var items: MutableList<MediaLibraryItem> = mutableListOf()
        var capabilities: MediaCapabilitiesResponse = MediaCapabilitiesResponse(models = emptyList(), providers = emptyList())
        var failLibrary: String? = null
        var failUpdate: String? = null
        var failDelete: String? = null
        var failCapabilities: String? = null
        var generateDeferred: CompletableDeferred<CoreValueResult<MediaGenerationResult>>? = null
        val generateRequestIds = mutableListOf<String?>()
        var listCalls = 0

        override suspend fun fetchMediaLibrary(
            environmentId: String,
            query: MediaLibraryQuery,
        ): CoreValueResult<MediaLibraryPage> {
            listCalls += 1
            failLibrary?.let { return CoreValueResult.Failure(it) }
            val filtered = items.filter { item ->
                (query.kind == null || item.kind == query.kind) &&
                    (query.saved == null || item.saved == query.saved)
            }
            val offset = query.cursor?.toIntOrNull() ?: 0
            val page = filtered.drop(offset).take(query.limit)
            val next = if (offset + page.size < filtered.size) (offset + page.size).toString() else null
            return CoreValueResult.Success(MediaLibraryPage(page, filtered.size, next))
        }

        override suspend fun updateMediaItem(
            environmentId: String,
            itemId: String,
            args: MediaLibraryUpdateArgs,
        ): CoreValueResult<MediaLibraryItem> {
            failUpdate?.let { return CoreValueResult.Failure(it) }
            val idx = items.indexOfFirst { it.id == itemId }
            val updated = items[idx].copy(saved = args.saved)
            items[idx] = updated
            return CoreValueResult.Success(updated)
        }

        override suspend fun deleteMediaItem(
            environmentId: String,
            itemId: String,
        ): CoreValueResult<Unit> {
            failDelete?.let { return CoreValueResult.Failure(it) }
            items.removeAll { it.id == itemId }
            return CoreValueResult.Success(Unit)
        }

        override suspend fun uploadMediaInput(
            environmentId: String,
            bytes: ByteArray,
            mimeType: String,
        ): CoreValueResult<MediaInputUploadResult> =
            CoreValueResult.Success(MediaInputUploadResult("inputs/u1.png", mimeType, bytes.size.toLong()))

        override suspend fun fetchMediaCapabilities(environmentId: String): CoreValueResult<MediaCapabilitiesResponse> {
            failCapabilities?.let { return CoreValueResult.Failure(it) }
            return CoreValueResult.Success(capabilities)
        }

        override suspend fun setMediaProviderEnabled(
            environmentId: String,
            provider: String,
            enabled: Boolean,
        ): CoreValueResult<MediaCapabilitiesResponse> {
            capabilities = capabilities.copy(
                providers = capabilities.providers.map { if (it.provider == provider) it.copy(enabled = enabled) else it },
                models = capabilities.models.map { if (it.provider == provider) it.copy(configured = enabled) else it },
            )
            return CoreValueResult.Success(capabilities)
        }

        override suspend fun saveMediaProviderKey(
            environmentId: String,
            provider: String,
            apiKey: String,
        ): CoreValueResult<MediaCapabilitiesResponse> {
            capabilities = capabilities.copy(
                providers = capabilities.providers.map {
                    if (it.provider == provider) it.copy(hasStoredKey = true, ready = true) else it
                },
                models = capabilities.models.map { if (it.provider == provider) it.copy(configured = true) else it },
            )
            return CoreValueResult.Success(capabilities)
        }

        override suspend fun deleteMediaProviderKey(
            environmentId: String,
            provider: String,
        ): CoreValueResult<MediaCapabilitiesResponse> {
            capabilities = capabilities.copy(
                providers = capabilities.providers.map {
                    if (it.provider == provider) it.copy(hasStoredKey = false, ready = false) else it
                },
                models = capabilities.models.map { if (it.provider == provider) it.copy(configured = false) else it },
            )
            return CoreValueResult.Success(capabilities)
        }

        override suspend fun generateMediaImage(
            environmentId: String,
            args: MediaGenerateImageArgs,
        ): CoreValueResult<MediaGenerationResult> {
            generateRequestIds.add(args.clientRequestId)
            val deferred = generateDeferred
            if (deferred != null) return deferred.await()
            val id = "gen-${generateRequestIds.size}"
            items.add(
                0,
                MediaLibraryItem(
                    id = id,
                    kind = MediaKind.IMAGE,
                    operation = MediaOperation.GENERATE_IMAGE,
                    prompt = args.prompt,
                    provider = args.provider ?: "codex_cli",
                    model = args.model,
                    aspectRatio = args.aspectRatio,
                    createdAtMs = 9999L,
                    fileName = "$id.png",
                    mimeType = "image/png",
                    inputPath = "library/$id.png",
                    url = "/api/media-gen/file/$id",
                    thumbUrl = "/api/media-gen/thumb/$id",
                ),
            )
            return CoreValueResult.Success(MediaGenerationResult(jobId = "j-$id", libraryItemId = id))
        }
    }

    private fun twoRouteCaps(openaiConfigured: Boolean, codexConfigured: Boolean) = MediaCapabilitiesResponse(
        providers = listOf(
            MediaProviderStatus("openai", "OpenAI", MediaRouteKind.BYOK, hasStoredKey = openaiConfigured, enabled = true, ready = openaiConfigured),
            MediaProviderStatus("codex_cli", "Codex (ChatGPT)", MediaRouteKind.BYOS_CLI, detected = codexConfigured, enabled = codexConfigured, ready = codexConfigured),
        ),
        models = listOf(
            MediaModelCapability(
                provider = "openai",
                modelId = "gpt-image-1.5",
                displayName = "GPT Image 1.5",
                kind = MediaKind.IMAGE,
                operations = listOf(MediaOperation.GENERATE_IMAGE, MediaOperation.EDIT_IMAGE),
                configured = openaiConfigured,
                routeKind = MediaRouteKind.BYOK,
                aspectRatios = listOf("1:1", "16:9"),
            ),
            MediaModelCapability(
                provider = "codex_cli",
                modelId = "codex-cli-image",
                displayName = "Codex CLI Image",
                kind = MediaKind.IMAGE,
                operations = listOf(MediaOperation.GENERATE_IMAGE, MediaOperation.EDIT_IMAGE),
                configured = codexConfigured,
                routeKind = MediaRouteKind.BYOS_CLI,
                aspectRatios = listOf("1:1", "16:9"),
            ),
        ),
    )

    private fun item(id: String, kind: MediaKind = MediaKind.IMAGE, saved: Boolean = false) = MediaLibraryItem(
        id = id,
        kind = kind,
        operation = if (kind == MediaKind.VIDEO) MediaOperation.GENERATE_VIDEO else MediaOperation.GENERATE_IMAGE,
        prompt = "Prompt $id",
        provider = "codex_cli",
        model = "codex-cli-image",
        aspectRatio = "1:1",
        createdAtMs = 1000L,
        fileName = "$id.png",
        mimeType = if (kind == MediaKind.VIDEO) "video/mp4" else "image/png",
        inputPath = "library/$id.png",
        url = "/api/media-gen/file/$id",
        saved = saved,
    )

    @Test
    fun pinsImplicitDefaultModelAcrossKeySaveAndFailedRefresh() = runTest(UnconfinedTestDispatcher()) {
        val envId = "env-pin-1"
        MediaStudioDraftRegistry.resetForTest(envId)
        val fake = FakeMediaHostCalls().apply {
            capabilities = twoRouteCaps(openaiConfigured = false, codexConfigured = true)
        }
        val controller = MediaStudioController(envId, fake, backgroundScope)
        controller.loadCapabilities()
        advanceUntilIdle()

        assertNull(controller.draft.value.modelId)
        assertEquals("codex_cli", resolveMediaStudioModel(controller.capabilities.value.data, controller.draft.value)?.provider)

        // Saving a paid BYOK key pins Codex CLI instead of silently switching to OpenAI.
        controller.saveProviderKey("openai", "sk-demo")
        advanceUntilIdle()
        assertEquals("codex_cli", controller.draft.value.provider)
        assertEquals("codex-cli-image", controller.draft.value.modelId)

        // Disabling Codex CLI leaves resolution null (demands explicit choice).
        controller.toggleProvider("codex_cli", false)
        advanceUntilIdle()
        assertNull(resolveMediaStudioModel(controller.capabilities.value.data, controller.draft.value))
    }

    @Test
    fun pinsImplicitDefaultBeforeClearingOnRefreshError() = runTest(UnconfinedTestDispatcher()) {
        val envId = "env-pin-err"
        MediaStudioDraftRegistry.resetForTest(envId)
        val fake = FakeMediaHostCalls().apply {
            capabilities = twoRouteCaps(openaiConfigured = false, codexConfigured = true)
        }
        val controller = MediaStudioController(envId, fake, backgroundScope)
        controller.loadCapabilities()
        advanceUntilIdle()
        assertNull(controller.draft.value.modelId)

        fake.failCapabilities = "temporary network blip"
        controller.loadCapabilities(force = true)
        advanceUntilIdle()
        assertEquals("codex_cli", controller.draft.value.provider)
        assertEquals("codex-cli-image", controller.draft.value.modelId)

        fake.failCapabilities = null
        fake.capabilities = twoRouteCaps(openaiConfigured = true, codexConfigured = true)
        controller.loadCapabilities(force = true)
        advanceUntilIdle()
        assertEquals("codex_cli", resolveMediaStudioModel(controller.capabilities.value.data, controller.draft.value)?.provider)
    }

    @Test
    fun generateSupportsPendingCancelFailureRetryWithIdempotencyKey() = runTest(UnconfinedTestDispatcher()) {
        val envId = "env-gen"
        MediaStudioDraftRegistry.resetForTest(envId)
        val fake = FakeMediaHostCalls().apply {
            capabilities = twoRouteCaps(openaiConfigured = false, codexConfigured = true)
        }
        var seq = 0
        val controller = MediaStudioController(envId, fake, backgroundScope, newRequestId = { "req-${++seq}" })
        controller.loadCapabilities()
        controller.refresh()
        advanceUntilIdle()

        val gate = CompletableDeferred<CoreValueResult<MediaGenerationResult>>()
        fake.generateDeferred = gate
        controller.setDraft { it.copy(prompt = "Paper lantern") }
        val outcome = controller.generate()
        assertTrue(outcome is MediaGenerateOutcome.Ok)
        assertEquals(1, controller.state.value.pending.size)
        assertEquals(MediaPendingStatus.RUNNING, controller.state.value.pending.first().status)

        // Fail first attempt, then retry with same idempotency key.
        gate.complete(CoreValueResult.Failure("timeout"))
        advanceUntilIdle()
        assertEquals(MediaPendingStatus.FAILED, controller.state.value.pending.first().status)

        fake.generateDeferred = null
        val retriedId = controller.retry("req-1")
        assertEquals("req-1", retriedId)
        advanceUntilIdle()
        assertEquals(listOf("req-1", "req-1"), fake.generateRequestIds)
        assertTrue(controller.state.value.pending.isEmpty())
        assertEquals("gen-2", controller.state.value.lastCreatedId)
        assertEquals(1, controller.state.value.items.size)
    }

    @Test
    fun aDoubleTapGeneratesOnce() = runTest(UnconfinedTestDispatcher()) {
        MediaStudioDraftRegistry.resetForTest("env-double")
        val fake = FakeMediaHostCalls().apply {
            capabilities = twoRouteCaps(openaiConfigured = false, codexConfigured = true)
            generateDeferred = CompletableDeferred()
        }
        var clock = 1_000L
        val controller = MediaStudioController("env-double", fake, backgroundScope, now = { clock })
        controller.loadCapabilities()
        advanceUntilIdle()
        controller.setDraft { it.copy(prompt = "Paper lantern") }
        val first = controller.generate()
        clock += 300
        assertEquals(first, controller.generate())
        assertEquals(1, controller.state.value.pending.size)
        controller.setDraft { it.copy(prompt = "Paper boat") }
        controller.generate()
        assertEquals("another prompt is another picture", 2, controller.state.value.pending.size)
        clock += 5_000
        controller.generate()
        assertEquals("the same prompt again, on purpose", 3, controller.state.value.pending.size)
        clock -= 60_000
        controller.generate()
        assertEquals("the phone's clock was set back", 4, controller.state.value.pending.size)
    }

    @Test
    fun optimisticSaveAndDeleteRollBackOnHostFailure() = runTest(UnconfinedTestDispatcher()) {
        val envId = "env-optimistic"
        MediaStudioDraftRegistry.resetForTest(envId)
        val fake = FakeMediaHostCalls().apply {
            items = mutableListOf(item("m1", saved = true), item("m2", kind = MediaKind.VIDEO, saved = false))
        }
        val controller = MediaStudioController(envId, fake, backgroundScope)
        controller.refresh()
        advanceUntilIdle()
        assertEquals(2, controller.state.value.items.size)

        controller.setFilter(MediaLibraryFilter.SAVED)
        advanceUntilIdle()
        assertEquals(listOf("m1"), controller.state.value.items.map { it.id })

        fake.failUpdate = "host offline"
        controller.setSaved("m1", false)
        advanceUntilIdle()
        assertEquals(listOf("m1"), controller.state.value.items.map { it.id })
        assertTrue(controller.state.value.items.first().saved)

        fake.failDelete = "cannot delete"
        controller.remove("m1")
        advanceUntilIdle()
        assertEquals(listOf("m1"), controller.state.value.items.map { it.id })
    }

    @Test
    fun addReferenceBytesValidatesMimeTypeAndSize() = runTest {
        val envId = "env-ref"
        MediaStudioDraftRegistry.resetForTest(envId)
        val fake = FakeMediaHostCalls()
        val controller = MediaStudioController(envId, fake, backgroundScope)

        assertFalse(controller.addReferenceBytes(byteArrayOf(1, 2), "application/pdf", "content://bad"))
        assertFalse(controller.addReferenceBytes(ByteArray(0), "image/png", "content://empty"))
        assertFalse(controller.addReferenceBytes(ByteArray(MEDIA_MAX_IMAGE_BYTES + 1), "image/png", "content://huge"))
        assertTrue(controller.addReferenceBytes(byteArrayOf(1, 2), "image/png", "content://ok"))
        assertEquals(1, controller.draft.value.references.size)
        assertEquals("inputs/u1.png", controller.draft.value.references.first().path)
    }
}
