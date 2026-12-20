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

/**
 * N7-403 (P1):
 * (1) Manual match selection keyed by (query, entryId, occurrence) (RN ConversationFindBar.tsx:86-99,129-135).
 * (2) Native HistorySearchSheet and Search history wiring (RN HistorySearchSheet.tsx:1-204, ConversationFind.tsx:28-96,186-206).
 */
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

    private fun allTexts(): List<String> = allNodes().flatMap { node ->
        node.config.getOrNull(SemanticsProperties.Text).orEmpty().map { it.text }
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

    private fun clickByText(text: String) {
        val node = allNodes().firstOrNull { node ->
            val texts = node.config.getOrNull(SemanticsProperties.Text).orEmpty().map { it.text }
            texts.any { it.contains(text) } && node.config.getOrNull(SemanticsActions.OnClick) != null
        } ?: error("Clickable node containing text='$text' not found; texts=${allTexts()}")
        node.config.getOrNull(SemanticsActions.OnClick)?.action?.invoke()
        shadowOf(Looper.getMainLooper()).idle()
    }

    @Test
    fun n7_403_loadingOlderMessagesKeepsManualSelectionKeyedByEntryAndOccurrence() {
        var entries by mutableStateOf(
            listOf(
                ConversationFindEntry("m1", "alpha find one"),
                ConversationFindEntry("m2", "bravo find two and find again"),
                ConversationFindEntry("m3", "charlie find three"),
            ),
        )
        val revealed = mutableListOf<ConversationFindMatch>()
        val controller = Robolectric.buildActivity(MainActivity::class.java).setup()
        try {
            controller.get().setContent {
                root = LocalView.current as RootForTest
                GoatNativeTheme {
                    ConversationFindBar(
                        entries = entries,
                        hasOlderHistory = true,
                        initialQuery = "find",
                        onRevealMatch = { revealed += it },
                        onClose = {},
                    )
                }
            }
            shadowOf(Looper.getMainLooper()).idle()
            assertTrue("Expected 4/4 initially, got ${allTexts()}", allTexts().contains("4/4"))

            // Step previous once -> m2#1 ("find again", 3/4).
            revealed.clear()
            clickByDescription("Previous match")
            assertEquals(listOf("m2" to 1), revealed.map { it.entryId to it.occurrence })
            assertTrue("Expected 3/4 after stepping back, got ${allTexts()}", allTexts().contains("3/4"))

            // Prepend older messages with 2 matches before m1 -> total 6 matches.
            // Selection MUST stay on (m2, occurrence=1), now index 4 -> counter 5/6.
            entries = listOf(ConversationFindEntry("m0", "older find zero and find minus")) + entries
            shadowOf(Looper.getMainLooper()).idle()
            assertTrue(
                "Prepending older matches must keep selection on m2#1 (5/6), got ${allTexts()}",
                allTexts().contains("5/6"),
            )

            // Stepping next from m2#1 must advance to m3#0 (6/6), not shift to an earlier match.
            revealed.clear()
            clickByDescription("Next match")
            assertEquals(listOf("m3" to 0), revealed.map { it.entryId to it.occurrence })
            assertTrue("Expected 6/6 after stepping next, got ${allTexts()}", allTexts().contains("6/6"))
        } finally {
            controller.pause().stop().destroy()
            shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(16))
        }
    }

    @Test
    fun n7_403_streamingNewMessagesAndQueryChangesFollowKeyedSelectionRules() {
        val initialEntries = listOf(
            ConversationFindEntry("m1", "find one"),
            ConversationFindEntry("m2", "find two and find again"),
            ConversationFindEntry("m3", "find three"),
        )
        val initialMatches = findConversationMatches(initialEntries, "find")
        val settled = ConversationFindState(query = "find").settle(initialMatches)
        val stepped = settled.step(-1, initialMatches)
        assertEquals(ConversationFindSelection("find", "m2", 1), stepped.selectedMatch)
        assertEquals(2, resolveFindDisplayIndex(stepped, initialMatches))

        // Streaming new messages at the end keeps selection pinned on (m2, 1) at index 2 (3/6).
        val streamedEntries = initialEntries + ConversationFindEntry("m4", "find four and find five")
        val streamedMatches = findConversationMatches(streamedEntries, "find")
        assertEquals(2, resolveFindDisplayIndex(stepped, streamedMatches))
        assertEquals("m2", streamedMatches[2].entryId)
        assertEquals(1, streamedMatches[2].occurrence)

        // Prepending older messages shifts index to 4 (5/8) while keeping (m2, 1).
        val withOlder = listOf(ConversationFindEntry("m0", "find old and find older")) + streamedEntries
        val olderMatches = findConversationMatches(withOlder, "find")
        assertEquals(4, resolveFindDisplayIndex(stepped, olderMatches))
        val steppedPrev = stepped.step(-1, olderMatches)
        assertEquals(ConversationFindSelection("find", "m2", 0), steppedPrev.selectedMatch)
        assertEquals(3, resolveFindDisplayIndex(steppedPrev, olderMatches))

        // Different settledQuery invalidates selectedMatch -> falls back to startEntryId or newest.
        val staleQueryState = stepped.copy(query = "one", settledQuery = "one", startEntryId = null)
        assertEquals(0, resolveFindDisplayIndex(staleQueryState, findConversationMatches(initialEntries, "one")))

        // Selected match disappearing falls back to startEntryId (if loaded) or newest match.
        val withoutM2 = findConversationMatches(
            listOf(ConversationFindEntry("m1", "find one"), ConversationFindEntry("m3", "find three")),
            "find",
        )
        assertEquals(1, resolveFindDisplayIndex(stepped, withoutM2))
        assertEquals(0, resolveFindDisplayIndex(stepped.copy(startEntryId = "m1"), withoutM2))

        // Typing a new query clears selectedMatch, manual, and startEntryId.
        val typed = stepped.copy(startEntryId = "m1").withQuery("three")
        assertNull(typed.selectedMatch)
        assertFalse(typed.manual)
        assertNull(typed.startEntryId)

        // openFromHistoryHit positions on startEntryId without auto-revealing newest match.
        val fromHit = stepped.openFromHistoryHit(query = "find", startEntryId = "m1")
        assertNull(fromHit.selectedMatch)
        assertFalse(fromHit.manual)
        assertEquals("m1", fromHit.startEntryId)
        assertEquals(0, resolveFindDisplayIndex(fromHit, initialMatches))
        val autoReveal = fromHit.resolveAutoReveal(initialMatches)
        assertNull(autoReveal.match)
        assertEquals("find", autoReveal.state.revealedQuery)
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
    fun n7_403_historySheetContentRendersScopesStatesAndSelectsHit() {
        var uiState by mutableStateOf(
            HistorySearchUiState(query = "find bar", scope = HistorySearchScope.THREAD, status = HistorySearchStatus.SEARCHING),
        )
        val selectedScopes = mutableListOf<HistorySearchScope>()
        var retried = 0
        var closed = 0
        val openedHits = mutableListOf<HistorySearchHit>()

        val controller = Robolectric.buildActivity(MainActivity::class.java).setup()
        try {
            controller.get().setContent {
                root = LocalView.current as RootForTest
                GoatNativeTheme {
                    HistorySearchSheetContent(
                        state = uiState,
                        thisLabel = "This thread",
                        autoFocusQuery = false,
                        onQueryChange = {},
                        onSelectScope = { selectedScopes += it },
                        onRetry = { retried += 1 },
                        onClose = { closed += 1 },
                        onOpenHit = { openedHits += it },
                    )
                }
            }
            shadowOf(Looper.getMainLooper()).idle()

            assertTrue(allTexts().contains("Search history"))
            assertTrue(allTexts().contains("This thread"))
            assertTrue(allTexts().contains("Subtree"))
            assertTrue(allTexts().contains("All chats"))
            assertTrue(allTexts().contains("Searching…"))
            assertTrue(allDescriptions().contains("Close"))
            assertTrue(allDescriptions().contains("Search past messages"))

            clickByText("Subtree")
            clickByText("All chats")
            assertEquals(listOf(HistorySearchScope.SUBTREE, HistorySearchScope.ALL), selectedScopes)

            uiState = uiState.copy(status = HistorySearchStatus.DONE, hits = emptyList())
            shadowOf(Looper.getMainLooper()).idle()
            assertTrue(allTexts().contains("No results"))

            uiState = uiState.copy(status = HistorySearchStatus.FAILED, hits = emptyList())
            shadowOf(Looper.getMainLooper()).idle()
            assertTrue(allTexts().contains("Couldn't search history. Try again"))
            clickByText("Couldn't search history. Try again")
            assertEquals(1, retried)

            val hit = HistorySearchHit("t1", "Fix mobile", HistoryHitSource.ASSISTANT, "the find bar steps", "m9", hostName = "Mac Studio")
            uiState = HistorySearchUiState("find bar", HistorySearchScope.THREAD, HistorySearchStatus.DONE, listOf(hit), localOnly = true)
            shadowOf(Looper.getMainLooper()).idle()
            assertTrue(allTexts().contains("Searched this computer only."))
            assertTrue(allTexts().contains("Assistant"))
            assertTrue(allTexts().contains("the find bar steps"))
            assertFalse("This thread tab must hide thread title", allTexts().any { it.contains("Fix mobile") })

            uiState = uiState.copy(scope = HistorySearchScope.ALL, localOnly = false)
            shadowOf(Looper.getMainLooper()).idle()
            assertTrue(allTexts().contains("Fix mobile · Mac Studio"))
            clickByText("the find bar steps")
            assertEquals(listOf(hit), openedHits)

            clickByDescription("Close")
            assertEquals(1, closed)
        } finally {
            controller.pause().stop().destroy()
            shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(16))
        }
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
