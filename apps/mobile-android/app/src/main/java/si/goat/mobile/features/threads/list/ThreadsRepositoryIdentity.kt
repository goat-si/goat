package si.goat.mobile.features.threads.list

import java.util.Locale

private val UUID_SEGMENT_REGEX = Regex("^[\\da-f]{8}-(?:[\\da-f]{4}-){3}[\\da-f]{12}$", RegexOption.IGNORE_CASE)
private val MANAGED_LANE_SUFFIX_REGEX = Regex("-[a-f0-9]{16}(?:-\\d+)?$", RegexOption.IGNORE_CASE)
private val MANAGED_BARE_REPO_SUFFIX_REGEX = Regex("--[0-9a-f]{12}(?:\\.git)?$", RegexOption.IGNORE_CASE)
private val GOAT_DOT_DIR_REGEX = Regex("^\\.(?:goat2?|t3)(?:-.*)?$", RegexOption.IGNORE_CASE)
private val DRIVE_LETTER_REGEX = Regex("^[a-z]:$", RegexOption.IGNORE_CASE)
private val HOME_DIR_REGEX = Regex("^(?:~|/Users/[^/]+|/home/[^/]+|/root|/var/root|[A-Za-z]:[\\\\/]Users[\\\\/][^\\\\/]+)$")

/**
 * Strips GOAT's internal bare-repository cache suffix (`<repo>--<sha256_12>.git`) or trailing `.git`
 * for unified display and repository grouping (`PR #6936`, `packages/contracts-rs/src/folderPlacement.ts:57-61`).
 */
fun stripManagedBareRepoSuffix(segment: String): String {
    val trimmed = segment.trim()
    if (trimmed.isEmpty()) return trimmed
    val match = MANAGED_BARE_REPO_SUFFIX_REGEX.find(trimmed)
    if (match != null && match.range.first > 0) {
        return trimmed.substring(0, match.range.first)
    }
    if (trimmed.length > 4 && trimmed.endsWith(".git", ignoreCase = true)) {
        return trimmed.dropLast(4)
    }
    return trimmed
}

/**
 * Extracts a clean display/canonical folder label from a workspace root or worktree path
 * (`packages/contracts-rs/src/folderPlacement.ts:64-78`, `PR #6936`).
 *
 * Recognizes managed worktree paths like:
 * - `~/.goat2/worktrees/goat--daba010135ed/goat-ae728596-ce65596bb7d54134` -> `"goat"`
 * - `~/.goat2/repos/goat--daba010135ed.git` -> `"goat"`
 */
fun projectFolderLabel(path: String?, title: String? = null): String? {
    val trimmedPath = path?.trim()?.trimEnd('/', '\\').orEmpty()
    val parts = if (trimmedPath.isEmpty()) emptyList() else trimmedPath.split('/', '\\').filter { it.isNotEmpty() }
    val leaf = parts.lastOrNull()
    val cleanTitle = title?.trim()?.takeIf { it.isNotEmpty() }

    val isManagedWorktree = parts.size >= 3 &&
        parts[parts.size - 3].equals("worktrees", ignoreCase = true) &&
        (
            (leaf != null && (UUID_SEGMENT_REGEX.matches(leaf) || MANAGED_LANE_SUFFIX_REGEX.containsMatchIn(leaf))) ||
                parts.subList(0, parts.size - 3).any { GOAT_DOT_DIR_REGEX.matches(it) }
            )

    if (cleanTitle != null && !UUID_SEGMENT_REGEX.matches(cleanTitle)) {
        val looksLikeGeneratedLaneTitle = leaf != null &&
            cleanTitle == leaf &&
            (isManagedWorktree || MANAGED_LANE_SUFFIX_REGEX.containsMatchIn(cleanTitle))
        if (!looksLikeGeneratedLaneTitle && cleanTitle != leaf) {
            return stripManagedBareRepoSuffix(cleanTitle)
        }
        if (!looksLikeGeneratedLaneTitle && !isManagedWorktree) {
            return stripManagedBareRepoSuffix(cleanTitle)
        }
    }

    if (leaf == null || DRIVE_LETTER_REGEX.matches(leaf)) {
        return cleanTitle?.takeUnless { UUID_SEGMENT_REGEX.matches(it) }?.let(::stripManagedBareRepoSuffix)
    }
    val folder = if (isManagedWorktree) parts[parts.size - 2] else leaf
    if (folder.isEmpty() || UUID_SEGMENT_REGEX.matches(folder)) return null
    return stripManagedBareRepoSuffix(folder)
}

/**
 * Normalizes a canonical repository remote/key (`host/owner/repo`, SSH `git@host:owner/repo.git`,
 * or HTTPS URL) while preserving org/owner segments so `github.com/orgA/app` never collides with
 * `github.com/orgB/app` (`PR #6936`).
 */
private fun normalizeRepositoryKeyIdentity(rawKey: String): String? {
    var s = rawKey.trim().trimEnd('/', '\\')
    if (s.isEmpty()) return null
    val schemeIdx = s.indexOf("://")
    if (schemeIdx >= 0) {
        s = s.substring(schemeIdx + 3)
    }
    val atIdx = s.indexOf('@')
    if (atIdx >= 0 && (s.indexOf('/') < 0 || atIdx < s.indexOf('/'))) {
        s = s.substring(atIdx + 1)
    }
    // Convert SCP-style `github.com:org/repo` -> `github.com/org/repo`.
    val slashIdx = s.indexOf('/')
    val colonIdx = s.indexOf(':')
    if (colonIdx > 0 && (slashIdx < 0 || colonIdx < slashIdx)) {
        s = s.substring(0, colonIdx) + "/" + s.substring(colonIdx + 1)
    }
    val parts = s.split('/', '\\').filter { it.isNotEmpty() }
    if (parts.isEmpty()) return null
    val cleanedLast = stripManagedBareRepoSuffix(parts.last())
    if (cleanedLast.isEmpty()) return null
    val normalizedParts = parts.dropLast(1) + cleanedLast
    return normalizedParts.joinToString("/").lowercase(Locale.ROOT)
}

/**
 * Resolves the canonical repository identity key (`lowercase`) unifying bare repositories,
 * managed worktrees, and standard checkouts across machines (`PR #6936`).
 */
fun canonicalRepositoryIdentity(
    workspaceRoot: String?,
    projectName: String?,
    repositoryKey: String? = null,
): String? {
    val cleanRepoKey = repositoryKey?.trim()?.takeIf { it.isNotEmpty() }
    if (cleanRepoKey != null) {
        normalizeRepositoryKeyIdentity(cleanRepoKey)?.let { return it }
    }
    val trimmedRoot = workspaceRoot?.trim()?.trimEnd('/', '\\').orEmpty()
    val rawName = projectName?.trim()?.takeIf { it.isNotEmpty() }
    if (trimmedRoot.isNotEmpty()) {
        if (HOME_DIR_REGEX.matches(trimmedRoot)) {
            val homeLeaf = trimmedRoot.substringAfterLast('/').substringAfterLast('\\')
            if (rawName == null || rawName == "~" || rawName.equals(homeLeaf, ignoreCase = true) || rawName.equals("No project", ignoreCase = true)) {
                return SCRATCH_PROJECT_KEY
            }
        } else {
            val fromPath = projectFolderLabel(trimmedRoot, rawName)
            if (!fromPath.isNullOrBlank()) {
                return fromPath.trim().lowercase(Locale.ROOT)
            }
        }
    }
    if (rawName == null) return null
    if (rawName == SCRATCH_PROJECT_KEY) return SCRATCH_PROJECT_KEY
    val stripped = stripManagedBareRepoSuffix(rawName).trim()
    return stripped.takeIf { it.isNotEmpty() }?.lowercase(Locale.ROOT)
}

/** Display label derived from canonical bare-repo / worktree normalization (`PR #6936`). */
fun canonicalRepositoryDisplayLabel(
    workspaceRoot: String?,
    projectName: String?,
    repositoryKey: String? = null,
): String? {
    val trimmedRoot = workspaceRoot?.trim()?.trimEnd('/', '\\').orEmpty()
    if (trimmedRoot.isNotEmpty() && !HOME_DIR_REGEX.matches(trimmedRoot)) {
        projectFolderLabel(trimmedRoot, projectName)?.takeIf { it.isNotBlank() }?.let { return it }
    }
    val cleanRepoKey = repositoryKey?.trim()?.takeIf { it.isNotEmpty() }
    if (cleanRepoKey != null) {
        val leaf = cleanRepoKey.trimEnd('/', '\\').substringAfterLast('/').substringAfterLast('\\')
        stripManagedBareRepoSuffix(leaf).takeIf { it.isNotBlank() }?.let { return it }
    }
    return projectName?.trim()?.takeIf { it.isNotEmpty() }?.let(::stripManagedBareRepoSuffix)
}
