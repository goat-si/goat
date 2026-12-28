package si.goat.mobile.core.rpc

import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.test.setMain
import org.json.JSONArray
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.Beta26Computer
import si.goat.mobile.Beta26Computer.Companion.ENV
import si.goat.mobile.Beta26Computer.Companion.MINI
import si.goat.mobile.Beta26Ui
import si.goat.mobile.core.ffi.NativeChangeKind
import si.goat.mobile.core.ffi.NativeClientChange
import si.goat.mobile.features.threads.list.ThreadHostAccessStore
import si.goat.mobile.features.threads.list.ThreadsScreen
import si.goat.mobile.features.threads.list.ThreadsViewModel

/** An empty list means "no threads" only once every connected computer has sent its list. */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "en")
class ThreadsAwaitedTest {
    private var openUi: Beta26Ui? = null

    @Before
    fun setUp() {
        Dispatchers.setMain(UnconfinedTestDispatcher())
        ThreadHostAccessStore.clearForTesting()
    }

    @After
    fun tearDown() {
        openUi?.close()
        ThreadHostAccessStore.clearForTesting()
        Dispatchers.resetMain()
    }

    private val Beta26Computer.awaits get() = client.workspace.value.awaitsThreads
    private fun Beta26Computer.sendsProjects() = emit(
        JSONObject().put("type", "projects").put("projects", JSONArray().put(JSONObject().put("id", "p1").put("title", "Demo").put("workspaceRoot", "/demo"))),
    )
    private fun Beta26Computer.sendsCard() = emit(
        JSONObject().put("type", "cards_changed").put("subId", subId())
            .put("cards", JSONArray().put(JSONObject().put("id", "t1").put("title", "Release checks").put("status", "idle").put("settledOverride", "active").put("appliedSeq", 1))),
    )
    private fun Beta26Computer.subId() = client.runtime.rpcCoordinator.subscriptionIdForScope(ENV, "ws:cards:$ENV")
    private fun Beta26Computer.caughtUp() = emit(
        JSONObject().put("type", "cards_caught_up").put("subId", subId()).put("cursor", JSONObject().put("epoch", "e").put("cardSeq", 9)),
    )

    private fun TestScope.page(computer: Beta26Computer): Beta26Ui {
        val model = ThreadsViewModel(computer.client, backgroundScope)
        return Beta26Ui { ThreadsScreen(coreClient = computer.client, onOpenPairing = null, onOpenThread = {}, viewModel = model) }.also { openUi = it }
    }

    @Test
    fun thePageShowsLoadingUntilTheListIsThere() = runTest(UnconfinedTestDispatcher()) {
        val computer = Beta26Computer.start(this, saysHello = false)
        computer.sendsProjects()
        val ui = page(computer)
        assertTrue("${ui.texts()}", ui.has("Loading threads"))
        assertFalse(ui.has("No threads yet"))
        computer.hello()
        ui.settle()
        assertTrue("asked, and not answered yet", ui.has("Loading threads"))
        computer.sendsCard()
        computer.caughtUp()
        ui.settle()
        assertTrue("${ui.texts()}", ui.has("Release checks"))
        assertFalse(ui.has("Loading threads"))
    }

    @Test
    fun thePageSaysThereAreNoThreadsOnceTheComputerSaidSo() = runTest(UnconfinedTestDispatcher()) {
        val computer = Beta26Computer.start(this, saysHello = false)
        computer.sendsProjects()
        val ui = page(computer)
        computer.hello()
        computer.caughtUp()
        ui.settle()
        assertTrue("${ui.texts()}", ui.has("No threads yet"))
        assertFalse(ui.has("Loading threads"))
    }

    @Test
    fun theSameEmptyAnswerOnANewConnectionEndsTheWaitToo() = runTest(UnconfinedTestDispatcher()) {
        val computer = Beta26Computer.start(this, saysHello = false)
        computer.hello()
        computer.caughtUp()
        assertFalse(computer.awaits)
        val runtime = computer.client.runtime
        val attached = runtime.attachedSockets.getValue(ENV)
        runtime.firstCards.startConnection(ENV, "again")
        assertTrue(computer.awaits)
        assertEquals(attached, runtime.attachedSockets.getValue(ENV))
        computer.caughtUp()
        assertFalse(computer.awaits)
    }

    @Test
    fun aComputerThatNeverAnswersIsNotWaitedForForever() = runTest(UnconfinedTestDispatcher()) {
        val computer = Beta26Computer.start(this, saysHello = false)
        computer.hello()
        advanceTimeBy(44_000)
        assertTrue(computer.awaits)
        advanceTimeBy(2_000)
        runCurrent()
        assertFalse(computer.awaits)
    }

    @Test
    fun aComputerThatGoesAwayIsNoLongerWaitedFor() = runTest(UnconfinedTestDispatcher()) {
        val computer = Beta26Computer.start(this, pairsMacmini = true, saysHello = false)
        computer.connect(MINI)
        computer.hello()
        computer.caughtUp()
        assertTrue("the other one has not answered", computer.awaits)
        val mini = computer.client.runtime.attachedSockets.getValue(MINI)
        computer.bridge.emitChange(
            NativeClientChange(
                revision = 3L, kind = NativeChangeKind.SOCKET_STATE_CHANGED, environmentId = MINI, socketId = mini.socketId,
                attachmentEpoch = mini.attachmentEpoch, connected = false, closeCode = 1006,
            ),
        )
        runCurrent()
        assertFalse(computer.awaits)
    }
}
