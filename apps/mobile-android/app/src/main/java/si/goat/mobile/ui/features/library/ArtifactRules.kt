package si.goat.mobile.ui.features.library

import si.goat.mobile.core.ArtifactRecord

data class ArtifactGroups(val pinned: List<ArtifactRecord>, val recent: List<ArtifactRecord>)

/** RN features/artifacts/artifactsModel.ts:60-82. */
fun groupLibraryArtifacts(records: List<ArtifactRecord>, query: String, kind: String, knownPinned: Set<String> = emptySet()): ArtifactGroups {
    val matching = records.filter { it.title.contains(query.trim(), ignoreCase = true) && (kind == "all" || it.kind == kind) }
        .sortedWith(compareByDescending<ArtifactRecord> { it.updatedAtMs }.thenBy { it.title.lowercase() })
    fun isPinned(record: ArtifactRecord) = record.pinnedCount?.let { it > 0 } ?: (record.id in knownPinned)
    return ArtifactGroups(matching.filter(::isPinned), matching.filterNot(::isPinned))
}

/** RN features/artifacts/ArtifactsBrowser.tsx:778-788. */
class ArtifactDeleteConfirmation {
    private var requested = false
    fun request() { requested = true }
    fun cancel() { requested = false }
    fun confirm(): Boolean = requested.also { requested = false }
}

/** RN features/artifacts/ArtifactsBrowser.tsx:496-498. */
fun validArtifactTitle(title: String): Boolean {
    val value = title.trim()
    return value.isNotEmpty() && value.codePointCount(0, value.length) <= 200 && value.none { it.code in 0..31 || it.code in 127..159 }
}

/** RN features/artifacts/ArtifactsBrowser.tsx:109-119. */
fun artifactExportName(record: ArtifactRecord): String {
    val extension = when (record.kind) {
        "html" -> "html"; "markdown" -> "md"; "svg" -> "svg"; "mermaid" -> "mmd"; "chart_json" -> "json"; else -> "txt"
    }
    val name = record.title.replace(Regex("[^\\p{L}\\p{N}._-]+"), "_").take(100).ifEmpty { "artifact" }
    return "$name.$extension"
}

/** RN features/artifacts/artifactsModel.ts:155-160. */
fun artifactSourceLanguage(record: ArtifactRecord): String {
    val extensions = setOf("ts", "tsx", "js", "py", "rs", "go", "json", "swift", "kt", "sh", "md", "css", "html", "yaml", "sql")
    val extension = record.title.substringAfterLast('.', "").lowercase()
    return if (record.kind == "code" && extension in extensions) extension else record.kind
}
