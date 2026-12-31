package si.goat.mobile

import si.goat.mobile.core.ffi.QuotedMessage
import android.content.ClipData
import android.content.ClipDescription
import android.content.ClipboardManager
import android.content.Context
import android.net.Uri
import android.os.Looper
import android.view.KeyEvent
import android.view.View
import android.view.inputmethod.EditorInfo
import android.view.inputmethod.InputConnection
import androidx.activity.compose.setContent
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.snapshots.Snapshot
import androidx.compose.ui.node.RootForTest
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getAllSemanticsNodes
import androidx.compose.ui.semantics.getOrNull
import androidx.core.view.inputmethod.EditorInfoCompat
import androidx.core.view.inputmethod.InputConnectionCompat
import androidx.core.view.inputmethod.InputContentInfoCompat
import java.io.ByteArrayInputStream
import java.io.File
import java.time.Duration
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.runTest
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.shadows.ShadowChoreographer
import org.robolectric.shadows.ShadowDialog
import si.goat.mobile.app.CutoverMigrationState
import si.goat.mobile.app.MainActivity
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.models.BotRunStatus
import si.goat.mobile.core.models.BotSummary
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.core.persistence.HotShellOverlayGoatCoreClient
import si.goat.mobile.core.rpc.CutoverGatedGoatCoreClient
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.rpc.LiveGoatCoreClientActionsQueueBackfill
import si.goat.mobile.core.rpc.ThreadQueueSnapshot
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.features.threads.AttachmentKind
import si.goat.mobile.features.threads.ServerQueueAndHoldStore
import si.goat.mobile.features.threads.ThreadExtendedActionsClient
import si.goat.mobile.features.threads.ThreadQueueOperationsClient
import si.goat.mobile.features.threads.detail.LocalThreadProjectionDispatcher
import si.goat.mobile.features.threads.detail.ThreadChromeDestinations
import si.goat.mobile.features.threads.detail.ThreadChromeSnapshot
import si.goat.mobile.features.threads.detail.ThreadContextUsage
import si.goat.mobile.features.threads.detail.ThreadContextUsageReading
import si.goat.mobile.features.threads.detail.ThreadContextUsageSource
import si.goat.mobile.features.threads.detail.ThreadDetailScreen
import si.goat.mobile.features.threads.detail.ThreadDraftEntry
import si.goat.mobile.features.threads.detail.ThreadDraftStore
import si.goat.mobile.features.threads.detail.ThreadQueueHoldController
import si.goat.mobile.features.threads.detail.newerReading
import si.goat.mobile.features.threads.detail.parseStoredUsagePage
import si.goat.mobile.features.threads.detail.stalePasteCopies
import si.goat.mobile.features.threads.detail.threadActionsMenuItems
import si.goat.mobile.features.threads.detail.threadFollowBots
import si.goat.mobile.features.threads.resolveLiveThreadRuntime
import si.goat.mobile.features.threads.resolveThreadQueueOperationsClient
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.testsupport.findComposeRoots
import si.goat.mobile.testsupport.rootViews

/**
 * Android Beta .21 lane B21-C: thread detail wiring (audit B22 P0-4, A-10, A-11, A-12, A-18, A-19).
 * The mounted tests drive the real [ThreadDetailScreen], so a control that is only built fails here.
 *
 * Compose keeps one dispatcher per class loader, and another suite in the same JVM can leave it stuck. The package in
 * instrumentedPackages does not exist. It only makes Robolectric give this class its own class loader.
 */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h891dp-xhdpi", instrumentedPackages = ["si.goat.mobile.beta21threaddetail"])
class Beta21ThreadDetailWiringTest {

    @Before
    fun setUp() {
        Dispatchers.resetMain()
        // Looping animations never let idleFor return unless each frame costs time.
        ShadowChoreographer.setPaused(true)
        ShadowChoreographer.setFrameDelay(Duration.ofMillis(16))
        ServerQueueAndHoldStore.clearAllForTests()
    }

    private val env = "host-mac-lan"
    private val rawThread = "thread-m3b"

    // ---- P0-4: controls the host refuses on a phone ----

    @Test
    fun p04_threadMenuNeverOffersRevertCheckpoint() {
        val items = threadActionsMenuItems(
            ThreadChromeSnapshot(threadId = "thr-1", environmentId = "env-1", localWorkspaceAvailable = true),
            ThreadChromeDestinations(revertCheckpoint = {}, resumeQueue = {}),
        )
        assertTrue(items.any { it.id == "resume-queue" })
        assertFalse("The host refuses revert_checkpoint from a phone", items.any { it.id == "revert-checkpoint" })
    }

    @Test
    fun aThreadOpenedFromTheListOffersItsTerminalAndFiles() {
        val base = PreviewGoatCoreClient()
        val client = object : GoatCoreClient by base {
            override val workspace: StateFlow<WorkspaceSnapshot> = base.workspace.value.let { current ->
                MutableStateFlow(
                    current.copy(
                        threads = current.threads.map {
                            it.copy(threadCwd = "/repo", workspaceRoot = "/repo", canOpenTerminal = true)
                        },
                    ),
                )
            }
        }
        val registry = GoatDestinationRegistry().apply {
            register(GoatRouteName.ThreadTerminal) {}
            register(GoatRouteName.ThreadFiles) {}
        }
        // The list hands over its row id, which names the machine; a link hands over the bare id.
        for (id in listOf(HostScopedThreadId.format(env, rawThread), rawThread)) {
            mountedThread(client = client, ref = GoatThreadRef(env, id), registry = registry) {
                assertNotNull("Terminal for $id", findByDescription("Open terminal") ?: findByDescription("Open terminal (1 running)"))
                assertNull("Two controls at most", findByDescription("Open files"))
                clickDescription("Thread actions")
                assertNotNull("Files for $id", findByText("Open files"))
            }
        }
    }

    // ---- A-11: /status, /usage, /board ----

    @Test
    fun a11_typedStatusOpensTheStatusSheet() = mountedThread(draft = "/status") {
        assertNull(findByText("Session status"))
        clickDescription("Send message")
        assertNotNull("Typed /status must open the status sheet", findByText("Session status"))
        clickDescription("Dismiss status")
        assertNull(findByText("Session status"))
    }

    @Test
    fun a11_typedUsageOpensTheStatusSheet() = mountedThread(draft = "/usage") {
        clickDescription("Send message")
        assertNotNull("Typed /usage must open the usage view", findByText("Session status"))
        assertNotNull("The context row stays next to usage", findByText("Context"))
    }

    @Test
    fun a11_typedBoardOpensTheBoardSheet() = mountedThread(draft = "/board") {
        val dialogsBefore = shownDialogs()
        clickDescription("Send message")
        assertNull("No toast in place of the board", findByText("Thread board opened."))
        assertEquals("Typed /board must open the board sheet", dialogsBefore + 1, shownDialogs())
    }

    @Test
    fun findTakesTheComposersPlaceUntilAQuoteGoesOnThere() {
        val drafts = ThreadDraftStore(persistence = null)
        mountedThread(draft = "half a thought", drafts = drafts) {
            assertTrue(isPlaced("Steer now"))
            clickDescription("Thread actions")
            clickText("Find in thread")
            assertFalse("Two fields share the keyboard", isPlaced("Steer now"))
            assertNotNull("An open request can still be answered", findByText("Allow once"))
            assertEquals("half a thought", drafts.get(threadKey).draftText)
            drafts.mutate(threadKey) { it.copy(quote = QuotedMessage(excerpt = "the answer")) }
            idle()
            assertTrue("A quote goes on in the composer", isPlaced("Steer now"))
        }
    }

    // ---- A-10: hold queue ----

    @Test
    fun a10_theStripHoldsAndReleasesTheQueue() {
        ServerQueueAndHoldStore.recordFold(
            "$env::$rawThread",
            JSONObject("""{"queueRevision":4,"queuedInputs":[{"inputId":"in-1","text":"Next step"}]}"""),
        )
        val client = HostClient()
        mountedThread(client = client) {
            assertNull("A running thread continues its queue by itself", findByText("Resume"))
            clickText("Hold")
            assertEquals(listOf(true to 4L), client.holds)
            assertNotNull(findByText("Held"))
            assertNull(findByText("Hold"))
            clickText("Resume")
            assertEquals(true to 4L, client.holds.first())
            assertEquals("Release uses the revision the hold returned", false to 5L, client.holds.last())
            assertNotNull(findByText("Hold"))
        }
    }

    @Test
    fun a10_aRevisionConflictReloadsTheQueueAndExplains() = runTest(UnconfinedTestDispatcher()) {
        val client = HostClient().apply { revision = 9L; heldOnHost = true; conflictOnce = true }
        val feedback = mutableListOf<String>()
        val controller = ThreadQueueHoldController("$env::thr-conflict", { client }, backgroundScope, feedback::add)
        controller.setHeld(true)
        assertEquals(9L, controller.state.value.queueRevision)
        assertEquals(true, controller.state.value.held)
        assertFalse(controller.state.value.busy)
        assertEquals(1, feedback.size)
    }

    @Test
    fun a10_productionWrappersReachTheLiveQueueParentAndUsage() = runTest {
        val bridge = FakeNativeClientBridge()
        val cutover = MutableStateFlow<CutoverMigrationState>(CutoverMigrationState.NoLegacyData)
        var live: LiveGoatCoreClient? = null
        val gated = CutoverGatedGoatCoreClient(
            penChannel = PenChannel.RELEASE,
            cutoverState = cutover,
            underlyingProvider = {
                LiveGoatCoreClient(PenChannel.RELEASE, bridge = bridge, ioDispatcher = Dispatchers.Unconfined).also { live = it }
            },
            scope = backgroundScope,
            ioDispatcher = Dispatchers.Unconfined,
        )
        val overlay = HotShellOverlayGoatCoreClient(gated, cutover, MutableStateFlow(null), backgroundScope, Dispatchers.Unconfined)
        overlay.clearVolatileCache()
        val client = requireNotNull(live) { "The live client was not built" }

        assertSame(client.runtime, resolveLiveThreadRuntime(overlay))
        assertTrue(resolveThreadQueueOperationsClient(overlay) is LiveGoatCoreClientActionsQueueBackfill)
        assertNull("Previews have no live runtime", resolveLiveThreadRuntime(PreviewGoatCoreClient()))

        client.runtime.frames.handleInboundFrame(
            "env-hub", "sock-1",
            """{"type":"thread_usage","threadId":"thr-1","subId":"s","updatedAt":"2026-12-22T10:00:00Z",
               "usage":{"usedTokens":80000,"maxTokens":100000}}""",
        )
        val usage = ThreadContextUsageSource(overlay, "env-hub::thr-1").observe().first()
        assertEquals("80% used (80K / 100K tokens)", usage?.summary(ko = false))
    }

    // ---- A-12: context usage ----

    @Test
    fun a12_anIdleThreadShowsItsStoredUsageAndOffersTheFork() {
        val client = HostClient()
        mountedThread(draft = "/status", client = client) {
            clickDescription("Send message")
            waitUntil { findByText("80% used (160K / 200K tokens)") != null }
            assertNotNull(findByDescription("Context usage"))
            clickText("Pre-compact fork")
            assertEquals(1, client.forks)
            assertNull("The sheet closes when the fork starts", findByText("Session status"))
        }
    }

    @Test
    fun a12_usageRulesMatchTheHost() {
        fun usage(json: String) = requireNotNull(ThreadContextUsage.parse(JSONObject(json)))
        assertTrue(usage("""{"usedTokens":65,"maxTokens":100}""").preCompactForkRecommended)
        assertFalse(usage("""{"usedTokens":64,"maxTokens":100}""").preCompactForkRecommended)
        assertFalse("The last request decides", usage("""{"usedTokens":90,"lastUsedTokens":10,"maxTokens":100}""").preCompactForkRecommended)
        assertTrue(usage("""{"usedTokens":70,"autoCompactThreshold":100}""").preCompactForkRecommended)
        assertFalse("No limit, no offer", usage("""{"usedTokens":70}""").preCompactForkRecommended)
        assertNull(ThreadContextUsage.parse(JSONObject("{}")))

        val cleared = parseStoredUsagePage(
            """{"hasMore":true,"lines":[
               {"seq":7,"type":"session.cleared","at":"2026-12-22T10:00:00Z"},
               {"seq":5,"type":"run.finished","at":"2026-12-22T09:00:00Z","tokenUsage":{"usedTokens":90,"maxTokens":100}}]}""",
        )
        assertNotNull(cleared?.reading)
        assertNull("A clear empties the context", cleared?.reading?.usage)
        assertEquals(5L, cleared?.oldestSeq)
        val stale = ThreadContextUsageReading(atMs = 1L, usage = usage("""{"usedTokens":90,"maxTokens":100}"""))
        fun at(raw: String) = parseStoredUsagePage("""{"lines":[{"seq":1,"type":"session.cleared","at":"$raw"}]}""")?.reading?.atMs
        assertEquals(1_766_361_600_000L, at("2025-12-22T00:00:00Z"))
        assertEquals(1_766_361_600_120L, at("2025-12-22T00:00:00.12Z"))
        assertEquals(1_766_361_600_123L, at("2025-12-22T00:00:00.123456789Z"))
        assertNull(at("yesterday"))
        assertNull("A clear also beats an older live value", newerReading(stale, cleared?.reading)?.usage)
    }

    // ---- A-18: bot follow ----

    @Test
    fun a18_onlyReachableBotsOnThisComputerAreOfferedMainFirst() {
        val workspace = PreviewGoatCoreClient().workspace.value.copy(
            bots = listOf(
                bot("helper", env, "thr-helper"),
                bot("goat", env, "$env::thr-main", main = true),
                bot("elsewhere", "host-cc03-ts", "thr-far"),
                bot("no-chat", env, null),
                bot("itself", env, rawThread),
                bot("asleep", env, "thr-asleep").copy(status = BotRunStatus.OFFLINE),
            ),
        )
        assertEquals(listOf("goat", "helper"), threadFollowBots(workspace, GoatThreadRef(env, rawThread)).map { it.id })
    }

    @Test
    fun a18_severalBotsAskWhichOne() {
        val client = ScreenClient(bots = listOf(bot("helper", env, "thr-helper"), bot("goat", env, "thr-main", main = true)))
        mountedThread(client = client) {
            clickDescription("Thread actions")
            clickText("Ask a bot to follow…")
            assertTrue(client.sent.isEmpty())
            assertNotNull(findByText("Choose a bot"))
            clickText("helper")
            assertTrue(client.sent.single().first.endsWith("thr-helper"))
            assertNull(findByText("Choose a bot"))
        }
    }

    @Test
    fun a18_threadMenuOffersFollowAndStopWhenABotLivesOnThisComputer() {
        val client = ScreenClient(bots = listOf(bot("goat", env, "thr-bot-main", main = true)))
        mountedThread(client = client) {
            clickDescription("Thread actions")
            clickText("Ask a bot to follow…")
            assertEquals(1, client.sent.size)
            assertTrue(client.sent.single().first.endsWith("thr-bot-main"))
            assertTrue(client.sent.single().second.contains("goat-thread://v1/$rawThread"))
            clickDescription("Thread actions")
            clickText("Stop following")
            assertEquals(2, client.sent.size)
            assertTrue(client.sent.last().second.startsWith("Stop following"))
        }
    }

    // ---- A-19: image paste ----

    @Test
    fun a19_imageCommittedByTheKeyboardAttachesToTheDraft() {
        val uri = Uri.parse("content://keyboard/clip.png")
        shadowOf(RuntimeEnvironment.getApplication().contentResolver)
            .registerInputStreamSupplier(uri) { ByteArrayInputStream(pngBytes) }
        val drafts = ThreadDraftStore(persistence = null)
        mountedThread(drafts = drafts) {
            val editor = EditorInfo()
            val connection = openKeyboard(editor)
            assertTrue(
                "The composer must tell the keyboard it takes images",
                EditorInfoCompat.getContentMimeTypes(editor).any { it.startsWith("image/") },
            )
            val info = InputContentInfoCompat(uri, ClipDescription("clip", arrayOf("image/png")), null)
            assertTrue(InputConnectionCompat.commitContent(connection, editor, info, 0, null))
            waitUntil { drafts.get(threadKey).attachments.isNotEmpty() }
            val attached = drafts.get(threadKey).attachments.single()
            assertEquals(AttachmentKind.IMAGE, attached.kind)
            assertEquals("image/png", attached.mimeType)
        }
    }

    @Test
    fun a19_ctrlVAttachesAnImageFromTheClipboard() {
        val uri = Uri.parse("content://browser/copied")
        val context = RuntimeEnvironment.getApplication()
        shadowOf(context.contentResolver).registerInputStreamSupplier(uri) { ByteArrayInputStream(pngBytes) }
        (context.getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager)
            .setPrimaryClip(ClipData(ClipDescription("clip", arrayOf("image/png")), ClipData.Item(uri)))
        val drafts = ThreadDraftStore(persistence = null)
        mountedThread(drafts = drafts) {
            openKeyboard(EditorInfo())
            pressKey(KeyEvent.KEYCODE_V, KeyEvent.META_CTRL_ON or KeyEvent.META_CTRL_LEFT_ON)
            waitUntil { drafts.get(threadKey).attachments.isNotEmpty() }
            val attached = drafts.get(threadKey).attachments.single()
            assertEquals("pasted-image.png", attached.name)
            val copy = File(requireNotNull(Uri.parse(attached.uriString).path))
            assertEquals("The draft owns a private copy", pngBytes.size.toLong(), copy.length())
        }
    }

    @Test
    fun a19_pasteKeyKeepsTheTextThatCameWithAnImage() {
        val uri = Uri.parse("content://browser/copied-with-text")
        val context = RuntimeEnvironment.getApplication()
        shadowOf(context.contentResolver).registerInputStreamSupplier(uri) { ByteArrayInputStream(pngBytes) }
        (context.getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager).setPrimaryClip(
            ClipData(ClipDescription("clip", arrayOf("image/png", "text/plain")), ClipData.Item("caption", null, uri)),
        )
        val drafts = ThreadDraftStore(persistence = null)
        mountedThread(drafts = drafts) {
            openKeyboard(EditorInfo())
            pressKey(KeyEvent.KEYCODE_PASTE)
            waitUntil { drafts.get(threadKey).attachments.isNotEmpty() }
            assertEquals("caption", drafts.get(threadKey).draftText)
        }
    }

    @Test
    fun a19_cleanupKeepsRecentAndReferencedCopies() {
        val directory = File(RuntimeEnvironment.getApplication().cacheDir, "paste-cleanup").apply { mkdirs() }
        val day = 24L * 60 * 60 * 1000
        val now = 100 * day
        fun copy(name: String, ageDays: Long) = File(directory, name).apply { writeText("x"); setLastModified(now - ageDays * day) }
        copy("recent", 6)
        copy("in-draft", 30)
        val orphan = copy("orphan", 8)
        assertEquals(listOf(orphan), stalePasteCopies(directory, listOf("""{"uriString":"file:\/\/\/x\/in-draft"}"""), now))
    }

    // ---- Harness ----

    private val pngBytes = byteArrayOf(0x89.toByte(), 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A) + ByteArray(56) { it.toByte() }

    /** A connected host: stored usage at 80%, a queue that can be held, and the fork command. */
    private class HostClient(
        private val base: PreviewGoatCoreClient = PreviewGoatCoreClient(),
    ) : GoatCoreClient by base, LiveViewHostRpc, ThreadExtendedActionsClient, ThreadQueueOperationsClient {
        val holds = mutableListOf<Pair<Boolean, Long?>>()
        var revision = 4L
        var heldOnHost = false
        var conflictOnce = false
        var forks = 0

        override suspend fun performLiveViewRpc(
            environmentId: String?, method: String, params: JSONObject, clientRequestId: String?,
        ): CoreValueResult<String> = if (method == "read_page" && !params.has("before")) {
            CoreValueResult.Failure("missing field before", errorCode = "invalid_request") // Required by ClientFrame::ReadPage.
        } else if (method == "read_page") {
            CoreValueResult.Success(
                """{"hasMore":false,"lines":[{"seq":3,"type":"run.finished","at":"2026-12-22T09:00:00Z",
                   "tokenUsage":{"usedTokens":160000,"maxTokens":200000}}]}""",
            )
        } else {
            CoreValueResult.Failure("Not scripted: $method", isUnavailable = true)
        }

        override fun unsubscribeLiveViewTopic(environmentId: String?, subId: String) = Unit

        override suspend fun preCompactForkThread(threadId: String): Pair<CoreActionResult, String?> {
            forks += 1
            return CoreActionResult.Accepted to "thr-fork"
        }

        override suspend fun setThreadParent(threadId: String, parentThreadId: String?) = CoreActionResult.Accepted
        override suspend fun listQueued(threadId: String) = CoreValueResult.Success(snapshot(threadId))
        override suspend fun holdQueue(threadId: String, held: Boolean, expectedQueueRevision: Long?): CoreValueResult<ThreadQueueSnapshot> {
            holds += held to expectedQueueRevision
            if (conflictOnce) {
                conflictOnce = false
                return CoreValueResult.Failure("queue changed", errorCode = "queue_revision_mismatch")
            }
            heldOnHost = held
            revision += 1
            return CoreValueResult.Success(snapshot(threadId))
        }

        private fun snapshot(threadId: String) = ThreadQueueSnapshot(threadId, revision, heldOnHost, emptyList())
    }

    private val threadKey get() = PreviewGoatCoreClient().threadKey(env, rawThread)

    private fun bot(id: String, environmentId: String, session: String?, main: Boolean = false) = BotSummary(
        id = id, name = id, environmentName = "Mac Studio", status = BotRunStatus.ONLINE, statusDetail = "",
        activeThreadCount = 0, rosterEnvironmentId = environmentId, sessionThreadId = session, isMain = main,
    )

    private class ScreenClient(
        bots: List<BotSummary>,
        private val base: PreviewGoatCoreClient = PreviewGoatCoreClient(),
    ) : GoatCoreClient by base {
        val sent = mutableListOf<Pair<String, String>>()
        // The preview thread belongs to a bot, and a bot's own chat never offers Follow.
        override val workspace: StateFlow<WorkspaceSnapshot> = base.workspace.value.let { current ->
            MutableStateFlow(current.copy(bots = bots, threads = current.threads.map { it.copy(botId = null) }))
        }
        override suspend fun sendMessage(threadId: String, text: String): CoreActionResult {
            sent += threadId to text
            return CoreActionResult.Accepted
        }
    }

    private fun mountedThread(
        draft: String = "",
        client: GoatCoreClient = PreviewGoatCoreClient(),
        drafts: ThreadDraftStore = ThreadDraftStore(persistence = null),
        ref: GoatThreadRef = GoatThreadRef(env, rawThread),
        registry: GoatDestinationRegistry = GoatDestinationRegistry(),
        verify: Harness.() -> Unit,
    ) {
        if (draft.isNotEmpty()) drafts.put(threadKey, ThreadDraftEntry(draftText = draft))
        val navigator = GoatNavigator(GoatNavigationState(), registry)
        mounted({
            CompositionLocalProvider(LocalThreadProjectionDispatcher provides Dispatchers.Main.immediate, LocalGoatNavigator provides navigator) {
                ThreadDetailScreen(
                    threadId = ref.threadId,
                    coreClient = client,
                    onNavigateBack = null,
                    draftStore = drafts,
                    threadRef = ref,
                )
            }
        }, verify)
    }

    private fun mounted(content: @Composable () -> Unit, verify: Harness.() -> Unit) {
        val controller = Robolectric.buildActivity(MainActivity::class.java).setup()
        var root: RootForTest? = null
        try {
            controller.get().setContent {
                root = LocalView.current as RootForTest
                GoatNativeTheme { content() }
            }
            shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(300))
            Harness(requireNotNull(root)).apply { idle() }.verify()
        } finally {
            controller.pause().stop().destroy()
            shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(300))
        }
    }

    private class Harness(private val root: RootForTest) {
        fun idle() = repeat(6) {
            Snapshot.sendApplyNotifications()
            shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(100))
        }

        fun shownDialogs(): Int = ShadowDialog.getShownDialogs().count { it.isShowing }

        fun waitUntil(condition: () -> Boolean) {
            val deadline = System.nanoTime() + 5_000_000_000L
            while (!condition()) {
                check(System.nanoTime() < deadline) { "Condition not met in 5 s" }
                Thread.sleep(10) // discipline-allow: test-fixed-sleep bounded poll that lets the IO copy finish
                idle()
            }
        }

        private fun nodes(): List<SemanticsNode> = (
            listOf(root) +
                ShadowDialog.getShownDialogs().filter { it.isShowing }.mapNotNull { it.window?.decorView }.flatMap(::findComposeRoots) +
                rootViews().flatMap(::findComposeRoots)
            ).distinct().flatMap { it.semanticsOwner.getAllSemanticsNodes(mergingEnabled = true) }

        fun findByText(text: String): SemanticsNode? = nodes().firstOrNull { n ->
            n.config.getOrNull(SemanticsProperties.Text).orEmpty().any { it.text == text }
        }

        fun findByDescription(text: String): SemanticsNode? =
            nodes().firstOrNull { text in it.config.getOrNull(SemanticsProperties.ContentDescription).orEmpty() }

        @OptIn(androidx.compose.ui.ExperimentalComposeUiApi::class)
        fun isPlaced(description: String) = root.run { measureAndLayoutForTest(); findByDescription(description)?.layoutInfo?.isPlaced == true }

        fun clickText(text: String) = click(requireNotNull(findByText(text)) { "No text '$text'" })
        fun clickDescription(text: String) = click(requireNotNull(findByDescription(text)) { "No description '$text'" })

        private fun click(node: SemanticsNode) {
            var cur: SemanticsNode? = node
            while (cur != null && cur.config.getOrNull(SemanticsActions.OnClick) == null) cur = cur.parent
            requireNotNull(cur) { "Nothing clickable" }.config[SemanticsActions.OnClick].action?.invoke()
            idle()
        }

        fun pressKey(keyCode: Int, metaState: Int = 0) {
            val now = android.os.SystemClock.uptimeMillis()
            for (action in listOf(KeyEvent.ACTION_DOWN, KeyEvent.ACTION_UP)) {
                (root as View).dispatchKeyEvent(KeyEvent(now, now, action, keyCode, 0, metaState))
            }
            idle()
        }

        fun openKeyboard(editor: EditorInfo): InputConnection {
            // The question card above the composer has a text field too. The composer is the last one.
            val field = nodes().last { it.config.getOrNull(SemanticsActions.SetText) != null }
            field.config.getOrNull(SemanticsActions.OnClick)?.action?.invoke()
            field.config.getOrNull(SemanticsActions.RequestFocus)?.action?.invoke()
            idle()
            return requireNotNull((root as View).onCreateInputConnection(editor)) { "The composer has no input session" }
        }
    }
}
