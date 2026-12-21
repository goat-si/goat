package si.goat.mobile.features.library.memory

import si.goat.mobile.features.library.MemoryFile
import si.goat.mobile.features.library.MemoryClientException

data class MemoryRow(val name: String, val count: Int = 0, val conflict: Boolean = false, val file: MemoryFile? = null, val secondary: String? = null)

/** RN features/library/hostMemoryClient.ts:250-318. */
fun memoryRows(files: List<MemoryFile>, folder: String?, query: String): List<MemoryRow> {
    fun row(file: MemoryFile, path: String): MemoryRow {
        val title = file.title?.trim().orEmpty()
        val subtitle = file.subtitle?.trim().orEmpty()
        return MemoryRow(if (title.isEmpty()) path else title, file = file, secondary = if (title.isEmpty()) null else if (subtitle.isNotEmpty() && subtitle != title && !path.contains(subtitle)) "$path · $subtitle" else path)
    }
    val q = query.trim()
    if (q.isNotEmpty()) return files.filter { listOf(it.path, it.title, it.summary, it.provenance).any { value -> value?.contains(q, ignoreCase = true) == true } }.sortedBy { it.path }.map { row(it, it.path) }
    if (folder != null) return files.filter { it.path.startsWith("$folder/") }.sortedBy { it.path }.map { row(it, it.path.removePrefix("$folder/")) }
    val folders = files.filter { it.path.indexOf('/') > 0 }.groupBy { it.path.substringBefore('/') }.toSortedMap().map { (name, entries) -> MemoryRow(name, entries.size, entries.any { it.hasConflict }) }
    return folders + files.filter { it.path.indexOf('/') <= 0 }.map { row(it, it.path) }.sortedBy { it.name }
}

/** RN features/library/hostMemoryClient.ts:320-325. */
fun memoryBytes(bytes: Long): String = when {
    bytes < 0 -> "0 B"
    bytes < 1024 -> "$bytes B"
    bytes < 1024 * 1024 -> String.format(java.util.Locale.ROOT, "%.1f KB", bytes / 1024.0)
    else -> String.format(java.util.Locale.ROOT, "%.1f MB", bytes / 1048576.0)
}

/** RN features/library/hostMemoryClient.ts:103-134. */
fun isMemoryUnavailable(error: Throwable): Boolean {
    val structured = error as? MemoryClientException
    val code = structured?.code?.lowercase()
    val reason = structured?.reason?.lowercase()
    if (code in setOf("not_authorized", "permission_denied", "forbidden", "not_available", "unknown_frame", "bad_frame") || reason in setOf("not_authorized", "permission_denied", "forbidden")) return true
    val text = error.message.orEmpty().lowercase()
    return listOf("not_authorized", "permission_denied", "not allowed on a phone connection", "not allowed on this phone connection", "forbidden", "not_available", "unknown_frame", "unknown request tag", "bad_frame", "not on goat 2").any { text.contains(it) }
}
