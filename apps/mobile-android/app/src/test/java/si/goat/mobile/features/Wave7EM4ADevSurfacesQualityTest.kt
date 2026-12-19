package si.goat.mobile.features

import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.luminance
import androidx.lifecycle.ViewModel
import androidx.lifecycle.ViewModelProvider
import androidx.lifecycle.ViewModelStore
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNotSame
import org.junit.Assert.assertNull
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Assert.fail
import org.junit.Test
import si.goat.mobile.core.CoreValueResult
import si.goat.mobile.core.DiffFileDetail
import si.goat.mobile.core.DiffFileStatus
import si.goat.mobile.core.DiffFileSummaryItem
import si.goat.mobile.core.DiffHunkItem
import si.goat.mobile.core.DiffLineItem
import si.goat.mobile.core.DiffLineKind
import si.goat.mobile.core.DiffScope
import si.goat.mobile.core.FileEntryKind
import si.goat.mobile.core.FileLineItem
import si.goat.mobile.core.FileLineSliceItem
import si.goat.mobile.core.FilePreviewMetaItem
import si.goat.mobile.core.FilePreviewResult
import si.goat.mobile.core.FileSearchMatchItem
import si.goat.mobile.core.FileTreeEntryItem
import si.goat.mobile.core.FilesSnapshot
import si.goat.mobile.core.GoatCoreClient
import si.goat.mobile.core.PrActionKind
import si.goat.mobile.core.PrCheckConclusion
import si.goat.mobile.core.PrCheckRollupItem
import si.goat.mobile.core.PrCheckRollupState
import si.goat.mobile.core.PrCheckStatus
import si.goat.mobile.core.PrDetailItem
import si.goat.mobile.core.PrMergeMethod
import si.goat.mobile.core.PrMergeableState
import si.goat.mobile.core.PrState
import si.goat.mobile.core.PreviewGoatCoreClient
import si.goat.mobile.core.TerminalSessionItem
import si.goat.mobile.core.TerminalStatus
import si.goat.mobile.features.diffviewer.DiffViewerDestinationStoreHolder
import si.goat.mobile.features.diffviewer.DiffViewerViewModel
import si.goat.mobile.features.diffviewer.DiffVirtualItem
import si.goat.mobile.features.diffviewer.MAX_DIFF_LINE_DISPLAY_COLUMNS
import si.goat.mobile.features.diffviewer.MAX_DIFF_ROW_WIDTH_DP
import si.goat.mobile.features.diffviewer.buildDiffVirtualItems
import si.goat.mobile.features.diffviewer.chunkNormalizedDiffText
import si.goat.mobile.features.diffviewer.computeDiffHunkRowWidthDp
import si.goat.mobile.features.diffviewer.estimateDiffLineColumns
import si.goat.mobile.features.diffviewer.normalizeDiffLineText
import si.goat.mobile.features.diffviewer.selectDiffMeasurementCandidates
import si.goat.mobile.features.filesbrowser.FilePreviewLoadState
import si.goat.mobile.features.filesbrowser.FilesBrowserDestinationStoreHolder
import si.goat.mobile.features.filesbrowser.FilesBrowserLoadState
import si.goat.mobile.features.filesbrowser.FilesBrowserViewModel
import si.goat.mobile.features.pullrequests.PrFeedbackTone
import si.goat.mobile.features.pullrequests.PullRequestsDestinationStoreHolder
import si.goat.mobile.features.pullrequests.PullRequestsViewModel
import si.goat.mobile.features.pullrequests.humanizeCheckLabel
import si.goat.mobile.features.pullrequests.humanizeMergeableLabel
import si.goat.mobile.features.pullrequests.humanizeRollupSummary
import si.goat.mobile.features.terminal.TerminalAnsiColor
import si.goat.mobile.features.terminal.TerminalAnsiParser
import si.goat.mobile.features.terminal.TerminalControlSequence
import si.goat.mobile.features.terminal.TerminalDestinationStoreHolder
import si.goat.mobile.features.terminal.TerminalPalette
import si.goat.mobile.features.terminal.TerminalQuickKey
import si.goat.mobile.features.terminal.TerminalViewModel
import si.goat.mobile.features.terminal.terminalSessionStatusDotColor
import si.goat.mobile.ui.theme.GoatTokens
import java.io.File
import java.io.IOException
import kotlin.math.max
import kotlin.math.min

/**
 * Wave 7E M4-A Developer Surfaces Quality & Audit-N3 regression suite covering every P0, P1, and
 * C-Gate finding across DiffViewer, FilesBrowser, Terminal, and PullRequests.
 */
@OptIn(ExperimentalCoroutinesApi::class)
class Wave7EM4ADevSurfacesQualityTest {

    // -------------------------------------------------------------------------
    // P0-3 + P1-5 + P2-1 + P2-2: ANSI SGR, Unicode overwrite, CSI 2K, controls
    // -------------------------------------------------------------------------

    @Test
    fun ansiParserConsumes256ColorAndTruecolorWithoutLeakingParamCodesAsSgr() {
        val spans256 = TerminalAnsiParser.parse("\u001B[38;5;31mindexed\u001B[48;5;236m bg\u001B[0m plain")
        assertEquals("indexed bg plain", spans256.joinToString("") { it.text })
        assertEquals(TerminalAnsiColor.STANDARD, spans256[0].color)
        assertNotNull("expected 256-color foreground RGB", spans256[0].foregroundRgb)
        assertNull(spans256[0].backgroundRgb)
        assertNotNull("expected 256-color background RGB", spans256[1].backgroundRgb)
        assertNull("reset 0 must clear extended fg", spans256[2].foregroundRgb)
        assertNull("reset 0 must clear extended bg", spans256[2].backgroundRgb)

        val spansTrue = TerminalAnsiParser.parse("\u001B[38;2;0;1;32;48;2;10;20;30mrgb\u001B[39;49m end")
        assertEquals("rgb end", spansTrue.joinToString("") { it.text })
        assertFalse("38;2;0;1;32 must not set bold from g=1", spansTrue[0].isBold)
        assertEquals(TerminalAnsiColor.STANDARD, spansTrue[0].color)
        assertEquals(0x000120, spansTrue[0].foregroundRgb)
        assertEquals(0x0A141E, spansTrue[0].backgroundRgb)
        assertNull("39 must clear fgRgb", spansTrue[1].foregroundRgb)
        assertNull("49 must clear bgRgb", spansTrue[1].backgroundRgb)

        val colonSpans = TerminalAnsiParser.parse("\u001B[38:2::255:128:64mcolon\u001B[0m")
        assertEquals("colon", colonSpans.joinToString("") { it.text })
        assertEquals(0xFF8040, colonSpans[0].foregroundRgb)
    }

    @Test
    fun ansiParserHandlesBoldOff22AndStandard30_37_97Colors() {
        val spans = TerminalAnsiParser.parse(
            "\u001B[1;32mBOLD_GREEN\u001B[22m_PLAIN_GREEN\u001B[30m_BLK\u001B[37m_WHT\u001B[97m_BRWHT\u001B[0m",
        )
        assertEquals(5, spans.size)
        assertEquals("BOLD_GREEN", spans[0].text)
        assertTrue(spans[0].isBold)
        assertEquals(TerminalAnsiColor.GREEN, spans[0].color)

        assertEquals("_PLAIN_GREEN", spans[1].text)
        assertFalse("SGR 22 must disable bold", spans[1].isBold)
        assertEquals("SGR 22 must preserve active foreground color", TerminalAnsiColor.GREEN, spans[1].color)

        assertEquals("_BLK", spans[2].text)
        assertEquals(TerminalAnsiColor.BLACK, spans[2].color)

        assertEquals("_WHT", spans[3].text)
        assertEquals(TerminalAnsiColor.WHITE, spans[3].color)

        assertEquals("_BRWHT", spans[4].text)
        assertEquals(TerminalAnsiColor.BRIGHT_WHITE, spans[4].color)
    }

    @Test
    fun ansiParserHandlesCarriageReturnOverwritesUnicodeWidthCsi2KAndControlFiltering() {
        val progress = TerminalAnsiParser.parse("Downloading  10%\rDownloading 100%")
        assertEquals("Downloading 100%", progress.joinToString("") { it.text })

        val erased = TerminalAnsiParser.parse("\u001B[33mCompiling crates...\u001B[0m\r\u001B[K\u001B[32mDone\u001B[0m")
        assertEquals("Done", erased.joinToString("") { it.text })
        assertEquals(TerminalAnsiColor.GREEN, erased.single().color)

        assertEquals("hello", TerminalAnsiParser.parse("hello\r").joinToString("") { it.text })
        assertEquals("a\nb", TerminalAnsiParser.parse("a\r\nb").joinToString("") { it.text })
        assertEquals("XYcde", TerminalAnsiParser.parse("abcde\rXY").joinToString("") { it.text })

        // P1-5: Surrogate-pair emoji & double-width Hangul overwrites must never produce unpaired surrogates.
        val emojiOverwrite = TerminalAnsiParser.parse("😀x\rY").joinToString("") { it.text }
        assertEquals("Y x", emojiOverwrite)
        assertTrue(emojiOverwrite.none { Character.isSurrogate(it) })

        val hangulOverwrite = TerminalAnsiParser.parse("안녕\rAB").joinToString("") { it.text }
        assertEquals("AB녕", hangulOverwrite)

        // P2-1: CSI 2K erases the entire line while preserving cursor column.
        assertEquals("   X", TerminalAnsiParser.parse("abc\u001B[2KX").joinToString("") { it.text })

        // P2-2: Unsupported bare control bytes (e.g. BEL U+0007) are filtered out in parse and stripAnsi.
        assertEquals("xy", TerminalAnsiParser.parse("x\u0007y").joinToString("") { it.text })
        assertEquals("xy", TerminalAnsiParser.stripAnsi("x\u0007y"))

        // R2 P2-1: Compound ZWJ emoji & skin-tone modifier clusters overwrite atomically without fragmenting.
        assertEquals("ABx", TerminalAnsiParser.parse("👩\u200D💻x\rAB").joinToString("") { it.text })
        assertEquals("XYz", TerminalAnsiParser.parse("👍🏽z\rXY").joinToString("") { it.text })
    }

    // -------------------------------------------------------------------------
    // P0-1 & P0-2: TerminalPalette dark divider & WCAG >= 3:1 tab dot contrast
    // -------------------------------------------------------------------------

    @Test
    fun terminalDividerIsDarkSurfaceTokenAndTabDotsObeyPhil02AndWcagContrast() {
        assertEquals(Color(0xFF2F2F2F), TerminalPalette.Divider)

        val themes = listOf(GoatTokens.LightColors, GoatTokens.DarkColors)
        for (colors in themes) {
            for (selected in listOf(false, true)) {
                assertNull(
                    "RUNNING tab dot must be omitted (PHIL-02)",
                    terminalSessionStatusDotColor(TerminalStatus.RUNNING, selected, colors),
                )
                assertNull(
                    "STARTING tab dot must be omitted (PHIL-02)",
                    terminalSessionStatusDotColor(TerminalStatus.STARTING, selected, colors),
                )

                val tabBg = if (selected) colors.primary else colors.groupedCard
                val abnormalStatuses = listOf(
                    TerminalStatus.RECONNECTING,
                    TerminalStatus.ERROR,
                    TerminalStatus.CLOSED,
                    TerminalStatus.EXITED,
                )
                for (status in abnormalStatuses) {
                    val dot = terminalSessionStatusDotColor(status, selected, colors)
                    assertNotNull("Abnormal status $status must render a dot", dot)
                    val ratio = contrastRatio(dot!!, tabBg)
                    assertTrue(
                        "Expected >= 3.0:1 for $status (selected=$selected, dark=${colors.isDark}), got $ratio",
                        ratio >= 3.0,
                    )
                }
            }
        }
    }

    // -------------------------------------------------------------------------
    // P0-4, C-Gate P0-1, P1-1, P1-2, P1-3: Terminal queue, retry, draft, clear
    // -------------------------------------------------------------------------

    @Test
    fun terminalAllowsEmptyEnterAndSerializesRapidQuickKeysInFifoOrder() = runTest(UnconfinedTestDispatcher()) {
        val sentPayloads = mutableListOf<String>()
        val gates = mutableListOf<CompletableDeferred<Unit>>()
        val baseClient = PreviewGoatCoreClient()
        val gatingClient = object : GoatCoreClient by baseClient {
            override suspend fun sendTerminalInput(
                sessionId: String,
                input: String,
            ): CoreValueResult<TerminalSessionItem> {
                sentPayloads.add(input)
                val gate = CompletableDeferred<Unit>()
                gates.add(gate)
                gate.await()
                return baseClient.sendTerminalInput(sessionId, input)
            }
        }

        val vm = TerminalViewModel(threadId = "thread-m3b", coreClient = gatingClient, scope = backgroundScope)
        vm.load()

        assertEquals("", vm.uiState.value.commandInput)
        vm.submitCommand()
        vm.sendQuickKey(TerminalQuickKey.ARROW_UP)
        vm.sendQuickKey(TerminalQuickKey.ARROW_UP)
        vm.sendQuickKey(TerminalQuickKey.TAB)
        vm.sendQuickKey(TerminalQuickKey.CTRL_C)

        assertEquals(listOf("\r"), sentPayloads)
        assertTrue(vm.uiState.value.isSendingInput)

        gates[0].complete(Unit)
        assertEquals(listOf("\r", "\u001B[A"), sentPayloads)
        gates[1].complete(Unit)
        assertEquals(listOf("\r", "\u001B[A", "\u001B[A"), sentPayloads)
        gates[2].complete(Unit)
        assertEquals(listOf("\r", "\u001B[A", "\u001B[A", "\t"), sentPayloads)
        gates[3].complete(Unit)
        assertEquals(listOf("\r", "\u001B[A", "\u001B[A", "\t", "\u0003"), sentPayloads)
        gates[4].complete(Unit)
        assertFalse(vm.uiState.value.isSendingInput)
    }

    @Test
    fun terminalPreservesQueuedInputsAfterFailureAndSupportsRetryAndDiscard() = runTest(UnconfinedTestDispatcher()) {
        var shouldFail = true
        val delivered = mutableListOf<String>()
        val firstGate = CompletableDeferred<Unit>()
        val baseClient = PreviewGoatCoreClient()
        val flakyClient = object : GoatCoreClient by baseClient {
            override suspend fun sendTerminalInput(
                sessionId: String,
                input: String,
            ): CoreValueResult<TerminalSessionItem> {
                if (shouldFail && input == "\t") {
                    firstGate.await()
                    return CoreValueResult.Failure("Temporary relay blip")
                }
                delivered.add(input)
                return baseClient.sendTerminalInput(sessionId, input)
            }
        }

        val vm = TerminalViewModel(threadId = "thread-m3b", coreClient = flakyClient, scope = backgroundScope)
        vm.load()

        // Reproduce C-Gate P0-1: Tab -> pwd -> Ctrl+C where Tab fails while others are queued.
        vm.sendQuickKey(TerminalQuickKey.TAB)
        vm.updateCommandInput("pwd")
        vm.submitCommand()
        vm.sendQuickKey(TerminalQuickKey.CTRL_C)

        firstGate.complete(Unit)
        assertFalse(vm.uiState.value.isSendingInput)
        assertEquals("All 3 queued items must be preserved on failure", 3, vm.uiState.value.activeFailedQueuedCount)
        assertEquals("Temporary relay blip", vm.uiState.value.activeFailedQueueError)
        assertTrue(delivered.isEmpty())

        // Retry after recovery delivers all 3 in exact FIFO order without loss.
        shouldFail = false
        vm.retryFailedInputs()
        assertEquals(0, vm.uiState.value.activeFailedQueuedCount)
        assertEquals(listOf("\t", "pwd", "\u0003"), delivered)
        assertFalse(vm.uiState.value.isSendingInput)
    }

    @Test
    fun terminalInFlightCancellationDoesNotStrandIsSendingInputFlag() = runTest(UnconfinedTestDispatcher()) {
        val gate = CompletableDeferred<Unit>()
        val baseClient = PreviewGoatCoreClient()
        val cancellingClient = object : GoatCoreClient by baseClient {
            override suspend fun sendTerminalInput(
                sessionId: String,
                input: String,
            ): CoreValueResult<TerminalSessionItem> {
                if (input == "\t") {
                    gate.await()
                    throw CancellationException("Single send aborted")
                }
                return baseClient.sendTerminalInput(sessionId, input)
            }
        }

        val vm = TerminalViewModel(threadId = "thread-m3b", coreClient = cancellingClient, scope = backgroundScope)
        vm.load()

        vm.sendQuickKey(TerminalQuickKey.TAB)
        vm.sendQuickKey(TerminalQuickKey.CTRL_C)
        assertTrue(vm.uiState.value.isSendingInput)

        gate.complete(Unit)
        assertFalse("isSendingInput must never stay stuck true after cancellation", vm.uiState.value.isSendingInput)
        assertEquals(2, vm.uiState.value.activeFailedQueuedCount)

        vm.discardFailedInputs()
        assertEquals(0, vm.uiState.value.activeFailedQueuedCount)
    }

    @Test
    fun terminalRestoresFailedDraftOnlyToOriginatingSessionAndRejectsStaleSendAfterClear() =
        runTest(UnconfinedTestDispatcher()) {
            val failGate = CompletableDeferred<Unit>()
            val delayedSendGate = CompletableDeferred<Unit>()
            val baseClient = PreviewGoatCoreClient()
            val raceClient = object : GoatCoreClient by baseClient {
                override suspend fun sendTerminalInput(
                    sessionId: String,
                    input: String,
                ): CoreValueResult<TerminalSessionItem> = when (input) {
                    "pwd" -> {
                        failGate.await()
                        CoreValueResult.Failure("Write failed")
                    }
                    "slow-cmd" -> {
                        val result = baseClient.sendTerminalInput(sessionId, input)
                        delayedSendGate.await()
                        result
                    }
                    else -> baseClient.sendTerminalInput(sessionId, input)
                }
            }

            val vm = TerminalViewModel(threadId = "thread-m3b", coreClient = raceClient, scope = backgroundScope)
            vm.load()
            val session1Id = vm.uiState.value.activeSession!!.sessionId

            // P1-2: Submit `pwd` on session 1, switch to session 2, then fail session 1's send.
            vm.updateCommandInput("pwd")
            vm.submitCommand()
            vm.selectSession("term-relay-2")
            assertEquals("", vm.uiState.value.commandInput)

            failGate.complete(Unit)
            assertEquals("Session 2 must NOT receive session 1's failed draft", "", vm.uiState.value.commandInput)

            // Switching back to session 1 restores its failed draft cleanly.
            vm.selectSession(session1Id)
            assertEquals("pwd", vm.uiState.value.commandInput)

            // P1-3: Serialized Send -> Clear leaves scrollback empty after both complete.
            vm.updateCommandInput("slow-cmd")
            vm.submitCommand()
            vm.clearScrollback()
            delayedSendGate.complete(Unit)
            assertEquals("Cleared scrollback must remain empty", 0, vm.uiState.value.activeSession?.outputLines?.size)
        }

    @Test
    fun terminalR2RegressionsBannerDismissalNewerDraftIOExceptionSerializationFailedKillAndClientSwap() =
        runTest(UnconfinedTestDispatcher()) {
            // R2 P0-1: Dismissing an unrelated transient banner must NEVER discard a paused failed queue.
            run {
                var failTab = true
                val delivered = mutableListOf<String>()
                val gate = CompletableDeferred<Unit>()
                val base = PreviewGoatCoreClient()
                val client = object : GoatCoreClient by base {
                    override suspend fun sendTerminalInput(
                        sessionId: String,
                        input: String,
                    ): CoreValueResult<TerminalSessionItem> {
                        if (failTab && input == "\t") {
                            gate.await()
                            return CoreValueResult.Failure("Relay offline")
                        }
                        delivered.add(input)
                        return base.sendTerminalInput(sessionId, input)
                    }
                }
                val vm = TerminalViewModel(threadId = "t1", coreClient = client, scope = backgroundScope)
                vm.load()
                val s1 = vm.uiState.value.activeSession!!.sessionId
                vm.sendQuickKey(TerminalQuickKey.TAB)
                vm.updateCommandInput("pwd")
                vm.submitCommand()
                vm.sendQuickKey(TerminalQuickKey.CTRL_C)
                gate.complete(Unit)
                assertEquals(3, vm.uiState.value.activeFailedQueuedCount)

                // Switch tabs and return -> trigger unrelated copy banner -> dismiss banner.
                vm.selectSession("term-relay-2")
                vm.selectSession(s1)
                vm.copyActiveSessionOutput()
                assertNotNull(vm.uiState.value.bannerMessage)
                vm.dismissBanner()
                assertNull(vm.uiState.value.bannerMessage)
                assertEquals("Dismissing copy banner must preserve paused queue", 3, vm.uiState.value.activeFailedQueuedCount)

                failTab = false
                vm.retryFailedInputs()
                assertEquals(listOf("\t", "pwd", "\u0003"), delivered)
                assertEquals(0, vm.uiState.value.activeFailedQueuedCount)
            }

            // R2 P1-1 + P1-2: Failed command when newer draft exists AND unhandled IOException preserve input.
            run {
                val gate1 = CompletableDeferred<Unit>()
                val base = PreviewGoatCoreClient()
                var throwIo = false
                val delivered = mutableListOf<String>()
                val client = object : GoatCoreClient by base {
                    override suspend fun sendTerminalInput(
                        sessionId: String,
                        input: String,
                    ): CoreValueResult<TerminalSessionItem> {
                        if (input == "first") {
                            gate1.await()
                            return CoreValueResult.Failure("Send failed")
                        }
                        if (throwIo) throw IOException("Socket reset")
                        delivered.add(input)
                        return base.sendTerminalInput(sessionId, input)
                    }
                }
                val vm = TerminalViewModel(threadId = "t1", coreClient = client, scope = backgroundScope)
                vm.load()
                vm.updateCommandInput("first")
                vm.submitCommand()
                vm.updateCommandInput("second")
                gate1.complete(Unit)

                assertEquals("Newer draft must remain intact", "second", vm.uiState.value.commandInput)
                assertEquals("Failed 'first' must be preserved in retry queue", 1, vm.uiState.value.activeFailedQueuedCount)
                vm.discardFailedInputs()

                // Unhandled IOException must not kill drain or lose the failed item.
                val ioGate = CompletableDeferred<Unit>()
                throwIo = true
                val ioClient = object : GoatCoreClient by base {
                    override suspend fun sendTerminalInput(
                        sessionId: String,
                        input: String,
                    ): CoreValueResult<TerminalSessionItem> {
                        if (throwIo) {
                            ioGate.await()
                            throw IOException("Socket reset")
                        }
                        delivered.add(input)
                        return base.sendTerminalInput(sessionId, input)
                    }
                }
                val ioVm = TerminalViewModel(threadId = "t1", coreClient = ioClient, scope = backgroundScope)
                ioVm.load()
                ioVm.updateCommandInput("third")
                ioVm.submitCommand()
                ioVm.sendQuickKey(TerminalQuickKey.CTRL_C)
                ioGate.complete(Unit)
                assertFalse(ioVm.uiState.value.isSendingInput)
                assertEquals(2, ioVm.uiState.value.activeFailedQueuedCount)
                throwIo = false
                ioVm.retryFailedInputs()
                assertEquals(listOf("third", "\u0003"), delivered)
            }

            // R2 P1-3: Clear(slow) -> Send("pwd") preserves the 2 host output lines from "pwd".
            run {
                val clearGate = CompletableDeferred<Unit>()
                val base = PreviewGoatCoreClient()
                val client = object : GoatCoreClient by base {
                    override suspend fun clearTerminalScrollback(sessionId: String): CoreValueResult<TerminalSessionItem> {
                        clearGate.await()
                        return base.clearTerminalScrollback(sessionId)
                    }
                }
                val vm = TerminalViewModel(threadId = "t1", coreClient = client, scope = backgroundScope)
                vm.load()
                vm.clearScrollback()
                vm.updateCommandInput("pwd")
                vm.submitCommand()
                clearGate.complete(Unit)
                assertEquals(2, vm.uiState.value.activeSession?.outputLines?.size)
            }

            // R2 P1-4: Failed kill preserves paused queue; confirmed kill clears it.
            run {
                val base = PreviewGoatCoreClient()
                var failClose = true
                val client = object : GoatCoreClient by base {
                    override suspend fun sendTerminalInput(
                        sessionId: String,
                        input: String,
                    ): CoreValueResult<TerminalSessionItem> = CoreValueResult.Failure("Disconnected")

                    override suspend fun closeTerminalSession(sessionId: String) =
                        if (failClose) CoreValueResult.Failure("Kill RPC failed") else base.closeTerminalSession(sessionId)
                }
                val vm = TerminalViewModel(threadId = "t1", coreClient = client, scope = backgroundScope)
                vm.load()
                vm.sendQuickKey(TerminalQuickKey.TAB)
                vm.sendQuickKey(TerminalQuickKey.CTRL_C)
                assertEquals(2, vm.uiState.value.activeFailedQueuedCount)

                vm.requestKillActiveSession()
                vm.confirmKillSession()
                assertEquals("Failed kill must preserve paused inputs", 2, vm.uiState.value.activeFailedQueuedCount)

                failClose = false
                vm.requestKillActiveSession()
                vm.confirmKillSession()
                assertEquals(0, vm.uiState.value.activeFailedQueuedCount)
            }

            // R2 P1-5: Swapping to a replacement same-class client quarantines old queued commands.
            run {
                val gate = CompletableDeferred<Unit>()
                val client1Delivered = mutableListOf<String>()
                val client2Delivered = mutableListOf<String>()
                val base1 = PreviewGoatCoreClient()
                val base2 = PreviewGoatCoreClient()

                class SpyClient(
                    private val delegate: PreviewGoatCoreClient,
                    private val sink: MutableList<String>,
                    private val holdFirst: Boolean,
                ) : GoatCoreClient by delegate {
                    override suspend fun sendTerminalInput(
                        sessionId: String,
                        input: String,
                    ): CoreValueResult<TerminalSessionItem> {
                        if (holdFirst && input == "cmd-1") gate.await()
                        sink.add(input)
                        return delegate.sendTerminalInput(sessionId, input)
                    }
                }

                val c1 = SpyClient(base1, client1Delivered, holdFirst = true)
                val c2 = SpyClient(base2, client2Delivered, holdFirst = false)
                val vm = TerminalViewModel(threadId = "t1", coreClient = c1, scope = backgroundScope)
                vm.load()
                vm.updateCommandInput("cmd-1")
                vm.submitCommand()
                vm.updateCommandInput("cmd-2")
                vm.submitCommand()

                // Swap to replacement same-class client while cmd-2 is still queued.
                vm.attachClient(c2)
                gate.complete(Unit)
                assertTrue("Replacement client must never execute old client's queued commands", client2Delivered.isEmpty())
            }
        }

    @Test
    fun terminalStickyCtrlModifierEncodesControlCharactersAndDisarms() = runTest(UnconfinedTestDispatcher()) {
        assertEquals("\u0003", TerminalControlSequence.encodeCtrl('c'))
        assertEquals("\u0004", TerminalControlSequence.encodeCtrl('D'))
        assertEquals("\u000C", TerminalControlSequence.encodeCtrl('l'))
        assertEquals("\u001A", TerminalControlSequence.encodeCtrl('z'))
        assertNull(TerminalControlSequence.encodeCtrl('5'))

        val sent = mutableListOf<String>()
        val baseClient = PreviewGoatCoreClient()
        val spyClient = object : GoatCoreClient by baseClient {
            override suspend fun sendTerminalInput(
                sessionId: String,
                input: String,
            ): CoreValueResult<TerminalSessionItem> {
                sent.add(input)
                return baseClient.sendTerminalInput(sessionId, input)
            }
        }

        val vm = TerminalViewModel(threadId = "thread-m3b", coreClient = spyClient, scope = backgroundScope)
        vm.load()

        vm.toggleCtrlModifier()
        assertTrue(vm.uiState.value.ctrlModifierActive)
        vm.updateCommandInput("d")
        assertEquals(listOf("\u0004"), sent)
        assertEquals("", vm.uiState.value.commandInput)
        assertFalse(vm.uiState.value.ctrlModifierActive)
    }

    // -------------------------------------------------------------------------
    // P0-6 + P1-6 + P1-7: Real AndroidX ViewModel retention + destination clear
    // -------------------------------------------------------------------------

    @Test
    fun destinationStoreHoldersRetainAcrossConfigChangesAndClearFreshOnDismissal() {
        val client = PreviewGoatCoreClient()

        // DiffViewer: retained across config change, cleared on actual dismissal so reopen starts fresh.
        val diffHolder = DiffViewerDestinationStoreHolder()
        val diffKey = "diff:${client::class.java.name}:t1:${DiffScope.WORKING_TREE.name}"
        val diffVm1 = ViewModelProvider(
            diffHolder.storeFor(diffKey),
            DiffViewerViewModel.factory("t1", DiffScope.WORKING_TREE, client),
        )[DiffViewerViewModel::class.java]
        diffVm1.updateSearchQuery("retained-query")
        val diffVmSame = ViewModelProvider(
            diffHolder.storeFor(diffKey),
            DiffViewerViewModel.factory("t1", DiffScope.WORKING_TREE, client),
        )[DiffViewerViewModel::class.java]
        assertSame("Config change must retain exact DiffViewerViewModel", diffVm1, diffVmSame)
        assertEquals("retained-query", diffVmSame.uiState.value.searchQuery)

        // Dismiss destination -> store clears -> reopen starts fresh (e.g. PR jump to BRANCH_BASE).
        diffHolder.clear(diffKey)
        val diffReopened = ViewModelProvider(
            diffHolder.storeFor("diff:${client::class.java.name}:t1:${DiffScope.BRANCH_BASE.name}"),
            DiffViewerViewModel.factory("t1", DiffScope.BRANCH_BASE, client),
        )[DiffViewerViewModel::class.java]
        assertNotSame(diffVm1, diffReopened)
        assertEquals(DiffScope.BRANCH_BASE, diffReopened.uiState.value.selectedScope)
        assertEquals("", diffReopened.uiState.value.searchQuery)

        // FilesBrowser, Terminal, PullRequests destination holders obey identical retain-and-clear lifecycle.
        val filesHolder = FilesBrowserDestinationStoreHolder()
        val fKey = "files:${client::class.java.name}:t1"
        val fVm1 = ViewModelProvider(filesHolder.storeFor(fKey), FilesBrowserViewModel.factory("t1", client))[FilesBrowserViewModel::class.java]
        val fVm2 = ViewModelProvider(filesHolder.storeFor(fKey), FilesBrowserViewModel.factory("t1", client))[FilesBrowserViewModel::class.java]
        assertSame(fVm1, fVm2)
        filesHolder.clear(fKey)
        val fVm3 = ViewModelProvider(filesHolder.storeFor(fKey), FilesBrowserViewModel.factory("t1", client))[FilesBrowserViewModel::class.java]
        assertNotSame(fVm1, fVm3)

        val termHolder = TerminalDestinationStoreHolder()
        val tKey = "terminal:${client::class.java.name}:t1"
        val tVm1 = ViewModelProvider(termHolder.storeFor(tKey), TerminalViewModel.factory("t1", client))[TerminalViewModel::class.java]
        tVm1.updateCommandInput("cargo test")
        val tVm2 = ViewModelProvider(termHolder.storeFor(tKey), TerminalViewModel.factory("t1", client))[TerminalViewModel::class.java]
        assertSame(tVm1, tVm2)
        assertEquals("cargo test", tVm2.uiState.value.commandInput)
        termHolder.clear(tKey)
        val tVm3 = ViewModelProvider(termHolder.storeFor(tKey), TerminalViewModel.factory("t1", client))[TerminalViewModel::class.java]
        assertNotSame(tVm1, tVm3)
        assertEquals("", tVm3.uiState.value.commandInput)

        val prHolder = PullRequestsDestinationStoreHolder()
        val pKey = "prs:${client::class.java.name}"
        val pVm1 = ViewModelProvider(prHolder.storeFor(pKey), PullRequestsViewModel.factory(client))[PullRequestsViewModel::class.java]
        pVm1.updateReviewFeedbackDraft("retain draft")
        val pVm2 = ViewModelProvider(prHolder.storeFor(pKey), PullRequestsViewModel.factory(client))[PullRequestsViewModel::class.java]
        assertSame(pVm1, pVm2)
        assertEquals("retain draft", pVm2.uiState.value.reviewFeedbackDraft)
        prHolder.clear(pKey)
        val pVm3 = ViewModelProvider(prHolder.storeFor(pKey), PullRequestsViewModel.factory(client))[PullRequestsViewModel::class.java]
        assertNotSame(pVm1, pVm3)
        assertEquals("", pVm3.uiState.value.reviewFeedbackDraft)
    }

    // -------------------------------------------------------------------------
    // P0-7 + P1-8: Diff virtualization, tab normalization, chunking, width bound
    // -------------------------------------------------------------------------

    @Test
    fun diffVirtualItemsFlattenExpandedLinesNormalizeTabsChunkOversizedLinesAndBoundWidth() {
        val lines = (1..250).map { idx ->
            DiffLineItem(
                id = "l-$idx",
                kind = if (idx % 2 == 0) DiffLineKind.ADDITION else DiffLineKind.DELETION,
                oldLine = if (idx % 2 == 1) idx else null,
                newLine = if (idx % 2 == 0) idx else null,
                content = if (idx == 42) "\t\t\tval tabbedLine = " + "x".repeat(80) else "}",
            )
        }
        val hunk = DiffHunkItem(
            id = "h1",
            header = "@@ -1,125 +1,125 @@",
            oldStart = 1,
            oldCount = 125,
            newStart = 1,
            newCount = 125,
            lines = lines,
        )
        val detail = DiffFileDetail(
            summary = DiffFileSummaryItem(
                path = "src/Big.kt",
                status = DiffFileStatus.MODIFIED,
                additions = 125,
                deletions = 125,
            ),
            hunks = listOf(hunk),
        )

        val expanded = buildDiffVirtualItems(detail, collapsedHunkIds = emptySet(), commentsForHunk = { emptyList() })
        assertEquals(251, expanded.size)
        assertTrue(expanded.first() is DiffVirtualItem.HunkHeader)
        assertEquals(250, expanded.count { it is DiffVirtualItem.CodeLine })

        val collapsed = buildDiffVirtualItems(detail, collapsedHunkIds = setOf("h1"), commentsForHunk = { emptyList() })
        assertEquals(1, collapsed.size)

        // Tab normalization expands tabs consistently for both measurement and rendering.
        assertEquals("    a   b", normalizeDiffLineText("\ta\tb"))
        val candidates = selectDiffMeasurementCandidates(lines)
        assertTrue(candidates.any { it.contains("            val tabbedLine") })

        // Oversized minified line is deterministically chunked by display-column budget.
        val hugeHunk = DiffHunkItem(
            id = "h-huge",
            header = "@@ -1,1 +1,1 @@",
            oldStart = 1,
            oldCount = 1,
            newStart = 1,
            newCount = 1,
            lines = listOf(DiffLineItem("huge-1", DiffLineKind.ADDITION, null, 1, "a".repeat(600))),
        )
        val hugeDetail = detail.copy(hunks = listOf(hugeHunk))
        val hugeItems = buildDiffVirtualItems(hugeDetail, emptySet()) { emptyList() }
            .filterIsInstance<DiffVirtualItem.CodeLine>()
        assertEquals(3, hugeItems.size)
        assertFalse(hugeItems[0].isContinuationChunk)
        assertTrue(hugeItems[1].isContinuationChunk)
        assertTrue(hugeItems[2].isContinuationChunk)

        // R2 P1-8: 512-char Korean line (1024 display cols) chunks into <= 240-col segments so it never clips.
        val koreanChunks = chunkNormalizedDiffText("한".repeat(512))
        assertEquals(5, koreanChunks.size)
        assertTrue(koreanChunks.all { estimateDiffLineColumns(it) <= MAX_DIFF_LINE_DISPLAY_COLUMNS })
        // Combining marks contribute 0 display columns and stay attached to their base glyph.
        assertEquals(1, estimateDiffLineColumns("e\u0301\u0302"))

        // Row width spans at least viewportWidth and clamps safely below Compose's constraint ceiling.
        assertEquals(360f, computeDiffHunkRowWidthDp(viewportWidthDp = 360f, maxCodeWidthDp = 40f, gutterAndPaddingDp = 100f))
        assertEquals(720f, computeDiffHunkRowWidthDp(viewportWidthDp = 360f, maxCodeWidthDp = 620f, gutterAndPaddingDp = 100f))
        assertEquals(
            MAX_DIFF_ROW_WIDTH_DP,
            computeDiffHunkRowWidthDp(viewportWidthDp = 360f, maxCodeWidthDp = 500_000f, gutterAndPaddingDp = 100f),
        )
    }

    // -------------------------------------------------------------------------
    // P0-8 + P1-9 + P1-10 + P1-11 + P2-3: FilesBrowser pagination & race guards
    // -------------------------------------------------------------------------

    @Test
    fun filesBrowserSupportsBidirectionalPaginationAndEliminatesAsyncRaceStates() =
        runTest(UnconfinedTestDispatcher()) {
            val totalLines = 500
            val baseClient = PreviewGoatCoreClient()
            val loadGate = CompletableDeferred<CoreValueResult<FilesSnapshot>>()
            val refreshGate = CompletableDeferred<CoreValueResult<FilesSnapshot>>()
            val dirGateA = CompletableDeferred<CoreValueResult<FilesSnapshot>>()
            val dirGateB = CompletableDeferred<CoreValueResult<FilesSnapshot>>()
            val dirFailGate = CompletableDeferred<CoreValueResult<FilesSnapshot>>()
            val dirOverlapGate = CompletableDeferred<CoreValueResult<FilesSnapshot>>()
            val previewGateOld = CompletableDeferred<CoreValueResult<FilePreviewResult>>()
            val searchGateOld = CompletableDeferred<CoreValueResult<List<FileSearchMatchItem>>>()
            var interceptLoad = false
            var interceptRefresh = false
            var failSearchQuery: String? = null
            var slowPreviewPath: String? = null
            var slowSearchQuery: String? = null
            val previewStartRequests = mutableListOf<Int>()

            val fakeClient = object : GoatCoreClient by baseClient {
                override suspend fun loadFilesSnapshot(
                    threadId: String?,
                    path: String,
                ): CoreValueResult<FilesSnapshot> = if (interceptLoad) {
                    loadGate.await()
                } else {
                    baseClient.loadFilesSnapshot(threadId, path)
                }

                override suspend fun invalidateFilePath(
                    threadId: String?,
                    path: String,
                ): CoreValueResult<FilesSnapshot> = if (interceptRefresh) {
                    refreshGate.await()
                } else {
                    baseClient.invalidateFilePath(threadId, path)
                }

                override suspend fun setDirectoryExpanded(
                    threadId: String?,
                    path: String,
                    expanded: Boolean,
                ): CoreValueResult<FilesSnapshot> = when (path) {
                    "dir-a" -> dirGateA.await()
                    "dir-b" -> dirGateB.await()
                    "dir-fail" -> dirFailGate.await()
                    "dir-overlap" -> dirOverlapGate.await()
                    else -> baseClient.setDirectoryExpanded(threadId, path, expanded)
                }

                override suspend fun loadFilePreview(
                    threadId: String?,
                    path: String,
                    startLine: Int,
                    endLine: Int,
                ): CoreValueResult<FilePreviewResult> {
                    previewStartRequests.add(startLine)
                    if (slowPreviewPath == path) {
                        return previewGateOld.await()
                    }
                    val actualEnd = minOf(totalLines, endLine)
                    val sliceLines = (startLine..actualEnd).map { FileLineItem(it, "line $it") }
                    return CoreValueResult.Success(
                        FilePreviewResult(
                            meta = FilePreviewMetaItem(
                                path = path,
                                totalBytes = 16_000L,
                                totalLines = totalLines,
                                isBinary = false,
                                truncated = true,
                            ),
                            slice = FileLineSliceItem(
                                path = path,
                                startLine = startLine,
                                endLine = actualEnd,
                                totalLines = totalLines,
                                isBinary = false,
                                hasMore = actualEnd < totalLines,
                                lines = sliceLines,
                            ),
                            syntaxHint = "kotlin",
                        ),
                    )
                }

                override suspend fun searchFiles(
                    threadId: String?,
                    query: String,
                    limit: Int,
                ): CoreValueResult<List<FileSearchMatchItem>> {
                    if (failSearchQuery == query) return CoreValueResult.Failure("Search unavailable")
                    if (slowSearchQuery == query) return searchGateOld.await()
                    return baseClient.searchFiles(threadId, query, limit)
                }
            }

            // P1-9: Initial load -> refresh fails -> original load resolves -> must NOT stay permanently Loading!
            val initVm = FilesBrowserViewModel(threadId = "t1", coreClient = fakeClient, scope = backgroundScope)
            interceptLoad = true
            interceptRefresh = true
            initVm.load()
            initVm.refresh()
            refreshGate.complete(CoreValueResult.Failure("Refresh timeout"))
            loadGate.complete(CoreValueResult.Success(FilesSnapshot(1L, 0, 0, emptyList())))
            assertTrue(
                "Initial load invalidated by failed refresh must transition to Failed, not remain Loading",
                initVm.uiState.value.treeState is FilesBrowserLoadState.Failed,
            )

            // R2 P1-9: Initial load -> navigateToDirectory fails -> initial load resolves -> must transition to Failed!
            val navInitLoadGate = CompletableDeferred<CoreValueResult<FilesSnapshot>>()
            val navInitFailGate = CompletableDeferred<CoreValueResult<FilesSnapshot>>()
            val navRaceClient = object : GoatCoreClient by baseClient {
                override suspend fun loadFilesSnapshot(threadId: String?, path: String) = navInitLoadGate.await()
                override suspend fun setDirectoryExpanded(threadId: String?, path: String, expanded: Boolean) =
                    navInitFailGate.await()
            }
            val navInitVm = FilesBrowserViewModel(threadId = "t1", coreClient = navRaceClient, scope = backgroundScope)
            navInitVm.load()
            navInitVm.navigateToDirectory("missing-dir")
            navInitFailGate.complete(CoreValueResult.Failure("No such directory"))
            navInitLoadGate.complete(CoreValueResult.Success(FilesSnapshot(1L, 0, 0, emptyList())))
            assertTrue(
                "Failed directory navigation during initial load must exit Loading into Failed",
                navInitVm.uiState.value.treeState is FilesBrowserLoadState.Failed,
            )

            // R2 P2-2: Failed page-2 preview retry preserves lines 201..400 instead of resetting to page 1.
            var failPage2Once = true
            val pageRetryStarts = mutableListOf<Int>()
            val retryClient = object : GoatCoreClient by fakeClient {
                override suspend fun loadFilePreview(
                    threadId: String?,
                    path: String,
                    startLine: Int,
                    endLine: Int,
                ): CoreValueResult<FilePreviewResult> {
                    pageRetryStarts.add(startLine)
                    if (startLine == 201 && failPage2Once) {
                        failPage2Once = false
                        return CoreValueResult.Failure("Transient timeout on page 2")
                    }
                    return fakeClient.loadFilePreview(threadId, path, startLine, endLine)
                }
            }
            val retryVm = FilesBrowserViewModel(threadId = "t1", coreClient = retryClient, scope = backgroundScope)
            retryVm.openFilePreview("big.kt")
            retryVm.loadNextPreviewPage()
            assertTrue(retryVm.uiState.value.previewState is FilePreviewLoadState.Failed)
            retryVm.retryFilePreview()
            val retriedSlice = (retryVm.uiState.value.previewState as FilePreviewLoadState.Loaded).result.slice!!
            assertEquals(201, retriedSlice.startLine)
            assertEquals(listOf(1, 201, 201), pageRetryStarts)

            interceptLoad = false
            interceptRefresh = false
            val vm = FilesBrowserViewModel(threadId = "t1", coreClient = fakeClient, scope = backgroundScope)
            vm.load()

            // Two-way pagination: page 1 (1..200) -> page 2 (201..400) -> back to page 1 (1..200).
            vm.openFilePreview("big.kt")
            val page1 = (vm.uiState.value.previewState as FilePreviewLoadState.Loaded).result.slice!!
            assertEquals(1, page1.startLine)
            assertEquals(200, page1.endLine)
            vm.loadNextPreviewPage()
            val page2 = (vm.uiState.value.previewState as FilePreviewLoadState.Loaded).result.slice!!
            assertEquals(201, page2.startLine)
            assertEquals(400, page2.endLine)
            vm.loadPreviousPreviewPage()
            val backToPage1 = (vm.uiState.value.previewState as FilePreviewLoadState.Loaded).result.slice!!
            assertEquals(1, backToPage1.startLine)

            // P1-11: Refresh started while on page 1, then user paginates to page 2 before refresh completes ->
            // refresh MUST NOT override page 2 back to line 1!
            val refreshPageGate = CompletableDeferred<CoreValueResult<FilesSnapshot>>()
            val refreshRaceClient = object : GoatCoreClient by fakeClient {
                override suspend fun invalidateFilePath(threadId: String?, path: String): CoreValueResult<FilesSnapshot> =
                    refreshPageGate.await()
            }
            val pageVm = FilesBrowserViewModel(threadId = "t1", coreClient = refreshRaceClient, scope = backgroundScope)
            previewStartRequests.clear()
            pageVm.openFilePreview("big.kt")
            pageVm.refresh()
            pageVm.loadNextPreviewPage()
            refreshPageGate.complete(CoreValueResult.Success(FilesSnapshot(2L, 1, 1, emptyList())))
            assertEquals(listOf(1, 201), previewStartRequests)
            assertEquals(201, (pageVm.uiState.value.previewState as FilePreviewLoadState.Loaded).result.slice!!.startLine)

            // P1-10 (case 1): Failed directory navigation while preview is loading must NOT strand Loading preview.
            slowPreviewPath = "slow.kt"
            vm.openFilePreview("slow.kt")
            assertEquals(FilePreviewLoadState.Loading, vm.uiState.value.previewState)
            vm.navigateToDirectory("dir-fail")
            dirFailGate.complete(CoreValueResult.Failure("Directory inaccessible"))
            assertEquals(FilePreviewLoadState.Idle, vm.uiState.value.previewState)
            assertNull(vm.uiState.value.selectedFilePath)

            // P1-10 (case 2): Overlapping nav + newer preview must preserve both preview and non-null selectedFilePath.
            slowPreviewPath = null
            vm.navigateToDirectory("dir-overlap")
            vm.openFilePreview("big.kt")
            dirOverlapGate.complete(CoreValueResult.Success(FilesSnapshot(3L, 1, 1, emptyList())))
            assertEquals("big.kt", vm.uiState.value.selectedFilePath)
            assertTrue(vm.uiState.value.previewState is FilePreviewLoadState.Loaded)

            // Stale navigateToDirectory response (dir-a resolving AFTER dir-b) must be dropped.
            vm.navigateToDirectory("dir-a")
            vm.navigateToDirectory("dir-b")
            val snapB = FilesSnapshot(
                revision = 4L,
                cachedDirectoryCount = 1,
                cachedPreviewCount = 0,
                visibleEntries = listOf(FileTreeEntryItem("dir-b/b.kt", "b.kt", FileEntryKind.FILE, depth = 1)),
            )
            val snapA = FilesSnapshot(
                revision = 3L,
                cachedDirectoryCount = 1,
                cachedPreviewCount = 0,
                visibleEntries = listOf(FileTreeEntryItem("dir-a/a.kt", "a.kt", FileEntryKind.FILE, depth = 1)),
            )
            dirGateB.complete(CoreValueResult.Success(snapB))
            dirGateA.complete(CoreValueResult.Success(snapA))
            assertEquals("dir-b", vm.uiState.value.currentDirectoryPath)
            assertEquals(snapB, (vm.uiState.value.treeState as FilesBrowserLoadState.Loaded).snapshot)

            // Stale preview resolving AFTER closePreview() must NOT resurrect preview.
            slowPreviewPath = "slow.kt"
            vm.openFilePreview("slow.kt")
            vm.closePreview()
            previewGateOld.complete(
                CoreValueResult.Success(
                    FilePreviewResult(
                        meta = FilePreviewMetaItem("slow.kt", 10, 1, false, false),
                        slice = FileLineSliceItem("slow.kt", 1, 1, 1, false, false, listOf(FileLineItem(1, "x"))),
                    ),
                ),
            )
            assertNull(vm.uiState.value.selectedFilePath)
            assertEquals(FilePreviewLoadState.Idle, vm.uiState.value.previewState)

            // P2-3: Failed search clears previous query's results; stale cleared search does not repopulate.
            vm.updateSearchQuery("GoatTokens")
            assertTrue(vm.uiState.value.searchResults.isNotEmpty())
            failSearchQuery = "broken-query"
            vm.updateSearchQuery("broken-query")
            assertTrue("Failed search must clear stale results", vm.uiState.value.searchResults.isEmpty())

            slowSearchQuery = "stale"
            vm.updateSearchQuery("stale")
            vm.updateSearchQuery("")
            searchGateOld.complete(
                CoreValueResult.Success(listOf(FileSearchMatchItem("stale.kt", "stale.kt", FileEntryKind.FILE, 100))),
            )
            assertFalse(vm.uiState.value.isSearchActive)
            assertTrue(vm.uiState.value.searchResults.isEmpty())
        }

    // -------------------------------------------------------------------------
    // P0-9 + P1-12 + P1-13 + P1-14 + P2-7: PullRequests feedback, races, rollups
    // -------------------------------------------------------------------------

    @Test
    fun pullRequestsSeparatesFeedbackProtectsDraftsGuardsStaleWatchAndHumanizesRollups() =
        runTest(UnconfinedTestDispatcher()) {
            val baseClient = PreviewGoatCoreClient()
            val actionGate = CompletableDeferred<Unit>()
            val watchDetailGate = CompletableDeferred<Unit>()
            var gateAction = false
            var gateWatchDetail = false

            val raceClient = object : GoatCoreClient by baseClient {
                override suspend fun performPullRequestAction(
                    prId: String,
                    action: PrActionKind,
                ): CoreValueResult<PrDetailItem> {
                    if (gateAction) actionGate.await()
                    return baseClient.performPullRequestAction(prId, action)
                }

                override suspend fun loadPullRequestDetail(prId: String): CoreValueResult<PrDetailItem> {
                    val res = baseClient.loadPullRequestDetail(prId)
                    if (gateWatchDetail && prId == "pr-6436") {
                        watchDetailGate.await()
                    }
                    return res
                }
            }

            val vm = PullRequestsViewModel(coreClient = raceClient, scope = backgroundScope)
            vm.load()

            // Watch toggle is INFO (never amber warning).
            vm.toggleWatch("pr-6436", currentlyWatched = false)
            assertEquals(PrFeedbackTone.INFO, vm.uiState.value.actionMessageTone)

            // P1-12 + P2-7: Approve PR 6436 in-flight -> busy guard blocks new confirmation ->
            // switch to PR 6437 -> type feedback draft -> PR 6436 finishes -> PR 6437 draft stays intact!
            vm.openDetail("pr-6436")
            gateAction = true
            vm.requestApproveConfirmation()
            vm.confirmPendingAction()
            assertTrue(vm.uiState.value.isPerformingAction)

            // P2-7: Busy guard inside ViewModel prevents new confirmation while action is in-flight.
            vm.updateReviewFeedbackDraft("blocked while busy")
            vm.requestChangesConfirmation()
            assertNull(vm.uiState.value.pendingConfirmation)

            vm.openDetail("pr-6437")
            vm.updateReviewFeedbackDraft("Keep this PR 6437 draft")
            actionGate.complete(Unit)
            assertEquals("Keep this PR 6437 draft", vm.uiState.value.reviewFeedbackDraft)
            // R2 P2-4: Late notification for PR 6436 must NOT bleed into visible detail feedback for PR 6437.
            assertNull(vm.uiState.value.visibleDetailActionMessage)
            gateAction = false

            // R2 P1-10: Reopening the same PR while a merge is in flight reconciles to MERGED upon completion.
            val reopenMergeGate = CompletableDeferred<Unit>()
            val reopenBase = PreviewGoatCoreClient()
            val reopenClient = object : GoatCoreClient by reopenBase {
                override suspend fun performPullRequestAction(
                    prId: String,
                    action: PrActionKind,
                ): CoreValueResult<PrDetailItem> {
                    reopenMergeGate.await()
                    return reopenBase.performPullRequestAction(prId, action)
                }
            }
            val reopenVm = PullRequestsViewModel(coreClient = reopenClient, scope = backgroundScope)
            reopenVm.load()
            reopenVm.openDetail("pr-6436")
            reopenVm.requestMergeConfirmation()
            reopenVm.confirmPendingAction()
            // Close and reopen PR 6436 while merge is still in flight.
            reopenVm.closeDetail()
            reopenVm.openDetail("pr-6436")
            assertEquals(PrState.OPEN, reopenVm.uiState.value.activeDetail?.summary?.state)
            reopenMergeGate.complete(Unit)
            assertEquals(
                "Reopened PR detail must reconcile to MERGED when in-flight merge finishes",
                PrState.MERGED,
                reopenVm.uiState.value.activeDetail?.summary?.state,
            )
            assertNotNull(reopenVm.mergeGuardFailureReason(reopenVm.uiState.value.activeDetail!!))

            // P1-13: Delayed watch-detail refresh (captured OPEN state) resolving AFTER merge must NOT revert MERGED -> OPEN!
            vm.openDetail("pr-6436")
            gateWatchDetail = true
            vm.toggleWatch("pr-6436", currentlyWatched = true)
            vm.selectMergeMethod(PrMergeMethod.SQUASH)
            vm.requestMergeConfirmation()
            vm.confirmPendingAction()
            assertEquals(PrState.MERGED, vm.uiState.value.activeDetail?.summary?.state)
            assertEquals(PrFeedbackTone.INFO, vm.uiState.value.actionMessageTone)

            watchDetailGate.complete(Unit)
            assertEquals(
                "Stale watch refresh must never revert MERGED back to OPEN",
                PrState.MERGED,
                vm.uiState.value.activeDetail?.summary?.state,
            )

            // Failure sets DANGER tone; validation guard sets WARNING tone.
            vm.toggleWatch("non-existent-pr", currentlyWatched = false)
            assertEquals(PrFeedbackTone.DANGER, vm.uiState.value.actionMessageTone)

            vm.openDetail("pr-6438")
            vm.updateReviewFeedbackDraft("   ")
            vm.requestChangesConfirmation()
            assertEquals(PrFeedbackTone.WARNING, vm.uiState.value.actionMessageTone)

            // Humanized check & mergeable labels.
            assertEquals("Queued", humanizeCheckLabel(PrCheckStatus.QUEUED, PrCheckConclusion.PENDING))
            assertEquals("In progress", humanizeCheckLabel(PrCheckStatus.IN_PROGRESS, PrCheckConclusion.PENDING))
            assertEquals("Passed", humanizeCheckLabel(PrCheckStatus.COMPLETED, PrCheckConclusion.SUCCESS))
            assertEquals("Failed", humanizeCheckLabel(PrCheckStatus.COMPLETED, PrCheckConclusion.FAILURE))
            assertEquals("Timed out", humanizeCheckLabel(PrCheckStatus.COMPLETED, PrCheckConclusion.TIMED_OUT))

            assertNull(humanizeMergeableLabel(PrState.MERGED, PrMergeableState.UNKNOWN))
            assertNull(humanizeMergeableLabel(PrState.CLOSED, PrMergeableState.UNKNOWN))
            assertEquals("Has conflicts", humanizeMergeableLabel(PrState.OPEN, PrMergeableState.CONFLICTING))

            // P1-14: Skipped and neutral checks in PASSING rollups must NEVER be misreported as passed.
            assertEquals(
                "No checks",
                humanizeRollupSummary(PrCheckRollupItem(PrCheckRollupState.EMPTY, 0, 0, 0, 0)),
            )
            assertEquals(
                "All 4 passed",
                humanizeRollupSummary(PrCheckRollupItem(PrCheckRollupState.PASSING, 4, 4, 0, 0)),
            )
            assertEquals(
                "1 skipped",
                humanizeRollupSummary(PrCheckRollupItem(PrCheckRollupState.PASSING, 1, 0, 0, 0, skipped = 1)),
            )
            assertEquals(
                "1 skipped · 1 neutral",
                humanizeRollupSummary(PrCheckRollupItem(PrCheckRollupState.PASSING, 2, 0, 0, 0, skipped = 1, neutral = 1)),
            )
            assertEquals(
                "3 passed · 1 skipped",
                humanizeRollupSummary(PrCheckRollupItem(PrCheckRollupState.PASSING, 4, 3, 0, 0, skipped = 1)),
            )
            assertEquals(
                "1 of 4 failed",
                humanizeRollupSummary(PrCheckRollupItem(PrCheckRollupState.FAILING, 4, 3, 1, 0)),
            )
        }

    // -------------------------------------------------------------------------
    // P1: Static source hygiene (no 11sp / labelSmall, imePadding, Ascii IME)
    // -------------------------------------------------------------------------

    @Test
    fun m4aFeatureSourcesEnforce12spFloorImePaddingAndTerminalKeyboardOptions() {
        val root = m4aFeaturesRoot()
        val packages = listOf("diffviewer", "filesbrowser", "terminal", "pullrequests")
        val subFloorSpRegex = Regex("""\b([0-9]|10|11)\.sp\b""")

        for (pkg in packages) {
            val dir = File(root, pkg)
            assertTrue("Expected directory $dir", dir.isDirectory)
            val files = dir.listFiles { f -> f.isFile && f.extension == "kt" }?.toList().orEmpty()
            assertTrue("Expected Kotlin files in $pkg", files.isNotEmpty())
            for (file in files) {
                val text = file.readText()
                if (text.contains("labelSmall")) {
                    fail("${file.name} uses MaterialTheme.typography.labelSmall (11.sp sub-floor); use labelMedium (>= 12.sp)")
                }
                if (subFloorSpRegex.containsMatchIn(text)) {
                    fail("${file.name} uses sub-12sp typography literal")
                }
            }
        }

        val prComponents = File(root, "pullrequests/PullRequestsComponents.kt").readText()
        assertTrue(
            "PrDetailOverlayScreen must apply imePadding() so soft keyboard never obscures review composer",
            prComponents.contains("imePadding()"),
        )

        val terminalScreen = File(root, "terminal/TerminalScreen.kt").readText()
        assertTrue("Terminal input must use KeyboardType.Ascii", terminalScreen.contains("KeyboardType.Ascii"))
        assertTrue("Terminal input must disable autoCorrect", terminalScreen.contains("autoCorrectEnabled = false"))
        assertTrue("Terminal input must set ImeAction.Send", terminalScreen.contains("ImeAction.Send"))
        assertTrue("Terminal input must wire KeyboardActions", terminalScreen.contains("onSend"))
    }

    private fun contrastRatio(a: Color, b: Color): Double {
        val l1 = a.luminance().toDouble()
        val l2 = b.luminance().toDouble()
        return (max(l1, l2) + 0.05) / (min(l1, l2) + 0.05)
    }

    private fun m4aFeaturesRoot(): File {
        val candidates = listOf(
            File("src/main/java/si/goat/mobile/features"),
            File("app/src/main/java/si/goat/mobile/features"),
            File("apps/mobile-android/app/src/main/java/si/goat/mobile/features"),
        )
        return candidates.firstOrNull { it.isDirectory }
            ?: error("M4-A features directory not found from ${File(".").absolutePath}")
    }
}
