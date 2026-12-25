package si.goat.mobile.features.threads.list

import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import java.util.UUID
import org.json.JSONObject
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.models.BotSummary
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.features.threads.ThreadListItemMetadata
import si.goat.mobile.designsystem.l10n.appCopy

private const val MAX_PARENT_DEPTH = 256

internal fun rawThreadIdOf(threadId: String): String = HostScopedThreadId.parse(threadId).threadId

/** Web `isParentRow` (`apps/web/src/sidebar/threadParent.ts:7-9`): a row of its own, not a side chat or an agent's child. */
internal fun canHaveDisplayParent(thread: ThreadSummary, metadata: ThreadListItemMetadata?): Boolean =
    !thread.isArchived &&
        (metadata == null || (!metadata.isSideChat && !metadata.isSubagent && metadata.directParentThreadId == null))

/** Web `hasDisplayParent` (`threadParent.ts:11-13`): the row sits under another thread in the list. */
internal fun hasDisplayParent(metadata: ThreadListItemMetadata?): Boolean = metadata?.launchedByThreadId != null

internal fun threadsHiddenUnderBots(
    threads: List<ThreadSummary>,
    metadataByThreadId: Map<String, ThreadListItemMetadata>,
    bots: List<BotSummary>,
    showBotThreads: Boolean = false,
): Set<String> = ThreadsBotVisibility.unlistedThreadIds(
    threads = threads,
    metaMap = metadataByThreadId,
    knownBotSessions = ThreadsBotVisibility.knownBotSessionKeys(bots),
    folded = ThreadsBotVisibility.collectRunningBotCodingThreads(threads, metadataByThreadId, null, emptyMap()),
    showBotThreads = showBotThreads,
)

/** Finds the threads that a thread can move under. Built once per picker, because it indexes the whole list. */
internal class ThreadParentRules(
    private val threads: List<ThreadSummary>,
    private val metadataByThreadId: Map<String, ThreadListItemMetadata>,
    bots: List<BotSummary> = emptyList(),
    showBotThreads: Boolean = false,
) {
    // A thread moved under one that the list does not show would disappear.
    private val hiddenThreadIds = threadsHiddenUnderBots(threads, metadataByThreadId, bots, showBotThreads)
    private val byMachineAndId = threads.associateBy { it.environmentId to rawThreadIdOf(it.id) }

    fun candidatesFor(source: ThreadSummary): List<ThreadSummary> =
        threads.filter { it.id !in hiddenThreadIds && canNest(source, it) }.sortedByDescending { it.updatedEpochMs }

    /**
     * Web `canNestThread` (`threadParent.ts:15-34`): both threads are on one machine, and walking up from [target]
     * reaches the top without passing [source]. An ancestor that is not loaded refuses the move.
     */
    fun canNest(source: ThreadSummary, target: ThreadSummary): Boolean {
        if (!canHaveDisplayParent(source, metadataByThreadId[source.id])) return false
        if (!canHaveDisplayParent(target, metadataByThreadId[target.id])) return false
        val seen = hashSetOf(source.id)
        var at = target
        repeat(MAX_PARENT_DEPTH) {
            if (at.environmentId != source.environmentId || !seen.add(at.id)) return false
            val metadata = metadataByThreadId[at.id]
            val (next, machine) = when {
                metadata == null -> return true
                metadata.directParentThreadId != null -> metadata.directParentThreadId to null
                metadata.launchedByThreadId != null -> metadata.launchedByThreadId to metadata.launchedByEnvironmentId
                metadata.launchedByDetached || metadata.rawLaunchedByThreadId == null -> return true
                // The list does not fold every launched thread, but the host still counts its launcher as the parent.
                else -> metadata.rawLaunchedByThreadId to metadata.rawLaunchedByEnvironmentId
            }
            val nextMachine = machine ?: source.environmentId
            if (nextMachine != source.environmentId) return false
            at = byMachineAndId[nextMachine to rawThreadIdOf(next)] ?: return false
        }
        return false
    }
}

/**
 * Sends `set_thread_parent`; a null [parentThreadId] moves the thread to the top level. The frame is the one
 * `LiveGoatCoreClientActionsQueueBackfill.setThreadParent` builds, sent through the seam that every production
 * client wrapper implements.
 */
internal suspend fun setThreadParentOnHost(
    rpc: LiveViewHostRpc,
    thread: ThreadSummary,
    parentThreadId: String?,
    access: ThreadHostAccessSnapshot,
): CoreActionResult = sendToOwningMachine(
    rpc, thread, "set_thread_parent",
    JSONObject().put("threadId", rawThreadIdOf(thread.id)).put("parentThreadId", parentThreadId?.let(::rawThreadIdOf) ?: JSONObject.NULL),
    access,
)

/** Sends a command about [thread] to its computer, directly or through the paired hosts that relay it. */
internal suspend fun sendToOwningMachine(
    rpc: LiveViewHostRpc,
    thread: ThreadSummary,
    method: String,
    params: JSONObject,
    access: ThreadHostAccessSnapshot,
): CoreActionResult {
    val routes = access.routesTo(thread.environmentId)
    var result: CoreActionResult? = null
    if (routes.isEmpty() || thread.environmentId in access.byEnvironment) {
        result = rpc.sendThreadCommand(thread.environmentId.ifBlank { null }, method, params)
    }
    // One connection to the machine may be down while another paired host still reaches it.
    for (route in routes) {
        if (result != null && result !is CoreActionResult.Unavailable) return result
        val machine = JSONObject()
            .put("nodeId", route.machineNodeId)
            .put("name", route.machineName ?: route.machineNodeId)
        result = rpc.sendThreadCommand(route.transportEnvironmentId, method, JSONObject(params.toString()).put("machine", machine))
    }
    return checkNotNull(result)
}

internal suspend fun LiveViewHostRpc.sendThreadCommand(environmentId: String?, method: String, params: JSONObject): CoreActionResult =
    when (val result = performLiveViewRpc(environmentId, method, params, "crq-${UUID.randomUUID()}")) {
        is CoreValueResult.Success -> CoreActionResult.Accepted
        is CoreValueResult.Failure -> if (result.isUnavailable) {
            CoreActionResult.Unavailable(result.message)
        } else {
            CoreActionResult.Rejected(result.message, reason = result.errorCode)
        }
    }

/** Web `ThreadParentPicker.tsx`: pick the thread that [source] moves under. */
@Composable
internal fun ThreadParentPicker(
    source: ThreadListV2Entry.ThreadRow?,
    threads: List<ThreadSummary>,
    metadataByThreadId: Map<String, ThreadListItemMetadata>,
    bots: () -> List<BotSummary>,
    showBotThreads: Boolean,
    onDismiss: () -> Unit,
    onPick: (source: ThreadListV2Entry.ThreadRow, parentThreadId: String) -> Unit,
) {
    val tr = appCopy()
    if (source == null) return
    val options = remember(source.thread, threads, metadataByThreadId, showBotThreads) {
        ThreadParentRules(threads, metadataByThreadId, bots(), showBotThreads).candidatesFor(source.thread)
            .map { ThreadPickerOption(id = it.id, title = it.title, subtitle = it.projectName) }
    }
    val ko = rememberGroupsKorean()
    ThreadPickerDialog(
        title = if (ko) "다른 스레드 아래로 이동" else tr("Move under thread"),
        detail = source.thread.title,
        options = options,
        emptyText = if (ko) "이동할 수 있는 스레드가 없습니다." else tr("No threads it can move under."),
        onDismiss = onDismiss,
        onPick = { onPick(source, it) },
    )
}
