package si.goat.mobile.features.threads.list

import java.util.concurrent.atomic.AtomicLong
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.features.threads.launched.LaunchedThreadsClient
import si.goat.mobile.features.threads.launched.ThreadReadPlan
import si.goat.mobile.features.threads.launched.ThreadReadRequest

/** Reads the Priority section. Its rows leave at the tap, and each row with a read that failed comes back and is reported. */
internal class ThreadsPriorityReads(
    private val scope: CoroutineScope,
    private val launched: () -> LaunchedThreadsClient?,
    private val local: MutableStateFlow<ThreadsPartitionLocalState>,
    private val clockEpochMs: () -> Long,
    private val report: (CoreActionResult) -> Unit,
) {
    private val versions = AtomicLong(0L)

    fun run(plan: PriorityReadPlan) {
        val requests = note(plan)
        val version = versions.incrementAndGet()
        val before = local.value.priorityReleaseVersions
        local.update { it.copy(priorityReleaseVersions = it.priorityReleaseVersions + plan.releaseKeys.associateWith { version }) }
        if (requests.isEmpty()) return
        scope.launch {
            for (request in requests) {
                val result = request.send(clockEpochMs())
                if (result is CoreActionResult.Accepted) continue
                val failed = (request.threadIds + listOfNotNull(request.groupOwnerId)).mapNotNullTo(HashSet()) { plan.rowKeyByThreadId[it] }
                putBack(failed.ifEmpty { plan.releaseKeys.toSet() }, version, before)
                report(result)
            }
        }
    }

    private fun note(plan: PriorityReadPlan): List<ThreadReadRequest> =
        if (plan.hasReads) launched()?.noteReads(ThreadReadPlan(plan.markReadThreadIds, plan.groups)).orEmpty() else emptyList()

    private fun putBack(keys: Set<String>, version: Long, before: Map<String, Long>) = local.update { state ->
        val restored = HashMap(state.priorityReleaseVersions)
        for (key in keys) if (restored[key] == version) before[key]?.let { restored[key] = it } ?: restored.remove(key)
        state.copy(priorityReleaseVersions = restored)
    }
}
