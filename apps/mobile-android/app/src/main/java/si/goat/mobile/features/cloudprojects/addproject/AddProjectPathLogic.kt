package si.goat.mobile.features.cloudprojects.addproject

import java.net.URLDecoder
import java.text.Normalizer
import si.goat.mobile.core.AddProjectBrowseEntry
import si.goat.mobile.core.AddProjectExistingProject

/**
 * Pure path, browse, filter, and clone-destination helpers for Add Project.
 *
 * RN truth:
 * - packages/client-runtime/src/operations/projects.ts:216-392
 * - packages/client-runtime/src/state/filesystem.ts:53-71
 * - packages/goat2-client/src/shared/path.ts:1-249
 * - packages/goat2-client/src/shared/projectPaths.ts:1-209
 * - packages/goat2-client/src/shared/filesystemBrowse.ts:1-133
 * - packages/shared/src/cloneUrl.ts:5-109
 */

private val WINDOWS_PLATFORM = Regex("""^win(dows)?""", RegexOption.IGNORE_CASE)
private val WINDOWS_DRIVE_PATH = Regex("""^[a-zA-Z]:([/\\]|$)""")
private val WINDOWS_ROOT_DRIVE = Regex("""^[a-zA-Z]:[/\\]$""")
private val BARE_WINDOWS_DRIVE = Regex("""^[a-zA-Z]:$""")
private val WINDOWS_RESERVED_NAME = Regex("""^(con|prn|aux|nul|com[1-9]|lpt[1-9])$""")
private val QUOTED_PATH_AT_END = Regex("""(?:'((?:[^']|'\\'')+)'|"([^"]+)")\s*$""")
private val SHELL_ESCAPE = Regex("""\\([\s'"\\()\[\]{}<>|&;$`!*?#~^=])""")
private val TRAILING_SEP_REGEX = Regex("""[/\\]$""")

fun isWindowsPlatform(platform: String): Boolean = WINDOWS_PLATFORM.containsMatchIn(platform)

fun isWindowsDrivePath(value: String): Boolean = WINDOWS_DRIVE_PATH.containsMatchIn(value)

fun isUncPath(value: String): Boolean = value.startsWith("\\\\")

fun isWindowsAbsolutePath(value: String): Boolean = isUncPath(value) || isWindowsDrivePath(value)

fun isAbsolutePath(value: String): Boolean = value.startsWith("/") || isWindowsAbsolutePath(value)

fun isHostPath(value: String): Boolean =
    isAbsolutePath(value) || value.startsWith("~/") || value.startsWith("~\\")

fun isExplicitRelativePath(value: String): Boolean =
    value == "." || value == ".." ||
        value.startsWith("./") || value.startsWith("../") ||
        value.startsWith(".\\") || value.startsWith("..\\")

private fun isRootPath(value: String): Boolean =
    value == "/" || value == "\\" || WINDOWS_ROOT_DRIVE.matches(value)

private fun trimTrailingPathSeparators(value: String): String {
    if (value.isEmpty() || isRootPath(value)) return value
    val trimmed = if (value.startsWith("/")) {
        value.trimEnd('/')
    } else {
        value.trimEnd('/', '\\')
    }
    if (trimmed.isEmpty()) return value
    return if (BARE_WINDOWS_DRIVE.matches(trimmed)) "$trimmed\\" else trimmed
}

fun normalizeProjectPathForDispatch(value: String): String =
    trimTrailingPathSeparators(value.trim())

fun normalizeProjectPathForComparison(value: String): String {
    val normalized = normalizeProjectPathForDispatch(value)
    return if (isWindowsDrivePath(normalized) || isUncPath(normalized)) {
        normalized.replace('/', '\\').lowercase()
    } else {
        normalized
    }
}

private fun getAbsolutePathKind(value: String): String? = when {
    isWindowsDrivePath(value) || isUncPath(value) -> "windows"
    value.startsWith("/") -> "unix"
    else -> null
}

fun preferredPathSeparator(value: String): String = when (getAbsolutePathKind(value)) {
    "windows" -> "\\"
    "unix" -> "/"
    else -> if ('\\' in value) "\\" else "/"
}

fun hasTrailingPathSeparator(value: String): Boolean =
    if (getAbsolutePathKind(value) == "unix") value.endsWith("/") else value.endsWith("/") || value.endsWith("\\")

private fun getLastPathSeparatorIndex(value: String): Int =
    if (getAbsolutePathKind(value) == "unix") {
        value.lastIndexOf('/')
    } else {
        maxOf(value.lastIndexOf('/'), value.lastIndexOf('\\'))
    }

private data class SplitAbsolutePath(val root: String, val separator: String, val segments: List<String>)

private fun splitAbsolutePath(value: String): SplitAbsolutePath? {
    if (isWindowsDrivePath(value)) {
        val root = "${value.take(2)}\\"
        val segments = value.drop(root.length).split('/', '\\').filter { it.isNotEmpty() }
        return SplitAbsolutePath(root, "\\", segments)
    }
    if (isUncPath(value)) {
        val segments = value.split('/', '\\').filter { it.isNotEmpty() }
        if (segments.size < 2) return null
        return SplitAbsolutePath("\\\\${segments[0]}\\${segments[1]}\\", "\\", segments.drop(2))
    }
    if (value.startsWith("/")) {
        return SplitAbsolutePath("/", "/", value.drop(1).split('/').filter { it.isNotEmpty() })
    }
    return null
}

fun isFilesystemBrowseQuery(value: String, platform: String = ""): Boolean =
    value.startsWith("./") || value.startsWith("../") ||
        value.startsWith(".\\") || value.startsWith("..\\") ||
        value.startsWith("/") || value.startsWith("~/") ||
        (isWindowsPlatform(platform) && isWindowsAbsolutePath(value))

fun isUnsupportedWindowsProjectPath(value: String, platform: String): Boolean =
    isWindowsAbsolutePath(value) && !isWindowsPlatform(platform)

fun inferProjectTitleFromPath(value: String): String {
    val normalized = normalizeProjectPathForDispatch(value)
    val absolute = splitAbsolutePath(normalized)
    if (absolute != null) return absolute.segments.lastOrNull { it.isNotEmpty() } ?: normalized
    return normalized.split('/', '\\').lastOrNull { it.isNotEmpty() } ?: normalized
}

fun getBrowseDirectoryPath(currentPath: String): String {
    if (hasTrailingPathSeparator(currentPath)) return currentPath
    val lastSep = getLastPathSeparatorIndex(currentPath)
    return if (lastSep < 0) currentPath else currentPath.substring(0, lastSep + 1)
}

fun getBrowseLeafPathSegment(currentPath: String): String {
    val lastSep = getLastPathSeparatorIndex(currentPath)
    return currentPath.substring(lastSep + 1)
}

fun ensureBrowseDirectoryPath(currentPath: String): String {
    val trimmed = currentPath.trim()
    if (trimmed.isEmpty() || hasTrailingPathSeparator(trimmed)) return trimmed
    return "$trimmed${preferredPathSeparator(trimmed)}"
}

fun appendBrowsePathSegment(currentPath: String, segment: String): String {
    val sep = preferredPathSeparator(currentPath)
    return "${getBrowseDirectoryPath(currentPath)}$segment$sep"
}

fun getBrowseParentPath(currentPath: String): String? {
    val trimmed = normalizeProjectPathForDispatch(currentPath)
    val absolute = splitAbsolutePath(trimmed)
    if (absolute != null) {
        if (absolute.segments.isEmpty()) return null
        if (absolute.segments.size == 1) return absolute.root
        val parentSegments = absolute.segments.dropLast(1).joinToString(absolute.separator)
        return "${absolute.root}$parentSegments${absolute.separator}"
    }
    val sep = preferredPathSeparator(currentPath)
    val lastSep = getLastPathSeparatorIndex(trimmed)
    if (lastSep < 0) return null
    if (lastSep == 2 && Regex("""^[a-zA-Z]:""").containsMatchIn(trimmed)) {
        return "${trimmed.take(2)}$sep"
    }
    return trimmed.substring(0, lastSep + 1)
}

fun canNavigateUp(currentPath: String): Boolean =
    hasTrailingPathSeparator(currentPath) && getBrowseParentPath(currentPath) != null

data class FilesystemBrowsePath(
    val isBrowsing: Boolean,
    val directoryPath: String,
    val filterQuery: String,
    val parentPath: String?,
    val canBrowseUp: Boolean,
)

/** RN: packages/client-runtime/src/state/filesystem.ts:53-71. */
fun getFilesystemBrowsePath(query: String, platform: String = "", enabled: Boolean = true): FilesystemBrowsePath {
    val isBrowsing = enabled && isFilesystemBrowseQuery(query, platform)
    val browseQuery = if (BARE_WINDOWS_DRIVE.matches(query)) "$query\\" else query
    val directoryPath = if (isBrowsing) getBrowseDirectoryPath(browseQuery) else ""
    val filterQuery = if (isBrowsing && !hasTrailingPathSeparator(browseQuery)) {
        getBrowseLeafPathSegment(browseQuery)
    } else {
        ""
    }
    val parentPath = if (isBrowsing) getBrowseParentPath(directoryPath) else null
    return FilesystemBrowsePath(
        isBrowsing = isBrowsing,
        directoryPath = directoryPath,
        filterQuery = filterQuery,
        parentPath = parentPath,
        canBrowseUp = isBrowsing && canNavigateUp(directoryPath),
    )
}

/** RN: packages/goat2-client/src/shared/path.ts:223-242. */
fun resolvePastedPath(previous: String, next: String): String {
    val isTyping = if (next.startsWith(previous)) {
        next.length == previous.length + 1
    } else {
        previous.startsWith(next)
    }
    if (isTyping) return next

    val quotedMatch = QUOTED_PATH_AT_END.find(next)
    if (quotedMatch != null && previous.startsWith(next.substring(0, quotedMatch.range.first).trimEnd())) {
        val singleQuoted = quotedMatch.groups[1]?.value?.replace("'\\''", "'")
        val doubleQuoted = quotedMatch.groups[2]?.value
        val quoted = singleQuoted ?: doubleQuoted ?: ""
        if (isAbsolutePath(quoted) || quoted.startsWith("~/")) return quoted
    }

    val afterFolder = TRAILING_SEP_REGEX.containsMatchIn(previous) && next.startsWith(previous)
    val path = if (afterFolder) next.substring(previous.length) else next
    if (!(isAbsolutePath(path) || path.startsWith("~/"))) return next
    return if (isWindowsAbsolutePath(path)) path else SHELL_ESCAPE.replace(path, "$1")
}

// --- New project folder name & path preview ---

private val LATIN_FOLDS: Map<Char, String> = mapOf(
    'Ŀ' to "L", 'ŀ' to "l", 'ŉ' to "n", 'Đ' to "D", 'đ' to "d", 'Ð' to "D", 'ð' to "d",
    'ß' to "ss", 'ẞ' to "SS", 'Ł' to "L", 'ł' to "l", 'Ø' to "O", 'ø' to "o", 'Æ' to "AE",
    'æ' to "ae", 'Œ' to "OE", 'œ' to "oe", 'Þ' to "TH", 'þ' to "th", 'Ħ' to "H", 'ħ' to "h",
    'ı' to "i", 'ĸ' to "q", 'Ŋ' to "N", 'ŋ' to "n", 'Ŧ' to "T", 'ŧ' to "t",
)
private val DIACRITICS = Regex("""[\u0300-\u036f]""")

/** RN: packages/goat2-client/src/shared/path.ts:133-149. */
fun newProjectFolderName(name: String): String {
    val folded = buildString(name.length) {
        for (ch in name) append(LATIN_FOLDS[ch] ?: ch)
    }
    val ascii = Normalizer.normalize(folded, Normalizer.Form.NFKD).replace(DIACRITICS, "")
    val slug = ascii.lowercase()
        .replace(Regex("""[^a-z0-9]+"""), "-")
        .trimStart('-')
        .take(64)
        .trimEnd('-')
    if (slug.isEmpty()) return "project"
    val base = slug.substringBefore('.').trimEnd().lowercase()
    return if (WINDOWS_RESERVED_NAME.matches(base)) "$slug-project" else slug
}

/** RN: packages/client-runtime/src/operations/projects.ts:282-284. */
fun getNewProjectPathPreview(newProjectsRoot: String, name: String): String =
    getCloneDestinationPath(newProjectsRoot, newProjectFolderName(name))

// --- Clone destination & initial query helpers ---

/** RN: packages/client-runtime/src/operations/projects.ts:216-227. */
fun getAddProjectInitialQuery(baseDirectory: String?): String {
    val trimmed = baseDirectory?.trim().orEmpty()
    if (trimmed.isEmpty()) return "~/"
    val isAnchored = trimmed == "~" || isAbsolutePath(trimmed) ||
        trimmed.startsWith("~/") || isExplicitRelativePath(trimmed)
    return ensureBrowseDirectoryPath(if (isAnchored) trimmed else "~/$trimmed")
}

/** RN: packages/client-runtime/src/operations/projects.ts:229-248. */
fun getCloneDirectoryName(repositoryOrRemoteUrl: String?): String {
    val trimmed = repositoryOrRemoteUrl?.trim().orEmpty()
    val isLocalPath = !trimmed.contains("://") && (isHostPath(trimmed) || isExplicitRelativePath(trimmed))
    val withoutQuery = if (isLocalPath) trimmed else trimmed.split(Regex("""[?#]"""), limit = 2).first()
    val schemeIndex = withoutQuery.indexOf("://")
    val hasHost = schemeIndex >= 0 || Regex("""^[^/\\:]+@[^/\\:]+:""").containsMatchIn(withoutQuery)
    val pathPart = if (schemeIndex >= 0) withoutQuery.substring(schemeIndex + 3) else withoutQuery
    val segments = pathPart.split(Regex("""[/\\:]+""")).filter { it.trim().isNotEmpty() }
    if (hasHost && segments.size < 2) return ""
    val last = segments.lastOrNull()?.trim().orEmpty()
    if (hasHost && segments.size == 2 && Regex("""^\d+$""").matches(last)) return ""
    return if (last.endsWith(".git")) last.dropLast(4) else last
}

private val SCP_LIKE_URL = Regex("""^(?:[^@/\s]+@)?(\[[^\]@/\s]+]|[^:/\s\[\]]+):(?!/)(\S+)$""")
private val SSH_URL = Regex("""^ssh://(?:[^/\s]*@)?(\[[^\]@/\s]+]|[^@:/\s]+)(:\d+)?/(.+)$""")
private val HTTPS_URL = Regex("""^https?://(?:[^/\s]*@)?(\[[^\]@/\s]+]|[^@:/\s]+)(:\d+)?/(.+)$""")
private val UNSAFE_SEGMENT = Regex("""^\.{1,2}$|[\\:*?"<>|\p{Cc}]|[ .]$""")
private val WINDOWS_DEVICE = Regex("""^(?:con|prn|aux|nul|conin\$|conout\$|com[0-9¹²³]|lpt[0-9¹²³])(?: *\.| *$)""", RegexOption.IGNORE_CASE)

/** RN: packages/shared/src/cloneUrl.ts:85-109. */
fun cloneUrlRepositoryPath(url: String): String? {
    val trimmed = url.trim()
    if (isWindowsDrivePath(trimmed)) return null
    val parsed = SSH_URL.matchEntire(trimmed)?.let { Triple(it.groupValues[1], it.groupValues[3], false) }
        ?: HTTPS_URL.matchEntire(trimmed)?.let { Triple(it.groupValues[1], it.groupValues[3], false) }
        ?: SCP_LIKE_URL.matchEntire(trimmed)?.let { Triple(it.groupValues[1], it.groupValues[2], true) }
        ?: return null
    val (host, rawPath, isScp) = parsed
    val beforeQuery = rawPath.split(if (isScp) Regex("""\?""") else Regex("""[?#]"""), limit = 2).first()
    var pathSegments = beforeQuery.split('/').filter { it.isNotEmpty() }
    if (!isScp) {
        pathSegments = pathSegments.map {
            runCatching { URLDecoder.decode(it.replace("+", "%2B"), "UTF-8") }.getOrElse { return null }
        }
        if (pathSegments.any { '/' in it }) return null
    }
    val segments = (listOf(host) + pathSegments).toMutableList()
    val last = segments.lastOrNull().orEmpty()
    if (last.endsWith(".git")) segments[segments.lastIndex] = last.dropLast(4)
    if (segments.size < 2 || segments.any { it.isEmpty() || UNSAFE_SEGMENT.containsMatchIn(it) || WINDOWS_DEVICE.matches(it) }) {
        return null
    }
    return segments.joinToString("/")
}

/** RN: packages/client-runtime/src/operations/projects.ts:251-259. */
fun getCloneDirectoryPath(remoteUrl: String, ghqCloneLayout: Boolean, repository: String = remoteUrl): String =
    (if (ghqCloneLayout) cloneUrlRepositoryPath(remoteUrl) else null) ?: getCloneDirectoryName(repository)

/** RN: packages/client-runtime/src/operations/projects.ts:270-280. */
fun getCloneDestinationPath(directoryPath: String, directoryName: String?): String {
    val name = directoryName?.trim().orEmpty()
    if (name.isEmpty()) return directoryPath
    val base = ensureBrowseDirectoryPath(directoryPath)
    return "$base${if (base.endsWith("\\")) name.replace('/', '\\') else name}"
}

/** RN: packages/client-runtime/src/operations/projects.ts:324-340. */
fun getCloneDestinationBrowsePath(
    browseDirectoryPath: String,
    selectedDirectoryName: String,
    cloneDirectoryName: String,
    caseSensitive: Boolean,
): String {
    val selectedPath = appendBrowsePathSegment(browseDirectoryPath, selectedDirectoryName)
    val matches = if (caseSensitive) {
        selectedDirectoryName == cloneDirectoryName
    } else {
        selectedDirectoryName.equals(cloneDirectoryName, ignoreCase = true)
    }
    return if (matches) selectedPath else getCloneDestinationPath(selectedPath, cloneDirectoryName)
}

sealed interface AddProjectPathResolution {
    data class Ok(val path: String) : AddProjectPathResolution
    data class Error(val error: String) : AddProjectPathResolution
}

/** RN: packages/client-runtime/src/operations/projects.ts:362-379. */
fun resolveAddProjectPath(
    rawPath: String,
    platform: String,
    currentProjectCwd: String? = null,
): AddProjectPathResolution {
    val trimmed = rawPath.trim()
    if (trimmed.isEmpty()) return AddProjectPathResolution.Error("Enter a project path.")
    if (isUnsupportedWindowsProjectPath(trimmed, platform)) {
        return AddProjectPathResolution.Error("Windows-style paths are only supported on Windows environments.")
    }
    if (isExplicitRelativePath(trimmed) && currentProjectCwd.isNullOrEmpty()) {
        return AddProjectPathResolution.Error("Relative paths require an active project in this environment.")
    }
    val resolved = normalizeProjectPathForDispatch(trimmed)
    return if (resolved.isEmpty()) {
        AddProjectPathResolution.Error("Enter a project path.")
    } else {
        AddProjectPathResolution.Ok(resolved)
    }
}

/** RN: packages/client-runtime/src/operations/projects.ts:381-392. */
fun findExistingAddProject(
    projects: List<AddProjectExistingProject>,
    environmentId: String,
    path: String,
): AddProjectExistingProject? {
    val target = normalizeProjectPathForComparison(path)
    if (target.isEmpty()) return null
    return projects.firstOrNull {
        it.environmentId == environmentId &&
            normalizeProjectPathForComparison(it.workspaceRoot) == target
    }
}

// --- Browse entry filtering & ranking (packages/goat2-client/src/shared/filesystemBrowse.ts:11-60) ---

private val BROWSE_BOUNDARY_MARKERS = listOf(" ", "-", "_", ".")

private fun scoreBrowseQueryMatch(value: String, query: String): Int? {
    if (value.isEmpty() || query.isEmpty()) return null
    val penalty = minOf(64, maxOf(0, value.length - query.length))
    if (value == query) return 0
    if (value.startsWith(query)) return 1000 + penalty
    var bestBoundary: Int? = null
    for (marker in BROWSE_BOUNDARY_MARKERS) {
        val idx = value.indexOf("$marker$query")
        if (idx >= 0) {
            val matchIdx = idx + marker.length
            if (bestBoundary == null || matchIdx < bestBoundary) bestBoundary = matchIdx
        }
    }
    if (bestBoundary != null) return 2000 + bestBoundary * 2 + penalty
    val includesIdx = value.indexOf(query)
    if (includesIdx >= 0) return 3000 + includesIdx * 2 + penalty
    var qIdx = 0
    var firstMatch = -1
    var prevMatch = -1
    var gap = 0
    for (i in value.indices) {
        if (value[i] != query[qIdx]) continue
        if (firstMatch == -1) firstMatch = i
        if (prevMatch != -1) gap += i - prevMatch - 1
        prevMatch = i
        qIdx++
        if (qIdx == query.length) {
            val span = i - firstMatch + 1 - query.length
            return 4000 + firstMatch * 2 + gap * 3 + span + penalty
        }
    }
    return null
}

/** RN: packages/goat2-client/src/shared/filesystemBrowse.ts:11-60. */
fun filterFilesystemBrowseEntries(
    entries: List<AddProjectBrowseEntry>,
    query: String,
): List<AddProjectBrowseEntry> {
    val normalizedQuery = Normalizer.normalize(query, Normalizer.Form.NFC)
    val lowerQuery = query.lowercase()
    val lowerNormalizedQuery = normalizedQuery.lowercase()
    val showHidden = query.startsWith(".")
    val candidates = entries.filter { showHidden || !it.name.startsWith(".") }
    if (lowerQuery.isEmpty()) return candidates
    return candidates
        .mapNotNull { entry ->
            val raw = entry.name.lowercase()
            val normalized = Normalizer.normalize(entry.name, Normalizer.Form.NFC).lowercase()
            val rawScore = scoreBrowseQueryMatch(raw, lowerQuery)
            val normScore = if (raw == normalized && lowerQuery == lowerNormalizedQuery) {
                rawScore
            } else {
                scoreBrowseQueryMatch(normalized, lowerNormalizedQuery)
            }
            val score = listOfNotNull(rawScore, normScore).minOrNull() ?: return@mapNotNull null
            entry to score
        }
        .sortedBy { it.second }
        .map { it.first }
}
