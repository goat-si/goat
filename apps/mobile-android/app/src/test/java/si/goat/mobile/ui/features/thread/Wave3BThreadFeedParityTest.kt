package si.goat.mobile.ui.features.thread

import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.rpc.LiveGoatCoreClientFeedParser
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.features.threads.SubagentCallPayload
import si.goat.mobile.features.threads.SubagentRunStatus
import si.goat.mobile.features.threads.SuggestionTrigger
import si.goat.mobile.features.threads.ThreadDetailSnapshot
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadMessageKind
import si.goat.mobile.features.threads.ThreadRunBoundary
import si.goat.mobile.features.threads.ToolCallPayload
import si.goat.mobile.features.threads.ToolCallStatus
import si.goat.mobile.features.liveview.overlay.Wave11FBoardSummary
import si.goat.mobile.features.liveview.overlay.Wave11FThreadActionId
import si.goat.mobile.features.liveview.overlay.wave11fThreadActionMenuItems
import si.goat.mobile.features.threads.detail.ComposerPopoverIcon
import si.goat.mobile.features.threads.detail.ThreadFeedPresentationRow
import si.goat.mobile.features.threads.detail.ThreadViewModel
import si.goat.mobile.features.threads.detail.WorkLogMicroGlyphKind
import si.goat.mobile.features.threads.detail.buildThreadFeedPresentation
import si.goat.mobile.features.threads.detail.deriveThreadSubagentPill
import si.goat.mobile.features.threads.detail.resolveWorkLogRowLabel
import si.goat.mobile.features.threads.detail.subagentGroupElapsedLabel
import si.goat.mobile.features.threads.detail.summarizeSubagentStatuses

/**
 * Android Wave 3-B parity suite verifying all 8 RN Thread Main Feed & Composer Popover surfaces:
 * 1. Finished turn worklog collapsed & expanded ("Worked for 1.1s" + Thought micro-glyph row)
 * 2. Failed tool turn expansion (40%-danger glyph command row + exitCode + severe error passthrough)
 * 3. Subagents group expansion ("2 subagents", "2 done", elapsed, floating "2 done" pill)
 * 4. Board-seed collapsed turn fold
 * 5. Tools group toggle & expansion ("Used 2 tools", "Ran 2 commands", nested expandable items)
 * 6. '/' Slash commands popover (COMMANDS header, /model /status /side /btw /clear, actions & dismiss)
 * 7. '@' Capabilities & Categories popover (CAPABILITIES + CATEGORIES w/ @skill: hints)
 * 8. Thread actions menu (Board, Copy thread, Find in thread, Open side chat, Computer use history)
 */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [33])
class Wave3BThreadFeedParityTest {

    // ---- 1 & 4: Board-seed finished turn collapsed & expanded ----

    @Test
    fun settledTurnFoldsReasoningBehindWorkedForLabelAndRevealsThoughtRowWhenExpanded() {
        val runId = "run-board"
        val itemsNewestFirst = listOf(
            ThreadFeedItem(
                id = "a1",
                kind = ThreadMessageKind.ASSISTANT,
                authorLabel = "Assistant",
                body = "## Release readiness\n\nCI is running; confirm the signed builds.",
                timestampLabel = "9:49 AM",
                runId = runId,
                createdAtEpochMs = 2_100L,
            ),
            ThreadFeedItem(
                id = "r1",
                kind = ThreadMessageKind.TOOL,
                authorLabel = "Reasoning",
                body = "",
                timestampLabel = "9:49 AM",
                toolCall = ToolCallPayload(
                    toolName = "reasoning",
                    commandOrPath = "",
                    summary = "Check CI, signed builds and release notes before Friday.",
                    outputPreview = "Check CI, signed builds and release notes before Friday.",
                    status = ToolCallStatus.SUCCEEDED,
                    durationLabel = "1.1s",
                    itemType = "reasoning",
                ),
                runId = runId,
                createdAtEpochMs = 1_500L,
                isReasoning = true,
            ),
            ThreadFeedItem(
                id = "u1",
                kind = ThreadMessageKind.USER,
                authorLabel = "You",
                body = "[seed:board] Review release readiness.",
                timestampLabel = "9:49 AM",
                createdAtEpochMs = 1_000L,
            ),
        )
        val boundaries = listOf(ThreadRunBoundary(runId = runId, startedAtEpochMs = 1_000L, finishedAtEpochMs = 2_100L))

        // Collapsed by default (Screenshot 4): [assistant(newest), run-fold, user(oldest)]
        val collapsed = buildThreadFeedPresentation(
            itemsNewestFirst = itemsNewestFirst,
            runBoundaries = boundaries,
            isStreaming = false,
            expandedRunFoldIds = emptySet(),
            expandedWorkGroupIds = emptySet(),
            expandedSubagentGroupIds = emptySet(),
            expandedToolCallIds = emptySet(),
        )
        assertEquals(3, collapsed.size)
        val assistantRow = collapsed[0] as ThreadFeedPresentationRow.Message
        assertTrue("terminal settled assistant shows footer", assistantRow.showAssistantFooter)
        val foldRow = collapsed[1] as ThreadFeedPresentationRow.RunFold
        assertEquals("Worked for 1.1s", foldRow.label)
        assertFalse(foldRow.expanded)
        assertEquals(1, foldRow.hiddenItemCount)
        assertTrue(collapsed[2] is ThreadFeedPresentationRow.Message)

        // Expanded fold (Screenshot 1): reveals Thought micro-glyph row
        val expanded = buildThreadFeedPresentation(
            itemsNewestFirst = itemsNewestFirst,
            runBoundaries = boundaries,
            isStreaming = false,
            expandedRunFoldIds = setOf(foldRow.foldId),
            expandedWorkGroupIds = emptySet(),
            expandedSubagentGroupIds = emptySet(),
            expandedToolCallIds = emptySet(),
        )
        assertEquals(4, expanded.size)
        val thoughtRow = expanded[1] as ThreadFeedPresentationRow.WorkActivity
        assertEquals(WorkLogMicroGlyphKind.THOUGHT, thoughtRow.glyph)
        assertEquals("Check CI, signed builds and release notes before Friday.", thoughtRow.label)
        assertTrue(thoughtRow.canExpand)
        assertFalse(thoughtRow.failed)
        assertEquals("Thought", resolveWorkLogRowLabel(thoughtRow.item, expanded = true))
    }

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
    }

    @Test
    fun severeProviderErrorRemainsVisibleOutsideRunFold() {
        val rawPage = """
            {
              "lines": [
                {"seq": 1, "type": "run.started", "runId": "run-err", "at": "2026-12-20T10:06:00.000Z"},
                {"seq": 2, "type": "item.completed", "runId": "run-err", "at": "2026-12-20T10:06:01.000Z", "item": {"id": "err-1", "type": "error", "status": "failed", "failure": {"class": "provider", "message": "Upstream timeout", "log": "HTTP 504"}}},
                {"seq": 3, "type": "run.finished", "runId": "run-err", "at": "2026-12-20T10:06:01.000Z"}
              ]
            }
        """.trimIndent()
        val page = LiveGoatCoreClientFeedParser.parseThreadPage(rawPage)
        val rows = buildThreadFeedPresentation(
            itemsNewestFirst = page.items,
            runBoundaries = page.runBoundaries,
            isStreaming = false,
            expandedRunFoldIds = emptySet(),
            expandedWorkGroupIds = emptySet(),
            expandedSubagentGroupIds = emptySet(),
            expandedToolCallIds = emptySet(),
        )
        assertTrue("severe error must not be hidden behind a run fold", rows.none { it is ThreadFeedPresentationRow.RunFold })
        val errRow = rows.filterIsInstance<ThreadFeedPresentationRow.WorkActivity>().single()
        assertEquals(WorkLogMicroGlyphKind.ERROR, errRow.glyph)
        assertTrue(errRow.item.toolCall?.isSevereError == true)
        assertEquals("HTTP 504", errRow.item.toolCall?.errorLog)
        assertFalse(errRow.canExpand)
    }

    // ---- 3: Subagents group expansion & floating capsule pill ----

    @Test
    fun subagentsParseGroupSummarizeAndDeriveFloatingPill() {
        val rawPage = """
            {
              "lines": [
                {"seq": 1, "type": "item.completed", "at": "2026-12-20T10:06:00.000Z", "item": {"id": "u1", "type": "user_message", "text": "Split audit [golden:subagents]"}},
                {"seq": 2, "type": "run.started", "runId": "run-sub", "at": "2026-12-20T10:06:00.000Z"},
                {"seq": 3, "type": "item.completed", "runId": "run-sub", "at": "2026-12-20T10:06:00.010Z", "item": {"id": "sub-1", "type": "subagent", "subagentId": "sa-1", "title": "Inspect the demo", "status": "completed", "driver": "codex", "model": "Codex", "startedAt": "2026-12-20T10:06:00.000Z", "completedAt": "2026-12-20T10:06:00.005Z", "result": "Inspection complete."}},
                {"seq": 4, "type": "item.completed", "runId": "run-sub", "at": "2026-12-20T10:06:00.012Z", "item": {"id": "sub-2", "type": "subagent", "subagentId": "sa-2", "title": "Verify retry backoff", "status": "completed", "driver": "codex", "model": "Codex", "startedAt": "2026-12-20T10:06:00.000Z", "completedAt": "2026-12-20T10:06:00.012Z", "result": "Backoff verified."}},
                {"seq": 5, "type": "item.completed", "runId": "run-sub", "at": "2026-12-20T10:06:00.249Z", "item": {"id": "a1", "type": "assistant_message", "text": "Both helpers finished."}},
                {"seq": 6, "type": "run.finished", "runId": "run-sub", "at": "2026-12-20T10:06:00.249Z"}
              ]
            }
        """.trimIndent()

        val page = LiveGoatCoreClientFeedParser.parseThreadPage(rawPage)
        val rows = buildThreadFeedPresentation(
            itemsNewestFirst = page.items,
            runBoundaries = page.runBoundaries,
            isStreaming = false,
            expandedRunFoldIds = setOf("run-sub"),
            expandedWorkGroupIds = emptySet(),
            expandedSubagentGroupIds = setOf("sub:sub-1"),
            expandedToolCallIds = emptySet(),
        )
        val fold = rows.filterIsInstance<ThreadFeedPresentationRow.RunFold>().single()
        assertEquals("Worked for 249ms", fold.label)

        val group = rows.filterIsInstance<ThreadFeedPresentationRow.SubagentGroup>().single()
        assertEquals(2, group.subagents.size)
        assertTrue(group.expanded)
        assertEquals("2 done", summarizeSubagentStatuses(group.subagents.map { it.status }))
        assertEquals("12ms", subagentGroupElapsedLabel(group.subagents))
        assertEquals("5ms", group.subagents[0].durationLabel)

        val pill = deriveThreadSubagentPill(page.items)
        assertNotNull(pill)
        assertEquals("2 done", pill!!.label)
        assertEquals("2 agents done", pill.accessibilityLabel)

        // Active subagent switches floating pill to "1/2"
        val workingPill = deriveThreadSubagentPill(
            listOf(
                ThreadFeedItem(
                    id = "s1",
                    kind = ThreadMessageKind.SUBAGENT,
                    authorLabel = "A",
                    body = "",
                    timestampLabel = "now",
                    runId = "r2",
                    subagent = SubagentCallPayload("sa1", "A", SubagentRunStatus.RUNNING),
                ),
                ThreadFeedItem(
                    id = "s2",
                    kind = ThreadMessageKind.SUBAGENT,
                    authorLabel = "B",
                    body = "",
                    timestampLabel = "now",
                    runId = "r2",
                    subagent = SubagentCallPayload("sa2", "B", SubagentRunStatus.COMPLETED),
                ),
            ),
        )
        assertEquals("1/2", workingPill?.label)
        assertEquals("1 of 2 agents working", workingPill?.accessibilityLabel)
    }

    // ---- 5: Tools group aggregation ("Used 2 tools", "Ran 2 commands", etc.) ----

    @Test
    fun adjacentToolsAggregateIntoExpandableWorkGroupToggle() {
        val runId = "run-sim"
        val itemsNewestFirst = listOf(
            ThreadFeedItem(
                id = "a1",
                kind = ThreadMessageKind.ASSISTANT,
                authorLabel = "Assistant",
                body = "The machine row shows the **Online** chip.",
                timestampLabel = "9:49 AM",
                runId = runId,
                createdAtEpochMs = 1_594L,
            ),
            ThreadFeedItem(
                id = "t2",
                kind = ThreadMessageKind.TOOL,
                authorLabel = "goat_screen_run",
                body = "",
                timestampLabel = "9:49 AM",
                runId = runId,
                createdAtEpochMs = 1_400L,
                toolCall = ToolCallPayload(
                    toolName = "goat_screen_run",
                    commandOrPath = "",
                    summary = "Goat_screen_run: phone.screenshot()",
                    outputPreview = "screenshot ok",
                    status = ToolCallStatus.SUCCEEDED,
                    durationLabel = "120ms",
                    itemType = "dynamic_tool",
                ),
            ),
            ThreadFeedItem(
                id = "t1",
                kind = ThreadMessageKind.TOOL,
                authorLabel = "goat_screen_run",
                body = "",
                timestampLabel = "9:49 AM",
                runId = runId,
                createdAtEpochMs = 1_100L,
                toolCall = ToolCallPayload(
                    toolName = "goat_screen_run",
                    commandOrPath = "",
                    summary = "Goat_screen_run: phone.open(\"GOAT Dev iPhone\")",
                    outputPreview = "opened",
                    status = ToolCallStatus.SUCCEEDED,
                    durationLabel = "80ms",
                    itemType = "dynamic_tool",
                ),
            ),
            ThreadFeedItem(
                id = "u1",
                kind = ThreadMessageKind.USER,
                authorLabel = "You",
                body = "[seed:simulator] Open Settings > Machines.",
                timestampLabel = "9:49 AM",
                createdAtEpochMs = 1_000L,
            ),
        )
        val boundaries = listOf(ThreadRunBoundary(runId = runId, startedAtEpochMs = 1_000L, finishedAtEpochMs = 1_594L))

        val rows = buildThreadFeedPresentation(
            itemsNewestFirst = itemsNewestFirst,
            runBoundaries = boundaries,
            isStreaming = false,
            expandedRunFoldIds = setOf(runId),
            expandedWorkGroupIds = setOf("tools:t1"),
            expandedSubagentGroupIds = emptySet(),
            expandedToolCallIds = emptySet(),
        )
        val fold = rows.filterIsInstance<ThreadFeedPresentationRow.RunFold>().single()
        assertEquals("Worked for 594ms", fold.label)

        val group = rows.filterIsInstance<ThreadFeedPresentationRow.WorkGroupToggle>().single()
        assertEquals("Used 2 tools", group.summary)
        assertEquals(2, group.itemCount)
        assertTrue(group.expanded)
        assertEquals(listOf("t1", "t2"), group.items.map { it.id })
    }

    // ---- 6: '/' Slash commands popover ----

    @Test
    fun slashPopoverShowsCommandsSectionAndExecutesBuiltinActions() = runTest(UnconfinedTestDispatcher()) {
        val base = PreviewGoatCoreClient()
        val vm = ThreadViewModel("thread-m3b", base, backgroundScope)

        vm.updateDraftText("/")
        val popover = vm.uiState.value.popoverState
        assertNotNull(popover)
        assertEquals(listOf("Commands"), popover!!.sections.map { it.title })
        val titles = popover.sections.single().rows.map { it.title }
        assertTrue(titles.containsAll(listOf("/model", "/status", "/side", "/btw", "/clear")))

        // Dismiss hides BOTH popoverState and legacy autocompleteSuggestions for the exact active trigger; typing re-opens it.
        vm.dismissPopover()
        assertNull(vm.uiState.value.popoverState)
        assertTrue(vm.uiState.value.autocompleteSuggestions.isEmpty())

        vm.updateDraftText("/mod")
        val filtered = vm.uiState.value.popoverState
        assertNotNull(filtered)
        assertEquals("/model", filtered!!.sections.single().rows.first().title)

        // Selecting /model opens the model picker sheet and removes the trigger token.
        val modelRow = filtered.sections.single().rows.first { it.title == "/model" }
        vm.selectPopoverRow(modelRow)
        assertTrue(vm.uiState.value.showModelPickerSheet)
        assertEquals("", vm.uiState.value.draftText)

        // Selecting /side inserts "/side " cleanly.
        vm.updateDraftText("/side")
        val sideRow = vm.uiState.value.popoverState!!.sections.single().rows.first { it.title == "/side" }
        vm.selectPopoverRow(sideRow)
        assertEquals("/side ", vm.uiState.value.draftText)
    }

    // ---- 7: '@' Capabilities & Categories popover ----

    @Test
    fun bareAtPopoverShowsCapabilitiesAndCategoriesWithPrefixHints() = runTest(UnconfinedTestDispatcher()) {
        val base = PreviewGoatCoreClient()
        val vm = ThreadViewModel("thread-m3b", base, backgroundScope)

        vm.updateDraftText("@")
        val popover = vm.uiState.value.popoverState
        assertNotNull(popover)
        assertEquals(listOf("Capabilities", "Categories"), popover!!.sections.map { it.title })

        val capRows = popover.sections[0].rows
        assertEquals(listOf("Computer", "Browser", "Phone"), capRows.map { it.title })
        assertEquals(
            listOf(ComposerPopoverIcon.COMPUTER, ComposerPopoverIcon.BROWSER, ComposerPopoverIcon.PHONE),
            capRows.map { it.icon },
        )

        val catRows = popover.sections[1].rows
        assertEquals(listOf("Skills", "Apps", "Files", "Threads"), catRows.map { it.title })
        assertEquals(listOf("@skill:", "@app:", "@file:", "@thread:"), catRows.map { it.trailingHint })
        assertTrue(catRows.all { it.keepsMenuOpen })

        // Selecting a category replaces '@' with '@skill:' and keeps the popover open.
        vm.selectPopoverRow(catRows.first())
        assertEquals("@skill:", vm.uiState.value.draftText)
        assertEquals(SuggestionTrigger.MENTION, vm.uiState.value.activeTrigger?.trigger)
        assertNotNull(vm.uiState.value.popoverState)
    }

    // ---- 8: Thread actions menu ----

    @Test
    fun threadActionsMenuIncludesRnEntriesInExactOrderAndSideChatPrefillsComposer() = runTest(UnconfinedTestDispatcher()) {
        val withBoard = wave11fThreadActionMenuItems(
            boardSummary = Wave11FBoardSummary(needsYou = 1, active = 2),
            includeCopyThread = true,
            includeSideChat = true,
            includeComputerUseHistory = true,
        )
        assertEquals(
            listOf(
                Wave11FThreadActionId.BOARD,
                Wave11FThreadActionId.COPY_THREAD,
                Wave11FThreadActionId.FIND_IN_THREAD,
                Wave11FThreadActionId.OPEN_SIDE_CHAT,
                Wave11FThreadActionId.COMPUTER_USE_HISTORY,
            ),
            withBoard.map { it.id },
        )

        val withoutBoard = wave11fThreadActionMenuItems(
            boardSummary = null,
            includeCopyThread = true,
            includeSideChat = true,
            includeComputerUseHistory = true,
        )
        assertEquals(
            listOf(
                Wave11FThreadActionId.COPY_THREAD,
                Wave11FThreadActionId.FIND_IN_THREAD,
                Wave11FThreadActionId.OPEN_SIDE_CHAT,
                Wave11FThreadActionId.COMPUTER_USE_HISTORY,
            ),
            withoutBoard.map { it.id },
        )

        val base = PreviewGoatCoreClient()
        val vm = ThreadViewModel("thread-m3b", base, backgroundScope)
        vm.prepareSideChat()
        assertEquals("/side ", vm.uiState.value.draftText)
    }

    // ---- Duration formatting parity ----

    @Test
    fun durationFormattingMatchesRnTenthsUnderTenSecondsAndClamps9950Ms() {
        assertEquals("281ms", LiveGoatCoreClientFeedParser.formatWorkLogDurationMs(281L))
        assertEquals("594ms", LiveGoatCoreClientFeedParser.formatWorkLogDurationMs(594L))
        assertEquals("1.1s", LiveGoatCoreClientFeedParser.formatWorkLogDurationMs(1_100L))
        assertEquals("4.0s", LiveGoatCoreClientFeedParser.formatWorkLogDurationMs(4_000L))
        assertEquals("9.9s", LiveGoatCoreClientFeedParser.formatWorkLogDurationMs(9_949L))
        assertEquals("10s", LiveGoatCoreClientFeedParser.formatWorkLogDurationMs(9_950L))
        assertEquals("10s", LiveGoatCoreClientFeedParser.formatWorkLogDurationMs(9_999L))
        assertEquals("12s", LiveGoatCoreClientFeedParser.formatWorkLogDurationMs(12_000L))
        assertEquals("1m 15s", LiveGoatCoreClientFeedParser.formatWorkLogDurationMs(75_000L))
        // Legacy formatDurationMs stays backwards-compatible for existing parser tests.
        assertEquals("2s", LiveGoatCoreClientFeedParser.formatDurationMs(2_000L))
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

    @Test
    fun runlessPrefixDoesNotAbsorbSubsequentNamedRunAndReasoningStaysSeparateFromTools() {
        val runId = "run-named"
        val itemsNewestFirst = listOf(
            ThreadFeedItem("a1", ThreadMessageKind.ASSISTANT, "Assistant", "Done.", "10:00 AM", runId = runId, createdAtEpochMs = 2_100L),
            ThreadFeedItem(
                "c1", ThreadMessageKind.TOOL, "shell", "", "10:00 AM", runId = runId, createdAtEpochMs = 1_800L,
                toolCall = ToolCallPayload("shell", "ls", "ls", "ok", ToolCallStatus.SUCCEEDED, "10ms", itemType = "command_execution"),
            ),
            ThreadFeedItem(
                "r1", ThreadMessageKind.TOOL, "Reasoning", "", "10:00 AM", runId = runId, createdAtEpochMs = 1_400L,
                toolCall = ToolCallPayload("reasoning", "", "Plan command", "Plan command", ToolCallStatus.SUCCEEDED, "10ms", itemType = "reasoning"),
                isReasoning = true,
            ),
            ThreadFeedItem("sys0", ThreadMessageKind.SYSTEM, "System", "Notice", "10:00 AM", runId = null, createdAtEpochMs = 1_000L),
        )
        val boundaries = listOf(ThreadRunBoundary(runId = runId, startedAtEpochMs = 1_000L, finishedAtEpochMs = 2_100L))

        val rows = buildThreadFeedPresentation(
            itemsNewestFirst = itemsNewestFirst,
            runBoundaries = boundaries,
            isStreaming = false,
            expandedRunFoldIds = setOf(runId),
            expandedWorkGroupIds = emptySet(),
            expandedSubagentGroupIds = emptySet(),
            expandedToolCallIds = emptySet(),
        )
        val fold = rows.filterIsInstance<ThreadFeedPresentationRow.RunFold>().single()
        assertEquals("Worked for 1.1s", fold.label)
        assertTrue("reasoning + 1 command must not collapse into Used 2 tools", rows.none { it is ThreadFeedPresentationRow.WorkGroupToggle })
        val activities = rows.filterIsInstance<ThreadFeedPresentationRow.WorkActivity>()
        assertEquals(2, activities.size)
        assertTrue(activities.any { it.glyph == WorkLogMicroGlyphKind.THOUGHT })
        assertTrue(activities.any { it.glyph == WorkLogMicroGlyphKind.COMMAND })
    }

    @Test
    fun revealLatestSubagentsExpandsBothFoldedRunAndSubagentGroupAtomically() = runTest(UnconfinedTestDispatcher()) {
        val runId = "run-sub-folded"
        val snapshot = ThreadDetailSnapshot(
            threadId = "thr-sub",
            title = "Subagents",
            environmentName = "Mac",
            modelLabel = "Codex",
            isStreaming = false,
            runBoundaries = listOf(ThreadRunBoundary(runId, 1_000L, 1_249L)),
            items = listOf(
                ThreadFeedItem("a1", ThreadMessageKind.ASSISTANT, "Assistant", "Complete.", "10:06 AM", runId = runId, createdAtEpochMs = 1_249L),
                ThreadFeedItem(
                    "sub-2", ThreadMessageKind.SUBAGENT, "Verify", "", "10:06 AM", runId = runId, createdAtEpochMs = 1_012L,
                    subagent = SubagentCallPayload("sa-2", "Verify", SubagentRunStatus.COMPLETED, durationLabel = "7ms"),
                ),
                ThreadFeedItem(
                    "sub-1", ThreadMessageKind.SUBAGENT, "Inspect", "", "10:06 AM", runId = runId, createdAtEpochMs = 1_005L,
                    subagent = SubagentCallPayload("sa-1", "Inspect", SubagentRunStatus.COMPLETED, durationLabel = "5ms"),
                ),
                ThreadFeedItem("u1", ThreadMessageKind.USER, "You", "Run helpers", "10:06 AM", createdAtEpochMs = 1_000L),
            ),
        )
        val base = PreviewGoatCoreClient()
        val client = object : GoatCoreClient by base {
            override fun observeThread(threadId: String): StateFlow<ThreadDetailSnapshot?> = MutableStateFlow(snapshot)
        }
        val vm = ThreadViewModel("thr-sub", client, backgroundScope)

        // Initially folded: SubagentGroup hidden behind collapsed RunFold
        assertTrue(vm.uiState.value.presentationRows.none { it is ThreadFeedPresentationRow.SubagentGroup })

        // Single call expands BOTH enclosing fold AND subagent group
        val key = vm.revealLatestSubagents()
        assertEquals("subagent-group:sub:sub-1", key)
        val subGroup = vm.uiState.value.presentationRows.filterIsInstance<ThreadFeedPresentationRow.SubagentGroup>().single()
        assertTrue(subGroup.expanded)
        assertEquals(2, subGroup.subagents.size)
    }

    // ---- ViewModel toggle state persists & updates presentationRows ----

    @Test
    fun viewModelTogglesRunFoldWorkGroupAndSubagentGroup() = runTest(UnconfinedTestDispatcher()) {
        val runId = "run-toggle"
        val customSnapshot = ThreadDetailSnapshot(
            threadId = "thr-w3b",
            title = "Release readiness",
            environmentName = "Mac Studio",
            modelLabel = "Claude Sonnet 4",
            isStreaming = false,
            runBoundaries = listOf(ThreadRunBoundary(runId, 1_000L, 2_100L)),
            items = listOf(
                ThreadFeedItem("a1", ThreadMessageKind.ASSISTANT, "Assistant", "Ready.", "9:49 AM", runId = runId, createdAtEpochMs = 2_100L),
                ThreadFeedItem(
                    "t2", ThreadMessageKind.TOOL, "shell", "", "9:49 AM", runId = runId, createdAtEpochMs = 1_900L,
                    toolCall = ToolCallPayload("shell", "echo 2", "echo 2", "2", ToolCallStatus.SUCCEEDED, "10ms", itemType = "command_execution"),
                ),
                ThreadFeedItem(
                    "t1", ThreadMessageKind.TOOL, "shell", "", "9:49 AM", runId = runId, createdAtEpochMs = 1_500L,
                    toolCall = ToolCallPayload("shell", "echo 1", "echo 1", "1", ToolCallStatus.SUCCEEDED, "10ms", itemType = "command_execution"),
                ),
                ThreadFeedItem("u1", ThreadMessageKind.USER, "You", "Check release", "9:49 AM", createdAtEpochMs = 1_000L),
            ),
        )
        val base = PreviewGoatCoreClient()
        val client = object : GoatCoreClient by base {
            override fun observeThread(threadId: String): StateFlow<ThreadDetailSnapshot?> =
                MutableStateFlow(customSnapshot)
        }
        val vm = ThreadViewModel("thr-w3b", client, backgroundScope)

        // Initially collapsed behind RunFold
        assertTrue(vm.uiState.value.presentationRows.any { it is ThreadFeedPresentationRow.RunFold && !it.expanded })
        assertTrue(vm.uiState.value.presentationRows.none { it is ThreadFeedPresentationRow.WorkGroupToggle })

        // Expand RunFold -> reveals "Ran 2 commands" WorkGroupToggle
        vm.toggleRunFold(runId)
        val toggle = vm.uiState.value.presentationRows.filterIsInstance<ThreadFeedPresentationRow.WorkGroupToggle>().single()
        assertEquals("Ran 2 commands", toggle.summary)
        assertFalse(toggle.expanded)

        // Expand WorkGroupToggle
        vm.toggleWorkGroup(toggle.groupId)
        val expandedToggle = vm.uiState.value.presentationRows.filterIsInstance<ThreadFeedPresentationRow.WorkGroupToggle>().single()
        assertTrue(expandedToggle.expanded)
    }
}
