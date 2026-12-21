package si.goat.mobile.features.library.memory

import si.goat.mobile.core.transport.FleetMachine
import si.goat.mobile.core.transport.FleetStatus
import si.goat.mobile.core.transport.rank
import java.text.Collator

/** Selection precedence from RN features/workspace/LibraryTabScreen.tsx:140-200. */
internal class LibraryMachineSelection(lastBrowsableId: String? = null) {
    var lastBrowsableId: String? = lastBrowsableId
        private set
    private var localChoice: Pair<Long, String>? = null

    /** RN features/workspace/LibraryTabScreen.tsx:186-201. */
    fun choose(id: String, sharedRevision: Long, browsable: Boolean) {
        localChoice = sharedRevision to id
        if (browsable) lastBrowsableId = id
    }

    /** RN features/workspace/LibraryTabScreen.tsx:150-182 + Beta .12 online-primary default. */
    fun resolve(
        sharedId: String?,
        sharedRevision: Long,
        browsableIds: List<String>,
        remoteIds: Set<String> = emptySet(),
        onlineIds: Set<String> = emptySet(),
        preferredActiveId: String? = null,
    ): String? {
        val candidate = localChoice?.takeIf { it.first == sharedRevision }?.second ?: sharedId
        if (candidate in remoteIds) return candidate
        if (candidate != null && candidate in browsableIds) return candidate
        if (onlineIds.isNotEmpty()) {
            return lastBrowsableId?.takeIf { it in onlineIds && it in browsableIds }
                ?: preferredActiveId?.takeIf { it in onlineIds && it in browsableIds }
                ?: browsableIds.firstOrNull { it in onlineIds }
                ?: browsableIds.firstOrNull()
        }
        return lastBrowsableId?.takeIf { it in browsableIds }
            ?: preferredActiveId?.takeIf { it in browsableIds }
            ?: browsableIds.firstOrNull()
    }
}

/** LibraryTabScreen.tsx:158-169 puts online/connecting machines first, preferring the active primary host. */
internal fun orderedLibraryMachines(
    machines: List<FleetMachine>,
    activity: Map<String, Long>,
    activeHostId: String? = null,
): List<FleetMachine> {
    val labels = Collator.getInstance()
    return machines.sortedWith(
        compareByDescending<FleetMachine> { it.status == FleetStatus.ONLINE }
            .thenByDescending { it.status == FleetStatus.CONNECTING }
            .thenByDescending { activeHostId != null && it.id == activeHostId }
            .thenBy { it.rank() }
            .thenByDescending { activity[it.id] ?: 0L }
            .thenComparator { left, right -> labels.compare(left.label, right.label) }
            .thenBy { it.id },
    )
}
