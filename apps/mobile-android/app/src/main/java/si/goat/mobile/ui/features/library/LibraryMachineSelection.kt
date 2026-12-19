package si.goat.mobile.ui.features.library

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
