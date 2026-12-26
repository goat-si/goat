package si.goat.mobile

import java.util.Locale
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.test.setMain
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.Beta26Computer.Companion.CHAT
import si.goat.mobile.Beta26Computer.Companion.ENV
import si.goat.mobile.Beta26Computer.Companion.line
import si.goat.mobile.Beta26Computer.Companion.page
import si.goat.mobile.core.rpc.ThreadLogNotes
import si.goat.mobile.features.bots.chat.GoatBotBotTone
import si.goat.mobile.features.bots.chat.GoatBotChatRow
import si.goat.mobile.features.bots.chat.GoatBotCleanView
import si.goat.mobile.features.bots.chat.GoatBotEntry
import si.goat.mobile.features.bots.chat.GoatBotEntryBody
import si.goat.mobile.features.bots.chat.GoatBotFailure
import si.goat.mobile.features.bots.chat.GoatBotFailureKind
import si.goat.mobile.features.bots.chat.GoatBotFindMatches
import si.goat.mobile.features.bots.chat.GoatBotFullUiState
import si.goat.mobile.features.bots.chat.GoatBotFullViewModel
import si.goat.mobile.features.bots.chat.GoatBotGroupPosition
import si.goat.mobile.features.bots.chat.GoatBotWorkResult
import si.goat.mobile.features.bots.chat.GoatBotWorkResultState
import si.goat.mobile.features.bots.chat.computeGoatBotUnreadMark
import si.goat.mobile.features.bots.chat.goatBotNewBelowIds
import si.goat.mobile.features.bots.chat.goatBotWorks
import si.goat.mobile.features.threads.ServerQueueAndHoldStore
import si.goat.mobile.features.threads.detail.ThreadLogFactsStore

/**
 * Beta .26, the bot chat without internal text (AUDIT_BLANK_FLASH_AND_PARITY part 6). Every line is written as the host writes it: worker
 * results in guards/promise_and_reports.rs, schedules in runner/watch.rs, webhooks in runner/webhook.rs.
 */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "en")
class Beta26BotRawTest {
    private var openUi: Beta26Ui? = null

    @Before
    fun setUp() {
        Dispatchers.setMain(UnconfinedTestDispatcher())
        clear()
    }

    @After
    fun tearDown() {
        openUi?.close()
        clear()
        Dispatchers.resetMain()
    }

    private fun clear() {
        ThreadLogFactsStore.clearAllForTests()
        ServerQueueAndHoldStore.clearAllForTests()
        ThreadLogNotes.clearForTests()
    }

    // ---- Worker results ----

    @Test
    fun aWorkerResultIsOneFoldedRow() = runTest {
        val chat = open(reported(2, "thr-w", "completed", "All **three** checks pass."), fallback(3, "Check the build finished: All **three** checks pass."))
        val result = chat.results().single().results.single()
        assertEquals(listOf("Check the build", "All **three** checks pass.", "thr-w"), listOf(result.title, result.body, result.threadId))
        assertEquals(GoatBotWorkResultState.DONE, result.state)
        assertFalse(result.isSchedule)
        assertTrue("No raw line: ${chat.entries()}", chat.entries().none { it is GoatBotEntry.Bot })
    }

    @Test
    fun aWorkerThatFailedOrWasStoppedSaysSo() = runTest {
        val chat = open(
            reported(2, "thr-a", "failed", "The disk is full"), fallback(3, "Copy the files failed: The disk is full"),
            said(4, "user_message", "And?"),
            reported(5, "thr-b", "interrupted_by_restart", ""), fallback(6, "Index the docs stopped."),
        )
        val results = chat.results().flatMap { it.results }
        assertEquals(listOf(GoatBotWorkResultState.FAILED, GoatBotWorkResultState.STOPPED), results.map { it.state })
        assertEquals(listOf("Copy the files", "Index the docs"), results.map { it.title })
        assertEquals("", results.last().body)
    }

    @Test
    fun aResultIsFoundWhenItsReportCameLongBefore() = runTest {
        val pc = Beta26Computer.start(this)
        val chat = pc.openChat()
        pc.lines(CHAT, reported(2, "thr-w", "completed", "Done."))
        pc.lines(CHAT, line(3, "run.started") { put("runId", "run-9") }, line(4, "run.finished") { put("runId", "run-9").put("outcome", "completed") })
        pc.lines(CHAT, fallback(5, "Check the build finished: Done."))
        assertEquals("thr-w", chat.results().single().results.single().threadId)
    }

    @Test
    fun aLongReportIsMatchedAsTheComputerCutsIt() = runTest {
        // 240 characters as the computer counts them, so an emoji is one.
        val report = "🚀".repeat(200) + "x".repeat(100)
        val cut = "🚀".repeat(200) + "x".repeat(39) + "…"
        val chat = open(reported(2, "thr-w", "completed", report), fallback(3, "Launch finished: $cut"))
        assertEquals(cut, chat.results().single().results.single().body)
    }

    @Test
    fun aTitleMayHoldTheSameWords() = runTest {
        val chat = open(reported(2, "thr-w", "completed", "ok"), fallback(3, "See why it finished: slowly finished: ok"))
        assertEquals("See why it finished: slowly", chat.results().single().results.single().title)
    }

    @Test
    fun wordsAloneNeverMakeAWorkRow() = runTest {
        val chat = open(
            reported(2, "thr-w", "completed", "all rows moved"),
            // The bot says it itself.
            notified(3, "The migration finished: all rows moved", "session"),
            // The computer says it, and no report has these words.
            fallback(4, "Clean up finished: nothing left"),
            // The state does not fit the report.
            fallback(5, "The migration failed: all rows moved"),
        )
        assertEquals(emptyList<GoatBotEntry.WorkResult>(), chat.results())
        assertEquals(3, chat.entries().count { it is GoatBotEntry.Bot })
    }

    @Test
    fun aReportOfAnotherTimeDoesNotCount() = runTest {
        val early = reported(2, "thr-w", "completed", "ok").put("at", "2026-12-23T07:00:00Z")
        assertEquals("An hour before", 0, open(early, fallback(3, "Clean up finished: ok")).results().size)
    }

    @Test
    fun aReportAfterTheLineDoesNotCount() = runTest {
        val chat = open(fallback(2, "Clean up finished: ok"), reported(3, "thr-w", "completed", "ok"))
        assertEquals(1, chat.entries().count { it is GoatBotEntry.Bot })
    }

    @Test
    fun twoWorkersWithTheSameReportShowNoWrongLink() = runTest {
        val chat = open(reported(2, "thr-a", "completed", "Done."), reported(3, "thr-b", "completed", "Done."), fallback(4, "Second task finished: Done."))
        val result = chat.results().single().results.single()
        assertEquals("Second task", result.title)
        assertNull("Either thread could have done it", result.threadId)
    }

    @Test
    fun aShortLineOpensToTheReportOfTheLog() = runTest {
        val work = JSONObject().put("kind", "child").put("threadId", "thr-w").put("runId", "run-thr-w").put("title", "빌드 확인").put("state", "completed")
        val chat = open(
            reported(2, "thr-w", "completed", "모두 통과했어요. password=hunter2hunter2\nNEEDS INPUT: none"),
            fallback(3, "빌드 확인 완료.").put("work", work),
        )
        val result = chat.results().single().results.single()
        assertEquals("빌드 확인", result.title)
        assertEquals("모두 통과했어요. password=[REDACTED]", result.body)
        assertFalse(result.needsAnswer)
    }

    @Test
    fun aNewerComputerNamesTheWork() = runTest {
        val work = JSONObject().put("kind", "child").put("threadId", "thr-w").put("runId", "run-w").put("title", "빌드 확인").put("state", "failed")
        val chat = open(fallback(2, "빌드 확인 실패: 디스크가 가득 찼어요").put("work", work))
        val result = chat.results().single().results.single()
        assertEquals(listOf("빌드 확인", "디스크가 가득 찼어요", "thr-w"), listOf(result.title, result.body, result.threadId))
        assertEquals(GoatBotWorkResultState.FAILED, result.state)
        val item = pcItems.first { it.work != null }
        assertEquals("fallback" to "run-w", item.source to item.work?.runId)
    }

    @Test
    fun aScheduledTaskUsesTheSameRow() = runTest {
        val chat = open(
            fallback(2, "Scheduled task 'Morning brief' completed."), said(3, "user_message", "Hi"), fallback(4, "Scheduled task 'It's late' failed: run failed"),
            said(5, "user_message", "Hm"), notified(6, "Scheduled task 'Mine' completed.", "session"),
        )
        val results = chat.results().flatMap { it.results }
        assertEquals(listOf("Morning brief" to GoatBotWorkResultState.DONE, "It's late" to GoatBotWorkResultState.FAILED), results.map { it.title to it.state })
        assertTrue(results.all { it.isSchedule })
        assertEquals("run failed", results.last().body)
        assertEquals("The bot's own words stay", 1, chat.entries().count { it is GoatBotEntry.Bot })
    }

    @Test
    fun resultsInARowBecomeOneRow() = runTest {
        val chat = open(
            reported(2, "thr-a", "completed", "a"), fallback(3, "One finished: a"), reported(4, "thr-b", "failed", "b"), fallback(5, "Two failed: b"),
            said(6, "user_message", "Go on"), reported(7, "thr-c", "completed", "c"), fallback(8, "Three finished: c"),
            reported(9, "thr-d", "completed", "Which one?\n\nNEEDS INPUT: pick a region"), fallback(10, "Four finished: Which one?\n\nNEEDS INPUT: pick a region"),
        )
        val shown = chat.shown().filterIsInstance<GoatBotEntry.WorkResult>()
        assertEquals(listOf(listOf("One", "Two"), listOf("Three"), listOf("Four")), shown.map { row -> row.results.map { it.title } })
        assertEquals("A question is never folded away", listOf(false, false, false, true), shown.flatMap { it.results }.map { it.needsAnswer })
        assertEquals("The row keeps its place when another joins", chat.results().first().id, shown.first().id)
    }

    @Test
    fun aResultIsStillUnreadAndNew() {
        fun result(id: String, at: Long) = GoatBotEntry.WorkResult(id, at, listOf(GoatBotWorkResult(id, "T $id", "", GoatBotWorkResultState.DONE, at)))
        val entries = GoatBotCleanView.filterEntries(listOf(GoatBotEntry.Bot("a", "Hi", 1_000L), result("b", 2_000L), result("c", 3_000L)), showsTaskSteps = false)
        val mark = computeGoatBotUnreadMark(entries, readUpToMillis = 1_500L, newestAtOpenMillis = 3_000L)
        assertEquals("b" to 2, mark?.firstId to mark?.count)
        assertEquals("A result that joins a row counts as new", listOf("a", "b", "c"), goatBotNewBelowIds(entries))
    }

    // ---- Notices ----

    @Test
    fun aWebhookPostIsNotLost() = runTest {
        val posts = listOf("Deploy of **shop** is live: https://example.com/d/1", "[child thread 12 left the pool]", "Update from another thread of the forum")
        val chat = open(*posts.mapIndexed { i, text -> notified(2L + i, text, "fixed", kind = "notice") }.toTypedArray())
        assertEquals(posts, chat.shown().filterIsInstance<GoatBotEntry.Event>().map { it.text })
        assertTrue(chat.shown().filterIsInstance<GoatBotEntry.Event>().all { it.isNotice })
        val mark = computeGoatBotUnreadMark(chat.shown(), readUpToMillis = 0L, newestAtOpenMillis = Long.MAX_VALUE)
        assertEquals("The person has not read them", posts.size, mark?.count)
    }

    @Test
    fun aStalledWorkerStaysInTheDock() = runTest {
        val stall = JSONObject().put("threadId", "thr-w").put("runId", "run-w").put("lastActivityAt", Beta26Computer.AT)
        val chat = open(notified(2, "No progress for 20 minutes", "watchdog", kind = "notice").put("stall", stall), notified(3, "[GOAT watchdog: x] wake", "watchdog", kind = "notice"))
        assertEquals(emptyList<GoatBotEntry>(), chat.shown())
    }

    @Test
    fun aBriefingHasItsHeader() = runTest {
        val chat = open(notified(2, "Two reviews wait for you.", "proactive"), said(3, "assistant_message", "Anything else?"))
        assertEquals(listOf(true, false), chat.entries().filterIsInstance<GoatBotEntry.Bot>().map { it.proactive })
    }

    @Test
    fun aBriefingNamesItselfOnScreen() {
        assertTrue(render(GoatBotEntry.Bot("p", "Two reviews wait.", 1_000L, proactive = true)).has("GOAT · Update"))
    }

    // ---- Failures ----

    @Test
    fun aFailedRunShowsASentenceAndKeepsTheRawText() = runTest {
        val raw = "exit status 137: /usr/bin/claude --token abc\n  at spawn (node:internal:123)"
        val chat = open(line(2, "run.started") { put("runId", "run-1") }, line(3, "run.finished") { put("runId", "run-1").put("outcome", "failed").put("reason", raw) })
        val failed = chat.entries().filterIsInstance<GoatBotEntry.Bot>().single()
        assertEquals(GoatBotBotTone.FAILURE to GoatBotFailure(GoatBotFailureKind.RUN, raw), failed.tone to failed.failure)
        assertFalse(failed.text, failed.text.contains("137"))
    }

    @Test
    fun aFailedToolShowsNoRawOutput() = runTest {
        val error = JSONObject().put("id", "e1").put("type", "error").put("message", "TypeError: x is not a function\n    at foo.ts:12:3")
        val prepared = JSONObject().put("id", "p1").put("type", "workspace_preparation").put("status", "failed").put("message", "npm ERR! code 1")
        val chat = open(line(2, "item.completed") { put("item", error) }, line(3, "item.completed") { put("item", prepared) })
        val failed = chat.entries().filterIsInstance<GoatBotEntry.Bot>().filter { it.tone == GoatBotBotTone.FAILURE }
        assertTrue("$failed", failed.isNotEmpty())
        failed.forEach { assertFalse(it.text, "TypeError" in it.text || "npm" in it.text) }
        assertTrue("The raw text is kept", failed.any { it.failure?.detail.orEmpty().contains("foo.ts:12:3") })
    }

    // ---- On screen ----

    @Test
    fun theRowOpensToTheReport() {
        val ui = render(row("One", "Read [the log](https://example.com). **All** good."))
        assertFalse("Closed by default", ui.has("good."))
        val label = ui.texts().single { it.startsWith("One") }
        assertTrue(label, "Done" in label)
        val closed = ui.heightOf(label)
        ui.click(label)
        assertTrue("${ui.texts()}", ui.has("good."))
        ui.click(ui.texts().first { it.startsWith("One") })
        assertFalse(ui.has("good."))
        assertTrue("One line: $closed", closed <= 60)
    }

    @Test
    fun severalResultsOpenToAList() {
        val first = result("a", "One", "first report")
        val ui = render(GoatBotEntry.WorkResult("a", 1_000L, listOf(first, result("b", "Two", "second report", GoatBotWorkResultState.FAILED), result("c", "Three", ""))))
        val label = ui.texts().single { it.startsWith("3 tasks") }
        assertTrue(label, "1 failed" in label)
        assertFalse(ui.has("Two"))
        ui.click(label)
        assertTrue("${ui.texts()}", ui.has("One") && ui.has("Two") && ui.has("Three"))
        assertFalse("Each report stays closed", ui.has("second report"))
        ui.click(ui.texts().first { it.startsWith("Two") })
        assertTrue(ui.has("second report"))
    }

    @Test
    fun aResultThatAsksIsOpen() {
        val ui = render(GoatBotEntry.WorkResult("a", 1_000L, listOf(result("a", "One", "Which region?").copy(needsAnswer = true))))
        assertTrue(ui.has("Which region?"))
    }

    @Test
    fun rawFailureTextIsBehindDetails() {
        val ui = render(GoatBotEntry.Bot("f", "The run failed.", 1_000L, tone = GoatBotBotTone.FAILURE, failure = GoatBotFailure(GoatBotFailureKind.RUN, "exit status 137")))
        assertTrue("${ui.texts()}", ui.has("run ended with an error"))
        assertFalse(ui.has("exit status 137"))
        ui.click("Details")
        assertTrue(ui.has("exit status 137"))
    }

    @Test
    @Config(qualifiers = "ko")
    fun aWorkThatReportsTwiceIsOneLine() {
        Locale.setDefault(Locale.KOREAN)
        try {
            val results = listOf(
                result("a", "빌드 점검", "절반을 확인했습니다.").copy(threadId = "thr-a"), result("b", "배포", "실패했습니다.", GoatBotWorkResultState.FAILED).copy(threadId = "thr-b"),
                result("c", "빌드 점검", "모두 통과했습니다.").copy(threadId = "thr-a"),
            )
            assertEquals(listOf(listOf("a", "c"), listOf("b")), goatBotWorks(results).map { work -> work.map { it.id } })
            val ui = render(GoatBotEntry.WorkResult("a", 1_000L, listOf(results[0], results[2])))
            assertFalse("One line, not a count: ${ui.texts()}", ui.has("작업 2개 완료"))
            ui.click(ui.texts().first { it.startsWith("빌드 점검") })
            assertTrue("${ui.texts()}", ui.has("모두 통과했습니다.") && ui.has("이전 결과") && ui.has("절반을 확인했습니다."))
        } finally {
            Locale.setDefault(Locale.ENGLISH)
        }
    }

    @Test
    @Config(qualifiers = "ko")
    fun theRowIsKorean() {
        Locale.setDefault(Locale.KOREAN)
        try {
            val ui = render(GoatBotEntry.WorkResult("a", 1_000L, listOf(result("a", "빌드", ""), result("b", "배포", ""))))
            assertTrue("${ui.texts()}", ui.has("작업 2개 완료"))
        } finally {
            Locale.setDefault(Locale.ENGLISH)
        }
    }

    @Test
    fun aSearchFindsAReport() {
        val entry = row("One", "Read the log")
        assertEquals(listOf("a"), GoatBotFindMatches.matchingEntryIds(listOf(entry), "the log"))
    }

    // ---- Helpers ----

    private var pcItems = emptyList<si.goat.mobile.features.threads.ThreadFeedItem>()

    private fun result(id: String, title: String, body: String, state: GoatBotWorkResultState = GoatBotWorkResultState.DONE) =
        GoatBotWorkResult(id, title, body, state, 1_000L)

    private fun row(title: String, body: String) = GoatBotEntry.WorkResult("a", 1_000L, listOf(result("a", title, body)))

    private fun render(entry: GoatBotEntry): Beta26Ui = Beta26Ui {
        GoatBotEntryBody(
            entry = entry, position = GoatBotGroupPosition.SINGLE, showReceipt = false, botName = "GOAT", canAnswer = true, state = GoatBotFullUiState(),
            onOpenArtifact = null, onAnswer = { _, _ -> }, onRespond = { _, _ -> }, onResolve = { _, _ -> },
        )
    }.also { openUi = it }

    private fun TestScope.open(vararg lines: JSONObject): GoatBotFullViewModel {
        val pc = Beta26Computer.start(this)
        pc.pages[CHAT] = page(CHAT, *lines)
        val chat = pc.openChat()
        pcItems = pc.client.runtime.threadFlows.values.firstNotNullOfOrNull { flow -> flow.value?.takeIf { CHAT in it.threadId } }?.items.orEmpty()
        return chat
    }

    private fun Beta26Computer.openChat(): GoatBotFullViewModel = GoatBotFullViewModel(client.goatBotFull(null, ENV)).also {
        it.load()
        pump()
    }

    private fun GoatBotFullViewModel.entries(): List<GoatBotEntry> = requireNotNull(uiState.value.snapshot).entries
    private fun GoatBotFullViewModel.results() = entries().filterIsInstance<GoatBotEntry.WorkResult>()
    private fun GoatBotFullViewModel.shown(): List<GoatBotEntry> = uiState.value.rows.mapNotNull { (it as? GoatBotChatRow.Item)?.entry }

    private fun said(seq: Long, type: String, text: String) =
        line(seq, "item.completed") { put("item", JSONObject().put("id", "m$seq").put("messageId", "m$seq").put("type", type).put("text", text)) }

    private fun reported(seq: Long, child: String, status: String, summary: String) = line(seq, "child.reported") {
        put("childThreadId", child).put("childRunId", "run-$child").put("status", status).put("summary", summary)
    }

    private fun notified(seq: Long, text: String, source: String, kind: String = "result") = line(seq, "user.notified") { put("kind", kind).put("text", text).put("source", source) }
    private fun fallback(seq: Long, text: String) = notified(seq, text, "fallback")
}
