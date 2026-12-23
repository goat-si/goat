package ai.trygoat.bridge.access

object TextInsertion {
    /** What a field holds after typing [added] at its cursor. [start] and [end] are the selection, or -1 when unknown. */
    fun insert(existing: String, start: Int, end: Int, added: String): String {
        val from = minOf(start, end)
        val to = maxOf(start, end)
        if (from < 0 || to > existing.length) return existing + added
        return existing.substring(0, from) + added + existing.substring(to)
    }
}

