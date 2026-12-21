package si.goat.mobile.features.threads

import org.json.JSONObject
import java.util.Locale

/**
 * Mirrors RN `projectFolderLabel` (`packages/contracts-rs/src/folderPlacement.ts`) and iOS
 * `ThreadProjectLabel.folderLabel`: a display name only. Never use a repository slug to
 * construct a path or a project ID.
 */
object ThreadProjectLabel {
    private val UUID_REGEX =
        Regex("^[0-9a-f]{8}-(?:[0-9a-f]{4}-){3}[0-9a-f]{12}$", RegexOption.IGNORE_CASE)
    private val DRIVE_REGEX = Regex("^[a-z]:$", RegexOption.IGNORE_CASE)
    private val GENERATED_LANE_REGEX = Regex("-[a-f0-9]{16}(?:-[0-9]+)?$", RegexOption.IGNORE_CASE)
    private val GOAT_DATA_DIR_REGEX = Regex("^\\.(?:goat2?|t3)(?:-.*)?$", RegexOption.IGNORE_CASE)
    // Exact format written by `goat2-host-worktree/src/worktree/managed_repo.rs` (`<repo>--<sha256_12>.git`),
    // plus the `.git`-stripped worktree parent folder form (`<repo>--<sha256_12>`).
    private val MANAGED_BARE_REPO_SUFFIX =
        Regex("^(.+)--[0-9a-f]{12}(?:\\.git)?$", RegexOption.IGNORE_CASE)

    fun stripManagedBareRepoSuffix(segment: String): String =
        MANAGED_BARE_REPO_SUFFIX.matchEntire(segment)?.groupValues?.get(1) ?: segment

    /**
     * Mirrors `repositoryGroupingKeyOf` (`contracts/project.rs` / `environment.ts`):
     * `origin.canonicalKey ?? canonicalKey`, trimmed and lowercased. Rejects non-string
     * values and empty objects so `JSONObject.optString` can never stringify `{}` into a key.
     */
    fun repositoryGroupingKey(projectObj: JSONObject?): String? {
        val raw = projectObj?.opt("repositoryIdentity") ?: return null
        val candidate: String? = when (raw) {
            is JSONObject -> {
                val originKey = raw.optJSONObject("origin")?.opt("canonicalKey") as? String
                val directKey = raw.opt("canonicalKey") as? String
                originKey?.trim()?.ifEmpty { null } ?: directKey?.trim()?.ifEmpty { null }
            }
            is String -> raw.trim().ifEmpty { null }
            else -> null
        }
        return candidate?.lowercase(Locale.ROOT)
    }

    fun folderLabel(path: String?, title: String? = null): String? {
        val parts = path?.trim()?.split('/', '\\')?.filter { it.isNotEmpty() }.orEmpty()
        val leaf = parts.lastOrNull()
        val name = title?.trim()
        if (!name.isNullOrEmpty() && name != leaf && !isUuid(name)) {
            val cleaned = stripManagedBareRepoSuffix(name)
            return cleaned.takeUnless(::isUuid)
        }
        if (leaf.isNullOrEmpty() || DRIVE_REGEX.matches(leaf)) return null
        val managed = parts.size >= 3 &&
            parts[parts.size - 3].equals("worktrees", ignoreCase = true) &&
            (isUuid(leaf) || GENERATED_LANE_REGEX.containsMatchIn(leaf) ||
                parts.subList(0, parts.size - 3).any { GOAT_DATA_DIR_REGEX.matches(it) })
        val rawFolder = if (managed) parts[parts.size - 2] else leaf
        val folder = stripManagedBareRepoSuffix(rawFolder)
        return folder.takeUnless(::isUuid)
    }

    internal fun isUuid(value: String): Boolean = UUID_REGEX.matches(value)
}
