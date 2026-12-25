package si.goat.mobile.features.prs.list

import si.goat.mobile.core.models.NewTaskCatalog
import si.goat.mobile.core.models.NewTaskConnectionPhase
import si.goat.mobile.features.prs.data.PullRequestEnvironment
import si.goat.mobile.features.prs.data.PullRequestRef
import si.goat.mobile.features.prs.data.PullRequestTarget

/**
 * Bridges live [NewTaskCatalog], [PullRequestEnvironment]s, and known [PullRequestProjectOption]s
 * into [pullRequestFallbackEnvironment] so PR screens and live RPCs transparently fall back to
 * another connected environment hosting the same canonical repository when the requested host is
 * disabled, offline, or fails (1:1 with RN `usePullRequestEnvironmentFallback.ts`).
 *
 * `mayAnswer` says which other computers the person lets step in. A page that moves asks with the right to write, because
 * from then on the other computer counts as the pull request's own and no later call is checked again.
 */
internal object PullRequestEnvironmentFallbackResolver {

    fun resolveFallbackTarget(
        target: PullRequestTarget,
        catalog: NewTaskCatalog,
        mayAnswer: (environmentId: String) -> Boolean,
        prEnvironments: List<PullRequestEnvironment> = emptyList(),
        extraProjects: List<PullRequestProjectOption> = emptyList(),
        treatRequestedAsFailed: Boolean = false,
    ): PullRequestTarget? {
        val match = resolveFallbackMatch(
            target = PullRequestEnvironmentTarget(
                environmentId = target.environmentId,
                projectId = target.projectId,
                repository = target.repository,
                host = target.host,
            ),
            catalog = catalog,
            mayAnswer = mayAnswer,
            prEnvironments = prEnvironments,
            extraProjects = extraProjects,
            treatRequestedAsFailed = treatRequestedAsFailed,
        ) ?: return null
        return target.copy(environmentId = match.environmentId, projectId = match.projectId)
    }

    fun resolveFallbackRef(
        ref: PullRequestRef,
        catalog: NewTaskCatalog,
        mayAnswer: (environmentId: String) -> Boolean,
        prEnvironments: List<PullRequestEnvironment> = emptyList(),
        extraProjects: List<PullRequestProjectOption> = emptyList(),
        treatRequestedAsFailed: Boolean = false,
    ): PullRequestRef? {
        val match = resolveFallbackMatch(
            target = PullRequestEnvironmentTarget(
                environmentId = ref.environmentId,
                projectId = ref.projectId,
                repository = ref.repository,
                host = ref.host,
            ),
            catalog = catalog,
            mayAnswer = mayAnswer,
            prEnvironments = prEnvironments,
            extraProjects = extraProjects,
            treatRequestedAsFailed = treatRequestedAsFailed,
        ) ?: return null
        return ref.copy(environmentId = match.environmentId, projectId = match.projectId)
    }

    private fun resolveFallbackMatch(
        target: PullRequestEnvironmentTarget,
        catalog: NewTaskCatalog,
        mayAnswer: (environmentId: String) -> Boolean,
        prEnvironments: List<PullRequestEnvironment>,
        extraProjects: List<PullRequestProjectOption>,
        treatRequestedAsFailed: Boolean,
    ): PullRequestFallbackMatch? {
        val projectMap = LinkedHashMap<String, PullRequestProjectOption>()
        for (project in catalog.projects) {
            if (project.isArchived) continue
            projectMap["${project.environmentId}:${project.id}"] = PullRequestProjectOption(
                id = project.id,
                title = project.title,
                environmentId = project.environmentId,
                isScratch = project.isScratch,
                canonicalRepoKey = project.repositoryKey,
            )
        }
        for (extra in extraProjects) {
            val key = "${extra.environmentId}:${extra.id}"
            val existing = projectMap[key]
            projectMap[key] = when {
                existing == null -> extra
                existing.canonicalRepoKey.isNullOrBlank() && !extra.canonicalRepoKey.isNullOrBlank() ->
                    existing.copy(canonicalRepoKey = extra.canonicalRepoKey)
                else -> existing
            }
        }
        if (projectMap.isEmpty()) return null
        val projects = projectMap.values.filter { it.environmentId == target.environmentId || mayAnswer(it.environmentId) }

        val envMap = LinkedHashMap<String, PullRequestFallbackEnvironmentInfo>()
        for (env in catalog.environments) {
            val connected = env.phase == NewTaskConnectionPhase.CONNECTED
            val available = connected ||
                env.phase == NewTaskConnectionPhase.AVAILABLE ||
                env.phase == NewTaskConnectionPhase.CONNECTING ||
                env.phase == NewTaskConnectionPhase.RECONNECTING
            envMap[env.environmentId] = PullRequestFallbackEnvironmentInfo(
                environmentId = env.environmentId,
                isEnabled = true,
                isAvailableOrConnected = available,
                isConnected = connected,
            )
        }
        // Merge live PullRequestEnvironment status while preserving pending catalog phases
        // (AVAILABLE / CONNECTING / RECONNECTING) so a reconnecting host does not prematurely jump.
        for (env in prEnvironments) {
            val existing = envMap[env.id]
            val preservePendingPhase = existing != null && existing.isAvailableOrConnected && !existing.isConnected
            envMap[env.id] = PullRequestFallbackEnvironmentInfo(
                environmentId = env.id,
                isEnabled = true,
                isAvailableOrConnected = env.connected || preservePendingPhase,
                isConnected = env.connected,
            )
        }
        if (treatRequestedAsFailed) {
            envMap[target.environmentId] = PullRequestFallbackEnvironmentInfo(
                environmentId = target.environmentId,
                isEnabled = true,
                isAvailableOrConnected = false,
                isConnected = false,
            )
        }
        if (envMap.isEmpty()) return null

        return pullRequestFallbackEnvironment(
            target = target,
            projects = projects,
            environments = envMap.values.toList(),
        )
    }
}
