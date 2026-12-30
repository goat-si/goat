package si.goat.mobile.parity6

import android.os.Looper
import androidx.activity.compose.setContent
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.node.RootForTest
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getOrNull
import java.time.Duration
import java.util.Locale
import java.util.TimeZone
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.shadows.ShadowTrace
import si.goat.mobile.app.MainActivity
import si.goat.mobile.R
import si.goat.mobile.features.threads.find.*
import si.goat.mobile.features.liveview.overlay.Wave11FText
import si.goat.mobile.designsystem.theme.GoatNativeTheme

/** N7-403: the history search handles empty results and failures, switches scopes, cancels stale searches, and opens a hit where it belongs. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w360dp-h800dp-xhdpi")
@OptIn(ExperimentalComposeUiApi::class, ExperimentalCoroutinesApi::class)
class Wave11FParity6N7403Test {
    @Before fun useAndroidMain() = Dispatchers.resetMain()
    @After fun clearTrace() = ShadowTrace.reset()

    private lateinit var root: RootForTest

    private fun allNodes(): List<SemanticsNode> {
        fun collect(node: SemanticsNode): List<SemanticsNode> = listOf(node) + node.children.flatMap(::collect)
        return collect(root.semanticsOwner.rootSemanticsNode)
    }

    private fun allDescriptions(): List<String> = allNodes().flatMap { node ->
        node.config.getOrNull(SemanticsProperties.ContentDescription).orEmpty()
    }

    private fun clickByDescription(description: String) {
        val node = allNodes().firstOrNull {
            it.config.getOrNull(SemanticsProperties.ContentDescription).orEmpty().contains(description)
        } ?: error("Node with contentDescription='$description' not found; descriptions=${allDescriptions()}")
        node.config.getOrNull(SemanticsActions.OnClick)?.action?.invoke()
            ?: error("Node '$description' is not clickable")
        shadowOf(Looper.getMainLooper()).idle()
    }

    @Test
    fun n7_403_historyControllerSearchesOnOpenSwitchesScopesAndCancelsStale() = runTest {
        val asked = mutableListOf<HistorySearchRequest>()
        val subtreeGate = CompletableDeferred<HistorySearchResult>()
        val client = HistorySearchClient { request ->
            asked += request
            when (request.scope) {
                HistorySearchScope.THREAD -> HistorySearchResult(
                    hits = listOf(HistorySearchHit("t1", "Fix mobile", HistoryHitSource.ASSISTANT, "the find bar steps", "m9")),
                    localOnly = true,
                )
                HistorySearchScope.SUBTREE -> subtreeGate.await()
                HistorySearchScope.ALL -> HistorySearchResult(
                    hits = listOf(HistorySearchHit("t2", "Other thread", HistoryHitSource.USER, "remote match", "m22", hostName = "Mac Studio")),
                    localOnly = false,
                )
            }
        }

        val controller = HistorySearchController(client, threadId = "t1", initialQuery = "find bar", scope = this)
        controller.start()
        assertEquals(HistorySearchStatus.SEARCHING, controller.state.value.status)
        assertTrue("Debounce should prevent immediate host call", asked.isEmpty())

        advanceTimeBy(HISTORY_SEARCH_DEBOUNCE_MS + 1L)
        runCurrent()
        assertEquals(listOf(HistorySearchRequest("find bar", HistorySearchScope.THREAD, "t1")), asked)
        assertEquals(HistorySearchStatus.DONE, controller.state.value.status)
        assertTrue(controller.state.value.showLocalOnlyBanner)
        assertFalse(controller.state.value.showTitle)

        // Start a slow Subtree request, then switch to All chats before Subtree resolves.
        controller.onScopeSelect(HistorySearchScope.SUBTREE)
        advanceTimeBy(HISTORY_SEARCH_DEBOUNCE_MS + 1L)
        runCurrent()
        assertEquals(HistorySearchStatus.SEARCHING, controller.state.value.status)
        assertEquals(HistorySearchScope.SUBTREE, asked.last().scope)

        controller.onScopeSelect(HistorySearchScope.ALL)
        advanceTimeBy(HISTORY_SEARCH_DEBOUNCE_MS + 1L)
        runCurrent()
        assertEquals(HistorySearchStatus.DONE, controller.state.value.status)
        assertTrue(controller.state.value.showTitle)
        assertFalse(controller.state.value.showLocalOnlyBanner)
        assertEquals("t2", controller.state.value.hits.single().threadId)

        // Completing the stale Subtree request later must NOT clobber All chats results.
        subtreeGate.complete(HistorySearchResult(listOf(HistorySearchHit("t-stale", "Stale", HistoryHitSource.TITLE, "stale"))))
        runCurrent()
        assertEquals("t2", controller.state.value.hits.single().threadId)

        // Queries shorter than 2 code points (including a single surrogate-pair emoji) reset to IDLE.
        val countBeforeShort = asked.size
        controller.onQueryChange("f")
        advanceTimeBy(HISTORY_SEARCH_DEBOUNCE_MS + 1L)
        runCurrent()
        assertEquals(HistorySearchStatus.IDLE, controller.state.value.status)
        assertTrue(controller.state.value.hits.isEmpty())
        assertEquals(countBeforeShort, asked.size)

        controller.onQueryChange("\uD83D\uDE00")
        advanceTimeBy(HISTORY_SEARCH_DEBOUNCE_MS + 1L)
        runCurrent()
        assertEquals(HistorySearchStatus.IDLE, controller.state.value.status)
        assertEquals(countBeforeShort, asked.size)
        assertFalse(historyQueryMeetsMinimumLength("\uD83D\uDE00"))
        assertTrue(historyQueryMeetsMinimumLength("\uD83D\uDE00\uD83D\uDE00"))

        // dispose() drops a pending debounced search.
        controller.onQueryChange("pending query")
        controller.dispose()
        advanceTimeBy(HISTORY_SEARCH_DEBOUNCE_MS + 1L)
        runCurrent()
        assertEquals(countBeforeShort, asked.size)
    }

    @Test
    fun n7_403_historyControllerHandlesEmptyAndErrorStatesAndRetry() = runTest {
        var attempt = 0
        val client = HistorySearchClient {
            attempt += 1
            when (attempt) {
                1 -> HistorySearchResult(hits = emptyList(), localOnly = false)
                2 -> throw IllegalStateException("host unavailable")
                else -> HistorySearchResult(
                    hits = listOf(HistorySearchHit("t1", "Recovered", HistoryHitSource.USER, "retry succeeded", "m5")),
                )
            }
        }

        val controller = HistorySearchController(client, threadId = "t1", initialQuery = "needle", scope = this)
        controller.start()
        advanceTimeBy(HISTORY_SEARCH_DEBOUNCE_MS + 1L)
        runCurrent()
        assertEquals(HistorySearchStatus.DONE, controller.state.value.status)
        assertTrue(controller.state.value.showEmptyState)

        controller.onQueryChange("needle two")
        advanceTimeBy(HISTORY_SEARCH_DEBOUNCE_MS + 1L)
        runCurrent()
        assertEquals(HistorySearchStatus.FAILED, controller.state.value.status)
        assertTrue(controller.state.value.hits.isEmpty())

        controller.retry()
        assertEquals(HistorySearchStatus.SEARCHING, controller.state.value.status)
        advanceTimeBy(HISTORY_SEARCH_DEBOUNCE_MS + 1L)
        runCurrent()
        assertEquals(HistorySearchStatus.DONE, controller.state.value.status)
        assertEquals("retry succeeded", controller.state.value.hits.single().snippet)
    }

    @Test
    fun n7_403_conversationFindBarWiresHistorySearchAndRoutesHits() {
        val requests = mutableListOf<HistorySearchRequest>()
        val fakeClient = HistorySearchClient { req ->
            requests += req
            HistorySearchResult(hits = emptyList())
        }
        assertTrue(isRemoteMachineThreadId("goat2-remote:node-1:t9"))
        assertFalse(isRemoteMachineThreadId("t1"))
        assertFalse(isHistorySearchEligible("goat2-remote:node-1:t9", fakeClient))
        assertTrue(isHistorySearchEligible("t1", fakeClient))
        assertFalse(isHistorySearchEligible("t1", null))

        var threadId by mutableStateOf("goat2-remote:node-1:t9")
        val controller = Robolectric.buildActivity(MainActivity::class.java).setup()
        try {
            controller.get().setContent {
                root = LocalView.current as RootForTest
                GoatNativeTheme {
                    ConversationFindBar(
                        entries = listOf(ConversationFindEntry("m1", "find here")),
                        hasOlderHistory = false,
                        initialQuery = "  find  ",
                        onRevealMatch = {},
                        onClose = {},
                        threadId = threadId,
                        historySearchClient = fakeClient,
                        onOpenHistoryHit = { _, _ -> },
                    )
                }
            }
            shadowOf(Looper.getMainLooper()).idle()
            assertFalse("Remote thread hides Search history", allDescriptions().contains("Search history"))

            threadId = "t1"
            shadowOf(Looper.getMainLooper()).idle()
            assertTrue("Local thread shows Search history", allDescriptions().contains("Search history"))

            // Tapping Search history opens HistorySearchSheet and issues the debounced host search.
            clickByDescription("Search history")
            shadowOf(Looper.getMainLooper()).idle()
            shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(HISTORY_SEARCH_DEBOUNCE_MS + 50L))
            shadowOf(Looper.getMainLooper()).idle()
            assertEquals(listOf(HistorySearchRequest("find", HistorySearchScope.THREAD, "t1")), requests)
        } finally {
            controller.pause().stop().destroy()
            shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(16))
        }

        // Backward compatibility: existing onSearchHistory callback receives trimmed query.
        val searchHistoryQueries = mutableListOf<String>()
        val compatController = Robolectric.buildActivity(MainActivity::class.java).setup()
        try {
            compatController.get().setContent {
                root = LocalView.current as RootForTest
                GoatNativeTheme {
                    ConversationFindBar(
                        entries = listOf(ConversationFindEntry("m1", "find here")),
                        hasOlderHistory = false,
                        initialQuery = "  find bar ",
                        onRevealMatch = {},
                        onClose = {},
                        onSearchHistory = { searchHistoryQueries += it },
                    )
                }
            }
            shadowOf(Looper.getMainLooper()).idle()
            clickByDescription("Search history")
            assertEquals(listOf("find bar"), searchHistoryQueries)
        } finally {
            compatController.pause().stop().destroy()
            shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(16))
        }

        // Thread & bot hit routing parity (RN ConversationFind.tsx:28-38,85-94,133-135,193-204).
        val sameThreadHit = HistorySearchHit("t1", "T", HistoryHitSource.ASSISTANT, "find", messageId = "m1")
        assertEquals(
            HistoryHitSelectionAction.JumpInCurrentThread("find", startEntryId = "m1", jumpMessageId = "m1"),
            resolveThreadHistoryHitAction("t1", sameThreadHit, "find"),
        )
        val otherThreadHit = sameThreadHit.copy(threadId = "t2", messageId = "m7")
        assertEquals(
            HistoryHitSelectionAction.OpenOtherThread("t2", "find", jumpMessageId = "m7"),
            resolveThreadHistoryHitAction("t1", otherThreadHit, "find"),
        )
        val botItems = listOf(BotFindItem("item-1", "msg-1"), BotFindItem("item-2", "msg-2"))
        val sameBotHit = HistorySearchHit("t1", "Bot", HistoryHitSource.USER, "find", messageId = "msg-1")
        assertEquals(
            HistoryHitSelectionAction.JumpInCurrentThread("find", startEntryId = "item-1", jumpMessageId = "msg-1", botRowIndex = 0),
            resolveBotHistoryHitAction("t1", botItems, sameBotHit, "find"),
        )
        assertEquals(
            HistoryHitSelectionAction.OpenOtherThread("t2", "find", jumpMessageId = "m7"),
            resolveBotHistoryHitAction("t1", botItems, otherThreadHit, "find"),
        )

        // Labels, wire mapping, and timestamp formatting.
        assertEquals(Wave11FText.Res(R.string.w11f_find_history_scope_this_thread), findHistoryThisLabel(ConversationFindSurface.THREAD))
        assertEquals(Wave11FText.Res(R.string.w11f_find_history_scope_this_chat), findHistoryThisLabel(ConversationFindSurface.CHAT))
        assertEquals(
            Wave11FText.Res(R.string.w11f_find_history_scope_subtree),
            historyScopeLabel(HistorySearchScope.SUBTREE, findHistoryThisLabel(ConversationFindSurface.THREAD)),
        )
        assertEquals(
            Wave11FText.Res(R.string.w11f_find_history_scope_all_chats),
            historyScopeLabel(HistorySearchScope.ALL, findHistoryThisLabel(ConversationFindSurface.THREAD)),
        )
        assertEquals(HistoryHitSource.USER, HistoryHitSource.fromWire("user"))
        assertEquals(HistoryHitSource.ASSISTANT, HistoryHitSource.fromWire("assistant"))
        assertEquals(HistoryHitSource.TITLE, HistoryHitSource.fromWire("title"))
        assertEquals(HistoryHitSource.TITLE, HistoryHitSource.fromWire("unknown"))
        assertEquals(Wave11FText.Res(R.string.w11f_find_history_source_you), historyHitSourceLabel(HistoryHitSource.USER))
        assertEquals(Wave11FText.Res(R.string.w11f_find_history_source_assistant), historyHitSourceLabel(HistoryHitSource.ASSISTANT))
        assertEquals(Wave11FText.Res(R.string.w11f_find_history_source_title), historyHitSourceLabel(HistoryHitSource.TITLE))
        assertEquals("Title · Host", historyHitDisplayTitle(sameThreadHit.copy(title = "Title", hostName = "Host")))
        assertEquals("Title", historyHitDisplayTitle(sameThreadHit.copy(title = "Title", hostName = null)))
        assertNull(formatHistoryHitTimestamp(null))
        assertNull(formatHistoryHitTimestamp("not-a-date"))
        val formatted = formatHistoryHitTimestamp("2026-12-19T05:00:00Z", Locale.US, TimeZone.getTimeZone("UTC"))
        assertNotNull(formatted)
        assertEquals("You · $formatted", historyHitMetaLine("You", formatted))
        assertEquals("You", historyHitMetaLine("You", null))
    }
}
