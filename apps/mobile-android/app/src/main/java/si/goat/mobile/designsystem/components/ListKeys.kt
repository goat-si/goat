package si.goat.mobile.designsystem.components

/**
 * One key per entry for a lazy list, which ends the app when a key repeats. For entries that may look alike and must all stay: from its
 * second time on a key carries a number.
 */
internal fun <T> List<T>.uniqueListKeys(key: (T) -> String): List<String> {
    val times = HashMap<String, Int>()
    val used = HashSet<String>()
    return map { entry ->
        val base = key(entry)
        var unique: String
        do {
            val time = times.merge(base, 1, Int::plus) ?: 1
            unique = if (time == 1) base else "$base#$time"
        } while (!used.add(unique))
        unique
    }
}
