package si.goat.mobile

import android.graphics.Bitmap
import android.os.Looper
import androidx.activity.ComponentActivity
import androidx.compose.foundation.layout.Column
import androidx.compose.runtime.BroadcastFrameClock
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.Recomposer
import androidx.compose.runtime.snapshots.Snapshot
import androidx.compose.ui.platform.ComposeView
import java.io.ByteArrayOutputStream
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.Job
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.test.setMain
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Before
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
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.features.bots.chat.GoatBotFullFixtures
import si.goat.mobile.features.bots.chat.GoatBotFullService
import si.goat.mobile.features.bots.chat.GoatBotFullSnapshot
import si.goat.mobile.features.bots.chat.GoatBotFullViewModel
import si.goat.mobile.features.bots.chat.GoatBotLink
import si.goat.mobile.features.bots.chat.PreviewGoatBotFullService
import si.goat.mobile.features.media.studio.UnifiedMediaCache
import si.goat.mobile.features.richcontent.LocalRichContentScope
import si.goat.mobile.features.richcontent.RichContentScope
import si.goat.mobile.features.richcontent.media.LocalMediaDecodeDispatcher
import si.goat.mobile.features.richcontent.media.ConnectionReloads
import si.goat.mobile.features.richcontent.media.MarkdownImageRef
import si.goat.mobile.features.richcontent.media.MessageAttachmentList
import si.goat.mobile.features.richcontent.media.RichMarkdownImage
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.threads.AttachmentKind
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.features.threads.detail.WorkLogOutputImages

/** Android .33 lane L8: what images and a bot chat do once the computer has a new connection. */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h891dp-xhdpi", instrumentedPackages = ["si.goat.mobile.beta33reload"])
class Beta33ReconnectReloadTest {
    @Before fun setUp() = UnifiedMediaCache.clearAll()
    @After fun tearDown() = UnifiedMediaCache.clearAll()

    // ---- Images ----

    /** A computer whose downloads hang, fail or work, as the test says. */
    private class ImageHost(connection: Long) : GoatRichContentHost {
        val connection = MutableStateFlow(connection)
        val asked = mutableListOf<String>()
        var hangs = false
        var fails = false

        override fun observeConnection(environmentId: String): Flow<Long> = connection
        override suspend fun loadThreadAttachment(environmentId: String, threadId: String?, attachmentId: String) = load(attachmentId)
        override suspend fun loadThreadImage(environmentId: String, threadId: String?, source: String) = load(source)

        private suspend fun load(what: String): HostCallResult<HostMediaPayload> {
            asked += what
            if (hangs) CompletableDeferred<Unit>().await()
            return if (fails) HostCallResult.Failure(HostCallError(code = HostCallError.NOT_CONNECTED)) else HostCallResult.Success(HostMediaPayload("a.png", "image/png", PNG))
        }

        fun count(what: String) = asked.count { it == what }
        fun reconnect() { connection.value = connection.value + 1 }
    }

    private val all = listOf(PHOTO, SHOT, DRAWING)

    private fun feed(host: ImageHost, body: (pump: () -> Unit) -> Unit) {
        val scope = RichContentScope(host = host, environmentId = "env", threadId = "thr", machineLabel = "Mac")
        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        val compose = ComposeHost(controller.get())
        try {
            compose.setContent {
                GoatNativeTheme {
                    CompositionLocalProvider(LocalRichContentScope provides scope, LocalMediaDecodeDispatcher provides Dispatchers.Unconfined) {
                        Column {
                            MessageAttachmentList(listOf(MessageAttachmentRef(PHOTO, "photo.png", "image/png", 10L)))
                            WorkLogOutputImages(listOf(ComposerAttachment(SHOT, "shot.png", AttachmentKind.IMAGE, "1 KB", mimeType = "image/png")))
                            RichMarkdownImage(MarkdownImageRef(DRAWING, "Drawing", null))
                        }
                    }
                }
            }
            compose.pump()
            body(compose::pump)
        } finally {
            compose.close()
            controller.pause().stop().destroy()
            shadowOf(Looper.getMainLooper()).idle()
        }
    }

    @Test
    fun imagesThatHangOnADeadConnectionLoadOverTheNextOne() {
        val host = ImageHost(connection = 1L).apply { hangs = true }
        feed(host) { pump ->
            all.forEach { assertEquals(it, 1, host.count(it)) }
            host.hangs = false
            host.reconnect()
            pump()
            all.forEach { assertEquals("$it is asked for again, past the download that hangs", 2, host.count(it)) }
            host.reconnect()
            pump()
            all.forEach { assertEquals("$it is here", 2, host.count(it)) }
        }
    }

    @Test
    fun imagesFirstDrawnWithoutAConnectionLoadOnceThereIsOne() {
        val host = ImageHost(connection = 0L).apply { fails = true }
        feed(host) { pump ->
            host.fails = false
            host.reconnect()
            pump()
            all.forEach { assertEquals(it, 2, host.count(it)) }
        }
    }

    @Test
    fun anImageThatIsBrokenIsNotAskedForForever() {
        val host = ImageHost(connection = 1L).apply { fails = true }
        feed(host) { pump ->
            repeat(ConnectionReloads.MAX_FAILED_LOADS + 6) {
                host.reconnect()
                pump()
            }
            all.forEach { assertEquals(it, ConnectionReloads.MAX_FAILED_LOADS, host.count(it)) }
        }
    }

    /** In a train the connection can go ten times before one image is through. That says nothing about the image. */
    @Test
    fun lostConnectionsCostAnImageNothing() {
        val host = ImageHost(connection = 1L).apply { hangs = true }
        feed(host) { pump ->
            repeat(12) {
                host.reconnect()
                pump()
            }
            all.forEach { assertEquals(it, 13, host.count(it)) }
            host.hangs = false
            host.reconnect()
            pump()
            host.reconnect()
            pump()
            all.forEach { assertEquals("$it is here", 14, host.count(it)) }
        }
    }

    // ---- The bot chat ----

    private class Chat : GoatBotFullService by PreviewGoatBotFullService() {
        val link = MutableStateFlow(GoatBotLink(isForeground = true, connection = 1L))
        var loads = 0
        var hangs = false
        var fails = false

        override fun observeUpdates(): Flow<Unit> = kotlinx.coroutines.flow.emptyFlow()
        override fun observeLink(): Flow<GoatBotLink> = link
        override suspend fun loadSavedSnapshot(): GoatBotFullSnapshot? = null
        override suspend fun loadSnapshot(): M4CResult<GoatBotFullSnapshot> {
            loads += 1
            if (hangs) CompletableDeferred<Unit>().await()
            return M4CResult.Success(GoatBotFullFixtures.snapshot().copy(historyFailed = fails))
        }
    }

    private fun chat(body: suspend kotlinx.coroutines.test.TestScope.(Chat, GoatBotFullViewModel) -> Unit) = runTest {
        Dispatchers.setMain(StandardTestDispatcher(testScheduler))
        try {
            val service = Chat()
            val chat = GoatBotFullViewModel(service)
            runCurrent()
            body(service, chat)
        } finally {
            Dispatchers.resetMain()
        }
    }

    @Test
    fun aChatThatHangsIsLoadedOverTheNextConnectionAtOnce() = chat { service, chat ->
        service.hangs = true
        chat.load()
        advanceTimeBy(60_000)
        assertEquals(1, service.loads)
        service.hangs = false
        service.link.value = service.link.value.copy(connection = 2L)
        advanceTimeBy(250)
        assertEquals(2, service.loads)
        advanceTimeBy(30_000)
        assertEquals("Once is enough", 2, service.loads)
    }

    @Test
    fun aFailedChatWaitsWhileTheAppIsAwayAndStartsAgainWithShortPauses() = chat { service, chat ->
        service.fails = true
        chat.load()
        advanceTimeBy(20_000)
        val before = service.loads
        assertTrue("0.5, 1, 2, 4 and 8 s: $before", before in 5..6)
        service.link.value = service.link.value.copy(isForeground = false)
        advanceTimeBy(600_000)
        assertEquals("Nothing in the background", before, service.loads)
        service.link.value = service.link.value.copy(isForeground = true)
        advanceTimeBy(250)
        assertEquals(before + 1, service.loads)
        advanceTimeBy(600)
        assertEquals("The pauses start over", before + 2, service.loads)
    }

    @Test
    fun aChatThatIsHereIsLoadedOncePerConnection() = chat { service, chat ->
        chat.load()
        advanceTimeBy(60_000)
        assertEquals(1, service.loads)
        service.link.value = service.link.value.copy(connection = 2L)
        advanceTimeBy(60_000)
        assertEquals(2, service.loads)
        service.link.value = service.link.value.copy(isForeground = false)
        service.link.value = service.link.value.copy(isForeground = true)
        advanceTimeBy(60_000)
        assertEquals("Coming back to a working chat asks for nothing", 2, service.loads)
    }

    private class ComposeHost(private val activity: ComponentActivity) {
        private val clock = BroadcastFrameClock()
        private val job = Job()
        private val scope = CoroutineScope(job + Dispatchers.Unconfined + clock)
        private val recomposer = Recomposer(scope.coroutineContext)
        private var nanos = 0L

        init {
            scope.launch(start = CoroutineStart.UNDISPATCHED) { recomposer.runRecomposeAndApplyChanges() }
        }

        fun setContent(content: @Composable () -> Unit) = activity.setContentView(ComposeView(activity).apply {
            setParentCompositionContext(recomposer)
            setContent(content)
        })

        fun pump() = repeat(8) {
            Snapshot.sendApplyNotifications()
            nanos += 16_000_000L
            clock.sendFrame(nanos)
            shadowOf(Looper.getMainLooper()).idle()
        }

        fun close() {
            recomposer.cancel()
            job.cancel()
        }
    }

    private companion object {
        const val PHOTO = "att-photo"
        const val SHOT = "att-shot"
        const val DRAWING = "/api/assets/tok/drawing.png"
        val PNG: ByteArray by lazy {
            ByteArrayOutputStream().also { out ->
                Bitmap.createBitmap(8, 8, Bitmap.Config.ARGB_8888).apply { compress(Bitmap.CompressFormat.PNG, 100, out) }.recycle()
            }.toByteArray()
        }
    }
}
