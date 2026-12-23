package si.goat.mobile.features.threads.detail

import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.features.threads.ThreadListItemMetadata
import si.goat.mobile.features.threads.ThreadMessageKind
import si.goat.mobile.features.threads.resolveLiveThreadRuntime
import si.goat.mobile.navigation.GoatThreadRef

/**
 * The thread a fork merges back into, matching RN `resolveMergeBackTargetThreadId` (`threadRelationships.ts`). The computer names
 * the source of a fork in `card.forkedFrom`. `launchedBy.kind` only says `launch` or `promotion`, and an agent's launch is no fork.
 */
internal fun resolveMergeBackTarget(
    ref: GoatThreadRef,
    state: ThreadUiState,
    summary: ThreadSummary?,
    meta: ThreadListItemMetadata?,
): String? {
    if (meta == null || meta.isRemoteMachine || !meta.canOperate || meta.isSubagent) return null
    val forkedFrom = meta.forkedFromThreadId?.trim()?.takeIf { it.isNotEmpty() }
    if (forkedFrom == null && !meta.launchedByKind.equals("fork", ignoreCase = true)) return null
    if (resolveMergeBackRunId(state, summary, meta) == null) return null
    // A fork lives on the computer of its source, so only an older record names another one.
    val explicitEnv = if (forkedFrom != null) null else {
        (meta.rawLaunchedByEnvironmentId ?: meta.launchedByEnvironmentId ?: summary?.parentEnvironmentId)?.trim()?.takeIf { it.isNotEmpty() }
    }
    val rawTarget = forkedFrom
        ?: (meta.rawLaunchedByThreadId ?: meta.launchedByThreadId ?: summary?.parentThreadId)?.trim()?.takeIf { it.isNotEmpty() }
        ?: return null
    val parsed = HostScopedThreadId.parse(rawTarget, explicitEnv ?: ref.environmentId)
    val targetEnv = parsed.environmentId.ifBlank { explicitEnv.orEmpty() }
    if (ref.environmentId.isNotBlank() && targetEnv.isNotBlank() && targetEnv != ref.environmentId) return null
    return parsed.threadId.takeIf { it.isNotEmpty() && it != ref.threadId }
}

/** The person's first message, when the start of the thread is loaded, without the parts GOAT added for the agent. */
internal fun loadedFirstPrompt(coreClient: GoatCoreClient?, threadKey: String): String? =
    coreClient?.let(::resolveLiveThreadRuntime)?.threadFlows?.get(threadKey)?.value?.takeIf { !it.hasMoreHistory }
        ?.items?.lastOrNull { it.kind == ThreadMessageKind.USER }?.body?.let(::promptAsTitle)

/** [body] as a person would read it: no standing instructions, no context block and no link addresses. */
internal fun promptAsTitle(body: String): String? =
    ComposerContextDisplay.forReading(body).trim().takeIf { it.isNotEmpty() }
