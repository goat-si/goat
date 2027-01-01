package si.goat.mobile.ui.features.thread

import kotlinx.coroutines.ExperimentalCoroutinesApi
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.Beta25TestScreen
import si.goat.mobile.core.rpc.LiveGoatCoreClientFeedParser
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadMessageKind
import si.goat.mobile.features.threads.ThreadRunBoundary
import si.goat.mobile.features.threads.ToolCallPayload
import si.goat.mobile.features.threads.ToolCallStatus
import si.goat.mobile.features.threads.detail.ThreadFeedPresentationRow
import si.goat.mobile.features.threads.detail.ThreadWorkActivityRow
import si.goat.mobile.features.threads.detail.WorkLogMicroGlyphKind
import si.goat.mobile.features.threads.detail.buildThreadFeedPresentation

/** Exit codes of failed commands, and list keys that stay unique after a steer. */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [33])
class Wave3BThreadFeedParityTest {

    // ---- 2: Failed tool turn parsing & expansion ----

    @Test
    fun failedCommandParsesExitCodeFoldsWithTurnAndShowsFailedCommandRowWhenExpanded() {
        val rawPage = """
            {
              "lines": [
                {"seq": 1, "type": "item.completed", "at": "2026-12-20T10:06:00.000Z", "item": {"id": "u1", "type": "user_message", "text": "Run the pairing tests [golden:failed]"}},
                {"seq": 2, "type": "run.started", "runId": "run-fail", "at": "2026-12-20T10:06:00.000Z"},
                {"seq": 3, "type": "item.completed", "runId": "run-fail", "at": "2026-12-20T10:06:00.200Z", "item": {"id": "cmd-1", "type": "command_execution", "input": "check demo", "output": "FAIL pairing_test.kt", "exitCode": 1}},
                {"seq": 4, "type": "item.completed", "runId": "run-fail", "at": "2026-12-20T10:06:00.281Z", "item": {"id": "a1", "type": "assistant_message", "text": "Demo complete."}},
                {"seq": 5, "type": "run.finished", "runId": "run-fail", "at": "2026-12-20T10:06:00.281Z"}
              ]
            }
        """.trimIndent()

        val page = LiveGoatCoreClientFeedParser.parseThreadPage(rawPage)
        val cmdItem = page.items.first { it.id == "cmd-1" }
        assertEquals(ToolCallStatus.FAILED, cmdItem.toolCall?.status)
        assertEquals(1, cmdItem.toolCall?.exitCode)
        assertEquals("command_execution", cmdItem.toolCall?.itemType)

        val expanded = buildThreadFeedPresentation(
            itemsNewestFirst = page.items,
            runBoundaries = page.runBoundaries,
            isStreaming = false,
            expandedRunFoldIds = setOf("run-fail"),
            expandedWorkGroupIds = emptySet(),
            expandedSubagentGroupIds = emptySet(),
            expandedToolCallIds = setOf("cmd-1"),
        )
        val fold = expanded.filterIsInstance<ThreadFeedPresentationRow.RunFold>().single()
        assertEquals("Worked for 281ms", fold.label)
        assertTrue(fold.expanded)

        val failedRow = expanded.filterIsInstance<ThreadFeedPresentationRow.WorkActivity>().single()
        assertEquals(WorkLogMicroGlyphKind.COMMAND, failedRow.glyph)
        assertEquals("check demo", failedRow.label)
        assertTrue(failedRow.failed)
        assertTrue(failedRow.canExpand)
        // TalkBack says collapsed only for a row that opens.
        listOf(true to "Collapsed", false to null).forEach { (canExpand, state) ->
            val screen = Beta25TestScreen {
                GoatNativeTheme { ThreadWorkActivityRow(failedRow.copy(canExpand = canExpand), expanded = false, onToggleExpanded = {}) }
            }
            assertTrue(screen.has("check demo, tool call failed"))
            assertEquals(state, screen.stateDescriptionOf("check demo, tool call failed"))
            screen.close()
        }
    }

    // ---- C-Gate regression tests: steered turn keys, runless prefix split, reasoning separation, folded subagent reveal ----

    @Test
    fun steeredTurnEmitsUniqueLazyColumnKeysWithoutCollisions() {
        val runId = "run-steered"
        val itemsNewestFirst = listOf(
            ThreadFeedItem("a2", ThreadMessageKind.ASSISTANT, "Assistant", "Final steered answer.", "10:02 AM", runId = runId, createdAtEpochMs = 5_000L),
            ThreadFeedItem(
                "t2", ThreadMessageKind.TOOL, "shell", "", "10:02 AM", runId = runId, createdAtEpochMs = 4_000L,
                toolCall = ToolCallPayload("shell", "echo post", "echo post", "post", ToolCallStatus.SUCCEEDED, "50ms", itemType = "command_execution"),
            ),
            ThreadFeedItem("u2", ThreadMessageKind.USER, "You", "Actually check tests too", "10:01 AM", createdAtEpochMs = 3_000L),
            ThreadFeedItem(
                "t1", ThreadMessageKind.TOOL, "shell", "", "10:00 AM", runId = runId, createdAtEpochMs = 2_000L,
                toolCall = ToolCallPayload("shell", "echo pre", "echo pre", "pre", ToolCallStatus.SUCCEEDED, "50ms", itemType = "command_execution"),
            ),
            ThreadFeedItem("u1", ThreadMessageKind.USER, "You", "Start audit", "10:00 AM", createdAtEpochMs = 1_000L),
        )
        val boundaries = listOf(ThreadRunBoundary(runId = runId, startedAtEpochMs = 1_000L, finishedAtEpochMs = 5_000L))

        val rows = buildThreadFeedPresentation(
            itemsNewestFirst = itemsNewestFirst,
            runBoundaries = boundaries,
            isStreaming = false,
            expandedRunFoldIds = emptySet(),
            expandedWorkGroupIds = emptySet(),
            expandedSubagentGroupIds = emptySet(),
            expandedToolCallIds = emptySet(),
        )
        val keys = rows.map { it.stableKey }
        assertEquals("all LazyColumn keys must be strictly unique", keys.size, keys.distinct().size)
        val folds = rows.filterIsInstance<ThreadFeedPresentationRow.RunFold>()
        assertEquals(2, folds.size)
        assertEquals(2, folds.map { it.foldId }.distinct().size)
    }
}
