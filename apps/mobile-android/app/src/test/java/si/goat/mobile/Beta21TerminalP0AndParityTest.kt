package si.goat.mobile

import android.content.Context
import androidx.compose.ui.input.key.Key
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.TextFieldValue
import androidx.test.core.app.ApplicationProvider
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.devtools.LiveGoatCoreClientDevSurfaces
import si.goat.mobile.features.devtools.LiveTerminalFrameState
import si.goat.mobile.features.devtools.LiveTerminalStreamClient
import si.goat.mobile.features.devtools.TerminalMetadata
import si.goat.mobile.features.devtools.TerminalOutputLine
import si.goat.mobile.features.devtools.TerminalSessionItem
import si.goat.mobile.features.devtools.TerminalStatus
import si.goat.mobile.features.devtools.terminal.TerminalBarAction
import si.goat.mobile.features.devtools.terminal.TerminalFontSize
import si.goat.mobile.features.devtools.terminal.TerminalFontSizeController
import si.goat.mobile.features.devtools.terminal.TerminalHostPlatform
import si.goat.mobile.features.devtools.terminal.TerminalInputModifiers
import si.goat.mobile.features.devtools.terminal.TerminalLiveInput
import si.goat.mobile.features.devtools.terminal.TerminalModifier
import si.goat.mobile.features.devtools.terminal.TerminalQuickKey
import si.goat.mobile.features.devtools.terminal.TerminalViewModel
import si.goat.mobile.features.devtools.terminal.attachTerminalOutputToDraft
import si.goat.mobile.features.devtools.terminal.findTerminalLinks
import si.goat.mobile.features.devtools.terminal.readStoredTerminalFont
import si.goat.mobile.features.devtools.terminal.terminalAttachableLines
import si.goat.mobile.features.devtools.terminal.terminalAttachmentText
import si.goat.mobile.features.devtools.terminal.terminalHardwareKeySequence
import si.goat.mobile.features.devtools.terminal.terminalKeyBarActions
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.settings.PreviewSettingsSuiteService
import si.goat.mobile.features.settings.SettingsLocalPrefsStore
import si.goat.mobile.features.settings.pages.SettingsControlIds
import si.goat.mobile.features.threads.detail.ThreadDraftStore
import si.goat.mobile.preview.PreviewGoatCoreClient

/** Beta .21 lane A1: safe terminal reconnect (P0-04) and React Native terminal parity. */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
// A plain Application: the real one preloads settings in the background, which can outlive these short tests.
@Config(sdk = [34], application = android.app.Application::class)
class Beta21TerminalP0AndParityTest {

    private fun session(
        id: String = "t1",
        status: TerminalStatus = TerminalStatus.RUNNING,
        lines: List<String> = emptyList(),
    ) = TerminalSessionItem(
        sessionId = id,
        environmentId = "env-1",
        threadId = "thr-1",
        cwd = "/repo",
        status = status,
        metadata = TerminalMetadata(title = "Shell", scrollbackLines = lines.size),
        outputLines = lines.mapIndexed { i, text -> TerminalOutputLine("$id:$i", text) },
    )

    private fun frame(type: String, build: JSONObject.() -> Unit = {}): JSONObject =
        JSONObject().put("type", type).put("subId", "sub-1").put("terminalId", "t1").apply(build)

    private fun output(data: String, position: Long, epoch: Long = 7L, reset: Boolean = false) = frame("terminal_output") {
        put("data", data)
        put("cursor", JSONObject().put("epoch", epoch).put("position", position))
        if (reset) put("reset", true)
    }

    private fun exited(reason: String, signal: Int? = null) = frame("terminal_exited") {
        put("reason", reason)
        signal?.let { put("signal", it) }
    }

    // ---- P0-04: Reconnect keeps the running shell ----

    @Test
    fun reconnectNeverRestartsTheShellAndKeepsItsIdAndHistory() = runTest(UnconfinedTestDispatcher()) {
        val methods = mutableListOf<String>()
        val frames = LiveTerminalFrameState(clockMs = { 1_000L })
        frames.seedSession("env-1", session(status = TerminalStatus.ERROR, lines = listOf("build started", "step 1")))
        val surfaces = LiveGoatCoreClientDevSurfaces(
            performRpc = { _, method, _, _ ->
                methods += method
                CoreValueResult.Success("""{"terminal":{"terminalId":"t-replacement","threadId":"thr-1","cwd":"/repo","title":"Shell","live":true}}""")
            },
            subscribeTopic = { _, _, _, _ -> true },
            sendFireAndForget = { _, _ -> true },
            terminalState = frames,
            subscribeTopicWithId = { _, _, _, _ -> "sub-1" },
            unsubscribeTopic = { _, _ -> },
        )

        val result = surfaces.reconnectTerminalSession("t1")

        assertFalse(
            "Reconnect must never send terminal_restart: it kills the shell and its history",
            LiveGoatCoreClientDevSurfaces.METHOD_TERMINAL_RESTART in methods,
        )
        assertTrue(result is CoreValueResult.Success)
        val item = (result as CoreValueResult.Success).value
        assertEquals("t1", item.sessionId)
        assertEquals(listOf("build started", "step 1"), item.outputLines.map { it.text })
        assertEquals(TerminalStatus.RECONNECTING, item.status)
    }

    @Test
    fun outputAfterADropMovesTheSessionBackToRunning() {
        for (dropped in listOf(TerminalStatus.ERROR, TerminalStatus.RECONNECTING)) {
            val frames = LiveTerminalFrameState(clockMs = { 1_000L })
            frames.seedSession("env-1", session(status = dropped))
            frames.handleTerminalOutput("env-1", output("still alive\n", position = 12L))
            assertEquals("output resumed from $dropped", TerminalStatus.RUNNING, frames.getSession("t1")?.status)
        }
    }

    @Test
    fun coreDisconnectThenOutputRecovers() {
        val frames = LiveTerminalFrameState(clockMs = { 1_000L })
        frames.seedSession("env-1", session())
        frames.handleTerminalExited("env-1", exited("core_disconnected"))
        assertEquals(TerminalStatus.ERROR, frames.getSession("t1")?.status)
        frames.handleTerminalOutput("env-1", output("back\n", position = 5L, epoch = 8L, reset = true))
        assertEquals(TerminalStatus.RUNNING, frames.getSession("t1")?.status)
        assertEquals(listOf("back"), frames.getSession("t1")?.outputLines?.map { it.text })
    }

    @Test
    fun signaledExitWaitsForTheHostsNewShell() {
        val frames = LiveTerminalFrameState(clockMs = { 1_000L })
        frames.seedSession("env-1", session())
        // The host sends a status frame right before every exit frame (terminal/ws/output.rs exit_with_status).
        frames.handleTerminalStatus("env-1", frame("terminal_status") { put("status", "exited"); put("live", false); put("signal", 9); put("exitCode", 137) })
        frames.handleTerminalExited("env-1", exited("signaled", signal = 9))
        assertEquals(TerminalStatus.RECONNECTING, frames.getSession("t1")?.status)

        frames.handleTerminalOutput("env-1", output("new shell % ", position = 12L, epoch = 8L, reset = true))
        assertEquals(TerminalStatus.RUNNING, frames.getSession("t1")?.status)
        assertNull("the old shell's exit code must not stick to the new one", frames.getSession("t1")?.exitCode)
    }

    @Test
    fun replayedOutputDoesNotReviveAnEndedShell() {
        val frames = LiveTerminalFrameState(clockMs = { 1_000L })
        frames.seedSession("env-1", session(status = TerminalStatus.EXITED))
        frames.handleTerminalOutput("env-1", output("old output\n", position = 11L, reset = true))
        assertEquals(TerminalStatus.EXITED, frames.getSession("t1")?.status)
    }

    @Test
    fun resubscribeReplayReplacesHistoryInsteadOfDuplicatingIt() {
        val frames = LiveTerminalFrameState(clockMs = { 1_000L })
        frames.seedSession("env-1", session())
        frames.handleTerminalOutput("env-1", output("one\n", position = 4L))
        frames.handleTerminalOutput("env-1", output("two\n", position = 8L))
        // A fresh subscription replays the buffer from its start without reset (terminal/service.rs read_locked).
        frames.handleTerminalOutput("env-1", output("one\ntwo\nthree\n", position = 14L))
        assertEquals(listOf("one", "two", "three"), frames.getSession("t1")?.outputLines?.map { it.text })
        frames.handleTerminalOutput("env-1", output("four\n", position = 19L))
        assertEquals(listOf("one", "two", "three", "four"), frames.getSession("t1")?.outputLines?.map { it.text })
    }

    @Test
    fun aNewShellWithoutResetReplacesTheOldOutput() {
        val frames = LiveTerminalFrameState(clockMs = { 1_000L })
        frames.seedSession("env-1", session())
        frames.handleTerminalOutput("env-1", output("old\n", position = 4L, epoch = 7L))
        frames.handleTerminalOutput("env-1", output("new shell\n", position = 400L, epoch = 8L))
        assertEquals(listOf("new shell"), frames.getSession("t1")?.outputLines?.map { it.text })
    }

    @Test
    fun invalidUtf8AndMultibyteOutputIsNotMistakenForAReplay() {
        val frames = LiveTerminalFrameState(clockMs = { 1_000L })
        frames.seedSession("env-1", session())
        frames.handleTerminalOutput("env-1", output("한글\n", position = 7L))
        // One raw byte on the host, three bytes here: the frame still continues the output.
        frames.handleTerminalOutput("env-1", output("\uFFFD\n", position = 9L))
        assertEquals(listOf("한글", "\uFFFD"), frames.getSession("t1")?.outputLines?.map { it.text })
    }

    // ---- The screen's view model against a host that answers like crates/goat2-host-ports/src/terminal/ws ----

    /** Runs the app's real frame and session code. Only the wire is fake. */
    private class FakeHost(
        val terminals: MutableList<String> = mutableListOf("t1"),
        private val base: PreviewGoatCoreClient = PreviewGoatCoreClient(),
    ) : GoatCoreClient by base, LiveTerminalStreamClient, LiveViewHostRpc {
        val frames = LiveTerminalFrameState(clockMs = { 1_000L }, outputCoalesceMs = 0L)
        val methods = mutableListOf<String>()
        val inputs = mutableListOf<Pair<String, String>>()
        val resizes = mutableListOf<Pair<Int, Int>>()
        val subscribed = mutableListOf<String>()
        val unsubscribed = mutableListOf<String>()
        var connected = true

        private fun terminal(id: String) = JSONObject().put("terminalId", id).put("threadId", "thr-1").put("cwd", "/home/jun/repo")
            .put("title", "Shell $id").put("cols", 80).put("rows", 24).put("live", true)

        private fun answer(method: String): CoreValueResult<String> {
            methods += method
            return when (method) {
                "terminal_list" -> CoreValueResult.Success(JSONObject().put("terminals", JSONArray(terminals.map(::terminal))).toString())
                "terminal_restart" -> {
                    terminals.clear()
                    terminals += "t9"
                    CoreValueResult.Success(JSONObject().put("terminal", terminal("t9")).toString())
                }
                else -> CoreValueResult.Success("{}")
            }
        }

        private fun send(frame: JSONObject): Boolean {
            if (!connected) return false
            when (frame.getString("type")) {
                "terminal_input" -> inputs += frame.getString("terminalId") to frame.getString("data")
                "terminal_resize" -> resizes += frame.getInt("cols") to frame.getInt("rows")
            }
            return true
        }

        private val surfaces = LiveGoatCoreClientDevSurfaces(
            performRpc = { _, method, _, _ -> answer(method) },
            subscribeTopic = { _, _, _, _ -> connected },
            sendFireAndForget = { _, frame -> send(frame) },
            terminalState = frames,
            subscribeTopicWithId = { _, _, _, _ -> if (connected) "surface-sub" else null },
            unsubscribeTopic = { _, _ -> },
        )

        override fun threadKey(environmentId: String, threadId: String) = HostScopedThreadId.format(environmentId, HostScopedThreadId.parse(threadId).threadId)
        override suspend fun loadTerminalSnapshot(threadId: String?) = surfaces.loadTerminalSnapshot(threadId)
        override suspend fun selectTerminalSession(sessionId: String) = surfaces.selectTerminalSession(sessionId)
        override suspend fun sendTerminalInput(sessionId: String, input: String) = surfaces.sendTerminalInput(sessionId, input)
        override suspend fun reconnectTerminalSession(sessionId: String) = surfaces.reconnectTerminalSession(sessionId)
        override fun observeTerminalSession(sessionId: String) = frames.observeSession(sessionId)
        override suspend fun resizeTerminalSession(sessionId: String, cols: Int, rows: Int, threadId: String?) =
            surfaces.resizeTerminalSession(sessionId, cols, rows, threadId)
        override suspend fun performLiveViewRpc(environmentId: String?, method: String, params: JSONObject, clientRequestId: String?) = answer(method)
        override fun subscribeLiveViewTopicWithId(scopeId: String, environmentId: String?, topic: String, params: JSONObject?): String? {
            if (!connected) return null
            subscribed += params!!.getString("terminalId")
            return "sub-" + subscribed.size
        }
        override fun unsubscribeLiveViewTopic(environmentId: String?, subId: String) { unsubscribed += subId }
    }

    private fun TestScope.openTerminal(host: FakeHost): TerminalViewModel =
        TerminalViewModel(threadId = "env-1::thr-1", coreClient = host, scope = backgroundScope, environmentId = "env-1").also {
            it.load()
            runCurrent()
        }

    private fun JSONObject.on(terminalId: String) = put("terminalId", terminalId)

    @Test
    fun reconnectResubscribesToTheSameTerminalAndTheBannerGoesWhenOutputResumes() = runTest(UnconfinedTestDispatcher()) {
        val host = FakeHost()
        val vm = openTerminal(host)
        host.frames.handleTerminalOutput("env-1", output("one\n", position = 4L))
        host.frames.handleTerminalExited("env-1", exited("core_disconnected"))
        runCurrent()
        assertTrue(vm.uiState.value.showsDisconnectedBanner)

        vm.reconnectActiveSession()
        runCurrent()

        assertFalse("terminal_restart" in host.methods)
        assertEquals(listOf("t1", "t1"), host.subscribed)
        assertEquals("the old subscription is released", listOf("sub-1"), host.unsubscribed)
        assertEquals(listOf("one"), vm.uiState.value.activeSession?.outputLines?.map { it.text })

        host.frames.handleTerminalOutput("env-1", output("one\ntwo\n", position = 8L))
        runCurrent()
        assertEquals(TerminalStatus.RUNNING, vm.uiState.value.activeSession?.status)
        assertFalse(vm.uiState.value.showsDisconnectedBanner)
        assertEquals(listOf("one", "two"), vm.uiState.value.activeSession?.outputLines?.map { it.text })
    }

    @Test
    fun reconnectWithoutAConnectionSaysSoAndCanBeTriedAgain() = runTest(UnconfinedTestDispatcher()) {
        val host = FakeHost()
        val vm = openTerminal(host)
        host.frames.handleTerminalExited("env-1", exited("core_disconnected"))
        host.connected = false
        vm.reconnectActiveSession()
        runCurrent()
        assertTrue(vm.uiState.value.bannerIsError)
        assertFalse(vm.uiState.value.isReconnecting)
        assertTrue(vm.uiState.value.showsDisconnectedBanner)

        host.connected = true
        vm.reconnectActiveSession()
        host.frames.handleTerminalOutput("env-1", output("back\n", position = 5L))
        runCurrent()
        assertNull(vm.uiState.value.bannerMessage)
        assertEquals(TerminalStatus.RUNNING, vm.uiState.value.activeSession?.status)
    }

    @Test
    fun restartNeedsConfirmationAndReplacesTheTerminal() = runTest(UnconfinedTestDispatcher()) {
        val host = FakeHost()
        val vm = openTerminal(host)
        vm.requestRestartActiveSession()
        vm.cancelRestartSession()
        assertFalse("terminal_restart" in host.methods)

        vm.requestRestartActiveSession()
        vm.confirmRestartSession()
        // The host reports the old terminal's end around its answer.
        host.frames.handleTerminalExited("env-1", exited("killed"))
        runCurrent()
        advanceTimeBy(TerminalViewModel.EXIT_REASON_GRACE_MS * 2)

        assertEquals(1, host.methods.count { it == "terminal_restart" })
        assertEquals(listOf("t9"), vm.uiState.value.sessions.map { it.sessionId })
        assertEquals("t9", vm.uiState.value.activeSession?.sessionId)
        assertEquals("/home/jun/repo", vm.uiState.value.activeSession?.cwd)
        assertEquals("t9", host.subscribed.last())
        assertNull(vm.uiState.value.restartingSessionId)
        assertFalse("a restart is not an exit", vm.uiState.value.exitNavigationPending)
    }

    @Test
    fun typedKeysReachTheShellOneByOne() = runTest(UnconfinedTestDispatcher()) {
        val host = FakeHost()
        val vm = openTerminal(host)
        assertTrue(vm.uiState.value.liveInputEnabled)
        listOf("l", "s", "\r").forEach { assertFalse(vm.sendLiveInput(it)) }
        vm.toggleModifier(TerminalModifier.CTRL)
        vm.sendLiveInput("c")
        vm.toggleModifier(TerminalModifier.META)
        vm.sendQuickKey(TerminalQuickKey.ARROW_LEFT)
        runCurrent()
        assertEquals(listOf("l", "s", "\r", "\u0003", "\u001B[1;3D").map { "t1" to it }, host.inputs)
        assertNull(vm.uiState.value.pendingModifier)

        vm.toggleModifier(TerminalModifier.CTRL)
        assertTrue("Ctrl+V pastes the phone's clipboard", vm.sendLiveInput("v"))
        assertEquals(5, host.inputs.size)
    }

    @Test
    fun aCleanExitLeavesTheScreenAndAFailedOneStays() = runTest(UnconfinedTestDispatcher()) {
        fun exitStatus(code: Int) = frame("terminal_status") { put("status", "exited"); put("live", false); put("exitCode", code) }
        for ((code, leaves) in listOf(0 to true, 2 to false)) {
            val host = FakeHost()
            val vm = openTerminal(host)
            host.frames.handleTerminalOutput("env-1", output("% ", position = 2L))
            host.frames.handleTerminalStatus("env-1", exitStatus(code))
            host.frames.handleTerminalExited("env-1", exited("exited"))
            advanceTimeBy(TerminalViewModel.EXIT_REASON_GRACE_MS + 1)
            assertEquals("exit code $code", leaves, vm.uiState.value.exitNavigationPending)
            assertTrue(vm.uiState.value.activeSessionEnded)
        }
    }

    @Test
    fun anExitShowsTheOtherOpenTerminalFirst() = runTest(UnconfinedTestDispatcher()) {
        val host = FakeHost(terminals = mutableListOf("t2", "t10", "t9"))
        val vm = openTerminal(host)
        vm.selectSession("t10")
        host.frames.handleTerminalOutput("env-1", output("% ", position = 2L).on("t10"))
        host.frames.handleTerminalExited("env-1", exited("exited").on("t10"))
        advanceTimeBy(TerminalViewModel.EXIT_REASON_GRACE_MS + 1)
        assertEquals("t9", vm.uiState.value.activeSession?.sessionId)
        assertFalse(vm.uiState.value.exitNavigationPending)
    }

    @Test
    fun aSignaledShellNeverLeavesTheScreen() = runTest(UnconfinedTestDispatcher()) {
        val host = FakeHost()
        val vm = openTerminal(host)
        host.frames.handleTerminalOutput("env-1", output("% ", position = 2L))
        host.frames.handleTerminalStatus("env-1", frame("terminal_status") { put("status", "exited"); put("live", false); put("signal", 9) })
        host.frames.handleTerminalExited("env-1", exited("signaled", signal = 9))
        advanceTimeBy(TerminalViewModel.EXIT_REASON_GRACE_MS * 2)
        assertFalse(vm.uiState.value.exitNavigationPending)
        assertFalse(vm.uiState.value.activeSessionEnded)
    }

    @Test
    fun openingAnEndedTerminalDoesNotLeaveTheScreen() = runTest(UnconfinedTestDispatcher()) {
        val host = FakeHost()
        host.frames.seedSession("env-1", session(status = TerminalStatus.EXITED))
        val vm = openTerminal(host)
        host.frames.handleTerminalStatus("env-1", frame("terminal_status") { put("status", "exited"); put("live", false) })
        host.frames.handleTerminalOutput("env-1", output("old\n", position = 4L))
        host.frames.handleTerminalExited("env-1", exited("exited"))
        advanceTimeBy(TerminalViewModel.EXIT_REASON_GRACE_MS * 2)
        assertTrue(vm.uiState.value.activeSessionEnded)
    }

    @Test
    fun fitPillShowsWhenAnotherViewerResizedAndTapFits() = runTest(UnconfinedTestDispatcher()) {
        val host = FakeHost()
        val vm = openTerminal(host)
        vm.resizeActiveSession(50, 30)
        assertFalse("no pill while our own resize is on its way", vm.uiState.value.showsFitPill)
        advanceTimeBy(1_000L)
        runCurrent()
        assertEquals(listOf(50 to 30), host.resizes)
        assertFalse(vm.uiState.value.showsFitPill)

        host.frames.handleTerminalResized("env-1", frame("terminal_resized") { put("cols", 200); put("rows", 60) })
        runCurrent()
        assertTrue(vm.uiState.value.showsFitPill)
        vm.fitActiveSession()
        runCurrent()
        assertEquals(50 to 30, host.resizes.last())
        assertFalse(vm.uiState.value.showsFitPill)
    }

    // ---- Key bar, typing, text size, links, attaching ----

    @Test
    fun keyBarHasEveryReactNativeKey() {
        val sent = terminalKeyBarActions(TerminalHostPlatform.LINUX).filterIsInstance<TerminalBarAction.Send>().associate { it.key.label to it.key.sequence }
        val expected = mapOf(
            "~" to "~", "|" to "|", "/" to "/", "-" to "-",
            "home" to "\u001B[H", "end" to "\u001B[F", "pgup" to "\u001B[5~", "pgdn" to "\u001B[6~",
            "⇧tab" to "\u001B[Z", "⇧←" to "\u001B[1;2D",
        )
        expected.forEach { (label, sequence) -> assertEquals(label, sequence, sent[label]) }
        fun modifiers(platform: TerminalHostPlatform) = terminalKeyBarActions(platform).filterIsInstance<TerminalBarAction.Modify>().map { it.label }
        assertEquals(listOf("CMD", "CTRL"), modifiers(TerminalHostPlatform.MAC))
        assertEquals(listOf("CTRL", "ALT"), modifiers(TerminalHostPlatform.UNKNOWN))
    }

    @Test
    fun modifiersFollowXtermAndTheHostPlatform() {
        fun resolve(data: String, modifier: TerminalModifier, platform: TerminalHostPlatform = TerminalHostPlatform.LINUX) =
            TerminalInputModifiers.resolve(data, modifier, platform)
        assertEquals("\u001Bb", resolve("b", TerminalModifier.META))
        assertEquals("\u001B[1;5C", resolve("\u001B[C", TerminalModifier.CTRL))
        assertEquals("\u001B[5;3~", resolve("\u001B[5~", TerminalModifier.META))
        assertNull(resolve("v", TerminalModifier.CTRL))
        assertNull(resolve("v", TerminalModifier.META, TerminalHostPlatform.MAC))
        assertEquals("\u0016", resolve("v", TerminalModifier.CTRL, TerminalHostPlatform.MAC))
        assertEquals(TerminalHostPlatform.MAC, TerminalInputModifiers.hostPlatform("/Users/jun/goat", "lidge"))
        assertEquals(TerminalHostPlatform.WINDOWS, TerminalInputModifiers.hostPlatform("C:\\work", null))
        assertEquals(TerminalHostPlatform.MAC, TerminalInputModifiers.hostPlatform("~", "Jun's MacBook"))
    }

    private fun TerminalLiveInput.type(body: String, composing: IntRange? = null): String {
        val text = TerminalLiveInput.ANCHOR + body
        val shift = TerminalLiveInput.ANCHOR.length
        return onFieldChange(TextFieldValue(text, TextRange(text.length), composing?.let { TextRange(it.first + shift, it.last + 1 + shift) }))
    }

    @Test
    fun liveInputSendsLatinWhileComposingAndCorrectsReplacements() {
        val input = TerminalLiveInput()
        assertEquals("g", input.type("g", 0..0))
        assertEquals("ti", input.type("gti", 0..2))
        assertEquals("the keyboard replaced the word", "\u007F\u007Fit ", input.type("git "))
        assertEquals("\u007F", input.type("git"))
        assertEquals("moving the composition alone sends nothing", "", input.type("git", 0..2))
    }

    @Test
    fun liveInputHoldsHangulUntilItIsCommitted() {
        val input = TerminalLiveInput()
        assertEquals("", input.type("ㅎ", 0..0))
        assertEquals("", input.type("하", 0..0))
        assertEquals("", input.type("한", 0..0))
        assertEquals("한", input.pending)
        assertEquals("the next syllable commits the first", "한", input.type("한ㄱ", 1..1))
        assertEquals("ㄱ", input.pending)
        assertEquals("글", input.type("한글"))
        assertEquals("", input.pending)
        input.type("한글ㅇ", 2..2)
        assertEquals("a key, Enter or a paste sends the open syllable first", "ㅇ", input.flush())
        assertEquals("", input.flush())
    }

    @Test
    fun backspaceOnAnEmptyLineStillReachesTheShell() {
        val input = TerminalLiveInput()
        val shorter = TerminalLiveInput.ANCHOR.dropLast(1)
        repeat(3) { assertEquals("\u007F", input.onFieldChange(TextFieldValue(shorter, TextRange(shorter.length)))) }
        assertEquals("a", input.type("a"))
        assertEquals("😀", input.type("a😀"))
        assertEquals("one key per character, not per UTF-16 unit", "\u007F", input.type("a"))
    }

    @Test
    fun hardwareKeysBecomeTerminalKeys() {
        fun keys(key: Key, shift: Boolean = false, ctrl: Boolean = false) = terminalHardwareKeySequence(key, shift, ctrl, alt = false)
        assertEquals("\r", keys(Key.Enter))
        assertEquals("\u001B[Z", keys(Key.Tab, shift = true))
        assertEquals("\u0003", keys(Key.C, ctrl = true))
        assertNull("letters go through the text field", keys(Key.C))
    }

    @Test
    fun textSizeFollowsTheAppearanceSettingAndIsSavedThere() = runTest(UnconfinedTestDispatcher()) {
        assertEquals(10.5, TerminalFontSize.effective(custom = false, storedPt = 14.0), 0.0)
        val settings = PreviewSettingsSuiteService()
        val controller = TerminalFontSizeController(settings, backgroundScope, readsSnapshot = true) { null }
        controller.load()
        val start = controller.sizePt
        controller.step(1)
        runCurrent()
        assertEquals(start + 0.5, controller.sizePt, 0.0)
        val saved = (settings.loadSnapshot() as M4CResult.Success).value.appearance
        assertTrue(saved.terminalCustomFont)
        assertEquals(controller.sizePt, saved.terminalFontPt, 0.0)
        repeat(40) { controller.step(-1) }
        assertEquals(6.0, controller.sizePt, 0.0)
    }

    @Test
    fun storedTextSizeIsReadFromThePhone() {
        val context = ApplicationProvider.getApplicationContext<Context>()
        val store = SettingsLocalPrefsStore { context }
        assertNull(readStoredTerminalFont(context))
        store.putToggle(SettingsControlIds.APPEARANCE_TERMINAL_CUSTOM, true)
        store.putStep(SettingsControlIds.APPEARANCE_TERMINAL_SIZE_HALF, 25)
        assertEquals(12.5, readStoredTerminalFont(context)!!.terminalFontPt, 0.0)
    }

    @Test
    fun linksStopBeforeSentencePunctuation() {
        fun urls(text: String) = findTerminalLinks(text).map { it.url }
        assertEquals(listOf("http://localhost:3000/"), urls("  ➜  Local:   http://localhost:3000/"))
        assertEquals(listOf("https://a.dev/x_(y)", "https://b.dev"), urls("see https://a.dev/x_(y), (https://b.dev)."))
        assertEquals(emptyList<String>(), urls("https:// file:///etc/passwd javascript:alert(1)"))
    }

    @Test
    fun attachedOutputLandsAfterTheDraftAndCannotCloseItsFence() {
        val drafts = ThreadDraftStore(persistence = null)
        drafts.mutate("env-1::thr-1") { it.copy(draftText = "Why does this fail?") }
        val output = listOf("\u001B[31merror\u001B[0m: x  ", "", "a ```` b", "", "")
        val lines = terminalAttachableLines(output.mapIndexed { i, text -> TerminalOutputLine("$i", text) })
        assertEquals(listOf("error: x", "", "a ```` b"), lines)
        val before = drafts.get("env-1::thr-1").draftRevision
        attachTerminalOutputToDraft(drafts, "env-1::thr-1", terminalAttachmentText("Shell", lines))
        val entry = drafts.get("env-1::thr-1")
        assertEquals("Why does this fail?\n\nShell:\n`````text\nerror: x\n\na ```` b\n`````\n", entry.draftText)
        assertEquals(before + 1L, entry.draftRevision)
    }

    // ---- Review round 2 ----

    @Test
    fun outputThatIsAlreadyShownIsSkippedByteForByte() {
        val frames = LiveTerminalFrameState(clockMs = { 1_000L })
        frames.seedSession("env-1", session())
        fun lines() = frames.getSession("t1")?.outputLines?.map { it.text }
        // Two subscriptions deliver every frame twice.
        repeat(2) { frames.handleTerminalOutput("env-1", output("한글\n", position = 7L)) }
        repeat(2) { frames.handleTerminalOutput("env-1", output("two\n", position = 11L)) }
        assertEquals(listOf("한글", "two"), lines())
        // A long replay comes in chunks; the first ones end before what is shown.
        frames.handleTerminalOutput("env-1", output("한", position = 3L))
        assertEquals(11L, frames.getSession("t1")?.cursor?.byteOffset)
        frames.handleTerminalOutput("env-1", output("글\ntwo\nthree\n", position = 17L))
        assertEquals(listOf("한글", "two", "three"), lines())
    }

    @Test
    fun aShellThatASignalEndedStaysOnScreen() = runTest(UnconfinedTestDispatcher()) {
        val host = FakeHost()
        val vm = openTerminal(host)
        host.frames.handleTerminalOutput("env-1", output("% ", position = 2L))
        host.frames.handleTerminalStatus("env-1", frame("terminal_status") { put("status", "exited"); put("live", false); put("signal", 11) })
        host.frames.handleTerminalExited("env-1", exited("exited", signal = 11))
        advanceTimeBy(TerminalViewModel.EXIT_REASON_GRACE_MS * 2)
        assertFalse(vm.uiState.value.exitNavigationPending)
        assertEquals(139, vm.uiState.value.activeSession?.exitCode)
    }

    @Test
    fun losingTheHostIsADropNotAnExit() {
        for (reason in listOf("host_shutdown", "server_stop", "holder_lost", "not_owned")) {
            val frames = LiveTerminalFrameState(clockMs = { 1_000L })
            frames.seedSession("env-1", session())
            frames.handleTerminalExited("env-1", exited(reason))
            assertEquals(reason, TerminalStatus.ERROR, frames.getSession("t1")?.status)
        }
    }

    @Test
    fun aSecondSignaledExitIsFinal() {
        val frames = LiveTerminalFrameState(clockMs = { 1_000L })
        frames.seedSession("env-1", session())
        frames.handleTerminalExited("env-1", exited("signaled", signal = 9))
        frames.handleTerminalExited("env-1", exited("signaled", signal = 9))
        assertEquals("the host gave up on a new shell", TerminalStatus.EXITED, frames.getSession("t1")?.status)

        val revived = LiveTerminalFrameState(clockMs = { 1_000L })
        revived.seedSession("env-1", session())
        revived.handleTerminalExited("env-1", exited("signaled", signal = 9))
        revived.handleTerminalOutput("env-1", output("% ", position = 2L, epoch = 8L, reset = true))
        revived.handleTerminalExited("env-1", exited("signaled", signal = 9))
        assertEquals("the new shell can be replaced as well", TerminalStatus.RECONNECTING, revived.getSession("t1")?.status)
    }

    @Test
    fun aReconnectTheHostNeverAnswersIsReported() = runTest(UnconfinedTestDispatcher()) {
        val host = FakeHost()
        val vm = openTerminal(host)
        host.frames.handleTerminalExited("env-1", exited("core_disconnected"))
        vm.reconnectActiveSession()
        advanceTimeBy(TerminalViewModel.REATTACH_TIMEOUT_MS - 1)
        assertNull(vm.uiState.value.bannerMessage)
        advanceTimeBy(2)
        assertTrue(vm.uiState.value.bannerIsError)
        host.frames.handleTerminalOutput("env-1", output("back\n", position = 5L))
        runCurrent()
        assertNull("the message goes when the shell answers after all", vm.uiState.value.bannerMessage)
    }
}
