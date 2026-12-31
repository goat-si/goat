package si.goat.mobile.core.rpc

import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.update
import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.core.ffi.DirectInboxUniFfi
import si.goat.mobile.core.ffi.InboxComputer
import si.goat.mobile.core.ffi.InboxFleet
import si.goat.mobile.core.ffi.InboxRef
import si.goat.mobile.core.ffi.InboxRoute
import si.goat.mobile.core.ffi.InboxRow
import si.goat.mobile.core.models.GoatCoreLog
import si.goat.mobile.core.models.InboxItem
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.features.inbox.InboxApprovalOption
import si.goat.mobile.features.inbox.InboxApprovalRequestKind
import si.goat.mobile.features.inbox.InboxHandoffKind
import si.goat.mobile.features.inbox.InboxQuestion
import si.goat.mobile.features.inbox.InboxRouting
import si.goat.mobile.features.inbox.InboxSecretKind

/** What the card of a listed request draws. Which request it is, and where its answer goes, is in its [InboxRow]. */
internal data class InboxResolutionMeta(
    val itemId: String, val environmentId: String, val threadId: String, val source: String,
    val rawKind: String = "", val threadTitle: String? = null, val firstQuestionId: String?, val options: List<Pair<String, String>>,
    val optionConsequences: Map<String, String> = emptyMap(), val recommended: String? = null, val questions: List<InboxQuestion> = emptyList(),
    val approvalOptions: List<InboxApprovalOption>? = null,
    val approvalRequestKind: InboxApprovalRequestKind? = null, val approvalReason: String? = null, val isTextCut: Boolean = false, val routing: InboxRouting = InboxRouting(),
    /** The list has the item of the approval. Without it nothing in the list says whether the request names one. */
    val isItemListed: Boolean = true,
    /** Its text says that one call is approved. That can be a call of a script, and the list never says which. */
    val isSingleCall: Boolean = false,
    val handoffKind: InboxHandoffKind = InboxHandoffKind.STEP, val handoffLocation: String? = null,
    val handoffNeed: String? = null, val handoffTabId: String? = null,
    val secretKind: InboxSecretKind = InboxSecretKind.SECRET, val secretPlaceholder: String? = null, val secretPendingHandoff: Boolean = false,
    val remoteMachineNodeId: String? = null, val remoteMachineName: String? = null,
)

internal class InboxListing(val row: InboxRow, val item: InboxItem, val meta: InboxResolutionMeta)

/** The Inbox lists of every paired computer. The shared core joins them and says where an answer goes. This keeps what the cards draw. */
internal class LiveInboxLists(
    private val workspaceFlow: MutableStateFlow<WorkspaceSnapshot>,
    /** With a connection of its own. A computer that only its hub reaches is answered over the hub. */
    private val isDirectlyConnected: (String) -> Boolean,
    /** The environment id of every id a computer is known by. */
    private val environmentsByNode: () -> Map<String, String>,
    private val clockMs: () -> Long,
) {
    private class Parts(val snapshotId: String, var nextIndex: Int, val items: MutableList<JSONObject>)

    private val lock = Any()
    private val publishing = Any()
    private val fleet: InboxFleet by lazy { DirectInboxUniFfi.fleet() }
    private val cards = HashMap<String, Map<String, Pair<InboxItem, InboxResolutionMeta>>>()
    private val pendingParts = HashMap<String, Parts>()
    private val dismissedBadgeCounts = LinkedHashMap<String, Int>()
    private val disconnected = HashSet<String>()

    /** The computers that sent their list on the connection they have now. */
    private val listedNow = HashSet<String>()

    /** The ids that hubs use for other computers. A computer can have several, and the core takes one. */
    private val nodesNamedByHubs = LinkedHashSet<String>()

    @Volatile private var listings: Map<String, InboxListing> = emptyMap()

    /** Hears of every new list before a screen does. */
    @Volatile var onListed: ((Collection<InboxListing>) -> Unit)? = null

    fun hasLists(): Boolean = synchronized(lock) { cards.isNotEmpty() }

    /** The listed request by the item id of its card. */
    fun listing(itemId: String): InboxListing? = listings[itemId]

    /** The request that a card, a notification or a link means. */
    fun find(wanted: InboxRef): InboxListing? = synchronized(lock) {
        fleet.setComputers(computers(forAnswer = true))
        fleet.find(wanted)?.let(::listingOf)
    }

    /** Where an answer goes. [loadedRequestId] is the request on screen that was read from its thread. */
    fun answerTarget(wanted: InboxRef, loadedRequestId: String?): InboxRoute = synchronized(lock) {
        fleet.setComputers(computers(forAnswer = true))
        fleet.answerTarget(wanted, loadedRequestId)
    }

    /** False while this computer's list is missing or from an earlier connection. A request that is not in it can still be open then. */
    fun isCurrent(environmentId: String): Boolean = isDirectlyConnected(environmentId) && synchronized(lock) { environmentId in listedNow }

    fun handleFrame(environmentId: String, root: JSONObject) {
        val items = synchronized(lock) { joinParts(environmentId, root) } ?: return
        val name = workspaceFlow.value.hosts.firstOrNull { it.id == environmentId }?.name ?: workspaceFlow.value.activeEnvironmentName ?: environmentId
        val nodes = environmentsByNode()
        val nowMs = clockMs()
        val drawn = items.mapNotNull { LiveGoatCoreClientProjections.parseDecisionItem(environmentId, name, it, nowMs, nodes) }.associateBy { it.first.id }
        synchronized(lock) {
            if (!fleet.applyList(environmentId, JSONArray(items).toString())) return GoatCoreLog.w("Inbox list of env=$environmentId could not be read")
            cards[environmentId] = drawn
            items.mapNotNullTo(nodesNamedByHubs) { it.optJSONObject("machine")?.optNullableString("nodeId")?.trim() }
            disconnected.remove(environmentId)
            listedNow.add(environmentId)
            dismissedBadgeCounts.remove(environmentId)
        }
        publish()
    }

    /** All items of a list, or null while parts of it are missing. */
    private fun joinParts(environmentId: String, root: JSONObject): List<JSONObject>? {
        val items = collectJsonObjects(root.optJSONArray("items") ?: JSONArray())
        val known = pendingParts.remove(environmentId)
        val part = root.optJSONObject("part") ?: return items
        val index = part.optInt("index", -1)
        val parts = when {
            index == 0 -> Parts(part.optString("snapshotId", ""), 0, ArrayList())
            known != null && known.snapshotId == part.optString("snapshotId", "") && known.nextIndex == index -> known
            else -> return null
        }
        parts.items += items
        parts.nextIndex = index + 1
        if (part.optBoolean("last", false)) return parts.items
        pendingParts[environmentId] = parts
        return null
    }

    fun onConnected(environmentId: String) {
        // Also without a list of its own: it can now take the answers that went through a hub.
        if (synchronized(lock) { disconnected.remove(environmentId); cards.isNotEmpty() }) publish()
    }

    fun onDisconnected(environmentId: String) {
        val shows = synchronized(lock) {
            disconnected.add(environmentId)
            listedNow.remove(environmentId)
            dismissedBadgeCounts.remove(environmentId) != null || cards.isNotEmpty()
        }
        if (shows) publish()
    }

    /** The computer counted what still waits after a notification was dismissed. */
    fun onBadgeCount(environmentId: String, count: Int) {
        val hasLists = synchronized(lock) {
            disconnected.remove(environmentId)
            dismissedBadgeCounts[environmentId] = count
            cards.isNotEmpty()
        }
        publish(updateItems = hasLists)
    }

    fun remove(environmentId: String) = synchronized(lock) {
        if (cards.remove(environmentId) != null) fleet.removeComputer(environmentId)
        dismissedBadgeCounts.remove(environmentId)
        disconnected.remove(environmentId)
        listedNow.remove(environmentId)
        pendingParts.remove(environmentId)
        Unit
    }

    /** A list stays on screen until its connection is known to be gone. An answer takes only a connection that is there. */
    private fun computers(forAnswer: Boolean): List<InboxComputer> {
        val environments = environmentsByNode()
        val named = nodesNamedByHubs.filter { environments[it] != null && environments[it] != it }.associateBy { environments[it] }
        val names = workspaceFlow.value.hosts.associate { it.id to it.name }
        return (environments.values + cards.keys).distinct().map { id ->
            InboxComputer(id, named[id], names[id], isDirectlyConnected(id) || (!forAnswer && id in cards && id !in disconnected))
        }
    }

    private fun listingOf(row: InboxRow): InboxListing? = cards[row.environmentId]?.get(row.itemId)?.let { (item, meta) -> InboxListing(row, item, meta) }

    fun publish(updateItems: Boolean = true) = synchronized(publishing) {
        val (listed, waiting) = synchronized(lock) {
            if (cards.isNotEmpty()) fleet.setComputers(computers(forAnswer = false))
            val rows = if (cards.isEmpty()) emptyList() else fleet.rows()
            val listed = rows.filter { dismissedBadgeCounts[it.environmentId] != 0 }.mapNotNull(::listingOf)
            listings = listed.associateBy { it.row.itemId }
            listed to listed.count { it.row.environmentId !in dismissedBadgeCounts && !it.row.routedToParent } +
                dismissedBadgeCounts.entries.sumOf { (id, count) -> if (isDirectlyConnected(id) || id !in disconnected) count else 0 }
        }
        onListed?.invoke(listed)
        workspaceFlow.update { if (updateItems) it.copy(inboxItems = listed.map(InboxListing::item), needsYouCount = waiting) else it.copy(needsYouCount = waiting) }
    }
}
