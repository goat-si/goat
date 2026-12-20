package si.goat.mobile.features.mediaviewer

import android.graphics.Bitmap
import android.os.Looper
import android.view.View
import android.view.ViewGroup
import androidx.activity.ComponentActivity
import androidx.compose.runtime.BroadcastFrameClock
import androidx.compose.runtime.Composable
import androidx.compose.runtime.Recomposer
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshots.Snapshot
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.platform.ComposeView
import androidx.compose.ui.platform.ViewRootForTest
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getAllSemanticsNodes
import androidx.compose.ui.semantics.getOrNull
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.launch
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.features.media.viewer.ImageLightboxState
import si.goat.mobile.features.media.viewer.ImageLightboxView
import si.goat.mobile.features.media.viewer.LightboxImageItem
import si.goat.mobile.features.media.viewer.LightboxImageSource
import si.goat.mobile.features.media.viewer.LightboxMath

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class ImageLightboxStabilityTest {
    // Compose state written here posts to the main looper once Compose's snapshot observer runs. Run it
    // before Robolectric's reset drops it and leaves Compose's main dispatcher stuck for later classes.
    @org.junit.After
    fun drainMainLooper() {
        org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper()).idleFor(java.time.Duration.ofMillis(16))
    }


    private fun bitmapSource(width: Int, height: Int): LightboxImageSource.BitmapSource =
        LightboxImageSource.BitmapSource(
            Bitmap.createBitmap(width, height, Bitmap.Config.ARGB_8888).asImageBitmap(),
        )

    @Test
    fun withUpdatedImages_preservesPageZoomPanAndChromeForSameEntryIdsAndResetsOnNewIds() {
        val placeholder = bitmapSource(1, 1)
        val decoded = bitmapSource(64, 48)
        val initialItems = listOf(
            LightboxImageItem(id = "md:0", title = "Zero", source = decoded),
            LightboxImageItem(id = "md:1", title = "One", source = decoded),
            LightboxImageItem(id = "md:2", title = "Two", source = placeholder),
        )
        val active = ImageLightboxState.initial(initialItems, startIndex = 0)
            .selectPage(1)
            .applyPinchZoom(
                zoomFactor = 2.5f,
                panDeltaX = 30f,
                panDeltaY = -20f,
                viewportWidth = 400f,
                viewportHeight = 400f,
            )
            .toggleChrome()

        val updatedItems = listOf(
            LightboxImageItem(id = "md:0", title = "Zero", source = decoded),
            LightboxImageItem(id = "md:1", title = "One", source = decoded),
            LightboxImageItem(id = "md:2", title = "Two", source = decoded),
        )
        val afterSiblingDecode = active.withUpdatedImages(updatedItems, startIndex = 0)
        assertEquals(1, afterSiblingDecode.currentIndex)
        assertEquals(active.scale, afterSiblingDecode.scale, 0.001f)
        assertEquals(active.offsetX, afterSiblingDecode.offsetX, 0.001f)
        assertEquals(active.offsetY, afterSiblingDecode.offsetY, 0.001f)
        assertEquals(false, afterSiblingDecode.chromeVisible)
        assertEquals(updatedItems, afterSiblingDecode.images)

        val differentGallery = listOf(
            LightboxImageItem(id = "md:other", title = "Other", source = decoded),
        )
        val afterSwap = active.withUpdatedImages(differentGallery, startIndex = 0)
        assertEquals(0, afterSwap.currentIndex)
        assertEquals(LightboxMath.MIN_ZOOM, afterSwap.scale, 0.001f)
        assertEquals(true, afterSwap.chromeVisible)
    }

    @Test
    fun siblingImageDecodeUpdate_preservesZoomInsteadOfResettingLightboxState() {
        val placeholder = bitmapSource(1, 1)
        val firstDecoded = bitmapSource(64, 48)
        val siblingDecoded = bitmapSource(80, 60)

        var items by mutableStateOf(
            listOf(
                LightboxImageItem(id = "md:first.png", title = "First", source = firstDecoded),
                LightboxImageItem(id = "md:second.png", title = "Second", source = placeholder),
            ),
        )

        withIsolatedComposeHost { hostRunner ->
            hostRunner.setContent {
                GoatNativeTheme(darkTheme = true) {
                    ImageLightboxView(
                        images = items,
                        initialIndex = 0,
                        onDismiss = {},
                    )
                }
            }

            val beforeNodes = hostRunner.nodes()
            val zoomAction = beforeNodes
                .flatMap { it.config.getOrNull(SemanticsActions.CustomActions).orEmpty() }
                .firstOrNull { it.label == "Zoom in" }
            assertNotNull("Expected 'Zoom in' TalkBack custom action", zoomAction)
            assertTrue(zoomAction!!.action())

            val zoomedNodes = hostRunner.nodes()
            assertTrue(
                "Expected lightbox to enter 250% zoomed state before sibling update",
                zoomedNodes.any { node ->
                    node.config.getOrNull(SemanticsProperties.StateDescription) == "Zoomed 250 percent"
                },
            )

            // Simulate sibling image finishing decode in MediaImageGalleryDialog (new list, same entry IDs).
            items = listOf(
                LightboxImageItem(id = "md:first.png", title = "First", source = firstDecoded),
                LightboxImageItem(id = "md:second.png", title = "Second", source = siblingDecoded),
            )

            val afterSiblingDecodeNodes = hostRunner.nodes()
            assertTrue(
                "Updating a sibling image with the same entry IDs must NOT reset zoom",
                afterSiblingDecodeNodes.any { node ->
                    node.config.getOrNull(SemanticsProperties.StateDescription) == "Zoomed 250 percent"
                },
            )
        }
    }

    @Test
    fun replacingGalleryWithDifferentEntryIds_resetsZoomAndPage() {
        val first = bitmapSource(64, 48)
        val replacement = bitmapSource(48, 48)

        var items by mutableStateOf(
            listOf(
                LightboxImageItem(id = "md:a.png", title = "A", source = first),
                LightboxImageItem(id = "md:b.png", title = "B", source = first),
            ),
        )

        withIsolatedComposeHost { hostRunner ->
            hostRunner.setContent {
                GoatNativeTheme(darkTheme = true) {
                    ImageLightboxView(
                        images = items,
                        initialIndex = 0,
                        onDismiss = {},
                    )
                }
            }

            val zoomAction = hostRunner.nodes()
                .flatMap { it.config.getOrNull(SemanticsActions.CustomActions).orEmpty() }
                .first { it.label == "Zoom in" }
            assertTrue(zoomAction.action())

            assertTrue(
                hostRunner.nodes().any {
                    it.config.getOrNull(SemanticsProperties.StateDescription) == "Zoomed 250 percent"
                },
            )

            // Swap to a different gallery (different entry IDs): zoom must reset.
            items = listOf(
                LightboxImageItem(id = "md:c.png", title = "C", source = replacement),
            )

            val afterReplace = hostRunner.nodes()
            assertTrue(
                "Replacing gallery entry IDs must reset zoom to Default zoom",
                afterReplace.any {
                    it.config.getOrNull(SemanticsProperties.StateDescription) == "Default zoom"
                },
            )
            assertEquals(
                1,
                afterReplace.count { node ->
                    node.config.getOrNull(SemanticsProperties.ContentDescription)
                        .orEmpty()
                        .contains("Image viewer")
                },
            )
        }
    }

    private class IsolatedComposeHost(private val activity: ComponentActivity) {
        private val frameClock = BroadcastFrameClock()
        private val parentJob = Job()
        private val scope = CoroutineScope(parentJob + Dispatchers.Unconfined + frameClock)
        private val recomposer = Recomposer(scope.coroutineContext)
        private var frameTimeNanos = 0L

        init {
            scope.launch(start = CoroutineStart.UNDISPATCHED) {
                recomposer.runRecomposeAndApplyChanges()
            }
        }

        fun setContent(content: @Composable () -> Unit) {
            val view = ComposeView(activity).apply {
                setParentCompositionContext(recomposer)
                setContent(content)
            }
            activity.setContentView(view)
            pumpFrames()
        }

        fun pumpFrames(count: Int = 6) {
            val looper = shadowOf(Looper.getMainLooper())
            repeat(count) {
                Snapshot.sendApplyNotifications()
                frameTimeNanos += 16_000_000L
                frameClock.sendFrame(frameTimeNanos)
                looper.idle()
            }
        }

        @OptIn(ExperimentalComposeUiApi::class)
        fun nodes(): List<SemanticsNode> {
            pumpFrames()
            return findComposeRoots(activity.window.decorView).flatMap { owner ->
                owner.measureAndLayoutForTest()
                owner.semanticsOwner.getAllSemanticsNodes(mergingEnabled = true)
            }
        }

        fun close() {
            recomposer.cancel()
            parentJob.cancel()
        }

        private fun findComposeRoots(view: View): List<ViewRootForTest> = when (view) {
            is ViewRootForTest -> listOf(view)
            is ViewGroup -> (0 until view.childCount).flatMap { findComposeRoots(view.getChildAt(it)) }
            else -> emptyList()
        }
    }

    private fun withIsolatedComposeHost(block: (IsolatedComposeHost) -> Unit) {
        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        val host = IsolatedComposeHost(controller.get())
        try {
            block(host)
        } finally {
            host.close()
            controller.pause().stop().destroy()
            // Run frames the teardown posted so none is left scheduled for the next Compose class in this sandbox.
            org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper()).idleFor(java.time.Duration.ofMillis(16))
        }
    }
}
