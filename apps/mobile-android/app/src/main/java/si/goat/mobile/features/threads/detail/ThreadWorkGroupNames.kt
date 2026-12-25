package si.goat.mobile.features.threads.detail

/**
 * Keeps the name a group of tool calls was first shown with. A group is named after its first call, and an older page can bring earlier calls of
 * it. Under a new name its row would count as another one, and a group the person opened would close.
 */
internal class ThreadWorkGroupNames {
    private val nameByCall = HashMap<String, String>()
    private val taken = HashSet<String>()

    /** Before the groups of a feed are named, from top to bottom. */
    fun begin() = taken.clear()

    /** Two groups never share a name, also after one was split. */
    fun nameOf(calls: List<String>): String {
        val known = calls.firstNotNullOfOrNull { call -> nameByCall[call]?.takeIf { it !in taken } }
        val name = known ?: calls.firstOrNull { it !in taken } ?: (calls.first() + ":" + taken.size)
        taken += name
        calls.forEach { nameByCall[it] = name }
        return name
    }
}
