package si.goat.mobile

import java.io.File
import javax.xml.parsers.DocumentBuilderFactory
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.Job
import kotlinx.coroutines.awaitCancellation
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.w3c.dom.Element
import si.goat.mobile.core.auth.ConnectionRouteKind
import si.goat.mobile.core.auth.HostConnectionSummary
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.core.rpc.LiveThreadOpenLoader
import si.goat.mobile.core.rpc.LiveThreadPageCache
import si.goat.mobile.core.rpc.LiveThreadCoverage
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.threads.ThreadDetailSnapshot
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadMessageKind
import si.goat.mobile.features.threads.detail.ThreadContentPresentation
import si.goat.mobile.features.threads.detail.ThreadLink
import si.goat.mobile.features.threads.detail.ThreadLinkAnnouncer
import si.goat.mobile.features.threads.detail.ThreadLinkClock
import si.goat.mobile.features.threads.detail.ThreadLinkState
import si.goat.mobile.features.threads.detail.ThreadLoadAge
import si.goat.mobile.features.threads.detail.ThreadLoadProblem
import si.goat.mobile.features.threads.detail.ThreadOpenRecord
import si.goat.mobile.features.threads.detail.ThreadOpenSignals
import si.goat.mobile.features.threads.detail.ThreadOpenStore
import si.goat.mobile.features.threads.detail.ThreadSyncStore
import si.goat.mobile.features.threads.detail.canRetryThreadContentPresentation
import si.goat.mobile.features.threads.detail.confirmsRequests
import si.goat.mobile.features.threads.detail.projectThreadContentPresentation
import si.goat.mobile.features.threads.detail.threadDisplayTitle
import si.goat.mobile.features.threads.detail.threadLink
import si.goat.mobile.features.threads.detail.threadOpenSignals

/** Android Beta .24 lane A1 (blueprint SN-A2, section 4): when a thread says what about its connection, and in which words. */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class Beta24ThreadOpenPresentationTest {
    private val env = "mac"
    private val key = HostScopedThreadId.format(env, "thr-1")
    private val thread = MutableStateFlow<ThreadDetailSnapshot?>(null)
    private val shell = MutableStateFlow(workspace(connected()))
    private val isLinkSlow = MutableStateFlow(false)

    @Before
    @After
    fun forget() {
        ThreadOpenStore.clearForTests()
        ThreadLinkClock.clearForTests()
    }

    // ---- When ----

    @Test
    fun aQuickLoadSaysNothingAndALongOneOnlySaysSyncing() = labels(messages()) { seen ->
        val load = loading()
        advanceTimeBy(799)
        assertEquals("Default is silence", listOf(ThreadLinkState.QUIET), seen)
        advanceTimeBy(2)
        assertEquals(ThreadLinkState.SYNCING, seen.last())
        advanceTimeBy(60_000)
        assertEquals("The connection works, however long the list takes", ThreadLinkState.SYNCING, seen.last())
        load.cancel()
        advanceTimeBy(601)
        assertEquals(listOf(ThreadLinkState.QUIET, ThreadLinkState.SYNCING, ThreadLinkState.QUIET), seen)
    }

    @Test
    fun onlyASlowConnectionIsCalledSlow() = labels(messages()) { seen ->
        isLinkSlow.value = true
        runCurrent()
        assertEquals("Also without a load", ThreadLinkState.SLOW, seen.last())
        isLinkSlow.value = false
        advanceTimeBy(601)
        assertEquals("Not a moment longer over confirmed messages", ThreadLinkState.QUIET, seen.last())
        drop()
        isLinkSlow.value = true
        advanceTimeBy(5_001)
        assertEquals("Gone is more than slow", ThreadLinkState.OFFLINE, seen.last())
    }

    @Test
    fun aLabelStaysAtLeastSixHundredMilliseconds() = labels(messages()) { seen ->
        val load = loading()
        advanceTimeBy(810)
        load.cancel()
        advanceTimeBy(580)
        assertEquals("It must not flash", ThreadLinkState.SYNCING, seen.last())
        advanceTimeBy(30)
        assertEquals(ThreadLinkState.QUIET, seen.last())
    }

    @Test
    fun aNetworkThatComesAndGoesEveryTwoSecondsFlashesNothing() = labels(messages()) { seen ->
        repeat(6) {
            drop()
            advanceTimeBy(2_000)
            shell.value = workspace(connected())
            thread.value = messages()
            advanceTimeBy(2_000)
        }
        assertEquals(listOf(ThreadLinkState.QUIET), seen)
    }

    @Test
    fun offlineTakesFiveSecondsWithoutASocket() = labels(messages()) { seen ->
        drop()
        advanceTimeBy(4_999)
        assertEquals(ThreadLinkState.QUIET, seen.last())
        advanceTimeBy(2)
        assertEquals(ThreadLinkState.OFFLINE, seen.last())
        shell.value = workspace(CoreConnectionState.Reconnecting("Mac"))
        advanceTimeBy(700)
        assertEquals(ThreadLinkState.RECONNECTING, seen.last())
        shell.value = workspace(connected())
        thread.value = messages()
        advanceTimeBy(700)
        assertEquals(ThreadLinkState.QUIET, seen.last())
    }

    @Test
    fun aThreadOpenedOnAComputerThatIsAlreadyGoneSaysSoAtOnce() {
        ThreadLinkClock.note(listOf(host(online = false)), nowMs = -60_000)
        shell.value = workspace(CoreConnectionState.Disconnected)
        labels(messages().copy(isOffline = true)) { seen -> assertEquals(ThreadLinkState.OFFLINE, seen.first()) }
    }

    @Test
    fun aSlowComputerIsNeverCalledOffline() = labels(null) { seen ->
        val load = loading()
        advanceTimeBy(30_000)
        ThreadOpenStore.failed(key, ThreadLoadProblem.NO_ANSWER, "Request 'read_page' timed out.")
        load.cancel()
        advanceTimeBy(60_000)
        assertEquals(listOf(ThreadLinkState.LOADING, ThreadLinkState.FAILED), seen)
    }

    @Test
    fun aFailedRefreshIsStaleUntilTheNextOneWorks() = labels(messages()) { seen ->
        ThreadOpenStore.failed(key, ThreadLoadProblem.NO_ANSWER, "x")
        runCurrent()
        assertEquals(ThreadLinkState.STALE, seen.last())
        ThreadOpenStore.loading(key)
        val retry = loading()
        advanceTimeBy(700)
        assertEquals("Retry starts quietly", ThreadLinkState.QUIET, seen.last())
        ThreadOpenStore.confirmed(key, 1L)
        retry.cancel()
        advanceTimeBy(700)
        assertEquals(ThreadLinkState.QUIET, seen.last())
    }

    @Test
    fun theActiveComputerSaysNothingAboutAThreadOnAnotherOne() {
        val away = workspace(CoreConnectionState.Disconnected).copy(hosts = listOf(host(online = false), host("studio", online = true, active = false)))
        assertEquals(ThreadLink.UP, threadLink("studio", messages(), away))
        assertEquals(ThreadLink.DOWN, threadLink(env, messages(), away))
        assertEquals(ThreadLink.DOWN, threadLink("studio", messages().copy(isOffline = true), workspace(connected()).copy(hosts = away.hosts)))
        assertEquals(ThreadLink.SIGN_IN, threadLink(env, messages(), workspace(CoreConnectionState.AuthExpired("Mac", "x"))))
    }

    // ---- What ----

    @Test
    fun nothingAboutTheConnectionTakesMessagesAway() {
        for (link in ThreadLink.entries) for (down in listOf(false, true)) for (load in ThreadLoadAge.entries) for (problem in ThreadLoadProblem.entries + null) {
            val signals = ThreadOpenSignals(link, down, load, isLinkSlow = down, ThreadOpenRecord(isUnconfirmed = true, problem = problem))
            val shown = projectThreadContentPresentation(hasContent = true, loadError = null, signals)
            if (problem == ThreadLoadProblem.DELETED) assertTrue(shown is ThreadContentPresentation.Unavailable)
            else assertTrue("$signals", shown is ThreadContentPresentation.Ready && !shown.confirmsRequests)
        }
    }

    @Test
    fun withoutMessagesTheBodySaysWhy() {
        fun body(signals: ThreadOpenSignals, error: String? = null) = projectThreadContentPresentation(hasContent = false, loadError = error, signals)
        fun problem(signals: ThreadOpenSignals, error: String? = null) = (body(signals, error) as ThreadContentPresentation.Unavailable).problem
        fun failed(problem: ThreadLoadProblem) = ThreadOpenRecord(problem = problem, detail = "raw")
        assertTrue(body(ThreadOpenSignals()) is ThreadContentPresentation.Loading)
        assertTrue("A retry goes back to the skeleton", body(ThreadOpenSignals(load = ThreadLoadAge.FRESH)) is ThreadContentPresentation.Loading)
        assertTrue("A short drop shows nothing", body(ThreadOpenSignals(ThreadLink.DOWN)) is ThreadContentPresentation.Loading)
        assertTrue(body(ThreadOpenSignals(record = failed(ThreadLoadProblem.CONNECTION_LOST))) is ThreadContentPresentation.Loading)
        assertEquals(ThreadLoadProblem.NOTHING_SAVED, problem(ThreadOpenSignals(ThreadLink.DOWN, isDownLong = true)))
        assertEquals(ThreadLoadProblem.NO_ANSWER, problem(ThreadOpenSignals(record = failed(ThreadLoadProblem.NO_ANSWER))))
        assertEquals(ThreadLoadProblem.SIGN_IN, problem(ThreadOpenSignals(ThreadLink.SIGN_IN)))
        assertEquals(ThreadLoadProblem.HOST_ERROR, problem(ThreadOpenSignals(), error = "store_error"))
        assertTrue(canRetryThreadContentPresentation(body(ThreadOpenSignals(record = failed(ThreadLoadProblem.NO_ANSWER)))))
        for (final in listOf(ThreadLoadProblem.DELETED, ThreadLoadProblem.SIGN_IN)) {
            assertTrue("$final", !canRetryThreadContentPresentation(body(ThreadOpenSignals(record = failed(final)))))
        }
    }

    @Test
    fun aFailureIsNamedByWhatIsKnownAboutIt() {
        fun of(message: String = "x", unavailable: Boolean = false, code: String? = null, connected: Boolean = true) =
            LiveThreadOpenLoader.problemOf(CoreValueResult.Failure(message, unavailable, code), connected)
        assertEquals(ThreadLoadProblem.NO_ANSWER, of("Request 'read_page' timed out.", unavailable = true))
        assertEquals(ThreadLoadProblem.CONNECTION_LOST, of(unavailable = true, connected = false))
        assertEquals("The hub answers, the computer behind it does not", ThreadLoadProblem.NO_ANSWER, of(code = "remote_unreachable"))
        assertEquals(ThreadLoadProblem.DELETED, of(code = "thread_not_found"))
        assertEquals(ThreadLoadProblem.SIGN_IN, of(code = "revoked", unavailable = true))
        assertEquals(ThreadLoadProblem.HOST_ERROR, of(code = "store_error"))
    }

    @Test
    fun aScreenReaderHearsEachChangeOnce() {
        val announcer = ThreadLinkAnnouncer()
        val heard = listOf(
            ThreadLinkState.QUIET, ThreadLinkState.LOADING, ThreadLinkState.SLOW, ThreadLinkState.SYNCING, ThreadLinkState.SLOW, ThreadLinkState.QUIET,
            ThreadLinkState.QUIET, ThreadLinkState.SYNCING, ThreadLinkState.QUIET, ThreadLinkState.OFFLINE, ThreadLinkState.RECONNECTING, ThreadLinkState.QUIET,
            ThreadLinkState.LOADING, ThreadLinkState.FAILED, ThreadLinkState.QUIET,
        ).mapNotNull(announcer::next).map { it.name }
        assertEquals(listOf("LOADING", "SLOW", "UPDATED", "OFFLINE", "UPDATED", "LOADING"), heard)
    }

    @Test
    fun aThreadIsNeverCalledThread() {
        val card = ThreadSummary("t", "Fix the build", "goat", "Mac", "now")
        assertEquals("Fix the build", threadDisplayTitle("Thread", card, "Hello", "goat", "Mac"))
        assertEquals("From the log", threadDisplayTitle("From the log", null, "Hello", "goat", "Mac"))
        assertEquals("Hello", threadDisplayTitle("Thread", null, "\n  Hello\nthere", "goat", "Mac"))
        assertEquals("goat", threadDisplayTitle("Thread", card.copy(title = ""), null, "goat", "Mac"))
        assertEquals("Mac", threadDisplayTitle("Untitled thread", null, null, "", "Mac"))
        assertNull(threadDisplayTitle("Thread", null, null, null, "Host"))
        assertEquals("A person may still call one that", "Thread", threadDisplayTitle("Thread", card.copy(title = "Thread"), null, null, null))
    }

    @Test
    fun aRetryThatOnlyStartsIsNoUpdateYet() {
        val announcer = ThreadLinkAnnouncer()
        assertEquals(ThreadLinkAnnouncer.Announcement.STALE, announcer.next(ThreadLinkState.STALE, isCurrent = false))
        assertNull(announcer.next(ThreadLinkState.QUIET, isCurrent = false))
        assertEquals(ThreadLinkAnnouncer.Announcement.UPDATED, announcer.next(ThreadLinkState.QUIET, isCurrent = true))
    }

    // ---- Saved pages and replays ----

    @Test
    fun savedPagesJoinOnlyWhenNothingIsMissing() {
        fun page(range: IntRange, more: Boolean = false, at: String = "a") =
            """{"hasMore":$more,"lines":[${range.joinToString { """{"seq":$it,"type":"item.completed","at":"$at"}""" }}]}"""
        fun seqs(raw: String?) = raw?.let { JSONObject(it).getJSONArray("lines") }?.let { lines -> (0 until lines.length()).map { lines.getJSONObject(it).getInt("seq") } }
        assertEquals((1..12).toList(), seqs(LiveThreadPageCache.join(page(1..10), page(8..12, more = true), mustOverlap = true)))
        assertNull("A gap", LiveThreadPageCache.join(page(1..5), page(8..12), mustOverlap = true))
        assertNull("The same numbers in a log written anew", LiveThreadPageCache.join(page(1..10), page(8..12, at = "b"), mustOverlap = true))
        assertEquals((1..12).toList(), seqs(LiveThreadPageCache.join(page(1..7), page(8..12), mustOverlap = false)))
        assertNull(LiveThreadPageCache.join(page(1..9), page(8..12), mustOverlap = false))
        val long = requireNotNull(LiveThreadPageCache.join(page(1..150), page(140..160), mustOverlap = true))
        assertEquals((61..160).toList(), seqs(long))
        assertTrue("What was cut off is still on the computer", JSONObject(long).getBoolean("hasMore"))
    }

    @Test
    fun onlyKnownTurnsAreLeftOutOfAReplay() {
        val lines = listOf("run.started" to 5L, "item.completed" to 6L, "run.finished" to 7L, "run.started" to 11L).map { (type, seq) -> JSONObject().put("type", type).put("seq", seq) }
        fun applied(known: Long) = mutableListOf<Long>().also { seqs ->
            LiveThreadCoverage().apply { page("t", known, isFirstConfirmed = true) }.accept("t", lines, null, 0L) { fresh -> seqs += fresh.map { it.getLong("seq") } }
        }
        assertEquals(listOf(6L, 11L), applied(known = 10))
        assertEquals(4, applied(known = 0).size)
    }

    // ---- Words ----

    @Test
    fun theWordsAreTheOnesAgreedOn() {
        val en = strings("values")
        val ko = strings("values-ko")
        val agreed = listOf(
            Triple("untitled", "Untitled thread", "제목 없는 스레드"),
            Triple("subtitle_loading", "Loading messages…", "메시지 불러오는 중…"),
            Triple("subtitle_syncing", "Syncing messages…", "메시지 동기화 중…"),
            Triple("subtitle_slow", "Slow connection", "연결 느림"),
            Triple("subtitle_offline", "%1\$s · Offline", "%1\$s · 오프라인"),
            Triple("subtitle_reconnecting", "Reconnecting…", "다시 연결 중…"),
            Triple("skeleton_slow", "Slow connection. Still loading.", "연결이 느립니다. 계속 불러오는 중입니다."),
            Triple("row_slow", "Slow connection · Showing saved messages", "연결 느림 · 저장된 메시지 표시 중"),
            Triple("row_stale", "Couldn't update · Saved %1\$s", "업데이트 실패 · %1\$s 저장"),
            Triple("row_offline", "%1\$s is offline · Saved %2\$s", "%1\$s 오프라인 · %2\$s 저장"),
            Triple("row_reconnecting", "Reconnecting to %1\$s…", "%1\$s에 다시 연결 중…"),
            Triple("age_now", "just now", "방금"),
            Triple("age_minutes", "%1\$d min ago", "%1\$d분 전"),
            Triple("age_hours", "%1\$d h ago", "%1\$d시간 전"),
            Triple("age_days", "%1\$d d ago", "%1\$d일 전"),
            Triple("retry", "Retry", "다시 시도"),
            Triple("copy_details", "Copy details", "오류 정보 복사"),
            Triple("failed_title", "Couldn't load messages", "메시지를 불러오지 못했습니다"),
            Triple("failed_slow", "The connection is slow or %1\$s didn't answer.", "연결이 느리거나 %1\$s에서 응답이 없습니다."),
            Triple("failed_nothing_saved", "No saved messages on this device. They load when %1\$s is back online.", "이 기기에 저장된 메시지가 없습니다. %1\$s에 다시 연결되면 불러옵니다."),
            Triple("failed_sign_in", "Sign in to %1\$s again.", "%1\$s에 다시 로그인하세요."),
            Triple("failed_deleted", "This thread was deleted or is no longer available.", "이 스레드가 삭제되었거나 더 이상 사용할 수 없습니다."),
            Triple("failed_host", "%1\$s returned an error.", "%1\$s에서 오류가 발생했습니다."),
            Triple("queued_waiting", "Waiting for connection", "연결 대기 중"),
            Triple("queued_sending", "Sending…", "보내는 중…"),
            Triple("request_checking", "Checking the latest status…", "최신 상태 확인 중…"),
            Triple("the_computer", "the computer", "컴퓨터"),
            Triple("say_loading", "Loading messages", "메시지 불러오는 중"),
            Triple("say_slow", "Slow connection", "연결이 느립니다"),
            Triple("say_stale", "Couldn't update. Showing saved messages", "업데이트하지 못했습니다. 저장된 메시지를 표시합니다"),
            Triple("say_offline", "%1\$s is offline", "%1\$s: 오프라인"),
            Triple("say_updated", "Messages updated", "메시지를 업데이트했습니다"),
            Triple("say_retry", "Retry loading messages", "메시지 다시 불러오기"),
        )
        for ((name, english, korean) in agreed) assertEquals(name, english to korean, en["b24o_$name"] to ko["b24o_$name"])
    }

    @Test
    fun everyLanguageSaysAllOfIt() {
        val base = strings("values")
        val placeholder = Regex("%\\d\\$[sd]")
        for (locale in listOf("ko", "ja", "zh", "de", "es", "fr", "pt-rBR", "ru")) {
            val words = strings("values-$locale")
            assertEquals(locale, base.keys, words.keys)
            for ((name, text) in words) {
                assertEquals("$locale $name", placeholder.findAll(base.getValue(name)).map { it.value }.toSet(), placeholder.findAll(text).map { it.value }.toSet())
                if (locale !in setOf("de", "fr", "es", "pt-rBR") || name != "b24o_subtitle_offline") assertTrue("$locale $name is still English", text != base[name])
            }
        }
    }

    // ---- Harness ----

    private fun labels(first: ThreadDetailSnapshot?, block: suspend TestScope.(List<ThreadLinkState>) -> Unit) = runTest(UnconfinedTestDispatcher()) {
        thread.value = first
        val seen = mutableListOf<ThreadLinkState>()
        backgroundScope.launch {
            threadOpenSignals(key, thread, shell, isLinkSlow, nowMs = { testScheduler.currentTime }).collect { if (seen.lastOrNull() != it.label) seen += it.label }
        }
        runCurrent()
        block(seen)
    }

    private fun TestScope.loading(): Job = ThreadSyncStore.launchTracked(CoroutineScope(backgroundScope.coroutineContext), key) { awaitCancellation() }

    private fun TestScope.drop() {
        ThreadLinkClock.clearForTests()
        ThreadLinkClock.note(listOf(host(online = false)), testScheduler.currentTime)
        shell.value = workspace(CoreConnectionState.Disconnected)
        thread.value = thread.value?.copy(isOffline = true)
    }

    private fun connected() = CoreConnectionState.Connected(env, "Mac", "LAN")
    private fun host(id: String = env, online: Boolean, active: Boolean = true) =
        HostConnectionSummary(id, id, ConnectionRouteKind.PEN_RELAY, "", isActive = active, isOnline = online)

    private fun workspace(state: CoreConnectionState) = WorkspaceSnapshot(
        connectionState = state, activeEnvironmentName = "Mac", accountInitial = "G", needsYouCount = 0, bots = emptyList(), threads = emptyList(),
        inboxItems = emptyList(), librarySections = emptyList(), hosts = listOf(host(online = state is CoreConnectionState.Connected)),
    )

    private fun messages() = ThreadDetailSnapshot(
        threadId = key, title = "T", environmentName = "Mac", modelLabel = "", isStreaming = false,
        items = listOf(ThreadFeedItem("m1", ThreadMessageKind.USER, "You", "Hi", "now")), hasLoadedHistory = true,
    )

    private fun strings(dir: String): Map<String, String> {
        val file = listOf("src/main/res", "app/src/main/res").map { File(it, "$dir/strings_b24_thread_open.xml") }.first { it.isFile }
        val nodes = DocumentBuilderFactory.newInstance().newDocumentBuilder().parse(file).documentElement.getElementsByTagName("string")
        return (0 until nodes.length).map { nodes.item(it) as Element }.associate { it.getAttribute("name") to it.textContent.replace("\\'", "'") }
    }
}
