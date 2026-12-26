package si.goat.mobile

import android.net.Uri
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import java.io.ByteArrayInputStream
import java.util.concurrent.CopyOnWriteArrayList
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.media.GoatRichContentHost
import si.goat.mobile.core.media.HostCallError
import si.goat.mobile.core.media.HostCallResult
import si.goat.mobile.core.media.HostMediaPayload
import si.goat.mobile.core.media.MessageAttachmentRef
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.richcontent.RichContentScope
import si.goat.mobile.features.richcontent.media.loadAttachment
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.features.threads.ThreadDetailSnapshot
import si.goat.mobile.features.threads.ThreadListStatus
import si.goat.mobile.features.threads.detail.ThreadComputerUse
import si.goat.mobile.features.threads.detail.ThreadLiveActivity
import si.goat.mobile.features.threads.detail.ThreadRunningWork
import si.goat.mobile.features.threads.detail.ThreadStatusLine
import si.goat.mobile.features.threads.detail.ThreadStatusLineState
import si.goat.mobile.features.threads.detail.rememberComputerUseApps
import si.goat.mobile.features.threads.detail.ThreadDraftEntry
import si.goat.mobile.features.threads.detail.ThreadDraftHandOver
import si.goat.mobile.features.threads.detail.ThreadDraftStore
import si.goat.mobile.features.threads.detail.ThreadViewModel
import si.goat.mobile.features.threads.detail.threadFeedBottomPadding
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.preview.PreviewRichContentHost

/** Android Beta .26: what the open thread draws from this phone, and what it stops drawing when the computer says so. */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h891dp-xhdpi", instrumentedPackages = ["si.goat.mobile.beta26parts"])
class Beta26ThreadScreenPartsTest : Beta23BranchingHarness() {
    private val app get() = RuntimeEnvironment.getApplication()

    /** A computer that is asked for attachments. It does not have a waiting file. */
    internal class Host(private val base: GoatRichContentHost = PreviewRichContentHost()) : GoatRichContentHost by base {
        val asked = CopyOnWriteArrayList<String>()
        override suspend fun loadThreadAttachment(environmentId: String, threadId: String?, attachmentId: String): HostCallResult<HostMediaPayload> {
            asked += attachmentId
            return HostCallResult.Failure(HostCallError(message = "Not here"))
        }
    }

    /** Files, answers and pauses take real time here. */
    private fun Ui.eventually(what: String, isSo: Ui.() -> Boolean) {
        val end = System.nanoTime() + 5_000_000_000L
        while (!isSo() && System.nanoTime() < end) {
            Thread.sleep(10) // discipline-allow: test-fixed-sleep bounded poll
            settle()
        }
        assertTrue("$what: ${texts()}", isSo())
    }

    // ---- A2: a waiting file is read from this phone ----

    private fun file(address: String, bytes: ByteArray) =
        shadowOf(app.contentResolver).registerInputStreamSupplier(Uri.parse(address)) { ByteArrayInputStream(bytes) }

    @Test
    fun a2_aWaitingFileIsReadFromThisPhone() = runBlocking {
        val host = Host()
        val scope = RichContentScope(host, HUB, "t", "Mac")
        file("content://media/1", byteArrayOf(1, 2, 3))
        val local = scope.loadAttachment(app, MessageAttachmentRef("local-1", "a.png", "image/png", 3, localUri = "content://media/1"))
        assertArrayEquals(byteArrayOf(1, 2, 3), (local as HostCallResult.Success).value.bytes)
        assertTrue("The computer is not asked", host.asked.isEmpty())
        scope.loadAttachment(app, MessageAttachmentRef("minted", "a.png", "image/png", 3))
        assertEquals(listOf("minted"), host.asked.toList())
    }

    // ---- The composer is free while the files go up ----

    @Test
    fun aDraftWithFilesIsGoneOnceItsMessageIsSaved() {
        val store = ThreadDraftStore(persistence = null)
        store.put(key, ThreadDraftEntry(draftText = "With a photo"))
        val reservation = requireNotNull(store.tryReserveSend(key))
        var released = 0
        val handOver = ThreadDraftHandOver(store, key, reservation) { released++ }
        handOver.onOutboxAccepted(releasesComposer = true)
        assertEquals("" to 1, store.get(key).draftText to released)
        store.put(key, ThreadDraftEntry(draftText = "The next one"))
        store.finishSend(key, reservation, clearDraftIfUnchanged = false)
        assertEquals("The end of the first send leaves the next draft alone", "The next one", store.get(key).draftText)
    }

    // ---- P3-I4: a message before the first page ----

    /** A thread whose page never comes. Its card is all there is. */
    private inner class ColdClient(status: ThreadListStatus, private val base: PreviewGoatCoreClient = PreviewGoatCoreClient()) : GoatCoreClient by base {
        val sent = CopyOnWriteArrayList<String>()
        private val nothing = MutableStateFlow<ThreadDetailSnapshot?>(null)
        override val workspace = MutableStateFlow(base.workspace.value.let { shell: WorkspaceSnapshot ->
            shell.copy(threads = listOf(shell.threads.first().copy(id = key, isArchived = false, needsAttention = false, threadStatus = status)))
        })
        override fun threadKey(environmentId: String, threadId: String) = HostScopedThreadId.format(environmentId, threadId)
        override fun observeThread(threadId: String) = nothing
        override suspend fun sendMessageWithOptions(threadId: String, text: String, selection: ComposerSelection, attachments: List<ComposerAttachment>): CoreActionResult {
            sent += text
            return CoreActionResult.Accepted
        }
    }

    private fun coldSend(status: ThreadListStatus): List<String> {
        val client = ColdClient(status)
        runTest(UnconfinedTestDispatcher()) {
            val store = ThreadDraftStore(persistence = null).apply { put(key, ThreadDraftEntry(draftText = "Early")) }
            val model = ThreadViewModel(threadId = key, coreClient = client, scope = backgroundScope, draftStore = store)
            runCurrent()
            if (model.uiState.value.canSend) model.sendMessage()
            runCurrent()
        }
        return client.sent.toList()
    }

    @Test
    fun i4_aMessageGoesOutBeforeTheThreadLoaded() {
        assertEquals(listOf("Early"), coldSend(ThreadListStatus.READY))
        assertEquals("With an open request it could be meant as the answer", emptyList<String>(), coldSend(ThreadListStatus.INPUT))
    }

    // ---- P4-4: computer use leaves the status pill when the access ends ----

    /** The status pill as the thread shows it while the agent may use the computer, and the apps it may use. */
    @Composable
    private fun ComputerUsePill(client: GoatCoreClient, thread: String, newest: String? = null) {
        val granted = rememberComputerUseApps(client, thread, isActive = true, turnEpoch = "r1", newestUse = newest)
        if (granted.apps.isNotEmpty()) {
            ThreadStatusLine(
                ThreadStatusLineState(goal = null, isWorking = true, work = ThreadRunningWork()), isStopping = false, canStop = true,
                onOpen = {}, onStop = {}, activity = ThreadLiveActivity(ThreadComputerUse.Active(apps = granted.apps)),
            )
            Text(granted.apps.joinToString())
        }
    }

    @Test
    fun p44_computerUseLeavesThePillWhenTheComputerEndsTheAccess() {
        val bridge = FakeNativeClientBridge()
        val client = liveClient(bridge, Dispatchers.Unconfined)
        bridge.rpcResponder = { rpc -> true to if (rpc.method == "list_computer_use_apps") """{"computerUseApps":{"threadId":"t","apps":[{"app":"Safari"}]}}""" else "{}" }
        val thread = HostScopedThreadId.format(HUB, "t")
        shown({ ComputerUsePill(client, thread) }) {
            val title = app.getString(R.string.w11f_remote_computer_use_active)
            eventually("The pill shows computer use") { has(title) }
            bridge.emitInboundFrame(HUB, "", """{"type":"computer_use_state","emergencyStopped":true}""")
            eventually("It goes in the middle of the turn") { !has(title) }
            bridge.emitInboundFrame(HUB, "", """{"type":"computer_use_state","emergencyStopped":false}""")
            eventually("Allowed again") { has(title) }
        }
    }

    @Test
    fun p44_theNextCallShowsThatAnAppWasTakenBack() {
        var apps = """[{"app":"Safari"}]"""
        val client = BranchClient(load(branchedLines()))
        client.answer = { _, _ -> CoreValueResult.Success("""{"computerUseApps":{"apps":${apps}}}""") }
        var newest by mutableStateOf<String?>("use-1")
        shown({ ComputerUsePill(client, key, newest) }) {
            eventually("The app is named") { has("Safari") }
            apps = "[]"
            newest = "use-2"
            eventually("The app is gone") { !has("Safari") }
        }
    }

    // ---- P4-7: no empty strip under the newest message ----

    @Test
    fun p47_onlyControlsOverTheFeedNeedRoom() {
        assertEquals(12, threadFeedBottomPadding(hasFloatingChips = false))
        assertEquals(66, threadFeedBottomPadding(hasFloatingChips = true))
    }
}
