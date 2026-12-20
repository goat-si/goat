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

    /** RN features/workspace/LibraryTabScreen.tsx:150-182. */
    fun resolve(
        sharedId: String?,
        sharedRevision: Long,
        browsableIds: List<String>,
        remoteIds: Set<String> = emptySet(),
    ): String? {
        val candidate = localChoice?.takeIf { it.first == sharedRevision }?.second ?: sharedId
        if (candidate in remoteIds) return candidate
        return candidate?.takeIf { it in browsableIds }
            ?: lastBrowsableId?.takeIf { it in browsableIds }
            ?: browsableIds.firstOrNull()
    }
}

/** LibraryTabScreen.tsx:158-169 puts connecting machines in the online group before sorting by rank. */
internal fun orderedLibraryMachines(
    machines: List<FleetMachine>,
    activity: Map<String, Long>,
): List<FleetMachine> {
    val labels = Collator.getInstance()
    return machines.sortedWith(
        compareByDescending<FleetMachine> { it.status == FleetStatus.ONLINE || it.status == FleetStatus.CONNECTING }
            .thenBy { it.rank() }
            .thenByDescending { activity[it.id] ?: 0L }
            .thenComparator { left, right -> labels.compare(left.label, right.label) }
            .thenBy { it.id },
    )
}
