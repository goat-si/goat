package si.goat.mobile.features.threads.detail

import si.goat.mobile.core.auth.HostConnectionSummary
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.features.threads.board.decodeRemoteMachineThreadId
import java.util.Locale

/** Resolved source thread for a `<remote_reports>` or cross-thread delivery card. */
data class ThreadDeliverySourceResolution(
    val title: String?,
    val targetThreadId: String,
)

/**
 * Pure Kotlin port of RN `findRemoteReportSource` (`packages/goat2-client/src/shared/remoteReports.ts`)
 * and `remoteReportTarget` (`apps/mobile/src/features/threads/RemoteReportCard.tsx`): resolves a
 * source thread id (+ optional machine name, including remote-machine encoded IDs) against held
 * workspace threads so delivery cards display real thread titles and navigate across machines.
 */
object ThreadDeliverySourceResolver {

    fun resolve(
        threadId: String?,
        machine: String?,
        workspace: WorkspaceSnapshot,
        currentEnvironmentId: String? = null,
    ): ThreadDeliverySourceResolution? = resolve(
        threadId = threadId,
        machine = machine,
        threads = workspace.threads,
        hosts = workspace.hosts,
        currentEnvironmentId = currentEnvironmentId,
    )

    fun resolve(
        threadId: String?,
        machine: String?,
        threads: List<ThreadSummary>,
        hosts: List<HostConnectionSummary> = emptyList(),
        currentEnvironmentId: String? = null,
    ): ThreadDeliverySourceResolution? {
        val rawInput = threadId?.trim()?.takeIf { it.isNotEmpty() } ?: return null
        val parsedInput = HostScopedThreadId.parse(rawInput)
        val decodedInput = decodeRemoteMachineThreadId(parsedInput.threadId)
        val targetRawId = decodedInput?.threadId ?: parsedInput.threadId
        val machineTokens = normalizedMachineTokens(machine ?: decodedInput?.nodeId ?: parsedInput.environmentId.ifBlank { null })

        val hostNameById = hosts.associate { it.id to it.name }
        val otherMachineNames = HashSet<String>()
        for (host in hosts) {
            if (currentEnvironmentId == null || host.id != currentEnvironmentId) {
                otherMachineNames.addAll(normalizedMachineTokens(host.name))
                otherMachineNames.addAll(normalizedMachineTokens(host.id))
            }
        }
        val described = threads.map { summary ->
            val scoped = HostScopedThreadId.parse(summary.id, summary.environmentId)
            val remoteDecoded = decodeRemoteMachineThreadId(scoped.threadId)
            val candidateRawId = remoteDecoded?.threadId ?: scoped.threadId
            val isRemoteEncoded = remoteDecoded != null
            val envId = scoped.environmentId.ifBlank { summary.environmentId }
            val hubName = hostNameById[envId].orEmpty()
            val candidateMachines = buildSet {
                if (isRemoteEncoded) {
                    val remoteLabel = summary.environmentName.trim()
                    if (remoteLabel.isNotEmpty() && !remoteLabel.equals(hubName, ignoreCase = true) && !remoteLabel.equals(envId, ignoreCase = true)) {
                        addAll(normalizedMachineTokens(remoteLabel))
                    }
                    addAll(normalizedMachineTokens(remoteDecoded?.nodeId))
                } else {
                    val envName = summary.environmentName.ifBlank { hubName }
                    addAll(normalizedMachineTokens(envName))
                    addAll(normalizedMachineTokens(envId))
                }
            }
            if (isRemoteEncoded || (currentEnvironmentId != null && envId.isNotBlank() && envId != currentEnvironmentId)) {
                otherMachineNames.addAll(candidateMachines)
            }
            DescribedCandidate(
                summary = summary,
                rawId = candidateRawId,
                scopedTargetId = formatTargetId(summary, envId, scoped.threadId),
                machineTokens = candidateMachines,
                isLocalToCurrentEnv = !isRemoteEncoded && (currentEnvironmentId == null || envId.isBlank() || envId == currentEnvironmentId),
            )
        }

        val namesThisMachine = machineTokens.isEmpty() || machineTokens.none { it in otherMachineNames }
        val exactIdCandidates = described.filter { it.rawId == targetRawId }

        // 1. Exact machine + threadId match (including remote-machine encoded threads).
        if (machineTokens.isNotEmpty()) {
            val machineMatches = exactIdCandidates.filter { cand ->
                cand.machineTokens.any { it in machineTokens }
            }
            if (machineMatches.size == 1) {
                val hit = machineMatches.single()
                return ThreadDeliverySourceResolution(
                    title = hit.summary.title.trim().takeIf { it.isNotEmpty() },
                    targetThreadId = hit.scopedTargetId,
                )
            }
            if (machineMatches.size > 1) return null
        }

        // 2. Local/current-env thread when no other named machine claims it, or machine unnamed.
        val fallbackMatches = exactIdCandidates.filter { cand ->
            when {
                machineTokens.isEmpty() -> true
                cand.isLocalToCurrentEnv -> namesThisMachine
                else -> false
            }
        }
        if (fallbackMatches.size == 1) {
            val hit = fallbackMatches.single()
            return ThreadDeliverySourceResolution(
                title = hit.summary.title.trim().takeIf { it.isNotEmpty() },
                targetThreadId = hit.scopedTargetId,
            )
        }
        if (fallbackMatches.size > 1 && currentEnvironmentId != null) {
            val currentEnvOnly = fallbackMatches.filter { it.isLocalToCurrentEnv }
            if (currentEnvOnly.size == 1) {
                val hit = currentEnvOnly.single()
                return ThreadDeliverySourceResolution(
                    title = hit.summary.title.trim().takeIf { it.isNotEmpty() },
                    targetThreadId = hit.scopedTargetId,
                )
            }
        }

        // 3. Not held in workspace list: if a known host uniquely matches the named machine, still allow cross-machine navigation.
        if (machineTokens.isNotEmpty()) {
            val matchingHosts = hosts.filter { host ->
                val tokens = normalizedMachineTokens(host.name) + normalizedMachineTokens(host.id)
                tokens.any { it in machineTokens }
            }
            if (matchingHosts.size == 1) {
                return ThreadDeliverySourceResolution(
                    title = null,
                    targetThreadId = HostScopedThreadId.format(matchingHosts.single().id, targetRawId),
                )
            }
            return null
        }

        // 4. Machine unnamed and thread not held: allow opening on current environment.
        return ThreadDeliverySourceResolution(
            title = null,
            targetThreadId = if (!currentEnvironmentId.isNullOrBlank()) {
                HostScopedThreadId.format(currentEnvironmentId, targetRawId)
            } else {
                targetRawId
            },
        )
    }

    private fun formatTargetId(summary: ThreadSummary, envId: String, threadIdOnEnv: String): String =
        if (envId.isNotBlank()) HostScopedThreadId.format(envId, threadIdOnEnv) else summary.id

    private fun normalizedMachineTokens(raw: String?): Set<String> {
        val trimmed = raw?.trim()?.takeIf { it.isNotEmpty() } ?: return emptySet()
        val lower = trimmed.lowercase(Locale.US)
        return buildSet {
            add(lower)
            val parenStart = lower.indexOf('(')
            val parenEnd = lower.indexOf(')', startIndex = (parenStart + 1).coerceAtLeast(0))
            if (parenStart > 0 && parenEnd > parenStart) {
                lower.substring(0, parenStart).trim().takeIf { it.isNotEmpty() }?.let(::add)
                lower.substring(parenStart + 1, parenEnd).trim().takeIf { it.isNotEmpty() }?.let(::add)
            }
        }
    }

    private data class DescribedCandidate(
        val summary: ThreadSummary,
        val rawId: String,
        val scopedTargetId: String,
        val machineTokens: Set<String>,
        val isLocalToCurrentEnv: Boolean,
    )
}
