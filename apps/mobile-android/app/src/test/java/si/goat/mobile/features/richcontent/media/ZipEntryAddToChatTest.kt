package si.goat.mobile.features.richcontent.media

import android.os.Looper
import android.view.View
import android.view.ViewGroup
import androidx.activity.ComponentActivity
import androidx.compose.runtime.BroadcastFrameClock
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
import org.junit.Assert.assertNull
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
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import java.time.Duration

/**
 * Audit N9-102: a ZIP entry preview offers "Add to chat" when a draft can take the file (RN ZipArchiveView.tsx:762-768,
 * 813-822). The entry's name, MIME type and bytes go to the draft; a refusal shows "Could not add file to chat" with
 * the draft's message. Without a draft target the action is hidden.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class ZipEntryAddToChatTest {
    @After
    fun drainMainLooper() {
        shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(16))
    }

    private val entry = ZipEntryData(
        path = "docs/notes.txt",
        name = "notes.txt",
        isDirectory = false,
        sizeBytes = 5,
        mimeType = "text/plain",
        bytes = "hello".toByteArray(),
    )

    private class RecordingTarget(private val answer: String?) : AttachmentDraftTarget {
        val added = mutableListOf<Triple<String, String, String>>()
        override suspend fun addFile(name: String, mimeType: String, bytes: ByteArray): String? {
            added += Triple(name, mimeType, bytes.decodeToString())
            return answer
        }
    }

    @Test
    fun withoutADraftTargetThereIsNoAddToChat() {
        render(draftTarget = null) { nodes ->
            assertNull(nodes.firstOrNull { it.descriptions().contains("Add to chat") })
            assertTrue("Save file stays", nodes.any { it.descriptions().contains("Save file") })
        }
    }

    @Test
    fun addToChatHandsTheEntryToTheDraft() {
        val target = RecordingTarget(answer = null)
        render(draftTarget = target) { nodes ->
            val action = nodes.first { it.descriptions().contains("Add to chat") }
            action.config[SemanticsActions.OnClick].action?.invoke()
        }
        assertEquals(listOf(Triple("notes.txt", "text/plain", "hello")), target.added)
        assertTrue(ShadowDialog.getShownDialogs().none { it.isShowing })
    }

    @Test
    fun aRefusalShowsTheDraftsMessage() {
        val target = RecordingTarget(answer = "This message already has as many attachments as it can hold.")
        render(draftTarget = target, afterClick = true) { texts ->
            assertTrue(texts.toString(), texts.contains("Could not add file to chat"))
            assertTrue(texts.toString(), texts.contains("This message already has as many attachments as it can hold."))
        }
    }

    @Test
    fun theThreadTargetsDefaultToNoneAndADraftSourceDefaultsToNoTarget() {
        assertNull(ThreadAttachmentDraftTargets.None.forThread(GoatThreadRef("env-1", "thr-1")))
        val source = object : NewTaskAttachmentSource {
            override suspend fun load(attachmentId: String): HostCallResult<HostMediaPayload> = error("unused")
            override fun canPasteInline(attachmentId: String) = false
            override fun pasteInline(attachmentId: String, text: String) = PasteInlineResult.Unavailable
            override fun removeFromDraft(attachmentId: String) = Unit
        }
        assertNull(source.draftTarget)
    }

    private fun SemanticsNode.descriptions(): List<String> =
        config.getOrNull(SemanticsProperties.ContentDescription).orEmpty()

    private fun render(draftTarget: AttachmentDraftTarget?, verify: (List<SemanticsNode>) -> Unit) =
        renderInternal(draftTarget, afterClick = false, verifyNodes = verify, verifyTexts = null)

    private fun render(draftTarget: AttachmentDraftTarget?, afterClick: Boolean, verifyTexts: (List<String>) -> Unit) =
        renderInternal(draftTarget, afterClick, verifyNodes = null, verifyTexts = verifyTexts)

    @OptIn(ExperimentalComposeUiApi::class)
    private fun renderInternal(
        draftTarget: AttachmentDraftTarget?,
        afterClick: Boolean,
        verifyNodes: ((List<SemanticsNode>) -> Unit)?,
        verifyTexts: ((List<String>) -> Unit)?,
    ) {
        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        val activity = controller.get()
        val frameClock = BroadcastFrameClock()
        val job = Job()
        val scope = CoroutineScope(job + Dispatchers.Unconfined + frameClock)
        val recomposer = Recomposer(scope.coroutineContext)
        scope.launch(start = CoroutineStart.UNDISPATCHED) { recomposer.runRecomposeAndApplyChanges() }
        var frame = 0L
        fun pump() = repeat(6) {
            Snapshot.sendApplyNotifications()
            frame += 16_000_000L
            frameClock.sendFrame(frame)
            shadowOf(Looper.getMainLooper()).idle()
        }
        fun nodes(): List<SemanticsNode> {
            val roots = LinkedHashSet<ViewRootForTest>()
            fun walk(view: View) {
                if (view is ViewRootForTest) roots += view
                if (view is ViewGroup) for (i in 0 until view.childCount) walk(view.getChildAt(i))
            }
            walk(activity.window.decorView)
            ShadowDialog.getShownDialogs().mapNotNull { it.window?.decorView }.forEach(::walk)
            return roots.flatMap { owner ->
                owner.measureAndLayoutForTest()
                owner.semanticsOwner.getAllSemanticsNodes(mergingEnabled = true)
            }
        }
        try {
            activity.setContentView(
                ComposeView(activity).apply {
                    setParentCompositionContext(recomposer)
                    setContent {
                        GoatNativeTheme(darkTheme = false) {
                            CompositionLocalProvider(
                                LocalAttachmentDispatchers provides
                                    AttachmentDispatchers(io = Dispatchers.Unconfined, default = Dispatchers.Unconfined),
                            ) {
                                ZipEntryPreviewScreen(
                                    archiveName = "bundle.zip",
                                    entry = entry,
                                    markdownScope = null,
                                    draftTarget = draftTarget,
                                    onBack = {},
                                )
                            }
                        }
                    }
                },
            )
            pump()
            if (afterClick) {
                nodes().first { it.descriptions().contains("Add to chat") }
                    .config[SemanticsActions.OnClick].action?.invoke()
                pump()
            }
            val found = nodes()
            verifyNodes?.invoke(found)
            verifyTexts?.invoke(
                found.flatMap { node ->
                    node.config.getOrNull(SemanticsProperties.Text).orEmpty().map { it.text } + node.descriptions()
                },
            )
        } finally {
            recomposer.cancel()
            job.cancel()
            controller.pause().stop().destroy()
            shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(16))
        }
    }
}
