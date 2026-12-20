package si.goat.mobile.features.richcontent.media

import android.content.ClipboardManager
import android.graphics.Bitmap
import android.os.Looper
import android.view.View
import android.view.ViewGroup
import androidx.activity.ComponentActivity
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.width
import androidx.compose.runtime.BroadcastFrameClock
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.Recomposer
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.snapshots.Snapshot
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.ComposeView
import androidx.compose.ui.platform.ViewRootForTest
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getAllSemanticsNodes
import androidx.compose.ui.semantics.getOrNull
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.launch
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import si.goat.mobile.core.media.GoatRichContentHost
import si.goat.mobile.core.media.HostCallError
import si.goat.mobile.core.media.HostCallResult
import si.goat.mobile.core.media.HostMediaPayload
import si.goat.mobile.core.media.MessageAttachmentRef
import si.goat.mobile.features.richcontent.ProvideRichContent
import si.goat.mobile.features.richcontent.RichContentScope
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import java.io.ByteArrayOutputStream
import java.util.concurrent.CopyOnWriteArrayList

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class RichMarkdownImageAndCollageTest {
    // Compose state written here posts to the main looper once Compose's snapshot observer runs. Run it
    // before Robolectric's reset drops it and leaves Compose's main dispatcher stuck for later classes.
    @org.junit.After
    fun drainMainLooper() {
        org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper()).idleFor(java.time.Duration.ofMillis(16))
    }


    private data class LoadImageCall(
        val environmentId: String,
        val threadId: String?,
        val source: String,
    )

    private class FakeMediaHost(
        private val onLoadImage: (String, String?, String) -> HostCallResult<HostMediaPayload> = { _, _, _ ->
            GoatRichContentHost.notAttached()
        },
        private val onLoadAttachment: (String, String?, String) -> HostCallResult<HostMediaPayload> = { _, _, _ ->
            GoatRichContentHost.notAttached()
        },
    ) : GoatRichContentHost {
        val imageCalls = CopyOnWriteArrayList<LoadImageCall>()

        override suspend fun loadThreadImage(
            environmentId: String,
            threadId: String?,
            source: String,
        ): HostCallResult<HostMediaPayload> {
            imageCalls += LoadImageCall(environmentId, threadId, source)
            return onLoadImage(environmentId, threadId, source)
        }

        override suspend fun loadThreadAttachment(
            environmentId: String,
            threadId: String?,
            attachmentId: String,
        ): HostCallResult<HostMediaPayload> = onLoadAttachment(environmentId, threadId, attachmentId)
    }

    private fun makePngBytes(width: Int = 32, height: Int = 24): ByteArray {
        val bitmap = Bitmap.createBitmap(width, height, Bitmap.Config.ARGB_8888)
        val out = ByteArrayOutputStream()
        bitmap.compress(Bitmap.CompressFormat.PNG, 100, out)
        bitmap.recycle()
        return out.toByteArray()
    }

    // ---- N6-203: RichMarkdownImage with threadId = null (artifacts) ----

    @Test
    fun richMarkdownImage_withNullThreadId_loadsViaHostAndRendersClickableImage() {
        val png = makePngBytes()
        val host = FakeMediaHost(
            onLoadImage = { _, _, _ ->
                HostCallResult.Success(HostMediaPayload("diagram.png", "image/png", png))
            },
        )
        val scope = RichContentScope(
            host = host,
            environmentId = "env-artifact",
            threadId = null,
            machineLabel = "Mac Studio",
        )

        withIsolatedComposeHost { hostRunner ->
            hostRunner.setContent {
                GoatNativeTheme(darkTheme = false) {
                    CompositionLocalProvider(LocalMediaDecodeDispatcher provides Dispatchers.Unconfined) {
                        ProvideRichContent(scope) {
                            Box(modifier = Modifier.width(360.dp)) {
                                RichMarkdownImage(
                                    image = MarkdownImageRef(
                                        source = "docs/diagram.png",
                                        alt = "Architecture diagram",
                                        title = null,
                                    ),
                                )
                            }
                        }
                    }
                }
            }

            val nodes = hostRunner.nodes()
            assertEquals("Expected loadThreadImage call for artifact markdown image", 1, host.imageCalls.size)
            assertEquals("env-artifact", host.imageCalls[0].environmentId)
            assertNull("Artifact markdown image must pass threadId = null", host.imageCalls[0].threadId)
            assertEquals("docs/diagram.png", host.imageCalls[0].source)

            val imageNode = nodes.firstOrNull { node ->
                node.config.getOrNull(SemanticsProperties.Role) == Role.Image &&
                    node.config.getOrNull(SemanticsProperties.ContentDescription)
                        .orEmpty()
                        .contains("Architecture diagram")
            }
            assertNotNull("Expected rendered Role.Image node for artifact image", imageNode)
        }
    }

    @Test
    fun richMarkdownImage_withBlankThreadId_normalizesToNullAndLoads() {
        val png = makePngBytes()
        val host = FakeMediaHost(
            onLoadImage = { _, _, _ ->
                HostCallResult.Success(HostMediaPayload("chart.png", "image/png", png))
            },
        )
        val scope = RichContentScope(
            host = host,
            environmentId = "env-1",
            threadId = "   ",
            machineLabel = "Mac",
        )

        withIsolatedComposeHost { hostRunner ->
            hostRunner.setContent {
                GoatNativeTheme(darkTheme = false) {
                    CompositionLocalProvider(LocalMediaDecodeDispatcher provides Dispatchers.Unconfined) {
                        ProvideRichContent(scope) {
                            Box(modifier = Modifier.width(360.dp)) {
                                RichMarkdownImage(
                                    image = MarkdownImageRef(
                                        source = "https://example.com/chart.png",
                                        alt = "Quarterly chart",
                                        title = null,
                                    ),
                                )
                            }
                        }
                    }
                }
            }

            val nodes = hostRunner.nodes()
            assertEquals(1, host.imageCalls.size)
            assertNull(host.imageCalls[0].threadId)
            assertTrue(
                nodes.any { node ->
                    node.config.getOrNull(SemanticsProperties.Role) == Role.Image &&
                        node.config.getOrNull(SemanticsProperties.ContentDescription)
                            .orEmpty()
                            .contains("Quarterly chart")
                },
            )
        }
    }

    @Test
    fun richMarkdownImage_withNullThreadId_failureStateAllowsRetry() {
        val png = makePngBytes()
        var attempts = 0
        val host = FakeMediaHost(
            onLoadImage = { _, _, _ ->
                attempts++
                if (attempts == 1) {
                    HostCallResult.Failure(HostCallError(code = "not_found", message = "Offline"))
                } else {
                    HostCallResult.Success(HostMediaPayload("shot.png", "image/png", png))
                }
            },
        )
        val scope = RichContentScope(
            host = host,
            environmentId = "env-1",
            threadId = null,
            machineLabel = "Mac",
        )

        withIsolatedComposeHost { hostRunner ->
            hostRunner.setContent {
                GoatNativeTheme(darkTheme = false) {
                    CompositionLocalProvider(LocalMediaDecodeDispatcher provides Dispatchers.Unconfined) {
                        ProvideRichContent(scope) {
                            Box(modifier = Modifier.width(360.dp)) {
                                RichMarkdownImage(
                                    image = MarkdownImageRef("shot.png", "Screenshot", null),
                                )
                            }
                        }
                    }
                }
            }

            val firstNodes = hostRunner.nodes()
            val retryNode = firstNodes.firstOrNull { node ->
                node.config.getOrNull(SemanticsProperties.ContentDescription)
                    .orEmpty()
                    .contains("Retry image")
            }
            assertNotNull("Expected Retry image button after artifact image failure", retryNode)
            retryNode!!.config.getOrNull(SemanticsActions.OnClick)?.action?.invoke()

            val afterRetryNodes = hostRunner.nodes()
            assertEquals(2, host.imageCalls.size)
            assertTrue(
                afterRetryNodes.any { node ->
                    node.config.getOrNull(SemanticsProperties.Role) == Role.Image &&
                        node.config.getOrNull(SemanticsProperties.ContentDescription)
                            .orEmpty()
                            .contains("Screenshot")
                },
            )
        }
    }

    @Test
    fun richMarkdownImage_withoutScope_keepsLinkTextFallback() {
        withIsolatedComposeHost { hostRunner ->
            hostRunner.setContent {
                GoatNativeTheme(darkTheme = false) {
                    Box(modifier = Modifier.width(360.dp)) {
                        RichMarkdownImage(
                            image = MarkdownImageRef("offline.png", "Offline diagram", null),
                        )
                    }
                }
            }

            val nodes = hostRunner.nodes()
            assertTrue(
                "Missing scope must render fallback label",
                nodes.any { node ->
                    node.config.getOrNull(SemanticsProperties.ContentDescription)
                        .orEmpty()
                        .contains("Offline diagram")
                },
            )
            assertFalse(
                "Missing scope must not render clickable Role.Image",
                nodes.any { it.config.getOrNull(SemanticsProperties.Role) == Role.Image },
            )
        }
    }

    // ---- N6-205b: Long-press MediaActionsMenu on RichMarkdownImage ----

    @Test
    fun richMarkdownImage_exposesLongPressMediaActionsMenu() {
        val png = makePngBytes()
        val host = FakeMediaHost(
            onLoadImage = { _, _, _ ->
                HostCallResult.Success(HostMediaPayload("diagram.png", "image/png", png))
            },
        )
        val scope = RichContentScope(
            host = host,
            environmentId = "env-1",
            threadId = "thr-1",
            machineLabel = "Mac",
        )

        withIsolatedComposeHost { hostRunner ->
            hostRunner.setContent {
                GoatNativeTheme(darkTheme = false) {
                    CompositionLocalProvider(LocalMediaDecodeDispatcher provides Dispatchers.Unconfined) {
                        ProvideRichContent(scope) {
                            Box(modifier = Modifier.width(360.dp)) {
                                RichMarkdownImage(
                                    image = MarkdownImageRef(
                                        source = "/workspace/docs/diagram.png",
                                        alt = "Diagram",
                                        title = null,
                                    ),
                                )
                            }
                        }
                    }
                }
            }

            val nodes = hostRunner.nodes()
            val imageNode = nodes.firstOrNull { node ->
                node.config.getOrNull(SemanticsProperties.Role) == Role.Image &&
                    node.config.getOrNull(SemanticsProperties.ContentDescription)
                        .orEmpty()
                        .contains("Diagram")
            }
            assertNotNull("Expected rendered image node", imageNode)
            val longClick = imageNode!!.config.getOrNull(SemanticsActions.OnLongClick)
            assertNotNull("RichMarkdownImage must expose OnLongClick for MediaActionsMenu", longClick)
            assertEquals("Media actions", longClick!!.label)
            assertTrue(longClick.action!!.invoke())

            val clipboard = hostRunner.activity.getSystemService(ClipboardManager::class.java)
            assertNull(clipboard?.primaryClip)
        }
    }

    // ---- N6-208: MessageImageCollage handling DecodedMedia.Svg ----

    @Test
    fun messageImageCollage_withSvgPayload_rendersSvgTileInsteadOfInfiniteLoading() {
        val svgBytes = """<svg viewBox="0 0 200 100"><rect width="200" height="100" fill="#111"/></svg>"""
            .toByteArray()
        val host = FakeMediaHost(
            onLoadAttachment = { _, _, _ ->
                HostCallResult.Success(HostMediaPayload("badge.png", "image/svg+xml", svgBytes))
            },
        )
        val scope = RichContentScope(
            host = host,
            environmentId = "env-1",
            threadId = "thr-1",
            machineLabel = "Mac",
        )
        val attachment = MessageAttachmentRef(
            attachmentId = "att-svg-1",
            name = "badge.png",
            mimeType = "image/png",
            sizeBytes = svgBytes.size.toLong(),
        )
        val decodedTiles = mutableStateMapOf<String, DecodedMedia>()
        var openedIndex: Int? = null

        withIsolatedComposeHost { hostRunner ->
            hostRunner.setContent {
                GoatNativeTheme(darkTheme = false) {
                    CompositionLocalProvider(LocalMediaDecodeDispatcher provides Dispatchers.Unconfined) {
                        Box(modifier = Modifier.width(320.dp)) {
                            MessageImageCollage(
                                images = listOf(attachment),
                                scope = scope,
                                decodedTiles = decodedTiles,
                                onOpenIndex = { openedIndex = it },
                            )
                        }
                    }
                }
            }

            val nodes = hostRunner.nodes()
            assertTrue(
                "Expected attachment bytes to decode as DecodedMedia.Svg",
                decodedTiles["att-svg-1"] is DecodedMedia.Svg,
            )
            assertFalse(
                "DecodedMedia.Svg tile must NOT stay stuck on Loading spinner",
                nodes.any { node ->
                    node.config.getOrNull(SemanticsProperties.ContentDescription)
                        .orEmpty()
                        .contains("Loading badge.png")
                },
            )
            val openNode = nodes.firstOrNull { node ->
                node.config.getOrNull(SemanticsProperties.Role) == Role.Image &&
                    node.config.getOrNull(SemanticsProperties.ContentDescription)
                        .orEmpty()
                        .contains("Open badge.png")
            }
            assertNotNull("Expected clickable SVG tile 'Open badge.png'", openNode)
            openNode!!.config.getOrNull(SemanticsActions.OnClick)?.action?.invoke()
            assertEquals(0, openedIndex)
        }
    }

    @Test
    fun collageTileHelpers_classifySvgAndClampIntrinsicAspectRatio() {
        val svg = DecodedMedia.Svg(
            xml = """<svg viewBox="0 0 400 100"></svg>""",
            bytes = "<svg/>".toByteArray(),
            name = "wide.svg",
            mimeType = "image/svg+xml",
        )
        assertEquals(
            CollageTileRenderState.SVG,
            resolveCollageTileState(hasScope = true, decoded = svg, loading = false),
        )
        assertEquals(
            CollageTileRenderState.FAILED,
            resolveCollageTileState(hasScope = false, decoded = null, loading = false),
        )
        assertEquals(
            CollageTileRenderState.LOADING,
            resolveCollageTileState(hasScope = true, decoded = null, loading = true),
        )
        // 400 / 100 = 4.0 -> clamped to MAX_LONE_ASPECT_RATIO (2.0f)
        assertEquals(2.0f, resolveCollageNaturalAspectRatio(svg), 0.001f)
    }

    /**
     * Drives Compose with a per-test [Recomposer] and [BroadcastFrameClock] so tests never suffer
     * from stale global Choreographer/GlobalSnapshotManager state when multiple Robolectric tests
     * share a JVM.
     */
    private class IsolatedComposeHost(val activity: ComponentActivity) {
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
