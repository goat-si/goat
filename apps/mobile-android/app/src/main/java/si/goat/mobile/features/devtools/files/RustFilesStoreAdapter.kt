package si.goat.mobile.features.devtools.files

import si.goat.mobile.core.ffi.Wave2DirectDevToolsAndLiveViewUniFfi
import si.goat.mobile.features.devtools.FileEntryKind
import si.goat.mobile.features.devtools.FileLineItem
import si.goat.mobile.features.devtools.FileLineSliceItem
import si.goat.mobile.features.devtools.FilePreviewMetaItem
import si.goat.mobile.features.devtools.FileTreeEntryItem
import si.goat.mobile.features.devtools.FilesSnapshot

/**
 * Zero-reflection, R8-safe adapter mirroring Rust UniFFI `FilesStoreHandle`
 * (`crates/goat2-client-ffi/src/domains_mvp_ffi/files.rs`).
 */
interface RustFilesStoreAdapter {
    fun setDirectoryEntries(dirPath: String, entries: List<FileTreeEntryItem>): List<FileTreeEntryItem>
    fun setDirExpanded(dirPath: String, expanded: Boolean): Boolean
    fun visibleTree(baseDir: String = ""): List<FileTreeEntryItem>
    fun cacheFilePreview(path: String, content: String, isBinary: Boolean, totalBytes: Long): FilePreviewMetaItem
    fun sliceFileLines(path: String, startLine: Int, endLine: Int): FileLineSliceItem?
    fun invalidatePath(path: String): Boolean
    fun clear()
    fun snapshot(baseDir: String = ""): FilesSnapshot

    companion object {
        const val DEFAULT_MAX_PREVIEW_BYTES: Long = 2L * 1024L * 1024L
        const val DEFAULT_MAX_SLICE_LINES: Int = 200

        @Volatile
        var factory: (Long, Int) -> RustFilesStoreAdapter = { maxBytes, maxLines ->
            Wave2DirectDevToolsAndLiveViewUniFfi.createFilesStore(maxBytes, maxLines)
                ?: LocalFilesStoreAdapter(maxBytes, maxLines)
        }

        fun create(
            maxPreviewBytes: Long = DEFAULT_MAX_PREVIEW_BYTES,
            maxSliceLines: Int = DEFAULT_MAX_SLICE_LINES,
        ): RustFilesStoreAdapter = factory(maxPreviewBytes, maxSliceLines)
    }
}

private class LocalFilesStoreAdapter(
    private val maxPreviewBytes: Long,
    private val maxSliceLines: Int,
) : RustFilesStoreAdapter {
    private data class CachedPreview(val meta: FilePreviewMetaItem, val lines: List<String>)

    private val lock = Any()
    private val entriesByDir = LinkedHashMap<String, List<FileTreeEntryItem>>()
    private val expandedDirs = LinkedHashSet<String>()
    private val previews = LinkedHashMap<String, CachedPreview>(16, 0.75f, true)
    private var revision = 1L

    private fun hasWindowsDrivePrefix(s: String): Boolean =
        s.length >= 2 && s[0].isLetter() && s[0].code < 0x80 && s[1] == ':'

    private fun validatePath(raw: String, allowEmpty: Boolean): String {
        if (raw.any { it.code < 0x20 || it.code == 0x7F }) throw IllegalArgumentException("Path contains control characters")
        if (raw.contains('\\') || raw.startsWith('/') || raw.startsWith('~') || hasWindowsDrivePrefix(raw)) {
            throw IllegalArgumentException("Path outside workspace: $raw")
        }
        val segments = ArrayList<String>()
        for (seg in raw.split('/')) {
            if (seg.isEmpty() || seg == ".") continue
            if (seg == "..") throw IllegalArgumentException("Path traversal rejected: $raw")
            segments.add(seg)
        }
        val first = segments.firstOrNull()
        if (first != null && (hasWindowsDrivePrefix(first) || first.startsWith('~'))) {
            throw IllegalArgumentException("Path outside workspace: $raw")
        }
        if (segments.isEmpty() && !allowEmpty) throw IllegalArgumentException("Workspace path must not be empty")
        val normalized = segments.joinToString("/")
        WorkspacePathValidator.validateRelativePath(normalized, allowEmpty)?.let { throw IllegalArgumentException(it) }
        return normalized
    }

    override fun setDirectoryEntries(dirPath: String, entries: List<FileTreeEntryItem>): List<FileTreeEntryItem> {
        val dir = validatePath(dirPath, allowEmpty = true)
        val validated = entries.map { e -> e.copy(path = validatePath(e.path, allowEmpty = false)) }
        return synchronized(lock) {
            entriesByDir[dir] = validated
            revision++
            validated.map { e ->
                if (e.kind == FileEntryKind.DIRECTORY) e.copy(expanded = e.path in expandedDirs, loaded = e.path in entriesByDir) else e
            }
        }
    }

    override fun setDirExpanded(dirPath: String, expanded: Boolean): Boolean {
        val dir = validatePath(dirPath, allowEmpty = false)
        return synchronized(lock) {
            if (expanded) expandedDirs.add(dir) else expandedDirs.remove(dir)
            revision++
            expanded
        }
    }

    override fun visibleTree(baseDir: String): List<FileTreeEntryItem> {
        val base = validatePath(baseDir, allowEmpty = true)
        return synchronized(lock) {
            buildList {
                fun append(dir: String) {
                    for (e in entriesByDir[dir].orEmpty()) {
                        val exp = e.kind == FileEntryKind.DIRECTORY && e.path in expandedDirs
                        add(e.copy(expanded = exp, loaded = e.path in entriesByDir))
                        if (exp) append(e.path)
                    }
                }
                append(base)
            }
        }
    }

    override fun cacheFilePreview(path: String, content: String, isBinary: Boolean, totalBytes: Long): FilePreviewMetaItem {
        val norm = validatePath(path, allowEmpty = false)
        val bytes = maxOf(totalBytes, content.toByteArray(Charsets.UTF_8).size.toLong())
        require(bytes <= maxPreviewBytes) { "PayloadTooLarge($bytes > $maxPreviewBytes)" }
        val lines = if (isBinary || content.isEmpty()) emptyList() else content.split('\n')
        val meta = FilePreviewMetaItem(norm, bytes, lines.size, isBinary, truncated = false)
        return synchronized(lock) {
            previews[norm] = CachedPreview(meta, lines)
            if (previews.size > 16) previews.keys.firstOrNull()?.let(previews::remove)
            revision++
            meta
        }
    }

    override fun sliceFileLines(path: String, startLine: Int, endLine: Int): FileLineSliceItem? {
        require(startLine >= 1 && endLine >= 1) { "Line numbers must be >= 1 (got $startLine..$endLine)" }
        val norm = validatePath(path, allowEmpty = false)
        return synchronized(lock) {
            val cached = previews[norm] ?: return null
            if (cached.meta.isBinary || cached.lines.isEmpty()) {
                return FileLineSliceItem(norm, 1, 0, 0, cached.meta.isBinary, false, emptyList())
            }
            val total = cached.lines.size
            val s = startLine.coerceIn(1, total)
            val e = endLine.coerceIn(s, minOf(total, s + maxSliceLines - 1))
            FileLineSliceItem(norm, s, e, total, false, e < total, (s..e).map { FileLineItem(it, cached.lines[it - 1]) })
        }
    }

    override fun invalidatePath(path: String): Boolean {
        val norm = validatePath(path, allowEmpty = true)
        return synchronized(lock) {
            val hit = (previews.remove(norm) != null) or (entriesByDir.remove(norm) != null) or
                entriesByDir.keys.removeAll { norm.isNotEmpty() && it.startsWith("$norm/") }
            if (hit) revision++
            hit
        }
    }

    override fun clear() {
        synchronized(lock) { entriesByDir.clear(); expandedDirs.clear(); previews.clear(); revision++ }
    }

    override fun snapshot(baseDir: String): FilesSnapshot {
        val visible = visibleTree(baseDir)
        return synchronized(lock) { FilesSnapshot(revision, entriesByDir.size, previews.size, visible) }
    }
}
