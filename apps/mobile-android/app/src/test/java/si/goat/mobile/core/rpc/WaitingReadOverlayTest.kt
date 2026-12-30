package si.goat.mobile.core.rpc

import java.util.concurrent.ConcurrentHashMap
import kotlinx.coroutines.flow.MutableStateFlow
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.core.ffi.DirectThreadReadsUniFfi
import si.goat.mobile.core.ffi.RustThreadNews
import si.goat.mobile.core.ffi.ThreadReadsFfi
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.features.threads.LiveThreadModels
import si.goat.mobile.features.threads.ThreadDetailSnapshot
import si.goat.mobile.features.usage.LiveGoatCoreClientUsageAndCatalog

/** Each call into the core costs far more than its answer, so a publish makes one, however many reads wait. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class WaitingReadOverlayTest {
    private class CountedRules : ThreadReadsFfi by DirectThreadReadsUniFfi {
        val asked = ArrayList<Int>()
        override fun showUnread(threads: List<RustThreadNews>): List<Boolean> {
            asked += threads.size
            return DirectThreadReadsUniFfi.showUnread(threads)
        }
    }

    private val rules = CountedRules()
    private val sequences = ConcurrentHashMap<String, Long>()
    private var waiting = emptyMap<String, Long>()
    private val workspace = MutableStateFlow(
        WorkspaceSnapshot(
            connectionState = CoreConnectionState.Connected(ENV, "Mac", "LAN"), activeEnvironmentName = "Mac", accountInitial = "G", needsYouCount = 0,
            bots = emptyList(), threads = emptyList(), inboxItems = emptyList(), librarySections = emptyList(), hosts = emptyList(),
        ),
    )
    private val threadFlows = ConcurrentHashMap<String, MutableStateFlow<ThreadDetailSnapshot?>>()
    private val store = LiveGoatCoreClientCardsStore(
        workspaceFlow = workspace, threadFlows = threadFlows, streamingDeltaFlows = ConcurrentHashMap(), latestSeqByThread = sequences,
        threadModels = LiveThreadModels(catalog = LiveGoatCoreClientUsageAndCatalog { NOW_MS }, threads = threadFlows),
        onFleetUpdated = {}, onCardsCaughtUpProvider = { null }, onCardsCursorUpdatedProvider = { null }, clockMs = { NOW_MS },
        coalesceScope = null, cardsPublishDebounceMs = 0L, coalesceYieldOnly = true,
        waitingReads = WaitingReadOverlay(sequences, rules) { waiting },
    )

    private fun card(id: String, seq: Long = 7L, title: String = "$id at $seq") =
        JSONObject().put("id", id).put("title", title).put("status", "idle").put("unread", true).put("appliedSeq", seq)
    private fun unread() = workspace.value.threads.filter { it.unreadCount > 0 }.map { it.title }
    private fun unseen() = store.threadsListMetadata.value.filterValues { it.hasUnseenCompletion }.keys

    @Test
    fun oneChangedCardAsksOnceWhileFiveHundredReadsWait() {
        val ids = (0 until 500).map { "t$it" }
        store.upsertCards(ENV, ids.map { card(it) })
        assertEquals(500, unread().size)
        assertEquals("nothing waits", emptyList<Int>(), rules.asked)
        waiting = ids.associate { "$ENV::$it" to 7L }
        store.upsertCards(ENV, listOf(card("t1", title = "renamed")))
        assertEquals("one call for the cards and their metadata", listOf(500), rules.asked)
        assertEquals(emptyList<String>(), unread())
        assertEquals(emptySet<String>(), unseen())
        store.upsertCards(ENV, listOf(card("t1", seq = 8L)))
        assertEquals(listOf(500, 500), rules.asked)
        assertEquals("news after the read", listOf("t1 at 8"), unread())
        assertEquals(setOf("$ENV::t1"), unseen())
    }

    private companion object {
        const val ENV = "env-1"
        const val NOW_MS = 1_797_844_000_000L
    }
}
