package si.goat.mobile.features.richcontent.markdown

import java.net.URI
import java.net.URLDecoder
import si.goat.mobile.navigation.GoatFilesScope
import si.goat.mobile.navigation.GoatRoute

/**
 * Parsed file link target with optional 1-based line, column, and end line.
 * Ported from RN `FilePathPosition` (`packages/goat2-client/src/shared/fileLinks.ts`).
 */
data class ParsedMarkdownFileLink(
    val path: String,
    val line: Int? = null,
    val column: Int? = null,
    val endLine: Int? = null,
)

private val WINDOWS_ABSOLUTE_PATH = Regex("""^(?:[A-Za-z]:[\\/]|\\\\[^\\]+\\[^\\]+)""")
private val SLASH_WINDOWS_DRIVE = Regex("""^/([A-Za-z]:[\\/])""")
private val RELATIVE_PATH_PREFIX = Regex("""^(?:~/|\.{1,2}/)""")
private val RELATIVE_FILE_PATH = Regex(
    """^(?:[\p{L}\p{M}\p{N}._$+@()\[\]-]+(?: +[\p{L}\p{M}\p{N}._$+@()\[\]-]+)*/)+(?:[\p{L}\p{M}\p{N}._$+@()\[\]-]+(?: +[\p{L}\p{M}\p{N}._$+@()\[\]-]+)*(?::\d+(?::\d+|-\d+)?)?)?$""",
)
private val RELATIVE_FILE_NAME = Regex(
    """^[\p{L}\p{M}\p{N}._$+()\[\]-]+(?: +[\p{L}\p{M}\p{N}._$+()\[\]-]+)*\.[\p{L}\p{M}\p{N}_-]+(?::\d+(?::\d+|-\d+)?)?$""",
)
private val EXTERNAL_SCHEME = Regex("""^([A-Za-z][A-Za-z0-9+.-]*):(.*)$""")
private val POSITION_ONLY = Regex("""^\d+(?::\d+|-\d+)?$""")
private val POSITION_SUFFIX = Regex(""":(\d+)(?::(\d+)|-(\d+))?$""")
private val POSITION_HASH = Regex("""^#L(\d+)(?:C(\d+)|-L?(\d+))?$""", RegexOption.IGNORE_CASE)
private val FILE_EXTENSION = Regex("""\.[A-Za-z0-9_-]+$""")
private val ELIDED_PATH_SEGMENT = Regex("""(?:^|[\\/])(?:\.{3,}|\u2026)(?:[\\/]|$)""")

private val POSIX_FILE_ROOT_PREFIXES = listOf(
    "/Users/", "/home/", "/tmp/", "/var/", "/etc/", "/opt/", "/mnt/",
    "/Volumes/", "/private/", "/root/", "/usr/", "/bin/", "/sbin/",
    "/lib/", "/lib64/", "/srv/", "/dev/", "/proc/", "/sys/", "/run/",
    "/boot/", "/media/", "/workspace/", "/workspaces/",
)

private val EXTENSIONLESS_FILE_NAMES = setOf(
    "Makefile", "makefile", "GNUmakefile", "Dockerfile", "Containerfile",
    "Justfile", "justfile", "Rakefile", "Gemfile", "Procfile", "Brewfile",
    "Caddyfile", "Vagrantfile", "Jenkinsfile", "Podfile", "Fastfile",
    "BUILD", "WORKSPACE", "LICENSE", "LICENCE", "COPYING", "NOTICE",
    "AUTHORS", "CONTRIBUTORS", "CHANGELOG", "README", "CODEOWNERS",
)

/**
 * Parses a Markdown link destination as a workspace or filesystem file link (e.g. `src/app.ts#L10`,
 * `docs/guide.md:42`, `file:///repo/src/app.ts#L10-L20`, `/repo/docs/plan.md`).
 * Rejects web URLs, script/data/mailto/intent schemes, fragment-only links, and elided paths.
 * Ported from RN `parseMarkdownFileLink` (`packages/goat2-client/src/shared/markdownLinks.ts:341-365`).
 */
fun parseMarkdownFileLink(href: String): ParsedMarkdownFileLink? {
    val normalized = normalizeDestination(href)
    if (normalized.isEmpty() || normalized.startsWith('#') || normalized.startsWith("//")) return null
    if (normalized.startsWith("http://", ignoreCase = true) || normalized.startsWith("https://", ignoreCase = true)) {
        return null
    }

    val (rawPath, rawHash) = (if (normalized.startsWith("file:", ignoreCase = true)) parseFileUrlHref(normalized) else null)
        ?: splitSearchAndHash(normalized)
    val path = stripSlashPrefixedWindowsDrive(safeDecodeUriComponent(rawPath.trim()))
    val hash = safeDecodeUriComponent(rawHash.trim())
    if (path.isEmpty() || hasExternalScheme(path)) return null

    val position = splitFilePathPosition(path, hash)
    if (ELIDED_PATH_SEGMENT.containsMatchIn(position.path)) return null
    return if (looksLikeFilePath(position.path, path)) position else null
}

/**
 * Normalizes a parsed file link path the way RN `resolveFileLinkPath(null, path)` does
 * (`apps/mobile/src/features/files/filePath.ts:62-71`): keeps absolute paths, rejects `..` in `~/`
 * paths or escaping past root in relative paths.
 */
fun resolveFileLinkPath(targetPath: String): String? {
    if (targetPath.startsWith("~/") || targetPath.startsWith("~\\")) {
        if (targetPath.split('/', '\\').any { it == ".." }) return null
        return targetPath
    }
    if (targetPath.startsWith("/") || WINDOWS_ABSOLUTE_PATH.containsMatchIn(targetPath)) {
        return targetPath
    }
    val segments = mutableListOf<String>()
    for (segment in targetPath.replace('\\', '/').split('/')) {
        when (segment) {
            "", "." -> continue
            ".." -> {
                if (segments.isEmpty()) return null
                segments.removeAt(segments.lastIndex)
            }
            else -> segments += segment
        }
    }
    return if (segments.isEmpty()) null else segments.joinToString("/")
}

/**
 * Splits a resolved file path into RN `ThreadFile` route `path` segments
 * (`fileRoutePathSegments`, `apps/mobile/src/features/files/filePath.ts:16-19`):
 * a leading `/` yields a leading empty string segment `""`.
 */
fun fileRoutePathSegments(path: String): List<String> {
    val segments = path.split('/').filter { it.isNotEmpty() }
    return if (path.startsWith('/')) listOf("") + segments else segments
}

/**
 * Resolves a Markdown link to a [GoatRoute.ThreadFile] when [href] is a valid file link and both
 * [environmentId] and [threadId] are present, matching RN `goatBotMarkdownLinkTarget` (kind `'file'`)
 * and `goatBotFileRouteParams` (`goatBotMarkdownLinks.ts:27-72`).
 */
fun resolveMarkdownFileLinkRoute(
    href: String,
    environmentId: String?,
    threadId: String?,
): GoatRoute.ThreadFile? {
    if (environmentId.isNullOrBlank() || threadId.isNullOrBlank()) return null
    val parsed = parseMarkdownFileLink(href) ?: return null
    val resolvedPath = resolveFileLinkPath(parsed.path) ?: return null
    return GoatRoute.ThreadFile(
        scope = GoatFilesScope(environmentId = environmentId, threadId = threadId),
        path = fileRoutePathSegments(resolvedPath),
        line = parsed.line,
    )
}

private fun normalizeDestination(value: String): String {
    val trimmed = value.trim()
    return if (trimmed.startsWith('<') && trimmed.endsWith('>') && trimmed.length >= 2) {
        trimmed.substring(1, trimmed.length - 1)
    } else {
        trimmed
    }
}

private fun parseFileUrlHref(href: String): Pair<String, String>? = runCatching {
    val uri = URI(href)
    if (!uri.scheme.equals("file", ignoreCase = true)) return null
    val host = uri.host.orEmpty()
    val rawPath = uri.rawPath.orEmpty()
    val path = if (host.isNotEmpty() && !host.equals("localhost", ignoreCase = true)) {
        "\\\\$host${rawPath.replace('/', '\\')}"
    } else {
        rawPath
    }
    if (path.isEmpty()) return null
    val hash = uri.rawFragment?.let { "#$it" }.orEmpty()
    stripSlashPrefixedWindowsDrive(path) to hash
}.getOrNull()

private fun splitSearchAndHash(value: String): Pair<String, String> {
    val hashIndex = value.indexOf('#')
    val pathWithSearch = if (hashIndex >= 0) value.substring(0, hashIndex) else value
    val hash = if (hashIndex >= 0) value.substring(hashIndex) else ""
    val queryIndex = pathWithSearch.indexOf('?')
    val path = if (queryIndex >= 0) pathWithSearch.substring(0, queryIndex) else pathWithSearch
    return path to hash
}

private fun stripSlashPrefixedWindowsDrive(path: String): String =
    if (SLASH_WINDOWS_DRIVE.containsMatchIn(path)) path.substring(1) else path

private fun safeDecodeUriComponent(value: String): String {
    if (!value.contains('%')) return value
    return runCatching {
        URLDecoder.decode(value.replace("+", "%2B"), "UTF-8")
    }.getOrDefault(value)
}

private fun hasExternalScheme(path: String): Boolean {
    if (WINDOWS_ABSOLUTE_PATH.containsMatchIn(path)) return false
    val match = EXTERNAL_SCHEME.matchEntire(path) ?: return false
    val rest = match.groupValues[2]
    if (rest.startsWith("//")) return true
    return !POSITION_ONLY.matches(rest)
}

private fun splitFilePathPosition(path: String, hash: String): ParsedMarkdownFileLink {
    val suffixMatch = POSITION_SUFFIX.find(path)
    val match = suffixMatch ?: POSITION_HASH.matchEntire(hash) ?: return ParsedMarkdownFileLink(path)
    val line = match.groupValues[1].toIntOrNull()?.takeIf { it > 0 }
    val column = match.groupValues[2].takeIf { it.isNotEmpty() }?.toIntOrNull()?.takeIf { it > 0 }
    val endLine = match.groupValues[3].takeIf { it.isNotEmpty() }?.toIntOrNull()
        ?.takeIf { line != null && it > line }
    val cleanPath = if (suffixMatch != null) path.substring(0, suffixMatch.range.first) else path
    return ParsedMarkdownFileLink(
        path = cleanPath,
        line = line,
        column = column,
        endLine = endLine,
    )
}

private fun looksLikePosixFilesystemPath(path: String): Boolean {
    if (!path.startsWith('/')) return false
    if (POSIX_FILE_ROOT_PREFIXES.any { path.startsWith(it) }) return true
    if (POSITION_SUFFIX.containsMatchIn(path)) return true
    val basename = path.substringAfterLast('/')
    return basename in EXTENSIONLESS_FILE_NAMES || FILE_EXTENSION.containsMatchIn(basename)
}

private fun looksLikeFilePath(path: String, authoredPath: String): Boolean {
    if (WINDOWS_ABSOLUTE_PATH.containsMatchIn(path) || RELATIVE_PATH_PREFIX.containsMatchIn(path)) return true
    if (path.startsWith('/')) return looksLikePosixFilesystemPath(authoredPath)
    if (path in EXTENSIONLESS_FILE_NAMES) return true
    return RELATIVE_FILE_PATH.matches(authoredPath) || RELATIVE_FILE_NAME.matches(path)
}
