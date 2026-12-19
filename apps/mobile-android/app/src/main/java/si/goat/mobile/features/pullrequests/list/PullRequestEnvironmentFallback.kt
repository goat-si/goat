package si.goat.mobile.features.pullrequests.list

/** Fallback target (`features/pull-requests/pullRequestEnvironmentFallback.ts:4-9`). */
data class PullRequestEnvironmentTarget(
    val environmentId: String,
    val projectId: String,
    val repository: String,
    val host: String? = null,
)

/** Environment connection metadata for fallback lookup (`pullRequestEnvironmentFallback.ts:14-16`). */
data class PullRequestFallbackEnvironmentInfo(
    val environmentId: String,
    val isEnabled: Boolean,
    val isAvailableOrConnected: Boolean,
    val isConnected: Boolean,
)

/** Fallback destination (`pullRequestEnvironmentFallback.ts:48`). */
data class PullRequestFallbackMatch(
    val environmentId: String,
    val projectId: String,
)

/**
 * Port of `features/pull-requests/pullRequestEnvironmentFallback.ts:11-49`:
 * finds another connected environment hosting the same repository when the requested environment
 * is disabled or failed.
 */
fun pullRequestFallbackEnvironment(
    target: PullRequestEnvironmentTarget,
    projects: List<PullRequestProjectOption>,
    environments: List<PullRequestFallbackEnvironmentInfo>,
): PullRequestFallbackMatch? {
    val requested = environments.firstOrNull { it.environmentId == target.environmentId }
    if (requested != null && requested.isEnabled && requested.isAvailableOrConnected) return null
    val connectedIds = environments
        .filter { it.isEnabled && it.isConnected }
        .mapTo(HashSet()) { it.environmentId }
    val own = projects.firstOrNull {
        it.environmentId == target.environmentId && it.id == target.projectId
    }
    val host = target.host ?: own?.canonicalRepoKey?.substringBefore('/')?.takeIf { it.isNotEmpty() }
        ?: return null
    val key = "$host/${target.repository}".lowercase()
    val copy = projects.firstOrNull { project ->
        project.environmentId != target.environmentId &&
            project.environmentId in connectedIds &&
            project.canonicalRepoKey?.lowercase() == key
    }
    return copy?.let { PullRequestFallbackMatch(it.environmentId, it.id) }
}
