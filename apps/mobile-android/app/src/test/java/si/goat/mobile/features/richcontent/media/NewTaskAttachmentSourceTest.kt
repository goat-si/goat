package si.goat.mobile.features.richcontent.media

import android.os.Looper
import android.view.View
import android.view.ViewGroup
import androidx.activity.ComponentActivity
import androidx.compose.runtime.BroadcastFrameClock
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.Recomposer
import androidx.compose.runtime.snapshots.Snapshot
import androidx.compose.ui.ExperimentalComposeUiApi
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
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.shadows.ShadowDialog
import si.goat.mobile.core.media.HostCallResult
import si.goat.mobile.core.media.HostMediaPayload
import si.goat.mobile.features.richcontent.registerNewTaskAttachmentDestination
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.designsystem.theme.GoatNativeTheme

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class NewTaskAttachmentSourceTest {
    // Compose state written here posts to the main looper once Compose's snapshot observer runs. Run it
    // before Robolectric's reset drops it and leaves Compose's main dispatcher stuck for later classes.
    @org.junit.After
    fun drainMainLooper() {
        org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper()).idleFor(java.time.Duration.ofMillis(16))
    }


    @Test
    fun canUnwrapPastedTextInline_andMenuActions_matchRnLimits() {
        assertTrue(canUnwrapPastedTextInline("x".repeat(COMPOSER_PASTE_INLINE_UNWRAP_MAX_CHARS)))
        assertFalse(canUnwrapPastedTextInline("x".repeat(COMPOSER_PASTE_INLINE_UNWRAP_MAX_CHARS + 1)))
        assertFalse(
            canUnwrapPastedTextInline(
                text = "hello",
                currentDraftChars = COMPOSER_PASTE_MAX_INPUT_CHARS - 5,
            ),
        )

        val preview = DecodedTextPreview(text = "pasted text", truncated = false)
        val truncatedPreview = DecodedTextPreview(text = "pasted text", truncated = true)
        assertTrue(shouldShowPasteInlineAction(isDraft = true, sourceSupportsPasteInline = true, textPreview = preview))
        assertFalse(shouldShowPasteInlineAction(isDraft = false, sourceSupportsPasteInline = true, textPreview = preview))
        assertFalse(shouldShowPasteInlineAction(isDraft = true, sourceSupportsPasteInline = false, textPreview = preview))
        assertFalse(shouldShowPasteInlineAction(isDraft = true, sourceSupportsPasteInline = true, textPreview = truncatedPreview))

        val actions = resolveAttachmentMenuActions(
            isDraft = true,
            canPasteInline = true,
            renderedMode = AttachmentRenderedMode.MARKDOWN,
            activeMode = AttachmentActiveMode.SOURCE,
            hasTextContent = true,
            canOpenInViewer = true,
        )
        assertEquals(
            listOf(
                AttachmentMenuActionId.PASTE_INLINE,
                AttachmentMenuActionId.PREVIEW,
                AttachmentMenuActionId.SOURCE,
                AttachmentMenuActionId.WORD_WRAP,
                AttachmentMenuActionId.COPY,
                AttachmentMenuActionId.SHARE,
                AttachmentMenuActionId.OPEN_IN_VIEWER,
                AttachmentMenuActionId.REMOVE_FROM_DRAFT,
            ),
            actions,
        )

        val noViewerActions = resolveAttachmentMenuActions(
            isDraft = false,
            canPasteInline = false,
            renderedMode = null,
            activeMode = AttachmentActiveMode.SOURCE,
            hasTextContent = false,
            canOpenInViewer = false,
        )
        assertEquals(listOf(AttachmentMenuActionId.SHARE), noViewerActions)
    }

    @Test
    fun registerNewTaskAttachmentDestination_rendersDraftSubtitlePasteInlineAndRemove() {
        var removedId: String? = null
        var pastedArgs: Pair<String, String>? = null
        val source = object : NewTaskAttachmentSource {
            override suspend fun load(attachmentId: String): HostCallResult<HostMediaPayload> =
                HostCallResult.Success(
                    HostMediaPayload(
                        name = "pasted-text.txt",
                        mimeType = "text/plain",
                        bytes = "Hello from pasted draft".toByteArray(),
                    ),
                )

            override fun canPasteInline(attachmentId: String): Boolean = true

            override fun pasteInline(attachmentId: String, text: String): PasteInlineResult {
                pastedArgs = attachmentId to text
                return PasteInlineResult.Pasted
            }

            override fun removeFromDraft(attachmentId: String) {
                removedId = attachmentId
            }
        }

        val registry = GoatDestinationRegistry()
        assertFalse(registry.isRegistered(GoatRouteName.NewTaskAttachment))
        registry.registerNewTaskAttachmentDestination(source)
        assertTrue(registry.isRegistered(GoatRouteName.NewTaskAttachment))
        val route = GoatRoute.NewTaskAttachment(attachmentId = "draft-att-1")
        assertTrue(registry.canDraw(route))

        val navigator = GoatNavigator(GoatNavigationState(), registry)
        navigator.navigate(route)
        assertEquals(1, navigator.stack.size)

        withIsolatedHost { composeHost ->
            composeHost.renderDraft(navigator, registry, route)

            val headerTexts = composeHost.collectTexts()
            assertTrue(
                "Expected 'Draft attachment · 1 KB' subtitle; saw $headerTexts",
                headerTexts.any { it == "Draft attachment · 1 KB" },
            )

            composeHost.clickByDescription("File actions")
            composeHost.pumpFrames()
            val menuTexts = composeHost.collectTexts()
            assertTrue("Expected 'Paste inline' action; saw $menuTexts", menuTexts.any { it == "Paste inline" })
            assertTrue("Expected 'Remove from draft' action; saw $menuTexts", menuTexts.any { it == "Remove from draft" })

            composeHost.clickByText("Paste inline")
            composeHost.pumpFrames()
            assertEquals("draft-att-1" to "Hello from pasted draft", pastedArgs)
            assertEquals("Pasting inline must pop back to the draft", 0, navigator.stack.size)

            // Verify Remove from draft also calls source and navigates back.
            navigator.navigate(route)
            assertEquals(1, navigator.stack.size)
            composeHost.clickByDescription("File actions")
            composeHost.pumpFrames()
            composeHost.clickByText("Remove from draft")
            composeHost.pumpFrames()
            assertEquals("draft-att-1", removedId)
            assertEquals("Removing from draft must pop back to the draft", 0, navigator.stack.size)
        }
    }

    @Test
    fun pasteInlineExceedsInputLimit_showsRnAlertDialogAndStaysOnScreen() {
        val source = object : NewTaskAttachmentSource {
            override suspend fun load(attachmentId: String): HostCallResult<HostMediaPayload> =
                HostCallResult.Success(
                    HostMediaPayload("pasted.txt", "text/plain", "long paste".toByteArray()),
                )

            override fun canPasteInline(attachmentId: String): Boolean = true
            override fun pasteInline(attachmentId: String, text: String): PasteInlineResult =
                PasteInlineResult.ExceedsInputLimit

            override fun removeFromDraft(attachmentId: String) = Unit
        }

        val registry = GoatDestinationRegistry().apply { registerNewTaskAttachmentDestination(source) }
        val navigator = GoatNavigator(GoatNavigationState(), registry)
        val route = GoatRoute.NewTaskAttachment("draft-att-2")
        navigator.navigate(route)

        withIsolatedHost { composeHost ->
            composeHost.renderDraft(navigator, registry, route)

            composeHost.clickByDescription("File actions")
            composeHost.pumpFrames()
            composeHost.clickByText("Paste inline")
            composeHost.pumpFrames()

            assertEquals("Screen must stay open on ExceedsInputLimit", 1, navigator.stack.size)
            val dialogTexts = composeHost.collectTexts()
            assertTrue("Expected 'Cannot paste inline' alert; saw $dialogTexts", dialogTexts.any { it == "Cannot paste inline" })
            assertTrue(
                "Expected RN limit copy; saw $dialogTexts",
                dialogTexts.any { it == "Unwrapping this pasted text would exceed the message character limit." },
            )
        }
    }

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

        fun renderDraft(
            navigator: GoatNavigator,
            registry: GoatDestinationRegistry,
            route: GoatRoute.NewTaskAttachment,
        ) {
            val testDispatchers = AttachmentDispatchers(
                io = Dispatchers.Unconfined,
                default = Dispatchers.Unconfined,
            )
            val view = ComposeView(activity).apply {
                setParentCompositionContext(recomposer)
                setContent {
                    GoatNativeTheme {
                        CompositionLocalProvider(
                            LocalGoatNavigator provides navigator,
                            LocalAttachmentDispatchers provides testDispatchers,
                        ) {
                            registry.Content(route)
                        }
                    }
                }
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
        fun allNodes(mergingEnabled: Boolean): List<SemanticsNode> {
            val roots = LinkedHashSet<ViewRootForTest>()
            fun walk(view: View) {
                if (view is ViewRootForTest) roots += view
                if (view is ViewGroup) {
                    for (i in 0 until view.childCount) walk(view.getChildAt(i))
                }
            }
            walk(activity.window.decorView)
            ShadowDialog.getShownDialogs().mapNotNull { it.window?.decorView }.forEach(::walk)
            runCatching {
                val wmg = Class.forName("android.view.WindowManagerGlobal")
                val inst = wmg.getMethod("getInstance").invoke(null)
                val field = wmg.getDeclaredField("mViews").apply { isAccessible = true }
                @Suppress("UNCHECKED_CAST")
                (field.get(inst) as? List<View>)?.forEach(::walk)
            }
            return roots.flatMap { owner ->
                owner.measureAndLayoutForTest()
                owner.semanticsOwner.getAllSemanticsNodes(mergingEnabled = mergingEnabled)
            }
        }

        fun collectTexts(): List<String> =
            allNodes(mergingEnabled = false).flatMap { node ->
                buildList {
                    node.config.getOrNull(SemanticsProperties.Text)?.forEach { add(it.text) }
                    node.config.getOrNull(SemanticsProperties.ContentDescription)?.forEach { add(it) }
                }
            }

        fun clickByDescription(description: String) {
            val node = allNodes(mergingEnabled = true).firstOrNull { candidate ->
                candidate.config.getOrNull(SemanticsProperties.ContentDescription)?.contains(description) == true &&
                    candidate.config.getOrNull(SemanticsActions.OnClick) != null
            }
            assertNotNull("Missing clickable node '$description'", node)
            node!!.config[SemanticsActions.OnClick].action?.invoke()
        }

        fun clickByText(label: String) {
            val node = allNodes(mergingEnabled = true).firstOrNull { candidate ->
                val hasText = candidate.config.getOrNull(SemanticsProperties.Text)?.any { it.text == label } == true
                val clickable = candidate.config.getOrNull(SemanticsActions.OnClick) != null
                hasText && clickable
            }
            assertNotNull("Missing clickable text node '$label'", node)
            node!!.config[SemanticsActions.OnClick].action?.invoke()
        }

        fun close() {
            recomposer.cancel()
            parentJob.cancel()
        }
    }

    private fun withIsolatedHost(block: (IsolatedComposeHost) -> Unit) {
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
