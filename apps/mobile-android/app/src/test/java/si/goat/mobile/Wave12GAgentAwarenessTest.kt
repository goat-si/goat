package si.goat.mobile

import java.io.File
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.setMain
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import si.goat.mobile.core.ForceStopOutcome
import si.goat.mobile.core.ForceStopResult
import si.goat.mobile.features.agentawareness.AgentAwarenessRepository
import si.goat.mobile.features.agentawareness.AgentAwarenessViewModel
import si.goat.mobile.features.agentawareness.BackgroundTask
import si.goat.mobile.features.agentawareness.CapsuleStopKind
import si.goat.mobile.features.agentawareness.CapsuleStopPolicy
import si.goat.mobile.features.agentawareness.ComposerTriggerAction
import si.goat.mobile.features.agentawareness.ComposerTriggerDetector
import si.goat.mobile.features.agentawareness.ComposerTriggerKind
import si.goat.mobile.features.agentawareness.ComposerTriggerMenuLogic
import si.goat.mobile.features.agentawareness.MentionKind
import si.goat.mobile.features.agentawareness.MentionQuery
import si.goat.mobile.features.agentawareness.ProviderSlashCommand
import si.goat.mobile.features.agentawareness.PullRequestCandidate
import si.goat.mobile.features.agentawareness.RunStopState
import si.goat.mobile.features.agentawareness.SlashCommandContext
import si.goat.mobile.features.agentawareness.StopOutcome
import si.goat.mobile.features.agentawareness.SubagentEntry
import si.goat.mobile.features.agentawareness.SubagentRoster
import si.goat.mobile.features.agentawareness.SubagentStatus
import si.goat.mobile.features.agentawareness.TriggerCandidate
import si.goat.mobile.features.agentawareness.TurnRun

@OptIn(ExperimentalCoroutinesApi::class)
class Wave12GAgentAwarenessTest {

    @Before
    fun setUpMain() {
        Dispatchers.setMain(UnconfinedTestDispatcher())
    }

    @After
    fun tearDownMain() {
        Dispatchers.resetMain()
    }

    // ---------------------------------------------------------------------------------------------
    // 1. Agent awareness (threadSubagents.ts, floating-working-status.ts, composerTriggerParity.ts)
    // ---------------------------------------------------------------------------------------------

    private fun agent(
        id: String,
        runId: String?,
        status: SubagentStatus,
        startedAt: Long? = null,
        updatedAt: Long = 0,
        workflow: String? = null,
    ) = SubagentEntry(id = id, label = id, runId = runId, status = status, startedAtMs = startedAt, updatedAtMs = updatedAt, workflow = workflow)

    @Test
    fun pillShowsLiveOverRosterWhileWorkingThenSettledDoneWithSingularPlural() {
        val runs = listOf(TurnRun(id = "r1", ordinal = 1, startedAtMs = 10, active = true))
        val one = SubagentRoster.derive(runs, listOf(agent("a", "r1", SubagentStatus.RUNNING, startedAt = 11)))
        assertEquals("1/1", SubagentRoster.pillSegment(one)?.label)
        assertEquals("1 of 1 agent working", SubagentRoster.pillSegment(one)?.accessibilityLabel)

        val three = SubagentRoster.derive(
            runs,
            listOf(
                agent("a", "r1", SubagentStatus.RUNNING, startedAt = 11),
                agent("b", "r1", SubagentStatus.COMPLETED, startedAt = 12),
                agent("c", "r1", SubagentStatus.WAITING, startedAt = 13),
            ),
        )!!
        assertEquals(2, three.liveCount)
        assertEquals(1, three.settledCount)
        assertEquals("2/3", SubagentRoster.pillSegment(three)?.label)
        assertEquals("2 of 3 agents working", SubagentRoster.pillSegment(three)?.accessibilityLabel)

        // idle counts in the denominator, never in the done count
        val settled = SubagentRoster.derive(
            listOf(TurnRun(id = "r1", ordinal = 1, startedAtMs = 10)),
            listOf(
                agent("a", "r1", SubagentStatus.COMPLETED, startedAt = 11),
                agent("b", "r1", SubagentStatus.IDLE, startedAt = 12),
            ),
        )
        assertEquals("1 done", SubagentRoster.pillSegment(settled)?.label)
        assertEquals("1 agent done", SubagentRoster.pillSegment(settled)?.accessibilityLabel)
    }

    @Test
    fun rosterDropsRolledBackRunsOrdersByStartAndLaterAgentlessTurnHidesPill() {
        val runs = listOf(
            TurnRun(id = "r1", ordinal = 1, startedAtMs = 10),
            TurnRun(id = "r2", ordinal = 2, startedAtMs = 20, rolledBack = true),
        )
        val turn = SubagentRoster.derive(
            runs,
            listOf(
                agent("z", "r1", SubagentStatus.COMPLETED, startedAt = 15),
                agent("y", "r1", SubagentStatus.FAILED, startedAt = 12),
                agent("x", "r2", SubagentStatus.RUNNING, startedAt = 21),
            ),
        )!!
        assertEquals(listOf("y", "z"), turn.subagents.map { it.id })
        assertEquals("2 done", SubagentRoster.pillSegment(turn)?.label)

        val later = listOf(TurnRun(id = "r1", ordinal = 1, startedAtMs = 10), TurnRun(id = "r3", ordinal = 3, startedAtMs = 30))
        val stale = SubagentRoster.derive(later, listOf(agent("z", "r1", SubagentStatus.COMPLETED, startedAt = 15, updatedAt = 16)))
        assertNull(SubagentRoster.pillSegment(stale))
        val workflow = SubagentRoster.derive(
            later,
            listOf(agent("w", "r1", SubagentStatus.COMPLETED, startedAt = 15, updatedAt = 16, workflow = "wf")),
        )
        assertEquals("1 done", SubagentRoster.pillSegment(workflow)?.label)
        assertNull(SubagentRoster.derive(later, emptyList()))
    }

    @Test
    fun capsuleStatusPrecedenceStopAndForceStopRules() {
        // healthy working turn: "Working …" label and no Stop on the capsule
        assertNull(CapsuleStopPolicy.resolve(runStop = null, background = emptyList(), stopping = false, canOperate = true, working = true))
        assertEquals("Working 12s", CapsuleStopPolicy.statusLabel(null, emptyList(), workingStartedAtMs = 0, nowMs = 12_999))
        assertEquals("Working 3m 04s", CapsuleStopPolicy.workingLabel(0, 184_000))
        assertEquals("Working 0s", CapsuleStopPolicy.workingLabel(5_000, 1_000))
        assertEquals("Working 1h 1m 0s", CapsuleStopPolicy.workingLabel(0, 3_660_000))

        val tasks = listOf(
            BackgroundTask(id = "t1", label = "lint", kind = "subagent", childThreadId = "c1"),
            BackgroundTask(id = "t2", label = "test", kind = "subagent", childThreadId = "c2"),
            BackgroundTask(id = "t3", label = "watch", kind = "command", childThreadId = null),
        )
        // background work does not preempt a working turn
        assertNull(CapsuleStopPolicy.resolve(null, tasks, stopping = false, canOperate = true, working = true))
        assertEquals("Working 1s", CapsuleStopPolicy.statusLabel(null, tasks, workingStartedAtMs = 0, nowMs = 1_000))

        val stop = CapsuleStopPolicy.resolve(null, tasks, stopping = false, canOperate = true)!!
        assertEquals(CapsuleStopKind.BACKGROUND_STOP, stop.kind)
        assertEquals("Stop", stop.label)
        assertEquals("Stop background work", stop.accessibilityLabel)
        assertTrue(stop.enabled)
        assertEquals("Running · lint +2", CapsuleStopPolicy.statusLabel(null, tasks))
        assertEquals("Waiting · lint +2", CapsuleStopPolicy.statusLabel(null, tasks, backgroundWaiting = true))
        val prWatch = listOf(BackgroundTask(id = "pull-request-watch:42", label = "Watching pull request #42", kind = "monitor", childThreadId = null),
            BackgroundTask(id = "t9", label = "build", kind = "command", childThreadId = null))
        assertEquals("Running · PR #42 +1", CapsuleStopPolicy.statusLabel(null, prWatch))
        val stoppingAction = CapsuleStopPolicy.resolve(null, tasks, stopping = true, canOperate = true)!!
        assertEquals("Stopping...", stoppingAction.label)
        assertFalse(stoppingAction.enabled)
        assertFalse(CapsuleStopPolicy.resolve(null, tasks, stopping = false, canOperate = false)!!.enabled)

        // stop in flight and still honored: no button; unresponsive + permitted + supported: Force stop
        val honoring = RunStopState(runId = "r1", unresponsive = false, forceStopSupported = true)
        assertNull(CapsuleStopPolicy.resolve(honoring, tasks, stopping = false, canOperate = true, working = true))
        assertEquals("Stopping…", CapsuleStopPolicy.statusLabel(honoring, tasks, workingStartedAtMs = 0, nowMs = 5_000))
        val stuck = RunStopState(runId = "r1", unresponsive = true, forceStopSupported = true, canForceStop = true)
        val force = CapsuleStopPolicy.resolve(stuck, emptyList(), stopping = false, canOperate = true)!!
        assertEquals(CapsuleStopKind.FORCE_STOP, force.kind)
        assertEquals("Force stop", force.label)
        assertEquals("Force stop the agent", force.accessibilityLabel)
        assertTrue(force.enabled)
        assertEquals("Force stopping...", CapsuleStopPolicy.resolve(stuck.copy(forceStopping = true), emptyList(), false, true)!!.label)
        assertFalse(CapsuleStopPolicy.resolve(stuck.copy(forceStopping = true), emptyList(), false, true)!!.enabled)
        assertEquals("Not responding to Stop", CapsuleStopPolicy.statusLabel(stuck, emptyList()))
        assertNull(CapsuleStopPolicy.resolve(stuck.copy(forceStopSupported = false), emptyList(), false, true))
        assertNull(CapsuleStopPolicy.resolve(stuck.copy(canForceStop = false), emptyList(), false, true))
        assertEquals("Force stop the agent?", CapsuleStopPolicy.FORCE_STOP_CONFIRM_TITLE)

        // idle parent: interrupt subagent children then parent; busy parent or no tasks: only parent
        assertEquals(listOf("c1", "c2", "p"), CapsuleStopPolicy.backgroundStopThreadIds("p", parentBusy = false, tasks = tasks))
        assertEquals(listOf("p"), CapsuleStopPolicy.backgroundStopThreadIds("p", parentBusy = true, tasks = tasks))
        assertEquals(listOf("p"), CapsuleStopPolicy.backgroundStopThreadIds("p", parentBusy = false, tasks = emptyList()))

        assertNull(CapsuleStopPolicy.stopFailureSummary(listOf(StopOutcome("c1", "lint", success = true))))
        assertEquals(
            "Stopped 1 of 3; could not stop test: boom; this thread",
            CapsuleStopPolicy.stopFailureSummary(
                listOf(
                    StopOutcome("c1", "lint", success = true),
                    StopOutcome("c2", "test", success = false, detail = "boom"),
                    StopOutcome("p", "this thread", success = false),
                ),
            ),
        )
        assertEquals(
            "Could not stop lint; test",
            CapsuleStopPolicy.stopFailureSummary(listOf(StopOutcome("c1", "lint", false), StopOutcome("c2", "test", false))),
        )
        assertEquals("nope", CapsuleStopPolicy.stopFailureSummary(listOf(StopOutcome("p", "this thread", false, "nope"))))
    }

    // composerTriggerParity.test.ts:15-98
    @Test
    fun triggerDetectionBoundariesSpacesCurrencyPathsAndCodeSuppression() {
        val at = ComposerTriggerDetector.detect("hi @vis", 7)!!
        assertEquals(ComposerTriggerKind.PATH, at.kind)
        assertEquals("vis", at.query)
        assertEquals(3, at.rangeStart)
        assertEquals(7, at.rangeEnd)
        assertEquals("pr 123", ComposerTriggerDetector.detect("(@pr 123", 8)?.query)
        assertEquals("visual studio code", ComposerTriggerDetector.detect("@visual studio code", 19)?.query)
        assertNull(ComposerTriggerDetector.detect("@a b c d", 8)) // three spaces
        assertNull(ComposerTriggerDetector.detect("@a  b", 5)) // double space
        assertNull(ComposerTriggerDetector.detect("@a\nb", 4)) // newline
        assertNull(ComposerTriggerDetector.detect("a@b.com", 7))
        assertNull(ComposerTriggerDetector.detect("@x", 0))

        assertEquals(ComposerTriggerKind.SKILL, ComposerTriggerDetector.detect("run \$cxc", 8)?.kind)
        assertEquals("cxc", ComposerTriggerDetector.detect("(\$cxc", 5)?.query)
        assertEquals("", ComposerTriggerDetector.detect("\$", 1)?.query)
        assertEquals("_skill", ComposerTriggerDetector.detect("\$_skill", 7)?.query)
        assertEquals(ComposerTriggerKind.SKILL, ComposerTriggerDetector.detect("€abc", 4)?.kind)
        listOf("\$5", "\$10k", "\$9.99", "\$!", "foo\$bar", "(\$5)").forEach { text ->
            assertNull("must not trigger: $text", ComposerTriggerDetector.detect(text, text.length)?.takeIf { it.kind == ComposerTriggerKind.SKILL })
        }
        assertTrue(ComposerTriggerDetector.isCurrencyAmountQuery("10k."))
        assertFalse(ComposerTriggerDetector.isCurrencyAmountQuery("cxc"))

        val slash = ComposerTriggerDetector.detect("/mod", 4)!!
        assertEquals(ComposerTriggerKind.SLASH_COMMAND, slash.kind)
        assertEquals("mod", slash.query)
        assertNull(ComposerTriggerDetector.detect("/usr/bin", 4))
        assertNull(ComposerTriggerDetector.detect("/dir/file", 9))
        assertNull(ComposerTriggerDetector.detect("./file", 6))
        assertEquals(ComposerTriggerKind.PULL_REQUEST, ComposerTriggerDetector.detect("fix #12", 7)?.kind)
        assertEquals("12", ComposerTriggerDetector.detect("fix #12", 7)?.query)

        assertNull(ComposerTriggerDetector.detect("see `@x", 7))
        assertNull(ComposerTriggerDetector.detect("```\n@fi", 7))
        assertTrue(ComposerTriggerDetector.isCursorInMarkdownCode("```kotlin\nval a", 15))
        assertFalse(ComposerTriggerDetector.isCursorInMarkdownCode("`a` @x", 6))
        assertEquals("x", ComposerTriggerDetector.detect("`a` @x", 6)?.query)
        assertEquals("x", ComposerTriggerDetector.detect("```\ncode\n```\n@x", 15)?.query)
    }

    @Test
    fun mentionPrefixesCategoriesRankingCapsAndFolding() {
        assertEquals(MentionQuery(MentionKind.FILE, "main"), ComposerTriggerMenuLogic.parseMentionQuery("files:main"))
        assertEquals(MentionKind.THREAD, ComposerTriggerMenuLogic.parseMentionQuery("Thread:x").kind)
        assertEquals(MentionQuery(null, "foo:bar"), ComposerTriggerMenuLogic.parseMentionQuery("foo:bar"))

        val categories = ComposerTriggerMenuLogic.bareAtCategories()
        assertEquals("Categories", categories.label)
        assertEquals(listOf("Skills", "Apps", "Files", "Threads"), categories.rows.map { it.title })
        assertEquals(listOf("@skill:", "@app:", "@file:", "@thread:"), categories.rows.map { it.insertText })
        assertEquals("Search files and folders in this workspace", categories.rows[2].description)
        assertTrue(categories.rows.all { it.keepsMenuOpen })

        assertEquals("cafe", ComposerTriggerMenuLogic.foldSearchText("Café"))
        assertEquals(1.0, ComposerTriggerMenuLogic.scoreText("readme", "README")!!, 1e-9)
        assertEquals(0.92, ComposerTriggerMenuLogic.scoreText("read", "readme.md")!!, 1e-9)
        assertTrue(ComposerTriggerMenuLogic.scoreText("tvm", "ThreadViewModel")!! >= 0.78)
        assertTrue(ComposerTriggerMenuLogic.scoreText("ㅎㄱ", "한국어")!! >= 0.84)
        assertNull(ComposerTriggerMenuLogic.scoreText("zzz", "readme"))
        assertNull(ComposerTriggerMenuLogic.scoreText("read zzz", "readme notes"))

        val files = (1..5).map { TriggerCandidate(id = "f$it", kind = MentionKind.FILE, title = "app$it.kt", insertText = "app$it.kt") }
        val threads = (1..5).map { TriggerCandidate(id = "t$it", kind = MentionKind.THREAD, title = "app thread $it", insertText = "t$it") }
        val skills = (1..5).map { TriggerCandidate(id = "s$it", kind = MentionKind.SKILL, title = "app-skill$it", insertText = "s$it") }
        val ranked = ComposerTriggerMenuLogic.rankMentions(MentionQuery(null, "app"), files + threads + skills, nowMs = 0)
        assertEquals(8, ranked.sumOf { it.rows.size })
        assertTrue(ranked.all { it.rows.size <= 3 })
        assertEquals("Skills", ranked.first().label)
        val prefixed = ComposerTriggerMenuLogic.rankMentions(MentionQuery(MentionKind.FILE, "app"), files + threads, nowMs = 0)
        assertEquals(listOf("Files & folders"), prefixed.map { it.label })
        assertEquals(5, prefixed.single().rows.size)

        val model = TriggerCandidate(id = "m1", kind = MentionKind.MODEL, title = "gpt", insertText = "gpt")
        assertTrue(ComposerTriggerMenuLogic.rankMentions(MentionQuery(null, "g"), listOf(model), nowMs = 0).isEmpty())
        assertEquals(1, ComposerTriggerMenuLogic.rankMentions(MentionQuery(null, "gp"), listOf(model), nowMs = 0).sumOf { it.rows.size })
    }

    @Test
    fun slashMenuGatingEmptyCopyFileLinksAndCleanReplacement() {
        val bareTitles = ComposerTriggerMenuLogic.slashCommands("", SlashCommandContext(atMessageStart = false)).flatMap { it.rows }.map { it.title }
        assertTrue(bareTitles.containsAll(listOf("/model", "/status")))
        assertFalse(bareTitles.contains("/board"))
        assertFalse(bareTitles.contains("/fork"))
        val ctx = SlashCommandContext(
            atMessageStart = true, offersBoard = true, offersPlanMode = true, offersFork = true, offersClear = true, offersSideChat = true,
            providerCommands = listOf(ProviderSlashCommand("review", "Review changes"), ProviderSlashCommand("fork", "provider fork")),
        )
        val full = ComposerTriggerMenuLogic.slashCommands("", ctx).flatMap { it.rows }
        assertEquals(ComposerTriggerAction.SET_PLAN_MODE, full.first { it.title == "/plan" }.action)
        assertEquals(ComposerTriggerAction.CLEAR, full.first { it.title == "/clear" }.action)
        assertEquals(ComposerTriggerAction.OPEN_BOARD, full.first { it.title == "/board" }.action)
        assertEquals("Switch model", full.first { it.title == "/model" }.description)
        assertEquals("Show session status", full.first { it.title == "/status" }.description)
        assertEquals("/side ", full.first { it.title == "/side" }.insertText)
        assertEquals("Same as /side", full.first { it.title == "/btw" }.description)
        assertEquals("/review ", full.first { it.title == "/review" }.insertText)
        assertEquals(1, full.count { it.title == "/fork" }) // provider fork skipped when GOAT offers fork
        val notStart = ComposerTriggerMenuLogic.slashCommands("", ctx.copy(atMessageStart = false)).flatMap { it.rows }.map { it.title }
        assertFalse(notStart.contains("/side"))
        assertFalse(notStart.contains("/review"))
        assertTrue(notStart.contains("/plan"))
        val filtered = ComposerTriggerMenuLogic.slashCommands("mod", SlashCommandContext(atMessageStart = true)).flatMap { it.rows }
        assertEquals("/model", filtered.first().title)

        assertEquals("No skills matching \"\$xy\".", ComposerTriggerMenuLogic.emptyMessage(ComposerTriggerKind.SKILL, "xy", loading = false))
        assertEquals("No matching mentions.", ComposerTriggerMenuLogic.emptyMessage(ComposerTriggerKind.PATH, "", loading = false))
        assertEquals("Searching files…", ComposerTriggerMenuLogic.emptyMessage(ComposerTriggerKind.PATH, "a", loading = true))
        assertEquals("Loading…", ComposerTriggerMenuLogic.emptyMessage(ComposerTriggerKind.SKILL, "a", loading = true))
        assertEquals("No command or skill matching \"/zz\".", ComposerTriggerMenuLogic.emptyMessage(ComposerTriggerKind.SLASH_COMMAND, "zz", false))
        assertEquals("No pull requests matching \"#9\".", ComposerTriggerMenuLogic.emptyMessage(ComposerTriggerKind.PULL_REQUEST, "9", false))

        assertEquals("[My File.kt](src/My%20File.kt)", ComposerTriggerMenuLogic.serializeFileLink("src/My File.kt"))
        val trigger = ComposerTriggerDetector.detect("see @rea now", 8)!!
        val (text, cursor) = ComposerTriggerMenuLogic.replaceTrigger("see @rea now", trigger, "[README.md](README.md)")
        assertEquals("see [README.md](README.md) now", text)
        assertEquals("see [README.md](README.md) ".length, cursor)
    }

    private class FakeAgentRepo : AgentAwarenessRepository {
        val pendingSkills = mutableMapOf<String, CompletableDeferred<List<TriggerCandidate>>>()
        val interrupted = mutableListOf<String>()
        val forceStopped = mutableListOf<String>()
        var failIds = setOf<String>()
        override suspend fun mentionCandidates(query: MentionQuery) =
            listOf(TriggerCandidate(id = "f1", kind = MentionKind.FILE, title = "README.md", insertText = "README.md"))
        override suspend fun skillCandidates(query: String) =
            pendingSkills[query]?.await() ?: listOf(TriggerCandidate(id = "s1", kind = MentionKind.SKILL, title = "cxc-dev", insertText = "\$cxc-dev"))
        override suspend fun interruptThread(threadId: String): Result<Unit> {
            interrupted += threadId
            return if (threadId in failIds) Result.failure(IllegalStateException("nope")) else Result.success(Unit)
        }
        override suspend fun forceStop(runId: String): Result<ForceStopResult> {
            forceStopped += runId
            return Result.success(ForceStopResult(ForceStopOutcome.STOPPED))
        }
    }

    @Test
    fun staleComposerLookupCannotRestoreOldDraft() {
        val repo = FakeAgentRepo()
        val old = CompletableDeferred<List<TriggerCandidate>>()
        repo.pendingSkills["old"] = old
        val vm = AgentAwarenessViewModel(repo, "thread")
        vm.onDraftChanged("\$old", 4)
        vm.onDraftChanged("new", 3)
        old.complete(emptyList())
        assertEquals("new", vm.uiState.value.draft)
        assertEquals(3, vm.uiState.value.cursor)
        assertNull(vm.uiState.value.trigger)
    }

    @Test
    fun agentAwarenessViewModelDrivesMenuActionsStopAndForceStopConfirm() {
        val repo = FakeAgentRepo()
        val vm = AgentAwarenessViewModel(repository = repo, parentThreadId = "p", nowMs = { 0L })
        assertTrue(vm is androidx.lifecycle.ViewModel)

        vm.onDraftChanged("@", 1)
        assertEquals("Categories", vm.uiState.value.sections.first().label)
        vm.selectRow(vm.uiState.value.sections.first().rows.first { it.title == "Files" })
        assertEquals("@file:", vm.uiState.value.draft)
        assertNotNull(vm.uiState.value.trigger)

        vm.onDraftChanged("/mod", 4)
        val model = vm.uiState.value.sections.flatMap { it.rows }.first { it.title == "/model" }
        vm.selectRow(model)
        assertEquals("", vm.uiState.value.draft)
        assertEquals(ComposerTriggerAction.OPEN_MODEL_PICKER, vm.uiState.value.pendingAction)
        vm.consumePendingAction()
        assertNull(vm.uiState.value.pendingAction)

        vm.onDraftChanged("use \$cx", 7)
        val skill = vm.uiState.value.sections.flatMap { it.rows }.first { it.title == "cxc-dev" }
        vm.selectRow(skill)
        assertEquals("use \$cxc-dev ", vm.uiState.value.draft)
        assertNull(vm.uiState.value.trigger)

        val tasks = listOf(
            BackgroundTask(id = "t1", label = "lint", kind = "subagent", childThreadId = "c1"),
            BackgroundTask(id = "t2", label = "test", kind = "subagent", childThreadId = "c2"),
        )
        vm.updateRoster(
            runs = listOf(TurnRun(id = "r1", ordinal = 1, startedAtMs = 1)),
            subagents = listOf(agent("a", "r1", SubagentStatus.RUNNING, startedAt = 2)),
            background = tasks,
            runStop = null,
            parentBusy = false,
        )
        assertEquals("1/1", vm.uiState.value.pill?.label)
        assertEquals("Stop", vm.uiState.value.stopAction?.label)
        repo.failIds = setOf("c2")
        vm.stopBackgroundWork()
        assertEquals(listOf("c1", "c2", "p"), repo.interrupted)
        assertEquals("Stopped 2 of 3; could not stop test: nope", vm.uiState.value.stopMessage)
        assertFalse(vm.uiState.value.stopping)

        vm.updateRoster(
            runs = listOf(TurnRun(id = "r1", ordinal = 1, startedAtMs = 1, active = true)),
            subagents = emptyList(),
            background = emptyList(),
            runStop = RunStopState(runId = "r1", unresponsive = true, forceStopSupported = true, canForceStop = true),
            parentBusy = true,
        )
        assertEquals(CapsuleStopKind.FORCE_STOP, vm.uiState.value.stopAction?.kind)
        vm.requestForceStop()
        assertTrue(vm.uiState.value.confirmForceStop)
        assertTrue(repo.forceStopped.isEmpty())
        vm.cancelForceStop()
        assertFalse(vm.uiState.value.confirmForceStop)
        vm.requestForceStop()
        vm.confirmForceStop()
        assertEquals(listOf("r1"), repo.forceStopped)
        assertFalse(vm.uiState.value.confirmForceStop)
    }

    // use-composer-command-menu.ts:627-658 + composerContext.ts:123-151 (PR rows only from '#', context reference kind review-comment)
    @Test
    fun hashTriggerListsPullRequestRowsAndInsertsContextReference() {
        val repo = object : AgentAwarenessRepository {
            override suspend fun mentionCandidates(query: MentionQuery) = emptyList<TriggerCandidate>()
            override suspend fun skillCandidates(query: String) = emptyList<TriggerCandidate>()
            override suspend fun interruptThread(threadId: String) = Result.success(Unit)
            override suspend fun forceStop(runId: String) =
                Result.success(ForceStopResult(ForceStopOutcome.STOPPED))
            override suspend fun pullRequestCandidates(query: String) = listOf(
                PullRequestCandidate(
                    id = "pr42", number = 42, title = "Fix capsule", description = "goat2_fix",
                    url = "https://github.com/goat-si/goat/pull/42", headBranch = "goat2_fix", baseBranch = "goat2",
                    state = "closed", isDraft = true,
                ),
            )
        }
        val vm = AgentAwarenessViewModel(repository = repo, parentThreadId = "p", nowMs = { 0L })
        vm.onDraftChanged("fix #4", 6)
        assertEquals(ComposerTriggerKind.PULL_REQUEST, vm.uiState.value.trigger?.kind)
        val row = vm.uiState.value.sections.flatMap { it.rows }.single()
        vm.selectRow(row)
        val metadata = requireNotNull(vm.uiState.value.contextRecords.single().pullRequest)
        assertEquals("closed", metadata.state)
        assertTrue(metadata.isDraft)
        val draft = vm.uiState.value.draft
        assertTrue(draft, draft.startsWith("fix [#42](goat-context://v1/review-comment/"))
        assertTrue(draft, draft.endsWith(") "))
        assertNull(vm.uiState.value.trigger)
    }
}
