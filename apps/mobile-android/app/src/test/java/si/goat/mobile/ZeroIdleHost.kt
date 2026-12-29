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
import si.goat.mobile.Beta26Computer.Companion.MINI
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
internal class ZeroIdleHost(
    private val scope: TestScope, private val isMacminiPaired: Boolean = false, private val sendsWholeList: Boolean = false,
    /** It never answered. Otherwise the first connection has already ended with an empty list. */
    private val isNew: Boolean = false,
) {
    /** The cards by machine; null is the paired computer. It also relays the macmini, which reports its groups when it has none, too. */
    val cards = linkedMapOf<String?, LinkedHashMap<String, JSONObject>>(null to LinkedHashMap(), REMOTE to LinkedHashMap())

    /** Machines that name only a part of their groups, and how many groups they have more. */
    val unnamed = HashMap<String?, Int>()
    val offline = HashSet<String>()
    val refused = HashSet<String>()
    /** Linked machines that are too old to be asked for a group. */
    val outdated = HashSet<String>()
    var isSilent = false
    var refusesPage: (JSONObject) -> Boolean = { false }
    var beforePage: (JSONObject) -> Unit = {}
    /** Groups that found no room among the rows. */
    val cutOff = HashSet<String>()
    val asked = ArrayList<JSONObject>()
    private var answered = 0
    private var seq = 1

    /** A computer without zero_idle_bootstrap/1 sends every card at once and counts nothing. */
    private val capabilities = JSONArray().apply { if (!sendsWholeList) put("zero_idle_bootstrap/1").put("fleet_thread_pages/1") }

    val computer: Beta26Computer by lazy { Beta26Computer.start(scope, pairsMacmini = isMacminiPaired, saysHello = !isNew) { put("capabilities", capabilities) } }
    val runtime get() = computer.client.runtime
    val fill get() = runtime.threadFill.state.value
    fun subId(env: String = ENV) = runtime.rpcCoordinator.subscriptionIdForScope(env, "ws:cards:$env")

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
            groups.entries.filter { it.key !in cutOff }.sortedBy { it.key.startsWith("thread:") }.map { (key, members) ->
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

    fun sendRows(node: String? = null, isReset: Boolean = true, env: String = ENV) {
        val rows = rows(node)
        computer.emit(
            JSONObject().put("type", "group_rollups").put("subId", subId(env)).apply { if (node != null && env == ENV) put("nodeId", node) }.put("epoch", "e").put("seq", seq++)
                .put("reset", isReset).put("groupCount", named.getValue(node).size + (unnamed[node] ?: 0)).put("stale", node in offline).put("rows", rows), env,
        )
    }

    /** The answer to the request of a connection. The macmini names its cards as its own. */
    fun answer(env: String = ENV) {
        val machines = if (env == ENV) cards.keys.toList() else listOf(REMOTE)
        val isWhole = sendsWholeList && env == ENV
        send(machines.flatMap(::live).filter { isWhole || isActive(it) }, env)
        if (!isWhole) machines.forEach { sendRows(it, env = env) }
        catchUp(env)
    }

    private fun catchUp(env: String = ENV) {
        computer.emit(JSONObject().put("type", "card_page").put("subId", subId(env)).put("pages", JSONArray()), env)
        val remotes = JSONArray(if (env == ENV) cards.keys.filterNotNull().map { JSONObject().put("nodeId", it).put("epoch", "e").put("cardSeq", 1) } else emptyList())
        computer.emit(
            JSONObject().put("type", "cards_caught_up").put("subId", subId(env))
                .put("cursor", JSONObject().put("epoch", "e").put("cardSeq", seq).put("remotes", remotes)),
            env,
        )
        serve()
    }

    /** A machine starts over, or the whole feed when it fell behind: the reset, its active cards, its rows and the end. */
    fun startOver(node: String?) {
        val reset = JSONObject().put("type", "cards_reset").put("subId", subId()).put("reason", if (node == null) "too_far_behind" else "epoch_changed")
        if (node != null) reset.put("machine", JSONObject().put("nodeId", node).put("name", "macmini"))
        computer.emit(reset)
        val machines = if (node == null) cards.keys.toList() else listOf(node)
        send(machines.flatMap(::live).filter(::isActive))
        machines.forEach(::sendRows)
        catchUp()
    }

    private fun own(card: JSONObject, env: String) = if (env == ENV) card else JSONObject(card.toString()).apply { remove("machine") }

    /** Sends every card in a frame of its own, as the computer does with a page. */
    var sendsSingleCards = false

    fun send(cards: List<JSONObject>, env: String = ENV) = computer.emit(
        JSONObject().put("type", "cards_changed").put("subId", subId(env)).put("cards", JSONArray(cards.map { own(it, env) })), env,
    )

    /** Changes a card and sends it, as a computer does with every changed one. */
    fun change(id: String, node: String? = null, change: JSONObject.() -> Unit) {
        val card = cards.getValue(node).getValue(id).apply(change).put("appliedSeq", seq++)
        send(listOf(card))
        sendRows(node, isReset = false)
        serve()
    }

    /** Answers the group pages the app asked for, and those it asks for then. */
    fun serve() {
        computer.deliver()
        while (!isSilent) {
            scope.runCurrent()
            val frame = pageFrames().getOrNull(answered) ?: break
            val socket = computer.bridge.sentRawTextFrames.first { it.second.contains("\"" + frame.getString("subId") + "\"") }.first
            answered++
            answerPage(frame.getString("subId"), frame.getJSONObject("projectPage"), if (runtime.attachedSockets[MINI]?.socketId == socket) MINI else ENV)
            computer.deliver()
        }
        scope.advanceTimeBy(2_000)
        scope.runCurrent()
    }

    fun pageFrames() =
        computer.bridge.sentRawTextFrames.map { JSONObject(it.second) }.filter { it.optJSONObject("projectPage")?.optString("kind") == "group" }

    private fun answerPage(subId: String, page: JSONObject, env: String) {
        asked += page
        beforePage(page)
        val key = page.getString("groupKey")
        if (key in refused || refusesPage(page)) {
            computer.emit(JSONObject().put("type", "error").put("subId", subId).put("code", "unavailable").put("message", "Not now."), env)
            return
        }
        val node = if (env == MINI) REMOTE else if (page.has("nodeId")) page.getString("nodeId") else null
        if (node in outdated) {
            val message = "macmini runs an older GOAT 2; update it to open its groups"
            computer.emit(JSONObject().put("type", "error").put("subId", subId).put("code", "remote_outdated").put("message", message), env)
            return
        }
        val members = live(node).filter { LiveGoatCoreClientCardMetadata.groupKeyOf(it) == key }
            .sortedWith(compareByDescending<JSONObject> { it.getString("updatedAt") }.thenBy { it.getString("id") })
        if (members.isEmpty() && page.isNull("before")) {
            computer.emit(JSONObject().put("type", "error").put("subId", subId).put("code", "bad_frame").put("message", "there is no such group"), env)
            return
        }
        val from = if (page.isNull("before")) 0 else page.getInt("before")
        val end = minOf(members.size, from + page.getInt("limit"))
        val cards = members.subList(from, end).map { own(it, env) }
        if (sendsSingleCards) cards.forEach { computer.emit(JSONObject().put("type", "card_changed").put("subId", subId).put("card", it), env) }
        else computer.emit(JSONObject().put("type", "cards_changed").put("subId", subId).put("cards", JSONArray(cards)), env)
        val entry = JSONObject().put("projectId", JSONObject.NULL).put("before", if (end < members.size) "$end" else JSONObject.NULL)
            .put("totalCount", members.size).put("remaining", members.size - end)
        computer.emit(JSONObject().put("type", "card_page").put("subId", subId).put("pages", JSONArray().put(entry)), env)
    }

    /** The connection drops. */
    fun disconnect(env: String = ENV) {
        val socket = runtime.attachedSockets.getValue(env)
        computer.bridge.emitChange(
            NativeClientChange(
                revision = 5L, kind = NativeChangeKind.SOCKET_STATE_CHANGED, environmentId = env, socketId = socket.socketId, attachmentEpoch = 1L, connected = false,
            ),
        )
        scope.runCurrent()
    }

    /** The app dials again and the computer says hello, but has not answered yet. */
    fun reconnect(env: String = ENV) {
        fun opened() = computer.bridge.openedManagedSockets.count { it.first == env }
        val before = opened()
        var waited = 0
        while (opened() == before && waited++ < 60) { scope.advanceTimeBy(1_000); scope.runCurrent() }
        if (env == MINI) connectMacmini(epoch = 2L) else {
            computer.connect(ENV, epoch = 2L)
            computer.hello { put("capabilities", capabilities) }
        }
        answered = pageFrames().size
    }

    /** The macmini is paired too, and counts its threads itself. */
    fun connectMacmini(epoch: Long = 1L) {
        computer.connect(MINI, epoch)
        val hello = JSONObject().put("hostVersion", "2.5.0").put("capabilities", JSONArray().put("zero_idle_bootstrap/1").put("fleet_thread_pages/1"))
        computer.emit(
            JSONObject().put("type", "phone_hello").put("environmentId", MINI).put("label", "macmini").put("phoneId", "phone-1").put("hello", hello)
                .put("scopes", JSONArray(listOf("orchestration:read", "orchestration:operate"))),
            MINI,
        )
    }

    fun list(
        filters: ThreadsFilterStore = ThreadsFilterStore(InMemoryFleetKeyValueStore()), sections: ProjectSectionsSource? = null,
    ) = ThreadsViewModel(computer.client, scope.backgroundScope, filterStore = filters, projectSections = sections).also(::follow)

    /** The screen shows the list. */
    fun follow(model: ThreadsViewModel) {
        model.screenShown()
        scope.backgroundScope.launch(UnconfinedTestDispatcher(scope.testScheduler)) { model.uiState.collect {} }
        scope.testScheduler.runCurrent()
    }

    companion object { val MACMINI = REMOTE }
}
