package si.goat.mobile

import android.app.Dialog
import android.graphics.Bitmap
import android.os.Looper
import android.os.SystemClock
import android.util.Base64
import android.view.InputDevice
import android.view.MotionEvent
import android.view.View
import android.view.ViewGroup
import android.view.WindowManager
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.size
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.platform.ViewRootForTest
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getAllSemanticsNodes
import androidx.compose.ui.semantics.getOrNull
import androidx.compose.ui.unit.dp
import androidx.test.core.app.ApplicationProvider
import java.io.ByteArrayOutputStream
import java.time.Duration
import org.junit.After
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
import org.robolectric.android.controller.ActivityController
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import org.robolectric.shadows.ShadowDialog
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.features.artifacts.ArtifactVersionChange
import si.goat.mobile.features.artifacts.ResourcesArtifactStrings
import si.goat.mobile.features.artifacts.artifactVersionChange
import si.goat.mobile.features.artifacts.artifactVersionSummaryLine
import si.goat.mobile.features.artifacts.resolveArtifactMachineName
import si.goat.mobile.features.bots.LiveGoatBotOutbox
import si.goat.mobile.features.bots.LiveGoatBotParityCalls
import si.goat.mobile.features.bots.chat.GoatBotDelivery
import si.goat.mobile.features.bots.chat.GoatBotEntry
import si.goat.mobile.features.bots.chat.GoatBotUserAttachment
import si.goat.mobile.features.bots.chat.goatBotAttachmentRefs
import si.goat.mobile.features.media.studio.MEDIA_ZOOM_ENGAGED_SCALE
import si.goat.mobile.features.media.studio.mediaViewerOwnsTransform
import si.goat.mobile.features.media.viewer.ZoomableImagePreview
import si.goat.mobile.features.secrets.SecretPagePreview
import si.goat.mobile.features.threads.AttachmentKind
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.features.threads.OutboxMessageItem
import si.goat.mobile.features.threads.OutboxStatus
import si.goat.mobile.features.threads.ServerQueueAndHoldStore
import si.goat.mobile.features.threads.ThreadDetailSnapshot
import org.json.JSONObject

/** The pieces P0-09, P0-10, P0-11, P0-12 and P1-08 added: transform ownership, local attachment addresses, the zoomable preview, machine names. */
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(sdk = [34], qualifiers = "w400dp-h800dp-mdpi")
class AndroidMediaZoomAndArtifactCopyTest {
    private var controller: ActivityController<ComponentActivity>? = null

    @After
    fun tearDown() {
        ShadowDialog.getLatestDialog()?.dismiss()
        controller?.pause()?.stop()?.destroy()
        controller = null
        shadowOf(Looper.getMainLooper()).idle()
        ShadowDialog.reset()
    }

    // ---- P0-11 ----

    @Test
    fun theViewerOwnsOnlyPinchesAndDragsOnAZoomedPhoto() {
        assertFalse(mediaViewerOwnsTransform(pressedPointers = 1, scale = 1f))
        assertFalse(mediaViewerOwnsTransform(pressedPointers = 1, scale = MEDIA_ZOOM_ENGAGED_SCALE))
        assertTrue(mediaViewerOwnsTransform(pressedPointers = 2, scale = 1f))
        assertTrue(mediaViewerOwnsTransform(pressedPointers = 1, scale = 2f))
    }

    // ---- P0-09 ----

    private val photo = ComposerAttachment(
        id = "local-1",
        name = "photo.jpg",
        kind = AttachmentKind.IMAGE,
        sizeLabel = "1 KB",
        uriString = "content://media/external/images/media/7",
        mimeType = "image/jpeg",
        sizeBytes = 1_024L,
    )

    @Test
    fun aWaitingBotMessageKeepsItsFilesOnThisPhone() {
        assertEquals(photo.uriString, LiveGoatBotParityCalls.userAttachment(photo).localUri)
        assertNull(LiveGoatBotParityCalls.userAttachment(photo.copy(uriString = " ")).localUri)
        assertNull(LiveGoatBotParityCalls.userAttachment(photo.copy(uriString = null)).localUri)

        for (status in listOf(OutboxStatus.QUEUED, OutboxStatus.FAILED)) {
            val entries = mutableListOf<GoatBotEntry>()
            val waiting = OutboxMessageItem(id = "outbox-$status", threadId = "thr-bot", text = "look", attachments = listOf(photo), status = status)
            LiveGoatBotOutbox.project(entries, listOf(waiting), nowMs = 10L)
            val row = entries.single() as GoatBotEntry.User
            assertEquals(if (status == OutboxStatus.FAILED) GoatBotDelivery.FAILED else GoatBotDelivery.QUEUED, row.delivery)
            val refs = goatBotAttachmentRefs(row.attachments)
            assertEquals("$status keeps the phone's copy", photo.uriString, refs.single().localUri)
            assertEquals("local-1", refs.single().attachmentId)
        }
    }

    @Test
    fun aWaitingRowTheComputerQueuedAlreadyStillReadsThePhonesCopy() {
        fun row(vararg files: GoatBotUserAttachment) =
            GoatBotEntry.User(id = "outbox-dup", text = "look", createdAtMillis = 1L, delivery = GoatBotDelivery.QUEUED, attachments = files.toList())
        val waiting = OutboxMessageItem(id = "outbox-dup", threadId = "thr-bot", text = "look", attachments = listOf(photo), status = OutboxStatus.QUEUED)
        for ((name, start) in listOf(
            "same id" to row(GoatBotUserAttachment("local-1", "photo.jpg", "image/jpeg")),
            "host id, same files" to row(GoatBotUserAttachment("host-att-9", "photo.jpg", "image/jpeg")),
            "no files listed" to row(),
        )) {
            val entries = mutableListOf<GoatBotEntry>(start)
            LiveGoatBotOutbox.project(entries, listOf(waiting), nowMs = 10L)
            val files = (entries.single() as GoatBotEntry.User).attachments
            assertEquals(name, photo.uriString, files.single().localUri)
        }
        // Files the phone does not hold stay as the computer listed them.
        val sent = row(GoatBotUserAttachment("host-att-9", "photo.jpg", "image/jpeg"))
        val entries = mutableListOf<GoatBotEntry>(sent)
        LiveGoatBotOutbox.project(entries, listOf(waiting.copy(attachments = listOf(photo.copy(uriString = null)))), nowMs = 10L)
        assertNull((entries.single() as GoatBotEntry.User).attachments.single().localUri)
    }

    @Test
    fun aWaitingMessageKeepsThePhonesFilesThroughTheMergedQueue() {
        val key = "env-bot::thr-bot-queue"
        ServerQueueAndHoldStore.clearAllForTests()
        try {
            // The computer queues its own input ids. A line naming the phone's entry id never enters its queue...
            ServerQueueAndHoldStore.applyLiveLine(key, acceptedLine(seq = 9, inputId = "outbox-cid-7"))
            assertTrue(ServerQueueAndHoldStore.serverQueuedFor(key).none { it.id == "outbox-cid-7" })
            // ...while one of its own does, next to the phone's waiting entry.
            ServerQueueAndHoldStore.applyLiveLine(key, acceptedLine(seq = 10, inputId = "inp_host_3"))
            assertEquals(listOf("inp_host_3"), ServerQueueAndHoldStore.serverQueuedFor(key).map { it.id })

            val local = OutboxMessageItem(id = "outbox-cid-7", threadId = "thr-bot-queue", text = "look", attachments = listOf(photo), status = OutboxStatus.QUEUED)
            val thread = ThreadDetailSnapshot(threadId = "thr-bot-queue", title = "Bot", environmentName = "Mac", modelLabel = "", isStreaming = true, items = emptyList(), outbox = listOf(local))
            val waiting = LiveGoatBotOutbox.waiting(key, thread)
            assertEquals(setOf("inp_host_3", "outbox-cid-7"), waiting.map { it.id }.toSet())

            val entries = mutableListOf<GoatBotEntry>()
            LiveGoatBotOutbox.project(entries, waiting, nowMs = 10L)
            val mine = entries.filterIsInstance<GoatBotEntry.User>().single { it.id == "outbox-cid-7" }
            assertEquals(photo.uriString, goatBotAttachmentRefs(mine.attachments).single().localUri)
            val theirs = entries.filterIsInstance<GoatBotEntry.User>().single { it.id == "inp_host_3" }
            assertTrue("the computer's files are read from the computer", goatBotAttachmentRefs(theirs.attachments).all { it.localUri == null })
        } finally {
            ServerQueueAndHoldStore.clearAllForTests()
        }
    }

    private fun acceptedLine(seq: Int, inputId: String) = JSONObject(
        """{"seq":$seq,"type":"input.accepted","inputId":"$inputId","mode":"followup","from":{"kind":"user"},"text":"look",""" +
            """"attachments":[{"id":"att_host_1","name":"photo.jpg","mimeType":"image/jpeg","type":"image"}]}""",
    )

    // ---- P0-12 ----

    @Test
    fun theViewerNamesTheMachineAndNeverItsId() {
        val env = "3c8c75d1-921f-40c9-9642-4a7c436875bf"
        assertEquals("Mac Studio", resolveArtifactMachineName("Mac Studio", env, "Other"))
        assertEquals("Mac Studio", resolveArtifactMachineName(env, env, "Mac Studio"))
        assertEquals("Mac Studio", resolveArtifactMachineName("", env, " Mac Studio "))
        assertNull(resolveArtifactMachineName(env, env, null))
        assertNull(resolveArtifactMachineName(null, env, env))

        assertEquals(ArtifactVersionChange.CREATE, artifactVersionChange("create"))
        assertEquals(ArtifactVersionChange.PATCH, artifactVersionChange(" Patch "))
        assertEquals(ArtifactVersionChange.OTHER, artifactVersionChange("merge"))

        val strings = ResourcesArtifactStrings(ApplicationProvider.getApplicationContext<android.content.Context>().resources)
        // The header names the machine, so the line under the title does not repeat it.
        assertEquals("v3 of 3 · Latest", artifactVersionSummaryLine(3, 3, 3, machineLabel = "", strings = strings))
        assertEquals("v2 of 3", artifactVersionSummaryLine(2, 3, 3, machineLabel = "", strings = strings))
    }

    // ---- P0-10 / P1-08 ----

    @Test
    fun anInlinePictureOpensFullScreenAndASecurePictureStaysSecure() {
        for (secure in listOf(false, true)) {
            show { Box(Modifier.size(200.dp)) { ZoomableImagePreview(ImageBitmap(40, 30), "Diagram", Modifier.fillMaxSize(), secure = secure) } }
            assertNull(ShadowDialog.getLatestDialog())
            tapCenter()
            val dialog = openedViewer()
            assertEquals(secure, dialog.window!!.attributes.flags and WindowManager.LayoutParams.FLAG_SECURE != 0)
            tearDown()
        }
    }

    @Test
    fun theSecretRequestPagePictureOpensInASecureZoomableViewer() {
        val png = ByteArrayOutputStream().also { out ->
            Bitmap.createBitmap(120, 80, Bitmap.Config.ARGB_8888).apply { eraseColor(0xFFEEEEEE.toInt()) }.compress(Bitmap.CompressFormat.PNG, 100, out)
        }.toByteArray()
        val dataUrl = "data:image/png;base64," + Base64.encodeToString(png, Base64.NO_WRAP)
        show { Box(Modifier.fillMaxSize()) { SecretPagePreview(dataUrl) } }
        tapCenterOfImage()
        val dialog = openedViewer()
        assertTrue("the full-screen page picture keeps FLAG_SECURE", dialog.window!!.attributes.flags and WindowManager.LayoutParams.FLAG_SECURE != 0)
    }

    private fun show(content: @Composable () -> Unit) {
        ShadowDialog.reset()
        controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        controller!!.get().setContent { GoatNativeTheme(darkTheme = false) { content() } }
        settle()
    }

    private fun openedViewer(): Dialog {
        settle()
        val dialog = ShadowDialog.getLatestDialog()
        assertNotNull("tapping the picture opens a full-screen window", dialog)
        val labels = nodes(dialog!!.window!!.decorView).flatMap { it.config.getOrNull(SemanticsProperties.ContentDescription).orEmpty() }
        assertTrue("the zoomable viewer shows: $labels", labels.contains("Image viewer"))
        return dialog
    }

    /**
     * The picture decodes off the main thread, so wait for it (bounded, 10 s) instead of a fixed idle. The looper's clock moves
     * one 16 ms frame per 16 ms of real time, so a fast machine cannot run the screen's own timers past the decode.
     */
    private fun awaitNode(root: View, what: String, predicate: (SemanticsNode) -> Boolean): SemanticsNode {
        val deadline = System.nanoTime() + 10_000_000_000L
        while (true) {
            nodes(root).firstOrNull(predicate)?.let { return it }
            if (System.nanoTime() > deadline) throw AssertionError("$what never appeared")
            val nextFrame = System.nanoTime() + 16_000_000L
            while (System.nanoTime() < nextFrame) Unit
            shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(16))
        }
    }

    private fun settle() = repeat(8) { shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(200)) }

    private fun tapCenter() {
        val root = controller!!.get().window.decorView
        val image = nodes(root).first { it.config.getOrNull(SemanticsProperties.ContentDescription).orEmpty().contains("Diagram") }
        tap(root, image.boundsInWindow.center.x, image.boundsInWindow.center.y)
    }

    private fun tapCenterOfImage() {
        val root = controller!!.get().window.decorView
        val image = awaitNode(root, "the page picture") { it.config.getOrNull(SemanticsProperties.Role) == androidx.compose.ui.semantics.Role.Image }
        tap(root, image.boundsInWindow.center.x, image.boundsInWindow.center.y)
    }

    private fun tap(root: View, x: Float, y: Float) {
        val down = SystemClock.uptimeMillis()
        for ((action, at) in listOf(MotionEvent.ACTION_DOWN to down, MotionEvent.ACTION_UP to down + 40)) {
            val event = MotionEvent.obtain(down, at, action, x, y, 0).apply { source = InputDevice.SOURCE_TOUCHSCREEN }
            root.dispatchTouchEvent(event)
            event.recycle()
            shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(16))
        }
    }

    private fun nodes(root: View): List<SemanticsNode> {
        val owners = mutableListOf<ViewRootForTest>()
        fun walk(view: View) {
            if (view is ViewRootForTest) owners += view
            if (view is ViewGroup) for (i in 0 until view.childCount) walk(view.getChildAt(i))
        }
        walk(root)
        return owners.flatMap { it.semanticsOwner.getAllSemanticsNodes(mergingEnabled = false) }
    }
}
