package si.goat.mobile.features.richcontent.media

import android.content.res.Resources
import androidx.annotation.StringRes
import si.goat.mobile.R
import java.io.ByteArrayInputStream
import java.io.ByteArrayOutputStream
import java.util.Locale
import java.util.zip.ZipException
import java.util.zip.ZipInputStream

/**
 * Hostile-input-hardened ZIP archive reader and read-only tree model.
 *
 * Parity references:
 * - RN `apps/mobile/src/features/files/ZipArchiveView.tsx`
 * - RN `apps/mobile/src/features/files/zipTree.ts`
 * - `packages/client-runtime/src/zip/boundedZip.ts`
 * - `packages/goat2-client/src/shared/zipArchiveSafety.ts`
 */

const val ARCHIVE_MAX_BYTES: Long = 50L * 1024L * 1024L
const val ARCHIVE_ENTRY_MAX_BYTES: Long = 10L * 1024L * 1024L
const val ARCHIVE_MAX_ENTRIES: Int = 2048
const val ARCHIVE_MAX_RATIO: Long = 200L
const val ARCHIVE_RATIO_FLOOR: Long = 64L * 1024L
const val ARCHIVE_MAX_PATH_LENGTH: Int = 1024
const val ARCHIVE_MAX_DEPTH: Int = 32
const val ARCHIVE_XML_ENTRY_MAX_BYTES: Long = 8L * 1024L * 1024L

private const val ZIP_READ_BUFFER_BYTES = 8192

private val WINDOWS_RESERVED_BASES: Set<String> = setOf(
    "con", "prn", "aux", "nul", "conin$", "conout$",
    "com1", "com2", "com3", "com4", "com5", "com6", "com7", "com8", "com9",
    "com\u00b9", "com\u00b2", "com\u00b3",
    "lpt1", "lpt2", "lpt3", "lpt4", "lpt5", "lpt6", "lpt7", "lpt8", "lpt9",
    "lpt\u00b9", "lpt\u00b2", "lpt\u00b3",
)

private val DOT_SPACE_ONLY_REGEX = Regex("^[. ]+$")
private val TRAILING_DOT_SPACE_REGEX = Regex("[. ]+$")
private val DRIVE_PREFIX_REGEX = Regex("^[A-Za-z]:")

/** RN `isZipFile` (`ZipArchiveView.tsx:55-62`). */
fun isZipFile(name: String, mimeType: String?): Boolean {
    val mime = normalizeMimeType(mimeType)
    if (mime == "application/zip" || mime == "application/x-zip-compressed") return true
    val cleanName = name.substringBefore('?').substringBefore('#').lowercase(Locale.US)
    return cleanName.endsWith(".zip")
}

sealed interface ArchivePathValidationResult {
    data class Valid(
        val normalized: String,
        val isDirectory: Boolean,
    ) : ArchivePathValidationResult

    data class Invalid(@StringRes val reasonRes: Int) : ArchivePathValidationResult
}

/**
 * Validates one ZIP entry path against zip-slip traversal, absolute paths, backslashes,
 * Windows drive/stream syntax, reserved device names, control/bidi characters, and excessive
 * length or nesting depth (`zipArchiveSafety.ts:180-232`).
 */
fun validateArchiveEntryPath(rawPath: String): ArchivePathValidationResult {
    if (rawPath.isEmpty()) {
        return ArchivePathValidationResult.Invalid(R.string.files_zip_error_empty_entry_path)
    }
    if (rawPath.length > ARCHIVE_MAX_PATH_LENGTH) {
        return ArchivePathValidationResult.Invalid(R.string.files_zip_error_path_too_long)
    }
    if (hasForbiddenArchiveControlChar(rawPath)) {
        return ArchivePathValidationResult.Invalid(R.string.files_zip_error_unsafe_control_char)
    }
    if ('\\' in rawPath) {
        return ArchivePathValidationResult.Invalid(R.string.files_zip_error_unsafe_backslash)
    }
    if (rawPath.startsWith('/')) {
        return ArchivePathValidationResult.Invalid(R.string.files_zip_error_unsafe_absolute_path)
    }
    if (DRIVE_PREFIX_REGEX.containsMatchIn(rawPath) || ':' in rawPath) {
        return ArchivePathValidationResult.Invalid(R.string.files_zip_error_unsafe_drive_path)
    }

    val isDirectory = rawPath.endsWith('/')
    val withoutTrailingSlash = if (isDirectory) rawPath.trimEnd('/') else rawPath
    if (withoutTrailingSlash.isEmpty()) {
        return ArchivePathValidationResult.Invalid(R.string.files_zip_error_empty_directory_entry)
    }

    val rawSegments = withoutTrailingSlash.split('/')
    if (rawSegments.size > ARCHIVE_MAX_DEPTH) {
        return ArchivePathValidationResult.Invalid(R.string.files_zip_error_depth_limit)
    }

    for (segment in rawSegments) {
        if (segment.isEmpty()) {
            return ArchivePathValidationResult.Invalid(R.string.files_zip_error_empty_segment)
        }
        if (segment == "." || segment == ".." || (DOT_SPACE_ONLY_REGEX.matches(segment) && ".." in segment)) {
            return ArchivePathValidationResult.Invalid(R.string.files_zip_error_path_traversal)
        }
        if (isWindowsReservedSegment(segment)) {
            return ArchivePathValidationResult.Invalid(R.string.files_zip_error_reserved_device)
        }
    }

    return ArchivePathValidationResult.Valid(
        normalized = rawSegments.joinToString("/"),
        isDirectory = isDirectory,
    )
}

private fun hasForbiddenArchiveControlChar(text: String): Boolean {
    var i = 0
    while (i < text.length) {
        val cp = text.codePointAt(i)
        i += Character.charCount(cp)
        if (cp <= 0x1F ||
            cp == 0x7F ||
            (cp in 0x80..0x9F) ||
            (cp in 0x202A..0x202E) ||
            (cp in 0x2066..0x2069) ||
            cp == 0x200E ||
            cp == 0x200F ||
            cp == 0x061C ||
            (cp in 0xE0000..0xE007F)
        ) {
            return true
        }
    }
    return false
}

private fun isWindowsReservedSegment(segment: String): Boolean {
    val withoutStream = segment.substringBefore(':')
    val trimmed = TRAILING_DOT_SPACE_REGEX.replace(withoutStream, "")
    if (trimmed.isEmpty()) return false
    val dot = trimmed.indexOf('.')
    val stem = (if (dot >= 0) trimmed.substring(0, dot) else trimmed).lowercase(Locale.US)
    return stem in WINDOWS_RESERVED_BASES
}

/** One validated file or directory entry inside a ZIP archive. */
class ZipEntryData(
    val path: String,
    val name: String,
    val isDirectory: Boolean,
    val sizeBytes: Long,
    val mimeType: String,
    val bytes: ByteArray,
)

/** Parsed ZIP archive ready for tree rendering. */
data class ZipArchiveData(
    val entries: List<ZipEntryData>,
    val fileCount: Int,
)

sealed interface ZipReadResult {
    data class Ready(val archive: ZipArchiveData) : ZipReadResult
    data object TooLarge : ZipReadResult
    data class Corrupt(
        @StringRes val reasonRes: Int,
        val rawReason: String? = null,
    ) : ZipReadResult {
        fun resolveReason(resources: Resources): String =
            rawReason?.takeIf { it.isNotBlank() } ?: resources.getString(reasonRes)
    }
}

/**
 * Reads a ZIP byte array using [checkZipDirectory] + [ZipInputStream] with strict hostile-input
 * bounds matching RN `boundedZip` (`packages/client-runtime/src/zip/boundedZip.ts`) and
 * `zipDirectory.ts` / `zipArchiveSafety.ts`.
 */
fun readBoundedZipArchive(
    bytes: ByteArray,
    maxArchiveBytes: Long = ARCHIVE_MAX_BYTES,
    maxEntryBytes: Long = ARCHIVE_ENTRY_MAX_BYTES,
    maxEntries: Int = ARCHIVE_MAX_ENTRIES,
    maxTotalBytes: Long = ARCHIVE_MAX_BYTES,
    maxRatio: Long = ARCHIVE_MAX_RATIO,
    ratioFloor: Long = ARCHIVE_RATIO_FLOOR,
    xmlEntryMaxBytes: Long = ARCHIVE_XML_ENTRY_MAX_BYTES,
): ZipReadResult {
    val cdEntries = when (
        val dirCheck = checkZipDirectory(
            bytes = bytes,
            maxArchiveBytes = maxArchiveBytes,
            maxEntryBytes = maxEntryBytes,
            maxEntries = maxEntries,
            maxTotalBytes = maxTotalBytes,
            maxRatio = maxRatio,
            ratioFloor = ratioFloor,
            xmlEntryMaxBytes = xmlEntryMaxBytes,
        )
    ) {
        is ZipDirectoryCheckResult.Valid -> dirCheck.entries
        ZipDirectoryCheckResult.TooLarge -> return ZipReadResult.TooLarge
        is ZipDirectoryCheckResult.Corrupt -> {
            return ZipReadResult.Corrupt(dirCheck.reasonRes, dirCheck.rawReason)
        }
    }

    val cdByOffset = cdEntries.sortedBy { it.localHeaderOffset }
    val ratioCeiling = maxOf(ratioFloor, maxOf(1L, bytes.size.toLong()) * maxRatio)
    val entries = ArrayList<ZipEntryData>(cdByOffset.size)
    val seenAny = HashMap<String, Boolean>()
    val seenFiles = HashSet<String>()
    val seenDirs = HashSet<String>()

    var entryIndex = 0
    var totalExpanded = 0L

    return try {
        ZipInputStream(ByteArrayInputStream(bytes)).use { zis ->
            val buffer = ByteArray(ZIP_READ_BUFFER_BYTES)
            while (true) {
                val zipEntry = zis.nextEntry ?: break
                if (entryIndex >= cdByOffset.size) {
                    return ZipReadResult.Corrupt(R.string.files_zip_corrupt_default_reason)
                }
                val cdEntry = cdByOffset[entryIndex++]
                if (entryIndex > maxEntries) {
                    return ZipReadResult.Corrupt(R.string.files_zip_error_too_many_entries)
                }

                val localRawName = zipEntry.name.orEmpty()
                if (localRawName != cdEntry.headerRawName) {
                    return ZipReadResult.Corrupt(R.string.files_zip_corrupt_default_reason)
                }
                val pathCheck = validateArchiveEntryPath(localRawName)
                if (pathCheck is ArchivePathValidationResult.Invalid) {
                    return ZipReadResult.Corrupt(pathCheck.reasonRes)
                }
                val valid = pathCheck as ArchivePathValidationResult.Valid
                val isDir = valid.isDirectory || zipEntry.isDirectory
                if (isDir != cdEntry.isDirectory) {
                    return ZipReadResult.Corrupt(R.string.files_zip_corrupt_default_reason)
                }

                val collisionErrorRes = checkPathCollision(
                    normalized = cdEntry.normalizedPath,
                    isDirectory = isDir,
                    seenAny = seenAny,
                    seenFiles = seenFiles,
                    seenDirs = seenDirs,
                )
                if (collisionErrorRes != null) {
                    return ZipReadResult.Corrupt(collisionErrorRes)
                }

                val declaredSize = zipEntry.size
                if (declaredSize > maxEntryBytes) {
                    return ZipReadResult.Corrupt(R.string.files_zip_error_ratio_limit)
                }
                if (isDir && declaredSize > 0L) {
                    return ZipReadResult.Corrupt(R.string.files_zip_corrupt_default_reason)
                }

                val isXml = cdEntry.normalizedPath.lowercase(Locale.US).endsWith(".xml")
                val entryOut = if (isDir) null else ByteArrayOutputStream()
                var entryBytesRead = 0L
                // Read every entry (directories included) through the counted bounded loop so
                // ZipInputStream.closeEntry() never drains an unbounded payload.
                while (true) {
                    val read = zis.read(buffer)
                    if (read <= 0) break
                    entryBytesRead += read
                    totalExpanded += read
                    if (totalExpanded > maxTotalBytes ||
                        totalExpanded > ratioCeiling ||
                        entryBytesRead > maxEntryBytes ||
                        (isXml && entryBytesRead > xmlEntryMaxBytes)
                    ) {
                        return ZipReadResult.Corrupt(R.string.files_zip_error_ratio_limit)
                    }
                    if (isDir) {
                        return ZipReadResult.Corrupt(R.string.files_zip_corrupt_default_reason)
                    }
                    entryOut!!.write(buffer, 0, read)
                }
                zis.closeEntry()
                if (entryBytesRead != cdEntry.uncompressedSize) {
                    return ZipReadResult.Corrupt(R.string.files_zip_corrupt_default_reason)
                }

                val name = cdEntry.normalizedPath.substringAfterLast('/')
                val entryBytes = if (isDir) ByteArray(0) else entryOut!!.toByteArray()
                entries += ZipEntryData(
                    path = cdEntry.normalizedPath,
                    name = name,
                    isDirectory = isDir,
                    sizeBytes = entryBytes.size.toLong(),
                    mimeType = if (isDir) "inode/directory" else inferZipEntryMimeType(name),
                    bytes = entryBytes,
                )
            }
        }
        if (entryIndex != cdByOffset.size) {
            return ZipReadResult.Corrupt(R.string.files_zip_corrupt_default_reason)
        }
        val fileCount = entries.count { !it.isDirectory }
        ZipReadResult.Ready(ZipArchiveData(entries = entries, fileCount = fileCount))
    } catch (error: ZipException) {
        ZipReadResult.Corrupt(
            reasonRes = R.string.files_zip_corrupt_default_reason,
            rawReason = error.message?.takeIf { it.isNotBlank() },
        )
    } catch (_: Exception) {
        ZipReadResult.Corrupt(R.string.files_zip_corrupt_default_reason)
    }
}

@StringRes
internal fun checkPathCollision(
    normalized: String,
    isDirectory: Boolean,
    seenAny: MutableMap<String, Boolean>,
    seenFiles: MutableSet<String>,
    seenDirs: MutableSet<String>,
): Int? {
    val key = normalized.lowercase(Locale.US)
    val prevDir = seenAny[key]
    if (prevDir != null) {
        if (!(prevDir && isDirectory)) {
            return R.string.files_zip_error_duplicate_paths
        }
    } else {
        seenAny[key] = isDirectory
    }
    if (isDirectory) {
        seenDirs += key
    } else {
        seenFiles += key
    }
    val parts = key.split('/')
    for (depth in 1 until parts.size) {
        val prefix = parts.subList(0, depth).joinToString("/")
        if (prefix in seenFiles) {
            return R.string.files_zip_error_file_dir_collision
        }
        seenDirs += prefix
    }
    if (!isDirectory && key in seenDirs) {
        return R.string.files_zip_error_file_dir_collision
    }
    return null
}

/** Tree node matching RN `ZipTreeNode` (`apps/mobile/src/features/files/zipTree.ts:10-16`). */
data class ZipTreeNode(
    val path: String,
    val label: String,
    val entry: ZipEntryData?,
    val children: List<ZipTreeNode>,
    val fileCount: Int,
)

/** Flattened tree row with indentation depth (`zipTree.ts:18-21`). */
data class ZipTreeRow(
    val node: ZipTreeNode,
    val depth: Int,
)

/** Compressed folder label split into dimmed prefix + leaf folder name (`zipTree.ts:106-111`). */
data class ZipFolderLabel(
    val prefix: String,
    val name: String,
)

private class MutableZipNode(
    val path: String,
    val name: String,
    var entry: ZipEntryData? = null,
    val children: LinkedHashMap<String, MutableZipNode> = LinkedHashMap(),
)

/** Builds a sorted, single-folder-compressed tree from ZIP entries (`zipTree.ts:53-74`). */
fun buildZipTree(entries: List<ZipEntryData>): List<ZipTreeNode> {
    val root = MutableZipNode(path = "", name = "")
    for (entry in entries) {
        val parts = entry.path.split('/').filter { it.isNotEmpty() }
        var current = root
        parts.forEachIndexed { index, part ->
            val leaf = index == parts.lastIndex && !entry.isDirectory
            val key = if (leaf) part else "$part/"
            val child = current.children.getOrPut(key) {
                MutableZipNode(
                    path = parts.subList(0, index + 1).joinToString("/"),
                    name = part,
                    entry = if (leaf) entry else null,
                )
            }
            if (leaf) child.entry = entry
            current = child
        }
    }
    return freezeZipNode(root).children
}

private fun freezeZipNode(node: MutableZipNode): ZipTreeNode {
    var current = node
    var label = node.name
    while (current.path.isNotEmpty() && current.entry == null && current.children.size == 1) {
        val only = current.children.values.first()
        if (only.entry != null) break
        current = only
        label = "$label/${only.name}"
    }
    val children = current.children.values
        .sortedWith(
            Comparator { left, right ->
                val leftIsDir = left.entry == null
                val rightIsDir = right.entry == null
                when {
                    leftIsDir != rightIsDir -> if (leftIsDir) -1 else 1
                    else -> compareNaturalIgnoreCase(left.name, right.name)
                }
            },
        )
        .map(::freezeZipNode)
    return ZipTreeNode(
        path = current.path,
        label = label,
        entry = current.entry,
        children = children,
        fileCount = if (current.entry == null) children.sumOf { it.fileCount } else 1,
    )
}

/** Flattens [nodes] respecting [collapsed] folder paths and case-insensitive [query] (`zipTree.ts:96-104`). */
fun flattenZipTree(
    nodes: List<ZipTreeNode>,
    collapsed: Set<String>,
    query: String,
): List<ZipTreeRow> {
    val output = mutableListOf<ZipTreeRow>()
    val normalized = query.trim().lowercase(Locale.US)
    for (node in nodes) {
        flattenNode(output, node, 0, collapsed, normalized)
    }
    return output
}

private fun flattenNode(
    output: MutableList<ZipTreeRow>,
    node: ZipTreeNode,
    depth: Int,
    collapsed: Set<String>,
    query: String,
): Boolean {
    if (node.entry != null) {
        if (query.isNotEmpty() && !node.entry.path.lowercase(Locale.US).contains(query)) {
            return false
        }
        output += ZipTreeRow(node = node, depth = depth)
        return true
    }
    val children = mutableListOf<ZipTreeRow>()
    var visible = query.isEmpty()
    if (query.isNotEmpty() || node.path !in collapsed) {
        for (child in node.children) {
            if (flattenNode(children, child, depth + 1, collapsed, query)) {
                visible = true
            }
        }
    }
    if (!visible) return false
    output += ZipTreeRow(node = node, depth = depth)
    output += children
    return true
}

/** RN `zipFolderLabel` (`zipTree.ts:106-111`). */
fun zipFolderLabel(label: String): ZipFolderLabel {
    val parts = label.split('/')
    val name = parts.lastOrNull() ?: label
    return when {
        parts.size > 3 -> ZipFolderLabel(prefix = "${parts.first()}/\u2026/${parts[parts.lastIndex - 1]}/", name = name)
        parts.size > 1 -> ZipFolderLabel(prefix = "${parts.dropLast(1).joinToString("/")}/", name = name)
        else -> ZipFolderLabel(prefix = "", name = name)
    }
}

private fun compareNaturalIgnoreCase(a: String, b: String): Int {
    var ia = 0
    var ib = 0
    while (ia < a.length && ib < b.length) {
        val ca = a[ia]
        val cb = b[ib]
        if (ca.isDigit() && cb.isDigit()) {
            var na = 0L
            while (ia < a.length && a[ia].isDigit()) {
                na = (na * 10L + (a[ia] - '0')).coerceAtMost(Long.MAX_VALUE / 10L)
                ia++
            }
            var nb = 0L
            while (ib < b.length && b[ib].isDigit()) {
                nb = (nb * 10L + (b[ib] - '0')).coerceAtMost(Long.MAX_VALUE / 10L)
                ib++
            }
            if (na != nb) return na.compareTo(nb)
        } else {
            val cmp = ca.lowercaseChar().compareTo(cb.lowercaseChar())
            if (cmp != 0) return cmp
            ia++
            ib++
        }
    }
    return (a.length - ia).compareTo(b.length - ib)
}

/** Maps a ZIP entry's extension to a MIME type (`filePreview.ts:212-225`). */
internal fun inferZipEntryMimeType(name: String): String {
    val clean = name.substringBefore('?').substringBefore('#')
    val dot = clean.lastIndexOf('.')
    val ext = if (dot > 0) clean.substring(dot).lowercase(Locale.US) else ""
    return ZIP_ENTRY_MIME_BY_EXT[ext] ?: "application/octet-stream"
}

private val ZIP_ENTRY_MIME_BY_EXT: Map<String, String> = mapOf(
    ".png" to "image/png",
    ".jpg" to "image/jpeg",
    ".jpeg" to "image/jpeg",
    ".gif" to "image/gif",
    ".webp" to "image/webp",
    ".bmp" to "image/bmp",
    ".svg" to "image/svg+xml",
    ".pdf" to "application/pdf",
    ".htm" to "text/html",
    ".html" to "text/html",
    ".md" to "text/markdown",
    ".markdown" to "text/markdown",
    ".csv" to "text/csv",
    ".tsv" to "text/tab-separated-values",
    ".json" to "application/json",
    ".xml" to "application/xml",
    ".txt" to "text/plain",
    ".mp3" to "audio/mpeg",
    ".wav" to "audio/wav",
    ".ogg" to "audio/ogg",
    ".m4a" to "audio/mp4",
    ".aac" to "audio/aac",
    ".flac" to "audio/flac",
    ".mp4" to "video/mp4",
    ".mov" to "video/quicktime",
    ".webm" to "video/webm",
    ".zip" to "application/zip",
)
