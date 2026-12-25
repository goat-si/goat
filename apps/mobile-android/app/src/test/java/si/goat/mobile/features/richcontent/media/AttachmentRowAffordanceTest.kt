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
import org.junit.After
import org.junit.Assert.assertEquals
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
import si.goat.mobile.core.media.MessageAttachmentRef
import si.goat.mobile.features.richcontent.ProvideRichContent
import si.goat.mobile.features.richcontent.RichContentScope
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import java.time.Duration

/**
 * Audit N9-105: a message file row or inline file card that cannot open (no thread in scope, or no ThreadAttachment
 * screen) shows no chevron, no "Open" label and no tap action. It keeps the long-press share. A row that can open
 * keeps all three, and a PDF opens its preview without a thread.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class AttachmentRowAffordanceTest {
    @After
    fun drainMainLooper() {
        shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(16))
    }

    private val docx = MessageAttachmentRef(
        "att-docx",
        "report.docx",
        "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        4_096,
    )
    private val pdf = MessageAttachmentRef("att-pdf", "spec.pdf", "application/pdf", 8_192)
    private val audio = MessageAttachmentRef("att-audio", "memo.m4a", "audio/mp4", 2_048)
    private val host = object : GoatRichContentHost {}

    @Test
    fun withoutAThreadTheRowsOfferOnlyTheLongPressShare() {
        render(threadId = null, registerAttachmentScreen = true, listOf(docx, audio)) { nodes, _ ->
            for (name in listOf("report.docx", "memo.m4a")) {
                assertNull("no Open label for $name", nodes.firstOrNull { it.descriptions().contains("Open $name") })
                val row = nodes.firstOrNull { it.descriptions().contains(name) }
                assertNotNull("row for $name", row)
                assertNull("no tap action for $name", row!!.config.getOrNull(SemanticsActions.OnClick))
                assertNotNull("long-press share for $name", row.config.getOrNull(SemanticsActions.OnLongClick))
            }
            assertEquals(0, nodes.count { it.config.getOrNull(SemanticsProperties.TestTag) == ATTACHMENT_OPEN_CHEVRON_TAG })
        }
    }

    @Test
    fun withoutTheAttachmentScreenTheRowsDoNotOpenEither() {
        render(threadId = "thr-1", registerAttachmentScreen = false, listOf(docx)) { nodes, _ ->
            assertNull(nodes.firstOrNull { it.descriptions().contains("Open report.docx") })
            assertEquals(0, nodes.count { it.config.getOrNull(SemanticsProperties.TestTag) == ATTACHMENT_OPEN_CHEVRON_TAG })
        }
    }

    @Test
    fun rowsThatCanOpenKeepTheChevronLabelAndTap() {
        render(threadId = "thr-1", registerAttachmentScreen = true, listOf(docx, audio)) { nodes, _ ->
            for (name in listOf("report.docx", "memo.m4a")) {
                val row = nodes.firstOrNull { it.descriptions().contains("Open $name") }
                assertNotNull("Open label for $name", row)
                assertNotNull("tap action for $name", row!!.config.getOrNull(SemanticsActions.OnClick))
            }
            // The file card's trailing place holds its save button; the audio card keeps the chevron.
            assertEquals(1, nodes.count { it.config.getOrNull(SemanticsProperties.TestTag) == ATTACHMENT_OPEN_CHEVRON_TAG })
            assertNotNull(nodes.firstOrNull { it.descriptions().contains("Save or share report.docx") })
        }
    }

    @Test
    fun aPdfOpensItsPreviewWithoutAThread() {
        render(threadId = null, registerAttachmentScreen = false, listOf(pdf)) { nodes, _ ->
            val row = nodes.firstOrNull { it.descriptions().contains("Open spec.pdf") }
            assertNotNull(row)
            assertNotNull(row!!.config.getOrNull(SemanticsActions.OnClick))
            assertTrue(nodes.any { it.descriptions().contains("Save or share spec.pdf") })
        }
    }

    @Test
    fun openingAFileRowCarriesItsNameTypeAndSizeToTheAttachmentScreen() {
        render(threadId = "thr-1", registerAttachmentScreen = true, listOf(docx)) { nodes, navigator ->
            val row = nodes.first { it.descriptions().contains("Open report.docx") }
            row.config[SemanticsActions.OnClick].action?.invoke()
            assertEquals(
                GoatRoute.ThreadAttachment(GoatThreadRef("env-1", "thr-1"), "att-docx", docx.name, docx.mimeType, docx.sizeBytes),
                navigator.stack.last().route,
            )
        }
    }

    private fun SemanticsNode.descriptions(): List<String> =
        config.getOrNull(SemanticsProperties.ContentDescription).orEmpty()

    @OptIn(ExperimentalComposeUiApi::class)
    private fun render(
        threadId: String?,
        registerAttachmentScreen: Boolean,
        attachments: List<MessageAttachmentRef>,
        verify: (List<SemanticsNode>, GoatNavigator) -> Unit,
    ) {
        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        val activity = controller.get()
        val frameClock = BroadcastFrameClock()
        val job = Job()
        val scope = CoroutineScope(job + Dispatchers.Unconfined + frameClock)
        val recomposer = Recomposer(scope.coroutineContext)
        scope.launch(start = CoroutineStart.UNDISPATCHED) { recomposer.runRecomposeAndApplyChanges() }
        val registry = GoatDestinationRegistry().apply {
            if (registerAttachmentScreen) register(GoatRouteName.ThreadAttachment) { }
        }
        val navigator = GoatNavigator(GoatNavigationState(), registry, onUnregisteredRoute = {})
        val content: @Composable () -> Unit = {
            GoatNativeTheme(darkTheme = false) {
                CompositionLocalProvider(
                    LocalGoatNavigator provides navigator,
                    LocalAttachmentDispatchers provides AttachmentDispatchers(io = Dispatchers.Unconfined, default = Dispatchers.Unconfined),
                ) {
                    ProvideRichContent(RichContentScope(host, "env-1", threadId, "Mac")) {
                        MessageAttachmentList(attachments)
                    }
                }
            }
        }
        try {
            activity.setContentView(
                ComposeView(activity).apply {
                    setParentCompositionContext(recomposer)
                    setContent(content)
                },
            )
            var frame = 0L
            repeat(6) {
                Snapshot.sendApplyNotifications()
                frame += 16_000_000L
                frameClock.sendFrame(frame)
                shadowOf(Looper.getMainLooper()).idle()
            }
            val roots = mutableListOf<ViewRootForTest>()
            fun walk(view: View) {
                if (view is ViewRootForTest) roots += view
                if (view is ViewGroup) for (i in 0 until view.childCount) walk(view.getChildAt(i))
            }
            walk(activity.window.decorView)
            verify(
                // Merged nodes carry the row's label and actions; the chevron's test tag shows only unmerged.
                roots.flatMap { owner ->
                    owner.measureAndLayoutForTest()
                    owner.semanticsOwner.getAllSemanticsNodes(mergingEnabled = true) +
                        owner.semanticsOwner.getAllSemanticsNodes(mergingEnabled = false)
                },
                navigator,
            )
        } finally {
            recomposer.cancel()
            job.cancel()
            controller.pause().stop().destroy()
            shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(16))
        }
    }
}
