package si.goat.mobile

import java.time.Instant
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.runCurrent
import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.Beta26Computer.Companion.ENV
import si.goat.mobile.Beta26Computer.Companion.REMOTE
import si.goat.mobile.core.ffi.NativeChangeKind
import si.goat.mobile.core.ffi.NativeClientChange
import si.goat.mobile.core.rpc.LiveGoatCoreClientCardMetadata
import si.goat.mobile.core.storage.ThreadsFilterStore
import si.goat.mobile.core.transport.InMemoryFleetKeyValueStore
import si.goat.mobile.features.threads.list.ProjectSectionsSource
import si.goat.mobile.features.threads.list.ThreadsViewModel

/**
 * A computer with `zero_idle_bootstrap/1` and its linked machines, answering as goat2-host-ws does (project_pages_rollups.rs): the active cards,
 * the counts of every group, an empty card_page, and group pages newest first.
 */
@OptIn(ExperimentalCoroutinesApi::class)
internal class ZeroIdleHost(private val scope: TestScope) {
    /** The cards by machine; null is the paired computer. It also relays the macmini, which reports its groups when it has none, too. */
    val cards = linkedMapOf<String?, LinkedHashMap<String, JSONObject>>(null to LinkedHashMap(), REMOTE to LinkedHashMap())

    /** Machines that name only a part of their groups, and how many groups they have more. */
    val unnamed = HashMap<String?, Int>()
    val offline = HashSet<String>()
    val refused = HashSet<String>()
    var isSilent = false
    val asked = ArrayList<JSONObject>()
    private var answered = 0
    private var seq = 1

    val computer: Beta26Computer by lazy {
        Beta26Computer.start(scope) { put("capabilities", JSONArray().put("zero_idle_bootstrap/1").put("fleet_thread_pages/1")) }
    }
    val runtime get() = computer.client.runtime
    val fill get() = runtime.threadFill.state.value
    private val subId get() = runtime.rpcCoordinator.subscriptionIdForScope(ENV, "ws:cards:$ENV")

    fun thread(id: String, project: String? = "p1", node: String? = null, minute: Int = 0, change: JSONObject.() -> Unit = {}): JSONObject {
        val at = Instant.parse("2026-12-20T00:00:00Z").plusSeconds(minute * 60L).toString()
        val card = JSONObject().put("id", id).put("title", id).put("status", "idle").put("projectId", project ?: JSONObject.NULL)
            .put("appliedSeq", seq++).put("createdAt", "2026-12-01T00:00:00Z").put("updatedAt", at)
            .apply { if (node != null) put("machine", JSONObject().put("nodeId", node).put("name", "macmini")) }.apply(change)
        cards.getOrPut(node) { LinkedHashMap() }[id] = card
        return card
    }

    private fun isActive(card: JSONObject) = card.optString("status") in setOf("running", "needs_you") || !card.isNull("pinnedAt")

    private fun live(node: String?) = cards[node].orEmpty().values.filter { it.isNull("archivedAt") }

    /** A group that lost its last thread is named once more, with none. */
    private val named = HashMap<String?, Set<String>>()

    private fun rows(node: String?): JSONArray {
        val groups = live(node).groupBy(LiveGoatCoreClientCardMetadata::groupKeyOf)
        val left = named.put(node, groups.keys).orEmpty() - groups.keys
        return JSONArray(
            left.map { key ->
                JSONObject().put("groupKey", key).put("kind", key.substringBefore(':')).put("total", 0).put("running", 0).put("needsYou", 0)
                    .put("failedUnread", 0).put("unread", 0).put("latestSeq", 6)
            } +
            groups.entries.sortedBy { it.key.startsWith("thread:") }.map { (key, members) ->
                val owner = key.removePrefix("thread:").takeIf { it != key }
                JSONObject().put("groupKey", key).put("kind", key.substringBefore(':')).put("total", members.size)
                    .put("projectId", key.removePrefix("project:").takeIf { it != key }).put("botId", key.removePrefix("bot:").takeIf { it != key })
                    .put("ownerThreadId", owner).put("ownerMissing", owner != null && live(node).none { it.getString("id") == owner })
                    .put("running", members.count { it.optString("status") == "running" }).put("needsYou", members.count { it.optString("status") == "needs_you" })
                    .put("failedUnread", 0).put("unread", members.count { it.optBoolean("unread") })
                    .put("latestActivityAt", members.maxOf { it.getString("updatedAt") }).put("latestSeq", 5)
            },
        )
    }

    fun sendRows(node: String? = null, isReset: Boolean = true) {
        val rows = rows(node)
        computer.emit(
            JSONObject().put("type", "group_rollups").put("subId", subId).apply { if (node != null) put("nodeId", node) }.put("epoch", "e").put("seq", seq++)
                .put("reset", isReset).put("groupCount", named.getValue(node).size + (unnamed[node] ?: 0)).put("stale", node in offline).put("rows", rows),
        )
    }

    /** The answer to the request of a connection. */
    fun answer() {
        send(cards.values.flatMap { it.values }.filter { it.isNull("archivedAt") && isActive(it) })
        cards.keys.forEach(::sendRows)
        computer.emit(JSONObject().put("type", "card_page").put("subId", subId).put("pages", JSONArray()))
        val remotes = JSONArray(cards.keys.filterNotNull().map { JSONObject().put("nodeId", it).put("epoch", "e").put("cardSeq", 1) })
        computer.emit(
            JSONObject().put("type", "cards_caught_up").put("subId", subId)
                .put("cursor", JSONObject().put("epoch", "e").put("cardSeq", seq).put("remotes", remotes)),
        )
        serve()
    }

    fun send(cards: List<JSONObject>) = computer.emit(JSONObject().put("type", "cards_changed").put("subId", subId).put("cards", JSONArray(cards)))

    /** Changes a card and sends it, as a computer does with every changed one. */
    fun change(id: String, node: String? = null, change: JSONObject.() -> Unit) {
        val card = cards.getValue(node).getValue(id).apply(change).put("appliedSeq", seq++)
        send(listOf(card))
        sendRows(node, isReset = false)
        serve()
    }

    /** Answers the group pages the app asked for, and those it asks for then. */
    fun serve() {
        while (!isSilent) {
            scope.runCurrent()
            val frames = computer.bridge.sentRawTextFrames.map { JSONObject(it.second) }.filter { it.optJSONObject("projectPage")?.optString("kind") == "group" }
            val frame = frames.getOrNull(answered) ?: break
            answered++
            answerPage(frame.getString("subId"), frame.getJSONObject("projectPage"))
        }
        scope.advanceTimeBy(2_000)
        scope.runCurrent()
    }

    private fun answerPage(subId: String, page: JSONObject) {
        asked += page
        val key = page.getString("groupKey")
        if (key in refused) {
            computer.emit(JSONObject().put("type", "error").put("subId", subId).put("code", "unavailable").put("message", "Not now."))
            return
        }
        val node = if (page.has("nodeId")) page.getString("nodeId") else null
        val members = live(node).filter { LiveGoatCoreClientCardMetadata.groupKeyOf(it) == key }
            .sortedWith(compareByDescending<JSONObject> { it.getString("updatedAt") }.thenBy { it.getString("id") })
        val from = if (page.isNull("before")) 0 else page.getInt("before")
        val end = minOf(members.size, from + page.getInt("limit"))
        computer.emit(JSONObject().put("type", "cards_changed").put("subId", subId).put("cards", JSONArray(members.subList(from, end))))
        val entry = JSONObject().put("projectId", JSONObject.NULL).put("before", if (end < members.size) "$end" else JSONObject.NULL)
            .put("totalCount", members.size).put("remaining", members.size - end)
        computer.emit(JSONObject().put("type", "card_page").put("subId", subId).put("pages", JSONArray().put(entry)))
    }

    /** The connection drops. */
    fun disconnect() {
        val socket = runtime.attachedSockets.getValue(ENV)
        computer.bridge.emitChange(
            NativeClientChange(
                revision = 5L, kind = NativeChangeKind.SOCKET_STATE_CHANGED, environmentId = ENV, socketId = socket.socketId, attachmentEpoch = 1L, connected = false,
            ),
        )
        scope.runCurrent()
    }

    /** The app dials again and the computer says hello, but has not answered yet. */
    fun reconnect() {
        val before = computer.bridge.openedManagedSockets.size
        var waited = 0
        while (computer.bridge.openedManagedSockets.size == before && waited++ < 60) { scope.advanceTimeBy(1_000); scope.runCurrent() }
        computer.connect(ENV, epoch = 2L)
        computer.hello { put("capabilities", JSONArray().put("zero_idle_bootstrap/1").put("fleet_thread_pages/1")) }
        answered = computer.bridge.sentRawTextFrames.count { JSONObject(it.second).optJSONObject("projectPage")?.optString("kind") == "group" }
    }

    fun list(
        filters: ThreadsFilterStore = ThreadsFilterStore(InMemoryFleetKeyValueStore()), sections: ProjectSectionsSource? = null,
    ) = ThreadsViewModel(computer.client, scope.backgroundScope, filterStore = filters, projectSections = sections).also { model ->
        model.screenShown()
        scope.backgroundScope.launch(UnconfinedTestDispatcher(scope.testScheduler)) { model.uiState.collect {} }
        scope.testScheduler.runCurrent()
    }

    companion object { val MACMINI = REMOTE }
}
