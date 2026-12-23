package si.goat.mobile.features.threads.list

import android.content.Context
import androidx.compose.runtime.CompositionLocalProvider
import androidx.test.core.app.ApplicationProvider
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.flowOf
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.Beta22TestScreen
import si.goat.mobile.R
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.transport.FleetMachine
import si.goat.mobile.core.transport.FleetStatus
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.devtools.TerminalSnapshot
import si.goat.mobile.features.devtools.TerminalStatus
import si.goat.mobile.features.devtools.terminal.TerminalAccess
import si.goat.mobile.features.devtools.terminal.TerminalEmulationClient
import si.goat.mobile.features.devtools.terminal.TerminalRawOutput
import si.goat.mobile.features.threads.ThreadsTerminalClient
import si.goat.mobile.features.threads.ThreadsTerminalSummary
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.preview.PreviewGoatCoreClient

/** Beta .26, 2.4-2.6: closing terminals from the list on the Threads tab. */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], application = android.app.Application::class)
class ThreadsTerminalCloseTest {
    private val context: Context get() = ApplicationProvider.getApplicationContext()

    private fun row(computer: String, id: String = "t1", status: TerminalStatus = TerminalStatus.RUNNING, needsYou: Boolean = false) =
        ThreadsTerminalSummary(id, computer, "thr-$computer", "zsh", "/work", status, needsYou = needsYou, hasRunningSubprocess = status == TerminalStatus.RUNNING)

    /** Answers a close when the test says so. */
    private class Host(rows: List<ThreadsTerminalSummary>, private val readOnly: Set<String> = emptySet()) :
        GoatCoreClient by PreviewGoatCoreClient(), ThreadsTerminalClient, TerminalEmulationClient {
        override val threadsTerminals = MutableStateFlow(rows)
        val asked = mutableListOf<Triple<String, String, String>>()
        var answer: CompletableDeferred<CoreValueResult<TerminalSnapshot>> = CompletableDeferred(OK)
        override suspend fun loadThreadsTerminals() = CoreValueResult.Success(threadsTerminals.value)
        override suspend fun closeTerminal(environmentId: String, threadId: String, terminalId: String): CoreValueResult<TerminalSnapshot> {
            asked += Triple(environmentId, threadId, terminalId)
            val result = answer.await()
            if (result is CoreValueResult.Success) threadsTerminals.update { all -> all.filterNot { it.environmentId == environmentId && it.sessionId == terminalId } }
            return result
        }
        override fun terminalRawOutput(sessionId: String) = TerminalRawOutput()
        override fun terminalAccess(environmentId: String?) = flowOf(TerminalAccess(canOperate = environmentId !in readOnly))
    }

    private fun closing(host: Host, body: (ThreadsTerminalCloser) -> Unit) = runTest(UnconfinedTestDispatcher()) {
        body(ThreadsTerminalCloser(host, backgroundScope, { host.threadsTerminals.value }, {}))
    }

    @Test
    fun everythingThatMayStillRunAsksFirst() {
        val asks = listOf(TerminalStatus.RUNNING, TerminalStatus.STARTING, TerminalStatus.RECONNECTING)
        for (status in asks) closing(Host(listOf(row("a", status = status)))) { closer ->
            closer.request(row("a").key, "work")
            assertEquals("$status", TerminalCloseQuestion.Running(row("a").key, "work"), closer.state.value.question)
        }
        assertTrue("one that waits for the person", row("a", status = TerminalStatus.EXITED, needsYou = true).asksBeforeClose)
        for (status in listOf(TerminalStatus.EXITED, TerminalStatus.ERROR)) {
            val host = Host(listOf(row("a", status = status)))
            closing(host) { closer ->
                closer.request(row("a").key, "work")
                assertNull("$status", closer.state.value.question)
                assertEquals(listOf(Triple("a", "thr-a", "t1")), host.asked)
            }
        }
    }

    @Test
    fun aConfirmedCloseNamesTheRowsOwnComputerThreadAndNumber() {
        val host = Host(listOf(row("a"), row("b")))
        closing(host) { closer ->
            closer.request(row("b").key, "work")
            assertTrue(host.asked.isEmpty())
            closer.confirm()
            assertEquals(listOf(Triple("b", "thr-b", "t1")), host.asked)
            assertEquals(listOf("a"), host.threadsTerminals.value.map { it.environmentId })
        }
    }

    @Test
    fun theRowAndTheCountGoAtOnceAndReturnWhenTheHostRefuses() = runTest(UnconfinedTestDispatcher()) {
        val host = Host(listOf(row(HOST_A), row(HOST_B)))
        host.answer = CompletableDeferred()
        val vm = ThreadsViewModel(coreClient = host, scope = backgroundScope)
        assertEquals(2, vm.uiState.value.runningTerminalsCount)
        vm.terminalCloser.request(row(HOST_B).key, "work")
        vm.terminalCloser.confirm()
        assertEquals("the host has not answered yet", 1, vm.uiState.value.runningTerminalsCount)
        host.answer.complete(CoreValueResult.Failure("Busy."))
        assertEquals(2, vm.uiState.value.runningTerminalsCount)
        assertEquals(TerminalCloseNotice.Failed(row(HOST_B).key, "work", "Busy."), vm.terminalCloser.state.value.notice)
        host.answer = CompletableDeferred(OK)
        vm.terminalCloser.retry()
        vm.terminalCloser.confirm()
        assertEquals(1, vm.uiState.value.runningTerminalsCount)
        assertNull(vm.terminalCloser.state.value.notice)
    }

    @Test
    fun aPhoneThatMayOnlyLookGetsTheReasonAndNothingIsSent() {
        val host = Host(listOf(row("a", status = TerminalStatus.EXITED)), readOnly = setOf("a"))
        closing(host) { closer ->
            closer.request(row("a").key, "work")
            closer.dismissNotice()
            closer.requestExited(host.threadsTerminals.value)
            assertEquals(TerminalCloseNotice.NotAllowed("a"), closer.state.value.notice)
            assertNull(closer.state.value.question)
            assertTrue(host.asked.isEmpty())
        }
    }

    @Test
    fun closeAllTakesOnlyWhatHasEndedAndIsStillOverWhenConfirmed() {
        val host = Host(
            listOf(
                row("a", "t1", TerminalStatus.EXITED), row("a", "t2"), row("a", "t3", TerminalStatus.ERROR),
                row("b", "t1", TerminalStatus.EXITED), row("c", "t1", TerminalStatus.EXITED),
            ),
            readOnly = setOf("c"),
        )
        closing(host) { closer ->
            closer.requestExited(host.threadsTerminals.value)
            val question = closer.state.value.question as TerminalCloseQuestion.Exited
            assertEquals(2, question.keys.size)
            assertEquals(listOf("a", "b"), question.environmentIds)
            // Somebody starts b's shell again while the question is open.
            host.threadsTerminals.update { all -> all.map { if (it.environmentId == "b") it.copy(status = TerminalStatus.RUNNING) else it } }
            closer.confirm()
            assertEquals(listOf(Triple("a", "thr-a", "t1")), host.asked)
        }
    }

    // ---- What the list shows ----

    private fun list(rows: List<ThreadsTerminalSummary>, readOnly: Set<String> = emptySet(), body: (Beta22TestScreen, MutableList<String>) -> Unit) {
        val taps = mutableListOf<String>()
        val screen = Beta22TestScreen {
            GoatNativeTheme {
                ThreadsTerminalsView(
                    terminals = rows,
                    connectedMachines = rows.map { it.environmentId }.distinct().map { FleetMachine(it, it, FleetStatus.ONLINE) },
                    threadTitles = rows.associate { it.threadId to "Title ${it.sessionId}" },
                    onNewTerminal = {},
                    onOpenTerminal = { taps += "open ${it.sessionId}" },
                    close = TerminalCloseActions(readOnly, null, { r, name -> taps += "close ${r.sessionId} $name" }, { taps += "close exited" }, {}, {}),
                )
            }
        }
        try {
            screen.settle()
            body(screen, taps)
        } finally {
            screen.close()
        }
    }

    @Test
    fun aRowHasACloseButtonOfFingerSizeAndALongPressMenu() = list(listOf(row("a"))) { screen, taps ->
        val button = "threads-terminal-close-a-t1"
        assertEquals(48f to 48f, screen.sizesOf(button).single())
        screen.clickTag(button)
        screen.clickTag("threads-terminal-t1")
        assertEquals(listOf("close t1 Title t1", "open t1"), taps)
        screen.longClickTag("threads-terminal-t1")
        assertEquals("the menu only offers it", 2, taps.size)
        screen.click(context.getString(R.string.action_close))
        assertEquals("close t1 Title t1", taps.last())
    }

    @Test
    fun closeAllShowsHowManyEndedAndOnlyWhenSomeDid() {
        val label = { n: Int -> context.getString(R.string.b26_terminal_close_exited, n) }
        list(listOf(row("a", "t1", TerminalStatus.EXITED), row("a", "t2", TerminalStatus.EXITED), row("a", "t3"))) { screen, taps ->
            assertTrue(screen.has(label(2)))
            screen.click(label(2))
            assertEquals(listOf("close exited"), taps)
        }
        list(listOf(row("a"))) { screen, _ -> assertFalse(screen.hasTag("threads-terminals-close-exited")) }
    }

    @Test
    fun theTerminalChipStaysWithoutANumberWhenNothingRuns() {
        for ((running, expected) in listOf(0 to null, 2 to "2")) {
            val navigator = GoatNavigator(GoatNavigationState(), GoatDestinationRegistry())
            val screen = Beta22TestScreen {
                GoatNativeTheme {
                    CompositionLocalProvider(LocalGoatNavigator provides navigator) {
                        ThreadsFilterRow(ThreadsUiState(runningTerminalsCount = running), {}, {}, null, {}, {}, {})
                    }
                }
            }
            try {
                screen.settle()
                val word = context.getString(R.string.threads_terminals)
                assertTrue("${screen.texts()}", listOfNotNull(word, expected).joinToString(" ") in screen.texts())
            } finally {
                screen.close()
            }
        }
    }

    private companion object {
        const val HOST_A = "host-mac-lan"
        const val HOST_B = "host-cc03-ts"
        val OK = CoreValueResult.Success(TerminalSnapshot(1L, null, sessions = emptyList()))
    }
}
