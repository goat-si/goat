package si.goat.mobile.features.terminal

import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.features.devtools.TerminalMetadata
import si.goat.mobile.features.devtools.TerminalSessionItem
import si.goat.mobile.features.devtools.TerminalStatus
import si.goat.mobile.features.devtools.terminal.TerminalAnsiColor
import si.goat.mobile.features.devtools.terminal.TerminalAnsiParser
import si.goat.mobile.features.devtools.terminal.TerminalQuickKey
import si.goat.mobile.features.devtools.terminal.TerminalStyledSpan
import si.goat.mobile.features.devtools.terminal.TerminalViewModel

@OptIn(ExperimentalCoroutinesApi::class)
class TerminalViewModelTest {

    @Test
    fun ansiParserExtractsColoredSpansWithoutLeakingEscapeSequences() {
        val spans = TerminalAnsiParser.parse("\u001B[32mPASS\u001B[0m \u001B[1;36m56 tests\u001B[0m")
        assertEquals(3, spans.size)
        assertEquals(TerminalStyledSpan("PASS", TerminalAnsiColor.GREEN, isBold = false), spans[0])
        assertEquals(TerminalStyledSpan(" ", TerminalAnsiColor.STANDARD, isBold = false), spans[1])
        assertEquals(TerminalStyledSpan("56 tests", TerminalAnsiColor.CYAN, isBold = true), spans[2])
        assertFalse(spans.joinToString("") { it.text }.contains("\u001B"))

        val complex = "\u001B]0;goat-shell\u0007\u001B[200~hello\u001B[201~\u001B(B\u001B]2;title\u001B\\ world\u001B"
        val cleaned = TerminalAnsiParser.parse(complex).joinToString("") { it.text }
        assertEquals("hello world", cleaned)
        assertFalse(cleaned.contains("\u001B"))
    }

    @Test
    fun sessionTabsCommandInputQuickKeysReconnectClearKillAndScrollbackCap() =
        runTest(UnconfinedTestDispatcher()) {
            val client = PreviewGoatCoreClient()
            val vm = TerminalViewModel(threadId = "thread-m3b", coreClient = client, scope = backgroundScope)

            vm.load()
            assertEquals(2, vm.uiState.value.sessions.size)
            assertEquals("term-build-1", vm.uiState.value.activeSession?.sessionId)
            assertFalse(vm.uiState.value.showsDisconnectedBanner)

            vm.updateCommandInput("pwd")
            vm.submitCommand()
            assertEquals("", vm.uiState.value.commandInput)
            assertTrue(vm.uiState.value.activeSession?.outputLines?.any { it.text == "/Users/jun/Developer/goat" } == true)

            vm.sendQuickKey(TerminalQuickKey.CTRL_C)
            assertEquals("^C", vm.uiState.value.activeSession?.outputLines?.lastOrNull()?.text)

            vm.sendQuickKey(TerminalQuickKey.TAB)
            assertTrue(vm.uiState.value.activeSession?.outputLines?.lastOrNull()?.text?.contains("tab-complete") == true)

            client.devSurfaceStore.terminalSessions.add(
                TerminalSessionItem(
                    sessionId = "term-capped",
                    environmentId = "mac-studio",
                    threadId = "thread-m3b",
                    cwd = "/tmp",
                    status = TerminalStatus.RUNNING,
                    metadata = TerminalMetadata(title = "capped", scrollbackLines = 0, scrollbackLimit = 3),
                ),
            )
            client.devSurfaceStore.activeTerminalSessionId = "term-capped"
            vm.load()
            for (idx in 1..5) {
                vm.updateCommandInput("echo $idx")
                vm.submitCommand()
            }
            assertEquals(3, vm.uiState.value.activeSession?.outputLines?.size)

            vm.selectSession("term-relay-2")
            assertTrue(vm.uiState.value.showsDisconnectedBanner)
            vm.reconnectActiveSession()
            assertFalse(vm.uiState.value.showsDisconnectedBanner)
            assertEquals(TerminalStatus.RUNNING, vm.uiState.value.activeSession?.status)
            assertEquals(3L, vm.uiState.value.activeSession?.reconnectGeneration)

            vm.clearScrollback()
            assertEquals(0, vm.uiState.value.activeSession?.outputLines?.size)

            vm.requestKillActiveSession()
            assertEquals("term-relay-2", vm.uiState.value.pendingKillSessionId)
            vm.cancelKillSession()
            assertNull(vm.uiState.value.pendingKillSessionId)
            assertEquals(3, vm.uiState.value.sessions.size)

            vm.requestKillActiveSession()
            vm.confirmKillSession()
            assertEquals(2, vm.uiState.value.sessions.size)
            assertFalse(vm.uiState.value.sessions.any { it.sessionId == "term-relay-2" })

            vm.createSession(cwd = "/Users/jun/Developer/goat", title = "zsh · fresh")
            assertEquals(3, vm.uiState.value.sessions.size)
            assertEquals("zsh · fresh", vm.uiState.value.activeSession?.metadata?.title)
        }
}
