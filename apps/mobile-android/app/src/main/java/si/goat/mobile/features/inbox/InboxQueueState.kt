package si.goat.mobile.features.inbox


enum class InboxDisplayMode { GROUPED, FOCUS }
enum class InboxCountKind { LOADED, NEED_YOU, WITH_AGENTS }

/**
 * Actionable Inbox badge count mirroring RN `liveInboxBadgeCount` / `inboxQueueWaitingCount`
 * (`apps/mobile/src/features/workspace/InboxTabScreen.tsx:355`, `features/decisions/inboxBadge.ts:16-31`).
 * Excludes items routed to a parent agent (`routedToAgent == true`) so only person-actionable items count.
 */
fun inboxActionableBadgeCount(snapshot: InboxQueueSnapshot): Int =
    snapshot.items.count { !it.routedToAgent }

fun inboxShowsFilters(queueCount: Int, machineCount: Int) = queueCount > 1 || machineCount > 1

/** RN features/workspace/InboxTabScreen.tsx:740-768, 920-948. */
fun inboxVisibleKinds(items: List<InboxQueueItem>): List<InboxQueueKind?> =
    listOf(null) + InboxQueueKind.entries.filter { kind -> items.any { it.kind == kind } }

/** Presentation choices for RN features/workspace/InboxTabScreen.tsx:329-335, 700-731. */
data class InboxQueueState(
    val items: List<InboxQueueItem> = emptyList(),
    val isLoading: Boolean = false,
    val waitingCount: Int? = null,
    val selectedMachineId: String? = null,
    val selectedKind: InboxQueueKind? = null,
    val expandedId: String? = null,
    val mode: InboxDisplayMode = InboxDisplayMode.GROUPED,
    val searchQuery: String = "",
) {
    val showModeSwitch: Boolean get() = items.isNotEmpty()
    val filteredItems: List<InboxQueueItem> get() = items.filter {
        (selectedMachineId == null || it.machineId == selectedMachineId) &&
            (selectedKind == null || it.kind == selectedKind) &&
            inboxMatchesSearch(it, searchQuery)
    }
    fun focusOrder(skipped: List<String>): List<InboxQueueItem> {
        val matching = filteredItems
        return matching.filterNot { it.id in skipped } +
            skipped.mapNotNull { id -> matching.find { it.id == id } }
    }

    val count: Pair<InboxCountKind, Int>? get() {
        val waiting = waitingCount ?: items.count { !it.routedToAgent }
        return when {
            isLoading && items.isNotEmpty() -> InboxCountKind.LOADED to items.size
            waiting > 0 -> InboxCountKind.NEED_YOU to waiting
            items.isNotEmpty() -> InboxCountKind.WITH_AGENTS to items.size
            else -> null
        }
    }
    /** RN features/workspace/InboxTabScreen.tsx:1260-1265, 1330-1340. */
    fun toggleRow(id: String): InboxQueueState = copy(expandedId = if (expandedId == id) null else id)
}
