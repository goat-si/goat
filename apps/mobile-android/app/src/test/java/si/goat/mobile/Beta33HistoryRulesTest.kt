package si.goat.mobile

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.core.rpc.ThreadHistoryGap
import si.goat.mobile.core.rpc.ThreadPageMerge
import si.goat.mobile.core.rpc.itemsWithGaps
import si.goat.mobile.core.rpc.withGap
import si.goat.mobile.core.rpc.without
import si.goat.mobile.features.bots.chat.GoatBotEntry
import si.goat.mobile.features.bots.chat.GoatBotFindMatches
import si.goat.mobile.features.bots.chat.goatBotNewBelowIds
import si.goat.mobile.features.threads.InlineApprovalPayload
import si.goat.mobile.features.threads.InlineDecisionState
import si.goat.mobile.features.threads.PendingApproval
import si.goat.mobile.features.threads.ProviderRequestKind
import si.goat.mobile.features.threads.ThreadDetailSnapshot
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadMessageKind
import si.goat.mobile.features.threads.ThreadRunBoundary
import si.goat.mobile.features.threads.ToolCallPayload
import si.goat.mobile.features.threads.ToolCallStatus
import si.goat.mobile.features.threads.detail.ThreadFeedPresentationRow
import si.goat.mobile.features.threads.detail.ThreadRequestWireParser
import si.goat.mobile.features.threads.detail.ThreadWorkGroupNames
import si.goat.mobile.features.threads.detail.buildThreadFeedPresentation

/** AND-B33-L3: the rules for missing lines, copies of replies and the names of tool groups. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class Beta33HistoryRulesTest {
    private fun gap(after: Long, before: Long) = ThreadHistoryGap(after, before)

    @Test
    fun aGapShrinksFromBothEndsAndCanBeSplit() {
        val gaps = listOf(gap(100, 201))
        assertEquals(listOf(gap(100, 151)), gaps.without(151, 200))
        assertEquals(listOf(gap(150, 201)), gaps.without(101, 150))
        assertEquals(listOf(gap(100, 140), gap(160, 201)), gaps.without(140, 160))
        assertEquals(emptyList<ThreadHistoryGap>(), gaps.without(90, 300))
        assertTrue("What does not touch it changes nothing", gaps.without(201, 300) === gaps && gaps.without(1, 100) === gaps)
        assertEquals("Neighbouring lines have nothing between them", gaps, gaps.withGap(300, 301))
        assertEquals("One place is marked once", listOf(gap(50, 301)), gaps.withGap(50, 301))
        val stuck = listOf(gap(100, 201).copy(isStuck = true))
        assertTrue("What is left of a stuck gap still says so", stuck.without(140, 160).let { it.size == 2 && it.all(ThreadHistoryGap::isStuck) })
    }

    @Test
    fun theRowOfAGapIsNoMessageOfTheBot() {
        val gap = GoatBotEntry.Event("history-gap:100", "loading", 1_000L, isNotice = true)
        val post = GoatBotEntry.Event("post", "Loading dock is open", 2_000L, isNotice = true)
        assertEquals("It does not count as new", listOf("post"), goatBotNewBelowIds(listOf(gap, post)))
        assertEquals("And is not found", listOf("post"), GoatBotFindMatches.matchingEntryIds(listOf(gap, post), "loading"))
    }

    @Test
    fun aRequestAboveAGapAsksOnlyWhileTheComputerListsIt() {
        val items = listOf(message("new", 300), approval("req-2", 60), approval("req-1", 50), message("old", 40))
        val shown = snapshot(items).copy(gaps = listOf(gap(60, 300)), pendingApprovals = listOf(PendingApproval("req-1", ProviderRequestKind.COMMAND)))
        assertEquals(listOf("new", "history-gap:60", "req-1", "old"), shown.itemsWithGaps().map { it.id })
        assertEquals("Without a gap nothing is left out", items, snapshot(items).itemsWithGaps())
    }

    @Test
    fun aGapWithoutRowsOnBothSidesIsNotMarked() {
        val items = listOf(message("b", 300), message("a", 200))
        assertEquals(listOf("b", "a"), snapshot(items).copy(gaps = listOf(gap(100, 200))).itemsWithGaps().map { it.id })
        assertEquals(listOf("b", "a"), snapshot(items).copy(gaps = listOf(gap(300, 400))).itemsWithGaps().map { it.id })
    }

    @Test
    fun turnsAreNotCountedAcrossAGap() {
        val items = listOf(checkpoint("c2", "r2", 300), checkpoint("c1", "r1", 10))
        val whole = snapshot(items).copy(runBoundaries = listOf(ThreadRunBoundary("r1", 1, 2), ThreadRunBoundary("r2", 3, 4)))
        assertEquals(mapOf("r1" to 1, "r2" to 2), ThreadRequestWireParser.resolveCheckpointTurnsByRunId(whole, atHistoryCap = false))
        assertEquals(
            "The missing lines can have turns", emptyMap<String, Int>(),
            ThreadRequestWireParser.resolveCheckpointTurnsByRunId(whole.copy(gaps = listOf(gap(10, 300))), atHistoryCap = false),
        )
    }

    @Test
    fun onlyTheCopyOfTheSameTurnGoes() {
        val rows = listOf(
            reply("notified-seq-9", "r2", "Done"), reply("m-8", "r2", " Done "), reply("notified-seq-5", "r1", "Done"), reply("notified-seq-3", null, "Done"),
        )
        assertEquals(listOf("m-8", "notified-seq-5", "notified-seq-3"), ThreadPageMerge.withoutCopies(rows).map { it.id })
    }

    @Test
    fun aGroupKeepsItsNameAndNoTwoShareOne() {
        val names = ThreadWorkGroupNames()
        fun name(vararg groups: List<String>): List<String> { names.begin(); return groups.map(names::nameOf) }
        assertEquals(listOf("c"), name(listOf("c", "d")))
        assertEquals("Earlier calls join it", listOf("c"), name(listOf("a", "b", "c", "d")))
        assertEquals("A message splits it", listOf("c", "d"), name(listOf("a", "b"), listOf("c", "d")))
        assertEquals("And every part has a name", 3, name(listOf("a"), listOf("b"), listOf("c", "d")).toSet().size)
    }

    @Test
    fun theOlderFeedKeepsAnOpenGroupOpenToo() {
        val names = ThreadWorkGroupNames()
        fun group(items: List<ThreadFeedItem>, open: Set<String>) = buildThreadFeedPresentation(
            itemsNewestFirst = items, runBoundaries = listOf(ThreadRunBoundary("r1", 1, null)), isStreaming = true, expandedRunFoldIds = emptySet(),
            expandedWorkGroupIds = open, expandedSubagentGroupIds = emptySet(), expandedToolCallIds = emptySet(), groupNames = names,
        ).filterIsInstance<ThreadFeedPresentationRow.WorkGroupToggle>().single()
        val first = group(listOf(tool("t4"), tool("t3")), emptySet())
        val grown = group(listOf(tool("t4"), tool("t3"), tool("t2"), tool("t1")), setOf(first.groupId))
        assertEquals(first.groupId, grown.groupId)
        assertTrue(grown.expanded && grown.itemCount == 4)
    }

    private fun snapshot(items: List<ThreadFeedItem>) =
        ThreadDetailSnapshot(threadId = "t", title = "", environmentName = "", modelLabel = "", isStreaming = false, items = items)

    private fun message(id: String, seq: Long) = ThreadFeedItem(id, ThreadMessageKind.ASSISTANT, "", id, "", seq = seq)
    private fun reply(id: String, run: String?, text: String) = ThreadFeedItem(id, ThreadMessageKind.ASSISTANT, "", text, "", runId = run)
    private fun approval(id: String, seq: Long) = ThreadFeedItem(
        id, ThreadMessageKind.APPROVAL, "", "", "", seq = seq,
        approval = InlineApprovalPayload(id, title = "Run", command = "ls", riskLabel = "", decisionState = InlineDecisionState.PENDING),
    )
    private fun tool(id: String, type: String = "command_execution", run: String = "r1", seq: Long? = null) = ThreadFeedItem(
        id, ThreadMessageKind.TOOL, "", "", "", runId = run, createdAtEpochMs = 1L, seq = seq,
        toolCall = ToolCallPayload(type, "ls", "Ran ls", "", ToolCallStatus.SUCCEEDED, "1s", itemType = type),
    )
    private fun checkpoint(id: String, run: String, seq: Long) = tool(id, "checkpoint", run, seq)
}
