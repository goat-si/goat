package si.goat.mobile

import android.graphics.Bitmap
import android.graphics.Canvas
import android.os.Handler
import android.os.Looper
import android.view.View
import androidx.activity.ComponentActivity
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.material3.Text
import androidx.compose.runtime.BroadcastFrameClock
import androidx.compose.runtime.Composable
import androidx.compose.runtime.Recomposer
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshots.Snapshot
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.ComposeView
import androidx.compose.ui.platform.ViewRootForTest
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getOrNull
import androidx.compose.ui.text.TextLayoutResult
import androidx.compose.ui.unit.dp
import java.io.File
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.android.asCoroutineDispatcher
import kotlinx.coroutines.launch
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import org.robolectric.shadows.ShadowDialog
import si.goat.mobile.core.ffi.RustLiveWork
import si.goat.mobile.core.ffi.RustNativeStopTarget
import si.goat.mobile.core.ffi.RustWorkflowAgent
import si.goat.mobile.core.ffi.RustWorkflowAgentCounts
import si.goat.mobile.core.ffi.RustWorkflowAgentState
import si.goat.mobile.core.ffi.RustWorkflowFailure
import si.goat.mobile.core.ffi.RustWorkflowPhase
import si.goat.mobile.core.ffi.RustWorkflowPhaseState
import si.goat.mobile.core.ffi.RustWorkflowRun
import si.goat.mobile.core.ffi.RustWorkflowRunStatus
import si.goat.mobile.core.rpc.FeedRowFactsStore
import si.goat.mobile.core.rpc.LiveGoatCoreClientFeedParser
import si.goat.mobile.core.rpc.ThreadLiveWork
import si.goat.mobile.core.rpc.ThreadWakeTrigger
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.features.threads.ThreadFeedSubagent
import si.goat.mobile.features.threads.ThreadFeedSubagentStatus
import si.goat.mobile.features.threads.ThreadMessageKind
import si.goat.mobile.features.threads.detail.ThreadLiveTaskRow
import si.goat.mobile.features.threads.detail.ThreadStopState
import si.goat.mobile.features.threads.detail.ThreadWakeDividerRow
import si.goat.mobile.features.threads.detail.ThreadWorkflowCardView
import si.goat.mobile.features.threads.detail.WorkflowAgentFacts
import si.goat.mobile.features.threads.detail.WorkflowAgentSwitcher
import si.goat.mobile.features.threads.detail.WorkflowMark
import si.goat.mobile.features.threads.detail.WorkflowRowParts
import si.goat.mobile.features.threads.detail.phaseWeight
import si.goat.mobile.features.threads.detail.unshown
import si.goat.mobile.features.threads.detail.wakeText
import si.goat.mobile.features.threads.detail.workflowDuration
import si.goat.mobile.features.threads.detail.workflowSiblings

/** The workflow card, its agents and what woke a turn. WORKFLOW_RENDER_DIR=<folder> writes the renders as PNGs. */
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(sdk = [34], qualifiers = "en-rUS-w390dp-h1400dp-xhdpi")
class ThreadWorkflowCardTest {
    private val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup().visible()
    private val activity: ComponentActivity = controller.get()

    // A recomposer of its own: Compose's shared one can stay stuck after another Robolectric test in the same process.
    private val frames = BroadcastFrameClock()
    private val uiContext = Handler(Looper.getMainLooper()).asCoroutineDispatcher() + frames
    private val recomposer = Recomposer(uiContext)
    private val recomposing = CoroutineScope(uiContext).launch(start = CoroutineStart.UNDISPATCHED) { recomposer.runRecomposeAndApplyChanges() }
    private var frameNanos = 0L

    @After
    fun tearDown() {
        activity.setContentView(View(activity))
        recomposer.cancel()
        recomposing.cancel()
        controller.pause().stop().destroy()
        shadowOf(Looper.getMainLooper()).idle()
    }

    private fun idle() = repeat(10) {
        Snapshot.sendApplyNotifications()
        shadowOf(Looper.getMainLooper()).idle()
        frameNanos += 32_000_000L
        frames.sendFrame(frameNanos)
        shadowOf(Looper.getMainLooper()).idle()
    }

    private fun roots(view: View): List<ViewRootForTest> =
        listOfNotNull(view as? ViewRootForTest) + ((view as? android.view.ViewGroup)?.let { g -> (0 until g.childCount).flatMap { roots(g.getChildAt(it)) } }.orEmpty())

    private fun nodes(): List<SemanticsNode> {
        fun all(node: SemanticsNode): List<SemanticsNode> = listOf(node) + node.children.flatMap(::all)
        return roots(activity.window.decorView).flatMap { all(it.semanticsOwner.rootSemanticsNode) }
    }

    private fun words(node: SemanticsNode): List<String> =
        node.config.getOrNull(SemanticsProperties.Text).orEmpty().map { it.text } + node.config.getOrNull(SemanticsProperties.ContentDescription).orEmpty()

    private fun shows(text: String) = nodes().any { text in words(it) }
    private fun control(text: String) = nodes().last { text in words(it) && SemanticsActions.OnClick in it.config }
    private fun isEnabled(text: String) = SemanticsProperties.Disabled !in control(text).config
    private val dialogs: List<View> get() = ShadowDialog.getShownDialogs().filter { it.isShowing }.mapNotNull { it.window?.decorView }
    private fun dialogNodes(): List<SemanticsNode> {
        fun all(node: SemanticsNode): List<SemanticsNode> = listOf(node) + node.children.flatMap(::all)
        return dialogs.flatMap(::roots).flatMap { all(it.semanticsOwner.rootSemanticsNode) }
    }
    private fun dialogShows(text: String) = dialogNodes().any { text in words(it) }
    private fun dialogClick(text: String) {
        dialogNodes().last { text in words(it) && SemanticsActions.OnClick in it.config }.config[SemanticsActions.OnClick].action?.invoke()
        idle()
    }
    private fun click(text: String) { control(text).config[SemanticsActions.OnClick].action?.invoke(); idle() }

    private fun agent(index: Int, label: String, state: RustWorkflowAgentState, error: String? = null, tool: String? = null) = RustWorkflowAgent(
        index, label, state, agentId = if (state == RustWorkflowAgentState.QUEUED) null else "agent-$index", phaseIndex = 1, model = "opus",
        error = error, lastToolSummary = tool, tokens = 48_200, toolCalls = 12, durationMs = 94_000,
    )

    private fun phase(position: Int, title: String, state: RustWorkflowPhaseState, done: Int, failed: Int, total: Int) =
        RustWorkflowPhase(position - 1, position, 3, title, null, state, done, failed, 0, 0, total)

    private fun run(status: RustWorkflowRunStatus = RustWorkflowRunStatus.RUNNING, ko: Boolean = false): RustWorkflowRun {
        val isActive = status == RustWorkflowRunStatus.RUNNING
        val phases = listOf(
            phase(1, if (ko) "변경 범위 조사" else "Map the change", RustWorkflowPhaseState.COMPLETED, 4, 0, 4),
            phase(2, if (ko) "모바일 화면과 접근성 문구를 함께 검토" else "Review each area", RustWorkflowPhaseState.RUNNING, 2, 1, 7),
            phase(3, if (ko) "결과 정리" else "Summarize", RustWorkflowPhaseState.WAITING, 0, 0, 1),
        )
        val why = if (ko) "테스트 실행이 제한 시간 안에 끝나지 않았어요" else "Tests did not finish in time"
        return RustWorkflowRun(
            taskId = "task-1", name = if (ko) "릴리스 전 전체 코드 검토" else "Release review", status = status, isActive = isActive,
            currentPhase = phases[1], phases = phases, counts = RustWorkflowAgentCounts(12, 2, 2, 6, 1),
            autoOpen = isActive || status == RustWorkflowRunStatus.FAILED,
            visibleAgents = listOf(
                agent(5, if (ko) "안드로이드 화면 검토" else "Review Android", RustWorkflowAgentState.FAILED, error = why),
                agent(4, if (ko) "아이폰 화면과 다크 모드 대비 검토" else "Review iOS", RustWorkflowAgentState.RUNNING, tool = "ThreadFeedRowView.swift"),
                agent(6, if (ko) "보안 검토" else "Review security", RustWorkflowAgentState.RUNNING, tool = "phone_policy.rs"),
                agent(7, if (ko) "문서 검토" else "Review docs", RustWorkflowAgentState.QUEUED),
                agent(8, if (ko) "번역 검토" else "Review copy", RustWorkflowAgentState.QUEUED),
            ),
            moreAgents = listOf(
                agent(0, if (ko) "호스트 조사" else "Map the host", RustWorkflowAgentState.COMPLETED),
                agent(1, if (ko) "웹 조사" else "Map the web app", RustWorkflowAgentState.STOPPED),
            ),
            hiddenCount = 7, failureCount = 1, inlineFailures = listOf(RustWorkflowFailure(5, if (ko) "안드로이드 화면 검토" else "Review Android", why)),
            stopTarget = if (isActive) RustNativeStopTarget("{}", "task-1", "run-1") else null, usageLimitResetsAt = null, interruptionReason = null,
        )
    }

    private fun live(id: String, run: RustWorkflowRun? = null) = RustLiveWork(id, false, "Look up the schema", null, "Read", "schema.sql", null, run)

    private fun show(dark: Boolean = false, content: @Composable () -> Unit) {
        val view = ComposeView(activity)
        view.setParentCompositionContext(recomposer)
        view.setContent {
            GoatNativeTheme(darkTheme = dark) {
                Column(Modifier.fillMaxSize().background(GoatTheme.colors.screen).padding(16.dp), Arrangement.spacedBy(12.dp)) { content() }
            }
        }
        activity.setContentView(view)
        idle()
    }

    // ---- rules ----

    @Test
    fun aStoppedAgentIsNoFailureAndNobodyWorksInAnEndedRun() {
        assertEquals(WorkflowMark.STOPPED, WorkflowMark.of(RustWorkflowAgentState.STOPPED, runIsActive = true))
        assertEquals(WorkflowMark.STOPPED, WorkflowMark.of(RustWorkflowAgentState.RUNNING, runIsActive = false))
        assertEquals(WorkflowMark.STOPPED, WorkflowMark.of(RustWorkflowAgentState.QUEUED, runIsActive = false))
        assertEquals("Every state has a shape of its own", WorkflowMark.entries.size, WorkflowMark.entries.map { it.icon.name }.toSet().size)
    }

    @Test
    fun theStripSharesItsWidthByAgents() = assertEquals(listOf(4f, 7f, 1f), run().phases.map(::phaseWeight))

    @Test
    fun theLiveRunReplacesTheRecordedOneAndItsAgentsDrawOnce() {
        val agents = listOf("task-1", "agent-4", "other").map {
            ThreadFeedSubagent(it, it, ThreadFeedSubagentStatus.RUNNING, "Working", workflowRun = if (it == "task-1") run(RustWorkflowRunStatus.INTERRUPTED) else null)
        }
        val parts = WorkflowRowParts.of(agents, ThreadLiveWork(listOf(live("task-1", run()))))
        assertEquals(listOf(RustWorkflowRunStatus.RUNNING), parts.runs.map { it.status })
        assertEquals(listOf("other"), parts.agents.map { it.id })
        assertEquals(listOf(RustWorkflowRunStatus.INTERRUPTED), WorkflowRowParts.of(agents, ThreadLiveWork()).runs.map { it.status })
    }

    @Test
    fun onlyWorkTheFeedDoesNotShowGetsARowBelow() {
        val work = ThreadLiveWork(listOf(live("task-1", run()), live("agent-4"), live("shown"), live("new")))
        assertEquals(listOf("task-1", "new"), work.unshown(setOf("shown")).map { it.taskId })
        assertEquals(listOf("new"), work.unshown(setOf("shown", "task-1")).map { it.taskId })
    }

    @Test
    fun siblingsKeepTheirStartOrder() = assertEquals(listOf(0, 1, 4, 5, 6, 7, 8), workflowSiblings(run()).map { it.index })

    // ---- the card ----

    @Test
    fun theCardFollowsTheRunUntilAPersonChooses() {
        var shown by mutableStateOf(run())
        show { ThreadWorkflowCardView(shown, stop = null, onOpenAgent = {}) }
        assertTrue(shows("Show 2 more"))
        shown = run(RustWorkflowRunStatus.COMPLETED)
        idle()
        assertFalse(shows("Show 2 more"))
        assertTrue(shows("Tests did not finish in time"))
        click("Release review")
        assertTrue(shows("Show 2 more"))
        click("Show 2 more")
        assertTrue(shows("Map the web app"))
        assertTrue(shows("Agents not listed: 5"))
    }

    @Test
    fun stopIsLargeEnoughAndAsksBeforeItEndsEveryAgent() {
        var asked = 0
        var stop by mutableStateOf(ThreadStopState(isStopping = false, problem = null) { asked += 1 })
        show { ThreadWorkflowCardView(run(), stop, onOpenAgent = {}) }
        val size = control("Stop Release review").size
        val least = (48 * activity.resources.displayMetrics.density).toInt()
        assertTrue("$size is smaller than 48dp", size.width >= least && size.height >= least)
        click("Stop Release review")
        assertEquals("A tap alone stops nothing", 0, asked)
        assertTrue(dialogShows("Stop the work of all agents (12)?"))
        dialogClick("Cancel")
        assertFalse(dialogShows("Cancel"))
        assertEquals(0, asked)
        click("Stop Release review")
        dialogClick("Stop")
        assertEquals(1, asked)
        assertFalse(dialogShows("Cancel"))
        stop = stop.copy(isStopping = true)
        idle()
        assertFalse(isEnabled("Stop Release review"))
    }

    @Test
    fun oneBackgroundTaskStopsAtOnce() {
        var asked = 0
        show { ThreadLiveTaskRow(live("task-2"), ThreadStopState(isStopping = false, problem = null) { asked += 1 }) }
        click("Stop Look up the schema")
        assertEquals(1, asked)
    }

    @Test
    fun theSwitcherGoesToTheAgentsBesideThisOne() {
        var selected = -1
        show { WorkflowAgentSwitcher(workflowSiblings(run()), runIsActive = true, place = 6) { selected = it } }
        assertTrue(shows("Agent 7 of 7 listed"))
        assertFalse(isEnabled("Next agent"))
        click("Previous agent")
        assertEquals(7, selected)
    }

    @Config(sdk = [34], qualifiers = "ko-rKR")
    @Test
    fun aDurationIsInTheWordsOfTheLanguage() {
        val said = listOf(400L, 1_500L, 9_960L, 59_700L, 94_000L, 3_600_000L, 3_725_000L).map { workflowDuration(activity.resources, it) }
        assertEquals(listOf("400밀리초", "1.5초", "10초", "1분 0초", "1분 34초", "1시간", "1시간 2분 5초"), said)
    }

    // ---- turns started by background work, and requests without a run ----

    private val wake = """{"type":"input.accepted","seq":1,"inputId":"in-1","author":"system","text":"Background work ended","at":"2026-12-27T10:00:00Z",
        "trigger":{"taskId":"task-1","workflowName":"Release review","status":"completed","completedAgents":11,"failedAgents":1}}"""

    @Test
    fun aWakeTurnKeepsARowThatNamesItsTrigger() {
        val item = LiveGoatCoreClientFeedParser.parseThreadPage("""{"threadId":"t","lines":[$wake]}""").items.single()
        assertEquals(ThreadMessageKind.SYSTEM, item.kind)
        val trigger = FeedRowFactsStore.of(item.id)?.wake
        assertEquals(ThreadWakeTrigger("Release review", RustWorkflowRunStatus.COMPLETED, 1), trigger)
        show { ThreadWakeDividerRow(trigger!!) }
        assertTrue(shows("Continued after Release review\u00A0· Completed\u00A0· 1 failed"))
        assertNull(ThreadWakeTrigger.of(JSONObject(wake).apply { remove("trigger") }))
    }

    /** Lays the divider's text out at every width a phone can give it. */
    @OptIn(ExperimentalComposeUiApi::class)
    @Test
    fun aLineEndsBetweenKoreanWords() {
        val name = "릴리스 전 전체 코드 검토 후 이어서 진행"
        var layout: TextLayoutResult? = null
        var width by mutableStateOf(90)
        show { Text(wakeText(name, listOf("완료", "1개 실패")), Modifier.width(width.dp), onTextLayout = { layout = it }) }
        val pieces = mutableSetOf<String>()
        for (dp in 95..340 step 5) {
            width = dp
            layout = null
            idle()
            roots(activity.window.decorView).forEach { it.measureAndLayoutForTest() }
            val shown = checkNotNull(layout) { "No layout at $dp dp" }
            val text = shown.layoutInput.text.text
            for (line in 0 until shown.lineCount) pieces += text.substring(shown.getLineStart(line), shown.getLineEnd(line)).replace("\u2060", "").trim()
        }
        val whole = name.split(' ') + listOf("완료\u00A0·", "1개\u00A0실패", "진행\u00A0·", "·")
        assertTrue("It wrapped", pieces.size > 5)
        assertEquals("Lines cut inside a word", emptyList<String>(), pieces.filterNot { line -> line.split(' ').all { it in whole } })
    }

    /** Background work asks without a run, and the request carries its own item. */
    @Test
    fun aRequestWithoutARunShowsItsCard() {
        val root = generateSequence(File("").absoluteFile) { it.parentFile }.first { File(it, "crates/goat2-contracts").isDirectory }
        val question = File(root, "crates/goat2-contracts/tests/fixtures/log_line/request_opened_runless_item.json").readText()
        val approval = """{"type":"request.opened","seq":2,"requestId":"req-2","runId":null,"itemId":null,"kind":"approval","summary":"Run npm test",
            "at":"2026-12-27T10:00:01Z","item":{"id":"ap-2","type":"approval_request","requestId":"req-2","runId":null,"status":"pending",
            "requestKind":"command","prompt":"npm test","threadId":"t"}}"""
        val items = LiveGoatCoreClientFeedParser.parseThreadPage("""{"threadId":"t","lines":[$question,$approval]}""").items
        assertNotNull("The question has its card", items.firstOrNull { it.ask != null })
        assertNotNull("The approval has its card", items.firstOrNull { it.approval != null })
    }

    // ---- evidence ----

    private fun render(name: String, dark: Boolean, ko: Boolean) {
        val stop = ThreadStopState(isStopping = false, problem = null) {}
        show(dark) {
            if (name == "stop") {
                ThreadWorkflowCardView(run(ko = ko), stop, onOpenAgent = {})
            } else if (name == "card") {
                ThreadWorkflowCardView(run(ko = ko), stop, onOpenAgent = {})
                ThreadWorkflowCardView(run(RustWorkflowRunStatus.COMPLETED, ko), null, onOpenAgent = {})
                ThreadLiveTaskRow(live("task-2"), stop)
                ThreadWakeDividerRow(ThreadWakeTrigger("Release review", RustWorkflowRunStatus.COMPLETED, 1))
                if (ko) ThreadWakeDividerRow(ThreadWakeTrigger("릴리스 전 모바일 화면 전체 코드 검토", RustWorkflowRunStatus.COMPLETED, 1))
            } else {
                ThreadWorkflowCardView(run(ko = ko), stop, onOpenAgent = {}, showsAllAtFirst = true)
                WorkflowAgentFacts(run(ko = ko).visibleAgents[0], run(ko = ko))
                WorkflowAgentSwitcher(workflowSiblings(run(ko = ko)), runIsActive = true, place = 3) {}
            }
        }
        if (name == "stop") click(if (ko) "릴리스 전 전체 코드 검토 중지" else "Stop Release review")
        val dir = System.getenv("WORKFLOW_RENDER_DIR") ?: return
        val decor = if (name == "stop") dialogs.last() else activity.window.decorView
        val bitmap = Bitmap.createBitmap(decor.width, decor.height, Bitmap.Config.ARGB_8888)
        decor.draw(Canvas(bitmap))
        File(dir).mkdirs()
        val file = "headless-android-workflow-$name-${if (ko) "ko" else "en"}-${if (dark) "dark" else "light"}.png"
        File(dir, file).outputStream().use { bitmap.compress(Bitmap.CompressFormat.PNG, 100, it) }
    }

    @Test fun rendersTheStopQuestionInLight() = render("stop", dark = false, ko = false)
    @Test fun rendersTheStopQuestionInDark() = render("stop", dark = true, ko = false)
    @Test fun rendersTheCardInLight() = render("card", dark = false, ko = false)
    @Test fun rendersTheCardInDark() = render("card", dark = true, ko = false)
    @Test fun rendersTheAgentsInLight() = render("agents", dark = false, ko = false)
    @Test fun rendersTheAgentsInDark() = render("agents", dark = true, ko = false)

    @Config(sdk = [34], qualifiers = "ko-rKR-w390dp-h1400dp-xhdpi")
    @Test fun rendersTheKoreanStopQuestion() = render("stop", dark = false, ko = true)

    @Config(sdk = [34], qualifiers = "ko-rKR-w390dp-h1400dp-xhdpi")
    @Test fun rendersKoreanInDark() = render("card", dark = true, ko = true)

    @Config(sdk = [34], qualifiers = "ko-rKR-w390dp-h1400dp-xhdpi")
    @Test fun rendersKoreanAgentsInLight() = render("agents", dark = false, ko = true)
}
