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
private val EXTERNAL_SCHEME = Regex("""^([A-Za-z][A-Za-z0-9+.-]*):(.*)$""")
private val POSITION_ONLY = Regex("""^\d+(?::\d+|-\d+)?$""")
private val POSITION_SUFFIX = Regex(""":(\d+)(?::(\d+)|-(\d+))?$""")
private val POSITION_HASH = Regex("""^#L(\d+)(?:C(\d+)|-L?(\d+))?$""", RegexOption.IGNORE_CASE)
private val FILE_EXTENSION = Regex("""\.[A-Za-z0-9_-]+$""")
private val ANY_FILE_EXTENSION = Regex("""\.[^./\\]+$""")
private val VERSION_SUFFIX = Regex("""\d\.\d[^.]*$""")
private val NUMERIC_DOTTED = Regex("""^\d+(?:\.\d+)+$""")
private val ELIDED_PATH_SEGMENT = Regex("""(?:^|[\\/])(?:\.{3,}|\u2026)(?:[\\/]|$)""")

private val SINGLE_LABEL_HOSTNAMES = setOf("localhost")
private val GENERIC_HOSTNAME_TLDS = setOf(
    "com", "net", "org", "io", "dev", "app", "ai", "co", "edu", "gov", "mil",
    "info", "biz", "xyz", "me", "tv", "gg", "chat", "cloud", "site", "online",
    "tech", "store", "link",
)
private val COUNTRY_HOSTNAME_TLDS = setOf(
    "uk", "de", "fr", "nl", "se", "no", "fi", "dk", "pl", "ch", "at", "be",
    "es", "it", "pt", "eu", "us", "ca", "au", "nz", "jp", "kr", "cn", "br",
    "ru", "mx", "ie", "cz", "tr", "sg", "hk", "cc",
)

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
 * and `goatBotFileRouteParams` (`goatBotMarkdownLinks.ts:27-72`). An absolute path inside [workspaceRoot] becomes relative
 * to it, because the file screen reads its path below the thread's folder ([MarkdownFileTargets.forWorkspace]).
 */
fun resolveMarkdownFileLinkRoute(
    href: String,
    environmentId: String?,
    threadId: String?,
    workspaceRoot: String? = null,
): GoatRoute.ThreadFile? {
    if (environmentId.isNullOrBlank() || threadId.isNullOrBlank()) return null
    val parsed = parseMarkdownFileLink(href) ?: return null
    val resolvedPath = resolveFileLinkPath(parsed.path) ?: return null
    return GoatRoute.ThreadFile(
        scope = GoatFilesScope(environmentId = environmentId, threadId = threadId),
        path = fileRoutePathSegments(MarkdownFileTargets.forWorkspace(resolvedPath, workspaceRoot)),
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
    return looksLikeRelativeFilePath(authoredPath) || looksLikeRelativeFileName(path)
}

/**
 * Identifies inline code spans that name a workspace or filesystem file path (e.g.
 * `apps/mobile/src/index.ts:10`, `./README.md`, `/Users/me/notes.md`), rejecting commands,
 * identifiers, hostnames, and elided paths.
 * Linear-time port of RN `inlineCodeFilePathCandidate` (`packages/goat2-client/src/shared/markdownLinks.ts:203-244`).
 */
internal fun inlineCodeFilePathCandidate(codeText: String): String? {
    val trimmed = codeText.trim()
    if (trimmed.isEmpty() || trimmed.contains('`') || trimmed.contains('<') || trimmed.contains('>')) return null
    val hasWhitespace = trimmed.any { it.isWhitespace() }
    if (hasWhitespace && !isSpacedAbsoluteFilePath(trimmed)) return null

    val isWinAbs = WINDOWS_ABSOLUTE_PATH.containsMatchIn(trimmed)
    val candidate = if (isWinAbs) trimmed else trimmed.replace('\\', '/')
    val hasPosition = POSITION_SUFFIX.containsMatchIn(candidate)
    if (!hasPosition && !candidate.contains('/') && !candidate.contains('\\')) return null
    val withoutPosition = candidate.replace(POSITION_SUFFIX, "")
    if (ELIDED_PATH_SEGMENT.containsMatchIn(withoutPosition)) return null

    val hasExplicitPathShape = RELATIVE_PATH_PREFIX.containsMatchIn(candidate) ||
        candidate.startsWith('/') ||
        isWinAbs
    if (!hasExplicitPathShape) {
        if (withoutPosition.endsWith('/')) return null
        val firstSegment = withoutPosition.substringBefore('/')
        if (looksLikeHostname(firstSegment, hasPosition)) return null
        val basename = markdownFileBasename(withoutPosition)
        if (VERSION_SUFFIX.containsMatchIn(basename)) return null
        if (!FILE_EXTENSION.containsMatchIn(basename)) {
            if (!hasPosition) return null
            if (withoutPosition.contains('/') &&
                !ANY_FILE_EXTENSION.containsMatchIn(basename) &&
                basename !in EXTENSIONLESS_FILE_NAMES
            ) {
                return null
            }
        }
    }
    return candidate
}

private fun looksLikeHostname(segment: String, hasPosition: Boolean): Boolean {
    if (segment.startsWith('.')) return false
    val lowered = segment.lowercase(java.util.Locale.ROOT)
    if (lowered in SINGLE_LABEL_HOSTNAMES) return true
    if (NUMERIC_DOTTED.matches(segment)) return true
    val labels = lowered.split('.')
    if (labels.size < 2) return false
    val lastLabel = labels.last()
    if (lastLabel in GENERIC_HOSTNAME_TLDS) return true
    return !hasPosition && lastLabel in COUNTRY_HOSTNAME_TLDS
}

private fun isSpacedAbsoluteFilePath(text: String): Boolean {
    val rootLen = when {
        text.startsWith("\\\\") -> 2
        text.startsWith("~/") -> 2
        text.startsWith("/") -> 1
        text.length >= 3 && text[0].isLetter() && text[1] == ':' && (text[2] == '/' || text[2] == '\\') -> 3
        else -> return false
    }
    val root = text.substring(0, rootLen)
    val body = text.substring(rootLen).replace(POSITION_SUFFIX, "")
    if (body.isEmpty() || !isLinearSpacedPathBody(body)) return false
    val firstSpace = body.indexOf(' ')
    if (firstSpace < 0) return false
    val foldersBeforeSpace = body.substring(0, firstSpace).split('/', '\\').dropLast(1)
    if (foldersBeforeSpace.any { it == "bin" || it == "sbin" }) return false
    val spaceInFolder = body.indexOf('/', firstSpace) >= 0 || body.indexOf('\\', firstSpace) >= 0
    if (root == "\\\\" && foldersBeforeSpace.size < (if (spaceInFolder) 1 else 2)) return false
    if (!spaceInFolder && root == "/" &&
        !body.startsWith("Users/") && !body.startsWith("Users\\") &&
        !body.startsWith("home/") && !body.startsWith("home\\")
    ) {
        return false
    }
    if (body.last() == '/' || body.last() == '\\') return true
    val basename = markdownFileBasename(body)
    return FILE_EXTENSION.containsMatchIn(basename) || basename in EXTENSIONLESS_FILE_NAMES
}

/** Linear-time validator matching RN `SPACED_PATH_BODY_PATTERN` without nested quantifiers. */
private fun isLinearSpacedPathBody(body: String): Boolean {
    var i = 0
    val n = body.length
    var segmentStart = true
    while (i < n) {
        val cp = body.codePointAt(i)
        val step = Character.charCount(cp)
        when {
            cp == '/'.code || cp == '\\'.code -> {
                if (segmentStart) return false
                segmentStart = true
            }
            cp == ' '.code -> {
                if (segmentStart || i + step >= n) return false
                val next = body.codePointAt(i + step)
                if (next == ' '.code || next == '/'.code || next == '\\'.code) return false
                // Reject CLI flags like ` -m` or ` --flag`
                if (next == '-'.code) {
                    var j = i + step
                    while (j < n && body[j] == '-') j++
                    if (j < n && Character.isLetter(body.codePointAt(j))) return false
                }
            }
            isAllowedSpacedPathCodePoint(cp) -> segmentStart = false
            else -> return false
        }
        i += step
    }
    return true
}

private fun isAllowedSpacedPathCodePoint(cp: Int): Boolean {
    if (Character.isLetterOrDigit(cp)) return true
    val type = Character.getType(cp)
    if (type == Character.NON_SPACING_MARK.toInt() ||
        type == Character.COMBINING_SPACING_MARK.toInt() ||
        type == Character.ENCLOSING_MARK.toInt()
    ) {
        return true
    }
    return cp < 128 && cp.toChar() in "._\$+@()[]-"
}
