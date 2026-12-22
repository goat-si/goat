package si.goat.mobile

import android.graphics.Bitmap
import android.graphics.Canvas
import android.os.Looper
import android.view.KeyEvent
import android.view.View
import android.view.ViewGroup
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.runtime.Composable
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.Modifier
import androidx.compose.ui.input.key.Key
import androidx.compose.ui.node.RootForTest
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getOrNull
import java.io.File
import java.time.Duration
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.json.JSONArray
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import org.robolectric.shadows.ShadowChoreographer
import org.robolectric.util.ReflectionHelpers
import si.goat.mobile.core.auth.ConnectionRouteKind
import si.goat.mobile.core.auth.HostConnectionSummary
import si.goat.mobile.core.ffi.RustNormalizedHostFrame
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.devtools.LiveGoatCoreClientDevSurfaces
import si.goat.mobile.features.devtools.LiveTerminalFrameState
import si.goat.mobile.features.devtools.LiveTerminalStreamClient
import si.goat.mobile.features.devtools.TerminalDimensions
import si.goat.mobile.features.devtools.terminal.LaunchedTerminal
import si.goat.mobile.features.devtools.terminal.LauncherMachine
import si.goat.mobile.features.devtools.terminal.LauncherThread
import si.goat.mobile.features.devtools.terminal.NewTerminalBlock
import si.goat.mobile.features.devtools.terminal.NewTerminalChoice
import si.goat.mobile.features.devtools.terminal.NewTerminalLogic
import si.goat.mobile.features.devtools.terminal.NewTerminalMemory
import si.goat.mobile.features.devtools.terminal.NewTerminalScreen
import si.goat.mobile.features.devtools.terminal.TerminalAccess
import si.goat.mobile.features.devtools.terminal.TerminalEmulationClient
import si.goat.mobile.features.devtools.terminal.TerminalHeldInputs
import si.goat.mobile.features.devtools.terminal.TerminalQuickKey
import si.goat.mobile.features.devtools.terminal.TerminalRawOutput
import si.goat.mobile.features.devtools.terminal.TerminalScreen
import si.goat.mobile.features.devtools.terminal.TerminalSurface
import si.goat.mobile.features.devtools.terminal.TerminalSurfaceController
import si.goat.mobile.features.devtools.terminal.TerminalViewModel
import si.goat.mobile.features.devtools.terminal.launchNewTerminal
import si.goat.mobile.features.devtools.terminal.terminalAccess
import si.goat.mobile.features.devtools.terminal.terminalHardwareKeySequence
import si.goat.mobile.features.devtools.terminal.terminalRawOutput
import si.goat.mobile.features.devtools.terminal.typesLayoutCharacterWithAlt
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.features.threads.detail.ThreadDraftStore
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationHost
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.GoatTerminalTarget
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.navigation.newTerminalLauncher
import si.goat.mobile.navigation.registerWorkspaceDestinations
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.terminal.GoatTerminalCoreView

/** Android Beta .22 lane A1: full-screen terminal programs, the new-terminal picker, and typing across reconnects. */
@OptIn(ExperimentalCoroutinesApi::class, ExperimentalComposeUiApi::class)
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(sdk = [34], qualifiers = "w411dp-h891dp-xxhdpi", application = android.app.Application::class)
class Beta22GhosttyTerminalTest {
    private val cleanups = ArrayDeque<() -> Unit>()

    @Before
    fun setUp() {
        ShadowChoreographer.setPaused(true)
        ShadowChoreographer.setFrameDelay(Duration.ofMillis(16))
    }

    @After
    fun tearDown() {
        while (cleanups.isNotEmpty()) cleanups.removeLast().invoke()
        idle()
    }

    @Test
    fun aFullScreenProgramIsDrawnOnATerminalGrid() {
        val host = FakeHost()
        val activity = render { TerminalScreen("env-1::thr-1", host, {}, environmentId = "env-1") }
        host.output("$ top\r\n")
        host.output("\u001B[?1049h\u001B[2J\u001B[3;5Hrow three\u001B[1;1Hfirst\u001B[2B\u001B[1Gx")
        idle()
        val terminal = terminal(activity)
        assertEquals(listOf("first", "", "x   row three"), terminal.screenText().lines().take(3))
        // htop redraws one line in place: up two rows, erase, write.
        host.output("\u001B[2A\r\u001B[KCPU 42%")
        idle()
        assertEquals(listOf("CPU 42%", "", "x   row three"), terminal.screenText().lines().take(3))
        host.output("\u001B[?1049l")
        idle()
        assertEquals("the shell is back as it was", "$ top", terminal.screenText().lines().first())
    }

    @Test
    fun theGridFollowsThePhoneAndTheProgramGetsItsAnswers() {
        val host = FakeHost()
        val activity = render { TerminalScreen("env-1::thr-1", host, {}, environmentId = "env-1") }
        val (cols, rows) = settledGrid(host)
        assertTrue("$cols columns", cols in 30..80)
        assertTrue("$rows rows", rows in 10..80)

        // A replay repeats old questions; answering them would type into the shell.
        host.frames.handleTerminalOutput("env-1", host.outputFrame("\u001B[6nold").put("reset", true))
        idle()
        assertEquals(emptyList<String>(), host.inputs)
        host.output("\u001B[2;3H\u001B[6n")
        idle()
        assertEquals(listOf("\u001B[2;3R"), host.inputs)
        assertEquals("the reply is no typing: nothing scrolls or composes", "old", terminal(activity).screenText().lines().first().trim())
    }

    @Test
    fun rawOutputKeepsEveryByteInOrderAndStartsOverWhenItMust() {
        val output = TerminalRawOutput(limitChars = 100)
        output.write("one ")
        val first = output.readFrom(null)
        assertTrue(first.startsOver)
        output.write("two ")
        output.write("three")
        val next = output.readFrom(first.next)
        assertEquals("two three" to false, next.data to next.startsOver)
        assertEquals("", output.readFrom(next.next).data)

        repeat(40) { output.write("line $it\n") }
        val behind = output.readFrom(next.next)
        assertTrue("what it had not read is gone", behind.startsOver)
        assertTrue(behind.data.startsWith("line ") && behind.data.endsWith("line 39\n"))
        assertTrue(behind.data.length <= 125)

        output.write("fresh", startsOver = true)
        assertEquals("fresh" to true, output.readFrom(behind.next).run { data to startsOver })
        assertFalse(output.showsFullScreenProgram)
        output.write("\u001B[?1049h")
        assertTrue(output.showsFullScreenProgram)
        output.write("\u001B[?1049l")
        assertFalse(output.showsFullScreenProgram)
    }

    @Test
    fun theEmulatorGetsReplaysOnceAndStartsOverAfterAGap() {
        val host = FakeHost()
        val raw = host.frames.rawOutput("t1")
        host.output("abc")
        host.frames.handleTerminalOutput("env-1", host.outputFrame("abc", advance = false))
        assertEquals("a second subscription repeats every frame", "abc", raw.readFrom(null).data)
        host.output("d")
        host.frames.handleTerminalOutput("env-1", host.outputFrame("after").put("gap", true))
        assertEquals("the screen before the gap is unknown", "after", raw.readFrom(null).data)
        host.frames.clearScrollback("t1")
        assertEquals("", raw.readFrom(null).data)
    }

    @Test
    fun aLongRunningFullScreenProgramKeepsItsScreen() {
        val output = TerminalRawOutput(limitChars = 100)
        output.write("\u001B[?1049h")
        repeat(40) { output.write("frame $it\n") }
        assertTrue("the switch was trimmed, the program still runs", output.showsFullScreenProgram)
        assertTrue(output.readFrom(null).data.startsWith("\u001B[?1049hframe "))
        output.write("\u001B[?1049l$ ")
        assertFalse(output.showsFullScreenProgram)
        repeat(40) { output.write("line $it\n") }
        assertTrue(output.readFrom(null).data.startsWith("line "))
    }

    @Test
    fun switchingTerminalsDrawsTheOtherOne() {
        val first = TerminalRawOutput().apply { write("first shell") }
        val second = TerminalRawOutput().apply { write("second shell") }
        val shown = mutableStateOf(first)
        val activity = render {
            TerminalSurface(
                output = shown.value, grid = TerminalDimensions(80, 24), fontSizePt = 12.0, readOnly = false, composingText = "",
                scrollToBottom = false, onScrolledToBottom = {}, onReply = {}, onGridMeasured = { _, _ -> }, onOpenLink = {},
                onRequestKeyboard = null, controller = remember { TerminalSurfaceController() }, modifier = Modifier.fillMaxSize(),
            )
        }
        assertEquals("first shell", terminal(activity).screenText().lines().first())
        shown.value = second
        idle()
        assertEquals("second shell", terminal(activity).screenText().lines().first())
    }

    @Test
    fun copyingFromAFullScreenProgramTakesItsScreen() {
        val host = FakeHost()
        val activity = render { TerminalScreen("env-1::thr-1", host, {}, environmentId = "env-1") }
        host.output("\u001B[?1049h\u001B[2J\u001B[2;3Hmiddle\u001B[1;1Htop")
        idle()
        click(activity, "Terminal options")
        val menu = popupNodes()
        assertFalse("the grid has nothing to wrap", menu.any { "line wrap" in it.label() })
        menu.first { "Copy output" in it.label() && it.config.getOrNull(SemanticsActions.OnClick) != null }
            .config[SemanticsActions.OnClick].action?.invoke()
        idle()
        val clipboard = activity.getSystemService(android.content.ClipboardManager::class.java)
        assertEquals("top\n  middle", clipboard.primaryClip?.getItemAt(0)?.text.toString())
    }

    @Test
    fun newTerminalWithoutAThreadAsksForAMachineAndFolder() {
        val host = FakeHost().apply { showWorkspace() }
        val registry = GoatDestinationRegistry().apply { registerWorkspaceDestinations(host, ThreadDraftStore(), false) { null } }
        val navigator = GoatNavigator(GoatNavigationState(), registry)
        // What the Terminals list does (ThreadsScreenNavigation.kt resolveNewTerminalAction): a route without a thread.
        navigator.navigate(GoatRoute.ThreadTerminal(GoatThreadRef("env-1", ""), GoatTerminalTarget.New))
        val activity = render { GoatNavigationHost(navigator = navigator) {} }
        val shown = texts(activity)
        assertTrue("shown: $shown", listOf("New terminal", "Studio", "Mini", "Folder on Studio", "repo", "~").all { it in shown })
        assertFalse(shown.any { "Open a thread to connect" in it })

        click(activity, "/home/jun/other")
        click(activity, "Open terminal")
        val route = navigator.stack.last().route as GoatRoute.ThreadTerminal
        assertEquals("the thread already in that folder", GoatThreadRef("env-1", "thr-2"), route.ref)
        assertEquals("the picker is replaced, so Back returns to the list", 1, navigator.stack.count { it.route is GoatRoute.ThreadTerminal })
        val opened = host.requests.single { it.first == "terminal_open" }.second
        assertEquals("/home/jun/other", opened.getString("cwd"))
        assertEquals("thr-2", opened.getString("threadId"))
        assertTrue(opened.getString("terminalId").startsWith("term-1-"))
        assertEquals("env-1", NewTerminalMemory(activity).lastMachineId)
        assertEquals("/home/jun/other", NewTerminalMemory(activity).lastFolder("env-1"))
    }

    @Test
    fun theDockHelperOpensThePickerOnlyWhereATerminalScreenExists() {
        val registry = GoatDestinationRegistry()
        val navigator = GoatNavigator(GoatNavigationState(), registry)
        assertNull(newTerminalLauncher(navigator, "env-1"))
        registry.register(GoatRouteName.ThreadTerminal) {}
        newTerminalLauncher(navigator, null)!!.invoke()
        assertEquals(GoatRoute.ThreadTerminal(GoatThreadRef("", ""), GoatTerminalTarget.New), navigator.stack.last().route)
    }

    private fun plan(
        machines: List<LauncherMachine>,
        threads: List<LauncherThread> = emptyList(),
        choice: NewTerminalChoice = NewTerminalChoice(),
        preferred: List<String> = emptyList(),
        remembered: Map<String, String> = emptyMap(),
    ) = NewTerminalLogic.plan(machines, threads, choice, preferred, remembered::get)

    private fun thread(machine: String, id: String, folder: String, usedAt: Long) = LauncherThread(GoatThreadRef(machine, id), folder, usedAt)

    @Test
    fun theLauncherPicksAMachineThatWorksAndItsLastFolder() {
        val machines = listOf(
            LauncherMachine("a", "Alpha", online = false),
            LauncherMachine("b", "Beta", online = true, canOperate = false),
            LauncherMachine("c", "Gamma", online = true),
            LauncherMachine("d", "Delta", online = true, direct = false),
        )
        val threads = listOf(thread("c", "1", "/w/old/", 1L), thread("c", "2", "/w/new", 5L), thread("a", "3", "/a", 9L))
        val first = plan(machines, threads, preferred = listOf("a", "b"))
        assertEquals("offline and read-only machines are not a default", "c", first.machine?.id)
        assertEquals(listOf("/w/new", "/w/old", "~"), first.folders.map { it.path })
        assertEquals("/w/new" to "2", first.folder to first.thread?.ref?.threadId)
        assertEquals("/w/old", plan(machines, threads, remembered = mapOf("c" to "/w/old")).folder)
        assertEquals("a forgotten folder is not offered", "/w/new", plan(machines, threads, remembered = mapOf("c" to "/gone")).folder)

        fun block(id: String, typed: String = "") =
            plan(machines, threads, NewTerminalChoice(machineId = id, folderMachineId = id, typedFolder = typed)).block
        assertEquals(NewTerminalBlock.OFFLINE, block("a"))
        assertEquals(NewTerminalBlock.NO_ACCESS, block("b"))
        assertEquals("a linked machine cannot start a thread from here", NewTerminalBlock.NEEDS_THREAD, block("d"))
        assertEquals(NewTerminalBlock.BAD_FOLDER, block("c", "code/app"))
        assertEquals(NewTerminalBlock.BAD_FOLDER, block("c", "~/../etc"))
        assertNull(block("c", "C:\\work"))
        assertEquals(NewTerminalBlock.NO_MACHINES, plan(emptyList()).block)
        assertEquals(NewTerminalBlock.NONE_ONLINE, plan(machines.take(1)).block)
    }

    @Test
    fun foldersUnderHomeAreReachedByTheShell() {
        val machines = listOf(LauncherMachine("c", "Gamma", online = true))
        val typed = NewTerminalChoice(machineId = "c", folderMachineId = "c", typedFolder = " ~/it's here/ ")
        val joined = plan(machines, listOf(thread("c", "1", "/w", 1L)), typed)
        assertEquals("/w" to "cd ~/'it'\\''s here'\r", joined.cwd to joined.initialInput)
        val fresh = plan(machines)
        assertEquals("no thread yet: home, from the root", Triple("~", "/", "cd ~\r"), Triple(fresh.folder, fresh.cwd, fresh.initialInput))
        assertNull("another machine starts with its own folders", plan(machines + LauncherMachine("d", "D", true), choice = typed.copy(machineId = "d")).typedFolder.ifEmpty { null })
    }

    @Test
    fun manyMachinesCanBeSearched() {
        val machines = (1..6).map { LauncherMachine("m$it", "Machine $it", online = it != 2) }
        val threads = (1..5).map { thread("m$it", "t$it", "/w", it.toLong()) }
        val all = plan(machines, threads)
        assertTrue(all.searchVisible)
        assertEquals(listOf("m5", "m4", "m3"), all.recentMachines.map { it.id })
        assertEquals("offline machines come last", listOf("m1", "m6", "m2"), all.otherMachines.map { it.id })
        val found = plan(machines, threads, NewTerminalChoice(query = " machine 2 "))
        assertEquals(emptyList<LauncherMachine>() to listOf("m2"), found.recentMachines to found.otherMachines.map { it.id })
        assertFalse(plan(machines.take(4), threads).searchVisible)
    }

    @Test
    fun aMachineWithoutThreadsGetsOneForTheTerminal() = runTest(UnconfinedTestDispatcher()) {
        val host = FakeHost()
        val machine = LauncherMachine("env-1", "Studio", online = true)
        val inFolder = plan(listOf(machine), choice = NewTerminalChoice(folderMachineId = "env-1", typedFolder = "/srv/app"))
        val opened = (launchNewTerminal(host, inFolder) { "id" } as CoreValueResult.Success).value
        assertEquals(LaunchedTerminal(GoatThreadRef("env-1", "thr-new"), "term-1-id"), opened)
        assertEquals("/srv/app", host.requests.single { it.first == "start_thread" }.second.getString("cwd"))
        launchNewTerminal(host, plan(listOf(machine))) { "id" }
        assertFalse("home is no folder a host opens", host.requests.last { it.first == "start_thread" }.second.has("cwd"))
        assertEquals("term-3-x", NewTerminalLogic.nextTerminalId(listOf("term-1", "term-2-ab", "build"), "x"))
    }

    @Test
    fun typingWhileReconnectingReachesTheShellAfterwards() = runTest(UnconfinedTestDispatcher()) {
        val host = FakeHost()
        val vm = openTerminal(host)
        host.exit("core_disconnected")
        vm.reconnectActiveSession()
        runCurrent()
        vm.sendLiveInput("l")
        vm.sendLiveInput("s")
        vm.sendQuickKey(TerminalQuickKey.TAB)
        runCurrent()
        assertEquals("nothing is sent before the shell is back", emptyList<String>(), host.inputs)
        assertEquals(3, vm.uiState.value.activeHeldInputCount)
        host.output("% ")
        runCurrent()
        assertEquals(listOf("l", "s", "\t"), host.inputs)
        assertEquals(0, vm.uiState.value.activeHeldInputCount)
        vm.sendLiveInput("x")
        runCurrent()
        assertEquals("x", host.inputs.last())
    }

    @Test
    fun aLostConnectionHoldsTypingUntilItIsBack() = runTest(UnconfinedTestDispatcher()) {
        val host = FakeHost()
        val vm = openTerminal(host)
        host.output("% ")
        host.connected = false
        listOf("a", "b", "c").forEach(vm::sendLiveInput)
        runCurrent()
        assertEquals(3, vm.uiState.value.activeHeldInputCount)
        assertTrue(vm.uiState.value.isActiveReconnecting)
        assertEquals("no Retry card: this repairs itself", 0, vm.uiState.value.activeFailedQueuedCount)
        advanceTimeBy(TerminalHeldInputs.RETRY_MS * 5)
        vm.sendLiveInput("d")
        assertEquals(emptyList<String>(), host.inputs)
        assertEquals("still waiting, in order", 4, vm.uiState.value.activeHeldInputCount)

        host.connected = true
        advanceTimeBy(TerminalHeldInputs.RETRY_MS * 2)
        runCurrent()
        assertEquals(listOf("a", "b", "c", "d"), host.inputs)
        assertFalse(vm.uiState.value.isActiveReconnecting)
    }

    @Test
    fun theReconnectBufferStopsAt64KiB() = runTest(UnconfinedTestDispatcher()) {
        val host = FakeHost()
        val vm = openTerminal(host)
        host.exit("core_disconnected")
        vm.reconnectActiveSession()
        runCurrent()
        val korean = "한".repeat(21_845) // 65,535 bytes
        assertTrue(vm.holdWhileReconnecting(korean))
        vm.sendLiveInput("a")
        assertFalse(vm.uiState.value.heldInputFull)
        vm.sendLiveInput("b")
        assertTrue("byte 65,537 is refused, and the screen says so", vm.uiState.value.heldInputFull)
        assertEquals(2, vm.uiState.value.activeHeldInputCount)
        host.output("% ")
        runCurrent()
        assertEquals(korean + "a", host.inputs.joinToString(""))
        assertFalse("connected again, a paste is sent the usual way", vm.holdWhileReconnecting("x"))
    }

    @Test
    fun heldTypingNeverReachesAnotherShell() = runTest(UnconfinedTestDispatcher()) {
        val host = FakeHost()
        val vm = openTerminal(host)
        host.output("% ")
        host.exit("core_disconnected")
        vm.reconnectActiveSession()
        runCurrent()
        vm.sendLiveInput("rm -rf build\r")
        host.exit("exited")
        runCurrent()
        assertEquals(0, vm.uiState.value.activeHeldInputCount)
        host.output("new % ")
        runCurrent()
        assertEquals(emptyList<String>(), host.inputs)
    }

    @Test
    fun theScreenShowsHowMuchIsWaiting() {
        val host = FakeHost()
        val activity = render { TerminalScreen("env-1::thr-1", host, {}, environmentId = "env-1") }
        host.connected = false
        click(activity, "Send Tab")
        click(activity, "Send Escape")
        assertTrue("shown: " + texts(activity), "Reconnecting… (2 queued)" in texts(activity))
        host.connected = true
        idle(2_000)
        assertFalse(texts(activity).any { "Reconnecting" in it })
        assertEquals(listOf("\t", "\u001B"), host.inputs)
    }

    @Test
    fun hardwareChordsMatchIos() {
        fun keys(key: Key, shift: Boolean = false, ctrl: Boolean = false, alt: Boolean = false) =
            terminalHardwareKeySequence(key, shift, ctrl, alt)
        assertEquals("forward delete", "\u001B[3~", keys(Key.Delete))
        assertEquals("Ctrl+Space", "\u0000", keys(Key.Spacebar, ctrl = true))
        assertEquals("Ctrl+@", "\u0000", keys(Key.Two, ctrl = true, shift = true))
        assertEquals("Ctrl+[", "\u001B", keys(Key.LeftBracket, ctrl = true))
        assertEquals("Ctrl+\\", "\u001C", keys(Key.Backslash, ctrl = true))
        assertEquals("Ctrl+]", "\u001D", keys(Key.RightBracket, ctrl = true))
        assertEquals("Ctrl+^", "\u001E", keys(Key.Six, ctrl = true, shift = true))
        assertEquals("Ctrl+-", "\u001F", keys(Key.Minus, ctrl = true))
        assertEquals("Ctrl+_", "\u001F", keys(Key.Minus, ctrl = true, shift = true))
        assertEquals("Ctrl+?", "\u007F", keys(Key.Slash, ctrl = true, shift = true))
        assertNull("a chord no terminal knows", keys(Key.One, ctrl = true))
        assertEquals("Alt+b", "\u001Bb", keys(Key.B, alt = true))
        assertEquals("Alt+Shift+b", "\u001BB", keys(Key.B, alt = true, shift = true))
        assertEquals("Alt+.", "\u001B.", keys(Key.Period, alt = true))
        assertEquals("Alt+3", "\u001B3", keys(Key.Three, alt = true))
        assertEquals("Ctrl+Alt+c", "\u001B\u0003", keys(Key.C, ctrl = true, alt = true))
        assertEquals("Ctrl+Alt+Space", "\u001B\u0000", keys(Key.Spacebar, ctrl = true, alt = true))
        assertEquals("Alt+Backspace deletes a word", "\u001B\u007F", keys(Key.Backspace, alt = true))
        assertEquals("Alt+Enter", "\u001B\r", keys(Key.Enter, alt = true))
        assertEquals("Ctrl+Right moves a word", "\u001B[1;5C", keys(Key.DirectionRight, ctrl = true))
        assertEquals("Alt+Left", "\u001B[1;3D", keys(Key.DirectionLeft, alt = true))
        assertEquals("\u001B[5;5~", keys(Key.PageUp, ctrl = true))
        for (plain in listOf(Key.B, Key.Period, Key.Spacebar, Key.Backspace)) assertNull("the text field types it", keys(plain))
    }

    @Test
    fun rightAltStillTypesTheLayoutsCharacters() {
        fun event(meta: Int, character: Int) = object : KeyEvent(0L, 0L, ACTION_DOWN, KEYCODE_Q, 0, meta) {
            override fun getUnicodeChar(metaState: Int) = if (metaState and META_ALT_RIGHT_ON != 0) character else 'q'.code
        }
        val rightAlt = KeyEvent.META_ALT_ON or KeyEvent.META_ALT_RIGHT_ON
        assertTrue("@ on a German keyboard", event(rightAlt, '@'.code).typesLayoutCharacterWithAlt())
        assertFalse("nothing on this key: Meta", event(rightAlt, 0).typesLayoutCharacterWithAlt())
        assertFalse("Left Alt is Meta", event(KeyEvent.META_ALT_ON or KeyEvent.META_ALT_LEFT_ON, '@'.code).typesLayoutCharacterWithAlt())
    }

    @Test
    fun aReadOnlyPhoneCannotTypeRestartOrClose() = runTest(UnconfinedTestDispatcher()) {
        val host = FakeHost().apply { access.value = TerminalAccess(canOperate = false) }
        val vm = openTerminal(host)
        host.output("% ")
        val before = host.methods.toList()
        vm.sendLiveInput("x")
        vm.sendQuickKey(TerminalQuickKey.CTRL_C)
        vm.updateCommandInput("ls")
        vm.submitCommand()
        vm.sendTerminalReply("\u001B[1;1R")
        vm.requestRestartActiveSession()
        vm.confirmRestartSession()
        vm.requestKillActiveSession()
        vm.confirmKillSession()
        vm.clearScrollback()
        vm.createSession()
        vm.openTuiSession()
        vm.resizeActiveSession(50, 30)
        advanceTimeBy(1_000)
        assertEquals("nothing reaches the host", before, host.methods)
        assertEquals(emptyList<String>(), host.inputs)
        assertEquals(emptyList<Pair<Int, Int>>(), host.resizes)
        assertNull(vm.uiState.value.pendingRestartSessionId)
        assertNull(vm.uiState.value.pendingKillSessionId)

        host.access.value = TerminalAccess()
        vm.sendLiveInput("x")
        runCurrent()
        assertEquals("a new pairing takes effect at once", listOf("x"), host.inputs)
    }

    @Test
    fun aReadOnlyPhoneShowsTheTerminalWithoutKeys() {
        val host = FakeHost().apply { access.value = TerminalAccess(canOperate = false) }
        val activity = render { TerminalScreen("env-1::thr-1", host, {}, environmentId = "env-1") }
        host.output("watching")
        idle()
        assertEquals("watching", terminal(activity).screenText().lines().first())
        assertTrue(texts(activity).any { it.startsWith("View only.") })
        assertFalse("no key bar", "esc" in texts(activity))

        host.access.value = TerminalAccess(canRead = false, canOperate = false)
        idle()
        assertTrue("No terminal access" in texts(activity))
        assertTrue(views(activity).none { it is GoatTerminalCoreView })
    }

    @Test
    fun theHostsHelloDecidesWhatThisPhoneMayDo() = runTest {
        val client = LiveGoatCoreClient(
            penChannel = PenChannel.DEV,
            bridge = FakeNativeClientBridge(),
            ioDispatcher = UnconfinedTestDispatcher(testScheduler),
        )
        cleanups.addLast { client.runtime.scope.cancel() }
        val frames = client.runtime.frames
        frames.hostFrameRouterOverride = { raw -> routed(raw) }
        fun hello(scopes: List<String>?) = JSONObject().put("type", "phone_hello").put("environmentId", "env-1")
            .apply { scopes?.let { put("scopes", JSONArray(it)) } }.toString()
        suspend fun access() = client.terminalAccess("env-1").first()
        assertEquals("nothing said yet", TerminalAccess(), access())
        frames.handleInboundFrame("env-1", "sock-1", hello(listOf("terminal:read", "orchestration:operate")))
        assertEquals(TerminalAccess(canRead = true, canOperate = false), access())
        frames.handleInboundFrame("env-1", "sock-1", hello(listOf("orchestration:read")))
        assertEquals(TerminalAccess(canRead = false, canOperate = false), access())
        frames.handleInboundFrame("env-1", "sock-1", hello(listOf("terminal:operate")))
        assertEquals(TerminalAccess(), access())
        frames.handleInboundFrame("env-1", "sock-1", hello(null))
        assertEquals("an older pairing may do everything", TerminalAccess(), access())
        assertSame("the live client's output is the frames' output", frames.terminalState.rawOutput("t1"), client.terminalRawOutput("t1"))
    }

    // ---- Evidence ----

    /** Draws the changed screens from this build into app/build/outputs/beta22-terminal. */
    @Test
    fun rendersTheChangedScreens() {
        for (dark in listOf(true, false)) {
            val suffix = if (dark) "dark" else "light"
            val htop = FakeHost()
            val terminal = render(dark) { TerminalScreen("env-1::thr-1", htop, {}, environmentId = "env-1") }
            htop.output(demoHtop(settledGrid(htop)))
            idle()
            capture(terminal, "terminal-htop-$suffix")
            htop.connected = false
            click(terminal, "Send Tab")
            capture(terminal, "terminal-reconnecting-$suffix")

            val watching = FakeHost().apply { access.value = TerminalAccess(canOperate = false) }
            val readOnly = render(dark) { TerminalScreen("env-1::thr-1", watching, {}, environmentId = "env-1") }
            watching.output("$ pnpm test\r\n\u001B[32m\u2713\u001B[0m 한글 출력 3 passed\r\n$ ")
            idle()
            capture(readOnly, "terminal-read-only-$suffix")

            val picker = render(dark) {
                NewTerminalScreen(FakeHost().apply { showWorkspace() }, "env-1", {}, {})
            }
            capture(picker, "new-terminal-$suffix")
        }
    }

    private fun demoHtop(grid: Pair<Int, Int>): String = buildString {
        val (cols, rows) = grid
        append("\u001B[?1049h\u001B[2J")
        for (cpu in 1..4) {
            val used = cpu * (cols - 14) / 5
            append("\u001B[$cpu;2H\u001B[36m$cpu\u001B[0;1m[\u001B[0;32m").append("|".repeat(used)).append("\u001B[$cpu;${cols - 7}H\u001B[90m${cpu * 20}.0%\u001B[0;1m]\u001B[0m")
        }
        append("\u001B[6;1H\u001B[30;42m").append("  PID USER      CPU% Command".padEnd(cols)).append("\u001B[0m")
        listOf("  411 jun       80.0 cargo test", "  212 jun        4.1 vim 메모.md", "    1 root       0.0 init").forEachIndexed { index, line ->
            append("\u001B[${7 + index};1H")
            if (index == 0) append("\u001B[30;46m").append(line.padEnd(cols)).append("\u001B[0m") else append(line)
        }
        append("\u001B[$rows;1H")
        for ((key, label) in listOf("F1" to "Help", "F3" to "Search", "F10" to "Quit")) append(key).append("\u001B[30;46m$label\u001B[0m ")
        append("\u001B[?25l")
    }

    // ---- Fakes ----

    private fun TestScope.openTerminal(host: FakeHost): TerminalViewModel =
        TerminalViewModel(threadId = "env-1::thr-1", coreClient = host, scope = backgroundScope, environmentId = "env-1").also {
            it.load()
            runCurrent()
        }

    /** Runs the app's real frame and session code. Only the wire is fake. */
    private class FakeHost(
        private val base: PreviewGoatCoreClient = PreviewGoatCoreClient(),
    ) : GoatCoreClient by base, LiveTerminalStreamClient, LiveViewHostRpc, TerminalEmulationClient {
        val frames = LiveTerminalFrameState(clockMs = { 1_000L }, outputCoalesceMs = 0L)
        val inputs = mutableListOf<String>()
        val requests = mutableListOf<Pair<String, JSONObject>>()
        val methods get() = requests.map { it.first }
        val resizes = mutableListOf<Pair<Int, Int>>()
        val access = MutableStateFlow(TerminalAccess())
        var connected = true
        private var position = 0L
        private val shown = MutableStateFlow(base.workspace.value)
        override val workspace: StateFlow<WorkspaceSnapshot> get() = shown

        /** Two machines; the first has threads in two folders. */
        fun showWorkspace() {
            fun machine(id: String, name: String, online: Boolean) = HostConnectionSummary(
                id = id, name = name, routeKind = ConnectionRouteKind.PEN_RELAY, endpointSummary = "", isActive = online, isOnline = online,
            )
            fun thread(id: String, folder: String, usedAt: Long) = ThreadSummary(
                id = "env-1::$id", title = id, projectName = "", environmentName = "Studio", updatedRelativeLabel = "",
                environmentId = "env-1", workspaceRoot = folder, updatedEpochMs = usedAt,
            )
            shown.value = shown.value.copy(
                hosts = listOf(machine("env-1", "Studio", true), machine("env-2", "Mini", false)),
                threads = listOf(thread("thr-1", "/home/jun/repo", 2L), thread("thr-2", "/home/jun/other", 1L), thread("bot", "~", 3L)),
            )
        }

        fun outputFrame(data: String, advance: Boolean = true): JSONObject {
            if (advance) position += data.toByteArray().size
            return frame("terminal_output").put("data", data).put("cursor", JSONObject().put("epoch", 7L).put("position", position))
        }

        fun output(data: String) = frames.handleTerminalOutput("env-1", outputFrame(data))

        fun exit(reason: String) = frames.handleTerminalExited("env-1", frame("terminal_exited").put("reason", reason))

        fun frame(type: String): JSONObject = JSONObject().put("type", type).put("subId", "sub-1").put("terminalId", "t1")

        private fun answer(method: String, params: JSONObject): CoreValueResult<String> {
            requests += method to params
            fun terminal(id: String, cwd: String) = JSONObject().put("terminalId", id).put("threadId", params.optString("threadId"))
                .put("cwd", cwd).put("title", "Shell").put("cols", 80).put("rows", 24).put("live", true)
            return CoreValueResult.Success(
                when (method) {
                    "terminal_list" -> {
                        val open = if (params.optString("threadId") == "thr-1") listOf(terminal("t1", "/home/jun/repo")) else emptyList()
                        JSONObject().put("terminals", JSONArray(open))
                    }
                    "terminal_open" -> JSONObject().put("terminal", terminal(params.getString("terminalId"), params.getString("cwd")))
                    "start_thread" -> JSONObject().put("threadId", "thr-new")
                    else -> JSONObject()
                }.toString(),
            )
        }

        private fun send(frame: JSONObject): Boolean {
            if (!connected) return false
            when (frame.getString("type")) {
                "terminal_input" -> inputs += frame.getString("data")
                "terminal_resize" -> resizes += frame.getInt("cols") to frame.getInt("rows")
            }
            return true
        }

        private val surfaces = LiveGoatCoreClientDevSurfaces(
            performRpc = { _, method, params, _ -> answer(method, params) },
            subscribeTopic = { _, _, _, _ -> connected },
            sendFireAndForget = { _, frame -> send(frame) },
            terminalState = frames,
            subscribeTopicWithId = { _, _, _, _ -> if (connected) "surface-sub" else null },
            unsubscribeTopic = { _, _ -> },
        )

        override fun threadKey(environmentId: String, threadId: String) =
            HostScopedThreadId.format(environmentId, HostScopedThreadId.parse(threadId).threadId)
        override suspend fun loadTerminalSnapshot(threadId: String?) = surfaces.loadTerminalSnapshot(threadId)
        override suspend fun selectTerminalSession(sessionId: String) = surfaces.selectTerminalSession(sessionId)
        override suspend fun sendTerminalInput(sessionId: String, input: String) = surfaces.sendTerminalInput(sessionId, input)
        override suspend fun reconnectTerminalSession(sessionId: String) = surfaces.reconnectTerminalSession(sessionId)
        override fun observeTerminalSession(sessionId: String) = frames.observeSession(sessionId)
        override suspend fun resizeTerminalSession(sessionId: String, cols: Int, rows: Int, threadId: String?) =
            surfaces.resizeTerminalSession(sessionId, cols, rows, threadId)
        override suspend fun performLiveViewRpc(environmentId: String?, method: String, params: JSONObject, clientRequestId: String?) =
            answer(method, params)
        override fun subscribeLiveViewTopicWithId(scopeId: String, environmentId: String?, topic: String, params: JSONObject?) =
            if (connected) "sub-1" else null
        override fun unsubscribeLiveViewTopic(environmentId: String?, subId: String) = Unit
        override fun terminalRawOutput(sessionId: String) = frames.rawOutput(sessionId)
        override fun terminalAccess(environmentId: String?) = access
    }

    private fun routed(raw: String) = RustNormalizedHostFrame(
        kindName = "", domainName = "", wireType = JSONObject(raw).getString("type"), subId = null, reqId = null, machineNodeId = null,
        machineName = null, threadId = null, itemId = null, botId = null, boardId = null, terminalId = null, cwd = null, sequence = null,
        epoch = null, ok = null, count = null, errorCode = null, errorMessage = null, hasReplayGap = false, requiresResync = false, rawJson = raw,
    )

    private fun render(dark: Boolean = true, content: @Composable () -> Unit): ComponentActivity {
        val activity = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        cleanups.addLast { activity.pause().stop().destroy() }
        activity.get().setContent { GoatNativeTheme(darkTheme = dark) { content() } }
        idle()
        return activity.get()
    }

    private fun capture(activity: ComponentActivity, name: String) {
        nodes(activity)
        val root = activity.findViewById<View>(android.R.id.content)
        val bitmap = Bitmap.createBitmap(root.width, root.height, Bitmap.Config.ARGB_8888)
        root.draw(Canvas(bitmap))
        val file = File("build/outputs/beta22-terminal/$name.png").apply { parentFile!!.mkdirs() }
        file.outputStream().use { bitmap.compress(Bitmap.CompressFormat.PNG, 100, it) }
        val colors = (0 until bitmap.height step 7).flatMapTo(mutableSetOf()) { y -> (0 until bitmap.width step 7).map { bitmap.getPixel(it, y) } }
        assertTrue("$name is blank", colors.size > 5)
    }

    private fun terminal(activity: ComponentActivity) = views(activity).filterIsInstance<GoatTerminalCoreView>().single()

    /** The grid the host was given. The resize waits for the layout and its debounce, so this polls (up to 10 s). */
    private fun settledGrid(host: FakeHost): Pair<Int, Int> {
        val deadline = System.nanoTime() + 10_000_000_000L
        while (host.resizes.isEmpty() && System.nanoTime() < deadline) {
            idle(200)
            Thread.sleep(5)
        }
        idle(500)
        return host.resizes.lastOrNull() ?: throw AssertionError("the host never got a grid")
    }

    private fun viewsUnder(view: View): List<View> =
        listOf(view) + if (view is ViewGroup) (0 until view.childCount).flatMap { viewsUnder(view.getChildAt(it)) } else emptyList()

    private fun views(activity: ComponentActivity): List<View> = viewsUnder(activity.findViewById(android.R.id.content))

    private fun nodesIn(views: List<View>): List<SemanticsNode> {
        fun walk(node: SemanticsNode): List<SemanticsNode> = listOf(node) + node.children.flatMap(::walk)
        return views.filterIsInstance<RootForTest>().flatMap { root ->
            repeat(3) {
                root.measureAndLayoutForTest()
                idle(50)
            }
            walk(root.semanticsOwner.unmergedRootSemanticsNode)
        }
    }

    private fun nodes(activity: ComponentActivity): List<SemanticsNode> = nodesIn(views(activity))

    /** Menus and sheets draw in windows of their own. */
    private fun popupNodes(): List<SemanticsNode> = nodesIn(windowRoots().flatMap(::viewsUnder))

    private fun windowRoots(): List<View> {
        val global = ReflectionHelpers.callStaticMethod<Any>(Class.forName("android.view.WindowManagerGlobal"), "getInstance")
        return ReflectionHelpers.getField<List<View>>(global, "mViews").toList()
    }

    private fun SemanticsNode.label(): String {
        fun own(node: SemanticsNode): List<String> = node.config.getOrNull(SemanticsProperties.ContentDescription).orEmpty() +
            node.config.getOrNull(SemanticsProperties.Text).orEmpty().map { it.text }
        fun all(node: SemanticsNode): List<String> = own(node) + node.children.flatMap(::all)
        return all(this).joinToString(" ")
    }

    private fun texts(activity: ComponentActivity): List<String> =
        nodes(activity).flatMap { it.config.getOrNull(SemanticsProperties.Text).orEmpty() }.map { it.text }

    /** Taps the smallest control whose label contains [label]. */
    private fun click(activity: ComponentActivity, label: String) {
        val found = nodes(activity).filter { it.config.getOrNull(SemanticsActions.OnClick) != null && label in it.label() }
        val node = found.minByOrNull { it.label().length } ?: throw AssertionError("no '$label' among " + texts(activity))
        node.config[SemanticsActions.OnClick].action?.invoke()
        idle()
    }

    private fun idle(ms: Long = 250) = shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(ms))
}
