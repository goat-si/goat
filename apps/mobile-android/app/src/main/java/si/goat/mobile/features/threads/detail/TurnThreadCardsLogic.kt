package si.goat.mobile.features.threads.detail

import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.features.threads.ThreadChildKind
import si.goat.mobile.features.threads.ThreadListItemMetadata
import si.goat.mobile.features.threads.ThreadListStatus
import si.goat.mobile.features.threads.list.childThreadPreview
import si.goat.mobile.features.threads.resolveThreadChildKind

/** How a turn reached another thread (`packages/shared/src/turnThreadTargets.ts:104`). */
enum class TurnThreadCardVia {
    LAUNCH,
    SEND,
}

/** Live card status matching Desktop & RN `TurnThreadCards.tsx:26-49`. */
enum class TurnThreadCardStatus {
    WORKING,
    WAITING,
    DONE,
    FAILED,
    IDLE,
}

/**
 * A child/launched/messaged thread started or contacted by a turn, rendered as an inline card
 * after the turn's answer. The shared core finds them ([CrossThreadFeed]).
 */
data class TurnThreadCardTarget(
    val threadId: String,
    val title: String? = null,
    val via: TurnThreadCardVia = TurnThreadCardVia.LAUNCH,
    val childKind: ThreadChildKind = ThreadChildKind.SUBTHREAD,
    val host: String? = null,
    val nodeId: String? = null,
    val providerId: String? = null,
    val modelLabel: String? = null,
    /** The bot whose own chat a send reached, as the computer recorded it. */
    val targetBotId: String? = null,
    val targetBotName: String? = null,
    val targetIsBot: Boolean = false,
    /** What the turn last sent there, on one line and without secrets. */
    val messagePreview: String? = null,
)

data class TurnThreadCardPresentation(
    val target: TurnThreadCardTarget,
    val title: String,
    val detailExcerpt: String?,
    val childKind: ThreadChildKind,
    val status: TurnThreadCardStatus?,
    val hostLabel: String?,
    val openTargetId: String?,
    val isDeleted: Boolean = false,
    /** Nothing this phone holds names the thread, so [title] is only a word for what it is. */
    val isTitleKnown: Boolean = true,
    /** Set when the thread is a bot's own chat. */
    val bot: CrossThreadBot? = null,
    val messagePreview: String? = null,
)

/**
 * Joins a [TurnThreadCardTarget] with live [workspace] and [metadata] to resolve live title,
 * canonical [ThreadChildKind], status dot/label, host label, and tappable open target ID.
 * Mirrors Desktop & RN `TurnThreadCards.tsx:26-49,134-184`.
 */
fun resolveTurnThreadCardPresentation(
    target: TurnThreadCardTarget,
    workspace: WorkspaceSnapshot?,
    metadata: Map<String, ThreadListItemMetadata>,
    currentEnvironmentId: String?,
    /** The computer the shown thread runs on, when the paired one only relays it. */
    currentMachine: String? = null,
): TurnThreadCardPresentation {
    val curEnv = currentEnvironmentId?.trim().orEmpty()
    val hosts = workspace?.hosts.orEmpty()
    val explicitHost = target.host?.trim()?.takeIf { it.isNotEmpty() }
    val namedHostMatches = explicitHost?.let { hostName ->
        hosts.filter { it.name.equals(hostName, ignoreCase = true) }
    }.orEmpty()
    val isAmbiguousHost = target.nodeId == null && namedHostMatches.size > 1
    val isUnknownHost = target.nodeId == null && explicitHost != null && namedHostMatches.isEmpty()
    val unresolvedRemote = isAmbiguousHost || isUnknownHost
    val matchedHost = target.nodeId?.let { node -> hosts.firstOrNull { it.isMachine(node) } }
        ?: namedHostMatches.singleOrNull()
    val isLocalMatchedHost = matchedHost != null && curEnv.isNotBlank() && matchedHost.id == curEnv
    val resolvedEnvId = if (unresolvedRemote) "" else (matchedHost?.id ?: target.nodeId ?: curEnv)
    val rawTid = HostScopedThreadId.parse(target.threadId, resolvedEnvId).threadId

    val matchedSummary: ThreadSummary? = if (unresolvedRemote) {
        null
    } else {
        workspace?.threads.orEmpty().firstOrNull { summary ->
            val parsed = HostScopedThreadId.parse(summary.id, summary.environmentId)
            parsed.threadId == rawTid &&
                (resolvedEnvId.isBlank() || parsed.environmentId.isBlank() || parsed.environmentId == resolvedEnvId)
        } ?: workspace?.threads.orEmpty().filter { summary ->
            HostScopedThreadId.parse(summary.id, summary.environmentId).threadId == rawTid
        }.singleOrNull()
    }

    val meta = matchedSummary?.let { metadata[it.id] }
        ?: if (unresolvedRemote) null else (metadata[HostScopedThreadId.format(resolvedEnvId, rawTid)] ?: metadata[rawTid])

    val refinedKind = when {
        target.childKind == ThreadChildKind.SUBAGENT -> ThreadChildKind.SUBAGENT
        matchedSummary != null -> resolveThreadChildKind(matchedSummary, meta, depth = 1) ?: target.childKind
        meta != null -> resolveThreadChildKind(
            ThreadSummary(rawTid, target.title.orEmpty(), "", "", "", environmentId = resolvedEnvId),
            meta,
            depth = 1,
        ) ?: target.childKind
        else -> target.childKind
    }

    val knownTitle = matchedSummary?.title?.trim()?.takeIf { it.isNotEmpty() }
        ?: target.title?.trim()?.takeIf { it.isNotEmpty() }
    val liveTitle = knownTitle ?: if (refinedKind == ThreadChildKind.SUBAGENT) "Subagent" else "Subthread"
    val bot = CrossThreadBots.ofThread(target.threadId, target.nodeId ?: explicitHost ?: currentMachine, workspace, metadata, currentEnvironmentId)
        ?: if (target.targetIsBot) CrossThreadBots.recorded(target.targetBotId, target.targetBotName) else null

    val hostLabel = if (isLocalMatchedHost) {
        null
    } else {
        matchedHost?.name?.takeIf { it.isNotBlank() && matchedHost.id != curEnv }
            ?: meta?.remoteMachineName?.takeIf { it.isNotBlank() }
            ?: matchedSummary?.environmentName?.takeIf {
                it.isNotBlank() && matchedSummary.environmentId.isNotBlank() && matchedSummary.environmentId != curEnv
            }
            ?: explicitHost
    }

    val status = matchedSummary?.let { resolveLiveCardStatus(it, meta) }
    val excerpt = childThreadPreview(matchedSummary?.lastMessagePreview)
    val openEnv = matchedSummary?.environmentId?.takeIf { it.isNotBlank() }
        ?: resolvedEnvId.takeIf { it.isNotBlank() }
    val openTargetId = when {
        unresolvedRemote -> null
        matchedSummary?.isArchived == true -> null
        openEnv != null -> HostScopedThreadId.format(openEnv, rawTid)
        else -> rawTid
    }

    return TurnThreadCardPresentation(
        target = target,
        title = liveTitle,
        detailExcerpt = excerpt,
        childKind = refinedKind,
        status = status,
        hostLabel = hostLabel,
        openTargetId = openTargetId,
        isDeleted = false,
        isTitleKnown = knownTitle != null,
        bot = bot,
        messagePreview = crossThreadPreview(target.messagePreview).takeIf { it.isNotEmpty() },
    )
}

private fun resolveLiveCardStatus(
    summary: ThreadSummary,
    meta: ThreadListItemMetadata?,
): TurnThreadCardStatus = when (meta?.status ?: summary.threadStatus) {
    ThreadListStatus.APPROVAL, ThreadListStatus.INPUT, ThreadListStatus.REQUEST -> TurnThreadCardStatus.WAITING
    ThreadListStatus.WORKING, ThreadListStatus.WAITING -> TurnThreadCardStatus.WORKING
    ThreadListStatus.FAILED, ThreadListStatus.LIMITED -> TurnThreadCardStatus.FAILED
    ThreadListStatus.READY -> when {
        summary.needsAttention -> TurnThreadCardStatus.WAITING
        summary.isRunning -> TurnThreadCardStatus.WORKING
        else -> TurnThreadCardStatus.DONE
    }
    null -> when {
        summary.needsAttention -> TurnThreadCardStatus.WAITING
        summary.isRunning -> TurnThreadCardStatus.WORKING
        summary.lastMessagePreview.isNotBlank() || summary.updatedEpochMs > 0L -> TurnThreadCardStatus.DONE
        else -> TurnThreadCardStatus.IDLE
    }
}
