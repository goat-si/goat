package si.goat.mobile.features.media

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.A8TestStringResolver
import si.goat.mobile.R
import si.goat.mobile.core.media.MediaCapabilitiesResponse
import si.goat.mobile.core.media.MediaCliAuthState
import si.goat.mobile.core.media.MediaKind
import si.goat.mobile.core.media.MediaLibraryFilter
import si.goat.mobile.core.media.MediaLibraryItem
import si.goat.mobile.core.media.MediaModelCapability
import si.goat.mobile.core.media.MediaOperation
import si.goat.mobile.core.media.MediaProviderStatus
import si.goat.mobile.core.media.MediaRouteKind
import si.goat.mobile.core.media.MediaStudioGenerateRequest
import si.goat.mobile.core.media.MediaStudioMode
import si.goat.mobile.features.media.studio.EMPTY_MEDIA_STUDIO_DRAFT
import si.goat.mobile.features.media.studio.MediaStudioBuildResult
import si.goat.mobile.features.media.studio.MediaStudioItemIntent
import si.goat.mobile.features.media.studio.MediaStudioReference
import si.goat.mobile.features.media.studio.MediaText
import si.goat.mobile.features.media.studio.balanceMasonryColumns
import si.goat.mobile.features.media.studio.buildMediaStudioRequest
import si.goat.mobile.features.media.studio.clampZoomOffset
import si.goat.mobile.features.media.studio.formatMobileRatioDescriptorRes
import si.goat.mobile.features.media.studio.groupMediaModelsByRoute
import si.goat.mobile.features.media.studio.mediaAspect
import si.goat.mobile.features.media.studio.mediaItemMatchesFilter
import si.goat.mobile.features.media.studio.mediaLibraryUrlsStale
import si.goat.mobile.features.media.studio.mediaProviderCliAuth
import si.goat.mobile.features.media.studio.mediaRatioGlyphSize
import si.goat.mobile.features.media.studio.mediaStudioDraftFromItem
import si.goat.mobile.features.media.studio.mergeMediaLibraryItems
import si.goat.mobile.features.media.studio.resolveMediaStudioModel
import si.goat.mobile.features.media.studio.sanitizeMobileMediaError

internal fun MediaText.resolveEnglish(): String = when (this) {
    is MediaText.Res -> {
        if (args.isEmpty()) {
            A8TestStringResolver.getString(id)
        } else {
            val resolvedArgs = Array<Any>(args.size) { i ->
                when (val arg = args[i]) {
                    is MediaText -> arg.resolveEnglish()
                    else -> arg
                }
            }
            A8TestStringResolver.getString(id, *resolvedArgs)
        }
    }
    is MediaText.Raw -> text
}

class MediaLogicTest {

    private fun sampleItem(
        id: String = "i1",
        kind: MediaKind = MediaKind.IMAGE,
        operation: MediaOperation = MediaOperation.GENERATE_IMAGE,
        saved: Boolean = false,
        aspectRatio: String? = "1:1",
        createdAtMs: Long = 1000L,
        urlsExpireAtMs: Long? = null,
    ) = MediaLibraryItem(
        id = id,
        kind = kind,
        operation = operation,
        prompt = "A calm harbor",
        provider = "openai",
        model = "gpt-image-1.5",
        aspectRatio = aspectRatio,
        width = null,
        height = null,
        createdAtMs = createdAtMs,
        fileName = "$id.png",
        mimeType = if (kind == MediaKind.VIDEO) "video/mp4" else "image/png",
        inputPath = "library/$id.png",
        url = "/api/media-gen/file/$id",
        thumbUrl = if (kind == MediaKind.IMAGE) "/api/media-gen/thumb/$id" else null,
        saved = saved,
        urlsExpireAtMs = urlsExpireAtMs,
    )

    private fun sampleModel(
        provider: String = "openai",
        modelId: String = "gpt-image-1.5",
        displayName: String = "GPT Image 1.5",
        kind: MediaKind = MediaKind.IMAGE,
        operations: List<MediaOperation> = listOf(MediaOperation.GENERATE_IMAGE, MediaOperation.EDIT_IMAGE),
        configured: Boolean = true,
        routeKind: MediaRouteKind? = MediaRouteKind.BYOK,
        maxReferenceImages: Int = 4,
        aspectRatios: List<String> = listOf("1:1", "16:9", "9:16"),
        resolutions: List<String> = listOf("1K", "2K"),
        durationsSeconds: List<Int> = emptyList(),
        supportsFirstFrame: Boolean = false,
        supportsAudio: Boolean = false,
        r2vMaxResolution: String? = null,
    ) = MediaModelCapability(
        provider = provider,
        modelId = modelId,
        displayName = displayName,
        kind = kind,
        operations = operations,
        configured = configured,
        routeKind = routeKind,
        maxReferenceImages = maxReferenceImages,
        aspectRatios = aspectRatios,
        resolutions = resolutions,
        durationsSeconds = durationsSeconds,
        supportsFirstFrame = supportsFirstFrame,
        supportsAudio = supportsAudio,
        r2vMaxResolution = r2vMaxResolution,
    )

    @Test
    fun filtersMatchExactlyLikeRn() {
        val img = sampleItem(kind = MediaKind.IMAGE, saved = false)
        val savedImg = sampleItem(kind = MediaKind.IMAGE, saved = true)
        val vid = sampleItem(kind = MediaKind.VIDEO, saved = false)

        assertTrue(mediaItemMatchesFilter(img, MediaLibraryFilter.ALL))
        assertTrue(mediaItemMatchesFilter(vid, MediaLibraryFilter.ALL))
        assertTrue(mediaItemMatchesFilter(img, MediaLibraryFilter.IMAGES))
        assertFalse(mediaItemMatchesFilter(vid, MediaLibraryFilter.IMAGES))
        assertTrue(mediaItemMatchesFilter(vid, MediaLibraryFilter.VIDEOS))
        assertFalse(mediaItemMatchesFilter(img, MediaLibraryFilter.VIDEOS))
        assertTrue(mediaItemMatchesFilter(savedImg, MediaLibraryFilter.SAVED))
        assertFalse(mediaItemMatchesFilter(img, MediaLibraryFilter.SAVED))
    }

    @Test
    fun aspectRatioAndMasonryBalancingFollowShortestColumn() {
        assertEquals(16f / 9f, mediaAspect("16:9", null, null), 0.001f)
        assertEquals(0.5f, mediaAspect("16:9", 500, 1000), 0.001f)
        assertEquals(4f, mediaAspect("100:1", null, null), 0.001f)
        assertEquals(0.25f, mediaAspect("1:100", null, null), 0.001f)
        assertEquals(1f, mediaAspect("invalid", null, null), 0.001f)

        val tall = sampleItem(id = "tall", aspectRatio = "1:2")
        val sq1 = sampleItem(id = "sq1", aspectRatio = "1:1")
        val sq2 = sampleItem(id = "sq2", aspectRatio = "1:1")
        val cols = balanceMasonryColumns(listOf(tall, sq1, sq2), 2) { mediaAspect(it.aspectRatio, it.width, it.height) }
        assertEquals(listOf("tall"), cols[0].map { it.id })
        assertEquals(listOf("sq1", "sq2"), cols[1].map { it.id })
    }

    @Test
    fun stalenessAndMergingDeduplicateNewestFirst() {
        val fresh = sampleItem(id = "a", createdAtMs = 100L, urlsExpireAtMs = 1_000_000L)
        val stale = sampleItem(id = "b", createdAtMs = 200L, urlsExpireAtMs = 500_000L)
        assertFalse(mediaLibraryUrlsStale(listOf(fresh), nowMs = 600_000L))
        assertTrue(mediaLibraryUrlsStale(listOf(fresh, stale), nowMs = 600_000L))

        val updatedA = fresh.copy(saved = true)
        val merged = mergeMediaLibraryItems(listOf(fresh), listOf(updatedA, stale))
        assertEquals(listOf("b", "a"), merged.map { it.id })
        assertTrue(merged.last().saved)
    }

    @Test
    fun cliAuthLabelsAndRouteGroupingMatchRn() {
        assertEquals(
            MediaCliAuthState.NOT_INSTALLED,
            mediaProviderCliAuth(MediaProviderStatus("grok_cli", "Grok", MediaRouteKind.BYOS_CLI, cliAuth = MediaCliAuthState.NOT_INSTALLED)),
        )
        assertEquals(
            MediaCliAuthState.SIGNED_IN,
            mediaProviderCliAuth(MediaProviderStatus("old_cli", "Old", MediaRouteKind.BYOS_CLI, detected = true, cliAuth = null)),
        )
        assertEquals(
            MediaCliAuthState.NOT_SIGNED_IN,
            mediaProviderCliAuth(MediaProviderStatus("old_cli", "Old", MediaRouteKind.BYOS_CLI, detected = false, cliAuth = null)),
        )

        val byok = sampleModel(provider = "openai", modelId = "gpt", routeKind = MediaRouteKind.BYOK)
        val cli = sampleModel(provider = "codex_cli", modelId = "codex-img", routeKind = MediaRouteKind.BYOS_CLI)
        val groups = groupMediaModelsByRoute(listOf(byok, cli))
        assertEquals(listOf(MediaRouteKind.BYOS_CLI, MediaRouteKind.BYOK), groups.map { it.routeKind })
    }

    @Test
    fun resolveModelNeverSilentlyFallsBackFromDisabledExplicitSelection() {
        val disabledCli = sampleModel(provider = "codex_cli", modelId = "codex-img", configured = false, routeKind = MediaRouteKind.BYOS_CLI)
        val enabledByok = sampleModel(provider = "openai", modelId = "gpt-image-1.5", configured = true, routeKind = MediaRouteKind.BYOK)
        val caps = MediaCapabilitiesResponse(models = listOf(disabledCli, enabledByok))

        val implicitDraft = EMPTY_MEDIA_STUDIO_DRAFT
        assertEquals("gpt-image-1.5", resolveMediaStudioModel(caps, implicitDraft)?.modelId)

        val explicitDisabledDraft = EMPTY_MEDIA_STUDIO_DRAFT.copy(provider = "codex_cli", modelId = "codex-img")
        assertNull(resolveMediaStudioModel(caps, explicitDisabledDraft))
    }

    @Test
    fun draftIntentTransformsAndValidationMatchRn() {
        val item = sampleItem(id = "src-1", kind = MediaKind.IMAGE, aspectRatio = "16:9")
        val editDraft = mediaStudioDraftFromItem(EMPTY_MEDIA_STUDIO_DRAFT.copy(prompt = "old"), item, MediaStudioItemIntent.EDIT)
        assertEquals(MediaStudioMode.EDIT, editDraft.mode)
        assertEquals("", editDraft.prompt)
        assertEquals(1, editDraft.references.size)

        val reuseDraft = mediaStudioDraftFromItem(EMPTY_MEDIA_STUDIO_DRAFT, item, MediaStudioItemIntent.REUSE)
        assertEquals("A calm harbor", reuseDraft.prompt)
        assertEquals("16:9", reuseDraft.aspectRatio)
        assertEquals("gpt-image-1.5", reuseDraft.modelId)

        val refOnce = mediaStudioDraftFromItem(EMPTY_MEDIA_STUDIO_DRAFT, item, MediaStudioItemIntent.REFERENCE)
        val refTwice = mediaStudioDraftFromItem(refOnce, item, MediaStudioItemIntent.REFERENCE)
        assertEquals(1, refTwice.references.size)

        val videoItem = sampleItem(id = "v1", kind = MediaKind.VIDEO)
        val refVideo = mediaStudioDraftFromItem(EMPTY_MEDIA_STUDIO_DRAFT, videoItem, MediaStudioItemIntent.REFERENCE)
        assertEquals(0, refVideo.references.size)

        val imageModel = sampleModel(maxReferenceImages = 1)
        val needsSource = buildMediaStudioRequest(
            EMPTY_MEDIA_STUDIO_DRAFT.copy(mode = MediaStudioMode.EDIT, prompt = "Change sky"),
            imageModel,
        )
        assertEquals("needs_source", (needsSource as MediaStudioBuildResult.Error).code)

        val tooManyRefs = buildMediaStudioRequest(
            EMPTY_MEDIA_STUDIO_DRAFT.copy(
                mode = MediaStudioMode.EDIT,
                prompt = "Change sky",
                references = listOf(MediaStudioReference("a"), MediaStudioReference("b")),
            ),
            imageModel,
        )
        assertEquals("too_many_references", (tooManyRefs as MediaStudioBuildResult.Error).code)

        val videoModel = sampleModel(
            provider = "xai",
            modelId = "grok-imagine-video",
            kind = MediaKind.VIDEO,
            operations = listOf(MediaOperation.GENERATE_VIDEO),
            resolutions = listOf("720p", "1080p"),
            durationsSeconds = listOf(5, 8),
            supportsFirstFrame = true,
            supportsAudio = true,
            r2vMaxResolution = "720p",
        )
        val okVideo = buildMediaStudioRequest(
            EMPTY_MEDIA_STUDIO_DRAFT.copy(
                mode = MediaStudioMode.VIDEO,
                prompt = "Ocean waves",
                count = 4,
                references = listOf(MediaStudioReference("first.png")),
            ),
            videoModel,
        )
        assertTrue(okVideo is MediaStudioBuildResult.Ok)
        val videoOk = okVideo as MediaStudioBuildResult.Ok
        assertEquals(1, videoOk.count)
        val req = videoOk.request as MediaStudioGenerateRequest.GenerateVideo
        assertEquals("first.png", req.args.imagePath)
        assertEquals(5, req.args.durationSeconds)
    }

    @Test
    fun displayFormatErrorSanitizationGlyphAndZoomClampMatchRn() {
        assertEquals("Square", formatMobileRatioDescriptorRes("1:1")?.let(A8TestStringResolver::getString))
        assertEquals("Widescreen", formatMobileRatioDescriptorRes("16:9")?.let(A8TestStringResolver::getString))
        assertEquals("Vertical", formatMobileRatioDescriptorRes("9:16")?.let(A8TestStringResolver::getString))
        assertEquals("Portrait", formatMobileRatioDescriptorRes("4:5")?.let(A8TestStringResolver::getString))
        assertEquals("Landscape", formatMobileRatioDescriptorRes("3:2")?.let(A8TestStringResolver::getString))
        assertNull(formatMobileRatioDescriptorRes("7:3"))

        val fallback = MediaText.Res(R.string.a8_media_generation_failed)
        assertEquals(
            "Too many requests. Please wait a moment and try again.",
            sanitizeMobileMediaError("HTTP 429 rate_limit exceeded", fallback).resolveEnglish(),
        )
        assertEquals(
            "Authentication failed. Check your provider account or API key.",
            sanitizeMobileMediaError("Missing OPENAI_API_KEY", fallback).resolveEnglish(),
        )
        assertEquals(
            "The request was blocked by safety filters. Try adjusting your prompt.",
            sanitizeMobileMediaError("content_policy rejection", fallback).resolveEnglish(),
        )
        assertEquals(
            "Generation failed",
            sanitizeMobileMediaError("""{"error":"raw_json"}""", fallback).resolveEnglish(),
        )

        assertEquals(16f to 9f, mediaRatioGlyphSize("16:9", 16f))
        assertEquals(16f to 16f, mediaRatioGlyphSize("bad", 16f))

        assertEquals(150f, clampZoomOffset(500f, 2f, 300f), 0.01f)
        assertEquals(-150f, clampZoomOffset(-500f, 2f, 300f), 0.01f)
        assertEquals(40f, clampZoomOffset(40f, 2f, 300f), 0.01f)
        assertEquals(0f, clampZoomOffset(80f, 1f, 300f), 0.01f)
    }
}
