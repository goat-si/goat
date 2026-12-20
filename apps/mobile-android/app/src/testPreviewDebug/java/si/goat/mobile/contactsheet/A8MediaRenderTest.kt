package si.goat.mobile.contactsheet

import android.content.Intent
import android.view.View
import androidx.activity.compose.setContent
import androidx.compose.runtime.CompositionLocalProvider
import androidx.test.core.app.ApplicationProvider
import kotlinx.coroutines.CompletableDeferred
import org.junit.After
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import org.robolectric.shadows.ShadowChoreographer
import si.goat.mobile.DemoLaunch
import si.goat.mobile.app.MainActivity
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.media.MediaBinaryPayload
import si.goat.mobile.core.media.MediaCapabilitiesResponse
import si.goat.mobile.core.media.MediaEditImageArgs
import si.goat.mobile.core.media.MediaGenerateImageArgs
import si.goat.mobile.core.media.MediaGenerateVideoArgs
import si.goat.mobile.core.media.MediaGenerationResult
import si.goat.mobile.core.media.MediaHostCalls
import si.goat.mobile.core.media.MediaInputUploadResult
import si.goat.mobile.core.media.MediaLibraryItem
import si.goat.mobile.core.media.MediaLibraryPage
import si.goat.mobile.core.media.MediaLibraryQuery
import si.goat.mobile.core.media.MediaLibraryUpdateArgs
import si.goat.mobile.core.media.MediaStudioMode
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.core.media.PreviewMediaHostCalls
import si.goat.mobile.core.media.defaultPreviewMediaCapabilities
import si.goat.mobile.core.media.defaultPreviewMediaItems
import si.goat.mobile.features.media.studio.EMPTY_MEDIA_STUDIO_DRAFT
import si.goat.mobile.features.media.studio.MediaStudioDestination
import si.goat.mobile.features.media.studio.MediaStudioDraft
import si.goat.mobile.features.media.studio.MediaStudioDraftRegistry
import si.goat.mobile.features.media.studio.MediaStudioReference
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import java.io.File
import java.time.Duration

/**
 * Headless Light and Dark evidence renders for lane A8 Media (`MediaStudioDestination`).
 * One `@Test` method per class so Robolectric shares one Choreographer across scenarios.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35], qualifiers = "w411dp-h891dp-xhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class A8MediaRenderTest {
    private val ui = ComposeWindowDriver()
    private val outDir = File("build/outputs/a8-evidence/media")

    private fun removeWindowsExcept(keep: View?) {
        val globalClass = Class.forName("android.view.WindowManagerGlobal")
        val global = globalClass.getMethod("getInstance").invoke(null)
        val remove = globalClass.getMethod("removeView", View::class.java, Boolean::class.javaPrimitiveType)
        ui.rootViews().filter { it !== keep }.forEach { remove.invoke(global, it, true) }
    }

    // The capsule's + menu is a DropdownMenu; with Robolectric's unpaused Choreographer its frame loop spins until the
    // heap runs out. Paused, frames advance only in settle().
    @Before
    fun pauseChoreographer() {
        ShadowChoreographer.setPaused(true)
        ShadowChoreographer.setFrameDelay(Duration.ofMillis(16))
    }

    @After
    fun closeWindows() {
        removeWindowsExcept(keep = null)
        ShadowChoreographer.reset()
    }

    private fun launchHost() = Robolectric.buildActivity(
        MainActivity::class.java,
        Intent(ApplicationProvider.getApplicationContext(), MainActivity::class.java).putExtra(DemoLaunch.EXTRA_DEMO, true),
    ).setup().also {
        ui.settle(400)
    }

    private class MediaOverrideClient(
        private val delegate: PreviewGoatCoreClient,
        private val media: MediaHostCalls,
    ) : GoatCoreClient by delegate {
        override suspend fun fetchMediaLibrary(environmentId: String, query: MediaLibraryQuery): CoreValueResult<MediaLibraryPage> =
            media.fetchMediaLibrary(environmentId, query)
        override suspend fun updateMediaItem(environmentId: String, itemId: String, args: MediaLibraryUpdateArgs): CoreValueResult<MediaLibraryItem> =
            media.updateMediaItem(environmentId, itemId, args)
        override suspend fun deleteMediaItem(environmentId: String, itemId: String): CoreValueResult<Unit> =
            media.deleteMediaItem(environmentId, itemId)
        override suspend fun uploadMediaInput(environmentId: String, bytes: ByteArray, mimeType: String): CoreValueResult<MediaInputUploadResult> =
            media.uploadMediaInput(environmentId, bytes, mimeType)
        override suspend fun fetchMediaCapabilities(environmentId: String): CoreValueResult<MediaCapabilitiesResponse> =
            media.fetchMediaCapabilities(environmentId)
        override suspend fun setMediaProviderEnabled(environmentId: String, provider: String, enabled: Boolean): CoreValueResult<MediaCapabilitiesResponse> =
            media.setMediaProviderEnabled(environmentId, provider, enabled)
        override suspend fun saveMediaProviderKey(environmentId: String, provider: String, apiKey: String): CoreValueResult<MediaCapabilitiesResponse> =
            media.saveMediaProviderKey(environmentId, provider, apiKey)
        override suspend fun deleteMediaProviderKey(environmentId: String, provider: String): CoreValueResult<MediaCapabilitiesResponse> =
            media.deleteMediaProviderKey(environmentId, provider)
        override suspend fun generateMediaImage(environmentId: String, args: MediaGenerateImageArgs): CoreValueResult<MediaGenerationResult> =
            media.generateMediaImage(environmentId, args)
        override suspend fun editMediaImage(environmentId: String, args: MediaEditImageArgs): CoreValueResult<MediaGenerationResult> =
            media.editMediaImage(environmentId, args)
        override suspend fun generateMediaVideo(environmentId: String, args: MediaGenerateVideoArgs): CoreValueResult<MediaGenerationResult> =
            media.generateMediaVideo(environmentId, args)
        override suspend fun fetchMediaBytes(environmentId: String, urlPath: String): CoreValueResult<MediaBinaryPayload> =
            media.fetchMediaBytes(environmentId, urlPath)
    }

    private fun renderState(
        name: String,
        darkTheme: Boolean,
        client: GoatCoreClient,
        initialDraft: MediaStudioDraft = EMPTY_MEDIA_STUDIO_DRAFT,
        drive: () -> Unit = {},
    ) {
        val envId = "host-mac-lan"
        MediaStudioDraftRegistry.updateDraft(envId) { initialDraft }
        val controller = launchHost()
        val activity = controller.get()
        val navigator = GoatNavigator(GoatNavigationState(), GoatDestinationRegistry())
        activity.setContent {
            GoatNativeTheme(darkTheme = darkTheme, dynamicColor = false) {
                CompositionLocalProvider(LocalGoatNavigator provides navigator) {
                    MediaStudioDestination(
                        route = GoatRoute.MediaStudio(environmentId = envId),
                        coreClient = client,
                    )
                }
            }
        }
        ui.settle(600)
        drive()
        ui.settle(400)
        val decor = activity.window.decorView
        val w = decor.width.coerceAtLeast(822)
        val h = decor.height.coerceAtLeast(1782)
        val suffix = if (darkTheme) "dark" else "light"
        val frame = ui.render(w, h)
        try {
            ui.writePng(frame, File(outDir, "media-$name-$suffix.png"))
        } finally {
            frame.recycle()
        }
        controller.pause().stop().destroy()
        removeWindowsExcept(keep = null)
    }

    @Test
    fun renderAllMediaStatesLightAndDark() {
        for (dark in listOf(false, true)) {
            // 1. Empty All + Empty Filtered ("No media" / "Nothing here yet")
            val emptyClient = MediaOverrideClient(
                PreviewGoatCoreClient(),
                PreviewMediaHostCalls(initialItems = emptyList()),
            )
            renderState("empty-all", dark, emptyClient) {
                ui.assertShows("No media")
                ui.assertShows("Quiet landscape")
            }
            renderState("empty-filtered", dark, emptyClient) {
                ui.click("Saved")
                ui.assertShows("Nothing here yet")
                ui.assertShows("Show all")
            }

            // 2. Populated grids per filter (All, Images, Videos, Saved)
            renderState("grid-all", dark, PreviewGoatCoreClient()) {
                ui.assertShows("Media")
                ui.assertShows("All")
            }
            renderState("grid-images", dark, PreviewGoatCoreClient()) {
                ui.click("Images")
                ui.assertShows("Sunlit ceramic vase")
            }
            renderState("grid-videos", dark, PreviewGoatCoreClient()) {
                ui.click("Videos")
                ui.assertShows("8s")
            }
            renderState("grid-saved", dark, PreviewGoatCoreClient()) {
                ui.click("Saved")
                ui.assertShows("Sunlit ceramic vase")
            }

            // 3. Generating state (in-flight pending tile)
            val pendingGate = CompletableDeferred<CoreValueResult<MediaGenerationResult>>()
            val baseMedia = PreviewMediaHostCalls()
            val generatingClient = MediaOverrideClient(
                PreviewGoatCoreClient(),
                object : MediaHostCalls by baseMedia {
                    override suspend fun generateMediaImage(
                        environmentId: String,
                        args: MediaGenerateImageArgs,
                    ): CoreValueResult<MediaGenerationResult> = pendingGate.await()
                },
            )
            renderState(
                name = "generating",
                darkTheme = dark,
                client = generatingClient,
                initialDraft = EMPTY_MEDIA_STUDIO_DRAFT.copy(prompt = "Glass sculpture in studio daylight"),
            ) {
                ui.click("Generate")
                ui.assertShows("Generating")
            }

            // 4. Capsule disabled/enabled per mode
            // The empty-prompt (disabled Generate) capsule is the default screen: see grid-all.
            renderState(
                name = "capsule-image-enabled",
                darkTheme = dark,
                client = PreviewGoatCoreClient(),
                initialDraft = EMPTY_MEDIA_STUDIO_DRAFT.copy(
                    mode = MediaStudioMode.IMAGE,
                    prompt = "Minimal ceramic bowl on linen table",
                ),
            ) {
                ui.assertShows("Codex CLI Image")
            }
            renderState(
                name = "capsule-video-enabled",
                darkTheme = dark,
                client = PreviewGoatCoreClient(),
                initialDraft = EMPTY_MEDIA_STUDIO_DRAFT.copy(
                    mode = MediaStudioMode.VIDEO,
                    prompt = "Slow dolly through misty cedar forest",
                ),
            ) {
                ui.assertShows("Video")
                ui.assertShows("5s")
            }
            renderState(
                name = "capsule-edit-enabled",
                darkTheme = dark,
                client = PreviewGoatCoreClient(),
                initialDraft = EMPTY_MEDIA_STUDIO_DRAFT.copy(
                    mode = MediaStudioMode.EDIT,
                    prompt = "Shift light to warm golden hour",
                    references = listOf(
                        MediaStudioReference(
                            path = "library/media-1.png",
                            previewUrl = "/api/media-gen/thumb/media-1",
                            itemId = "media-1",
                        ),
                    ),
                ),
            ) {
                ui.assertShows("Edit")
            }
            val unconfiguredCaps = defaultPreviewMediaCapabilities().let { caps ->
                MediaCapabilitiesResponse(
                    providers = caps.providers.map { it.copy(enabled = false, ready = false, hasStoredKey = false) },
                    models = caps.models.map { it.copy(configured = false) },
                )
            }
            val unconfiguredClient = MediaOverrideClient(
                PreviewGoatCoreClient(),
                PreviewMediaHostCalls(
                    initialItems = defaultPreviewMediaItems(),
                    initialCapabilities = unconfiguredCaps,
                ),
            )
            renderState(
                name = "capsule-unconfigured-disabled",
                darkTheme = dark,
                client = unconfiguredClient,
                initialDraft = EMPTY_MEDIA_STUDIO_DRAFT.copy(prompt = "Prompt with no configured model"),
            ) {
                ui.assertShows("Connect key")
            }

            // 5. Options sheet (Ratio sheet with glyphs & orientation subtitles)
            renderState("options-sheet", dark, PreviewGoatCoreClient()) {
                ui.click("1:1")
                ui.assertShows("Ratio")
                ui.assertShows("Widescreen")
            }

            // 5b. The capsule's + menu (RN MobileMediaPromptCapsule.tsx:169-178) and its Library item, which switches the
            // grid to images for picking a reference (RN MobileMediaStudioScreen.tsx:333-336).
            renderState("capsule-add-menu", dark, PreviewGoatCoreClient()) {
                ui.click("Add image")
                ui.settle(3_000)
                ui.assertShows("Library")
                ui.assertShows("Photos")
            }
            renderState("pick-from-library", dark, PreviewGoatCoreClient()) {
                ui.click("Add image")
                ui.settle(3_000)
                ui.click("Library")
                ui.settle()
                ui.assertShows("Choose image")
                ui.assertShows("Cancel")
            }

            // 6. Providers sheet
            renderState("providers-sheet", dark, PreviewGoatCoreClient()) {
                ui.click("Providers")
                ui.assertShows("Subscription & local")
                ui.assertShows("API keys")
            }

            // 7. Viewer (edited item with Before/After + Info open)
            renderState("viewer", dark, PreviewGoatCoreClient()) {
                ui.click("Warm dusk tungsten light on the ceramic vase")
                ui.assertShows("Before")
                ui.assertShows("After")
                ui.click("Info")
                ui.assertShows("OpenAI · GPT Image 1.5")
            }

            // 7b. Video viewer (routes video to framework MediaPlayer + TextureView player)
            renderState("viewer-video", dark, PreviewGoatCoreClient()) {
                ui.click("Slow pan across paper-cut architectural courtyard")
                ui.assertShows("Close")
                ui.assertShows("Share")
            }

            // 8. Delete confirmation ("Delete media?" / "This cannot be undone.")
            renderState("delete-confirm", dark, PreviewGoatCoreClient()) {
                ui.click("Sunlit ceramic vase on travertine plinth, soft morning shadows")
                ui.click("Delete")
                ui.assertShows("Delete media?")
                ui.assertShows("This cannot be undone.")
            }
        }
    }
}
