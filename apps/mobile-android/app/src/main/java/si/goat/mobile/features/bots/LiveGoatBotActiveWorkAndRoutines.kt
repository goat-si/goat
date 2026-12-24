package si.goat.mobile.features.bots

import org.json.JSONObject
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.features.bots.chat.GoatBotActiveWorkItem
import si.goat.mobile.features.bots.chat.GoatBotRoutine
import si.goat.mobile.features.bots.chat.GoatBotRoutineFormat
import si.goat.mobile.features.bots.chat.GoatBotWorkSection
import si.goat.mobile.features.bots.chat.GoatBotWorkTask
import si.goat.mobile.features.bots.chat.GoatBotWorkThreadRef

/**
 * Beta .15 helpers for live Active Work derivation (preserving remote-machine scoped worker IDs
 * and reactive workspace thread signatures) and raw scheduled-task error overlay recovery when
 * Rust UniFFI projections omit top-level `lastRunError`.
 */
internal object LiveGoatBotActiveWorkAndRoutines {

    fun buildActiveWork(
        workTasks: List<GoatBotWorkTask>,
        workspaceThreads: List<ThreadSummary>,
        botKey: String,
        activeRawThreadId: String?,
        effectiveEnvId: String?,
    ): List<GoatBotActiveWorkItem> {
        val byKey = LinkedHashMap<String, GoatBotActiveWorkItem>()
        val seenRawIds = HashSet<String>()
        for (task in workTasks) {
            if (task.section != GoatBotWorkSection.RUNNING || task.state == "waiting_reset") continue
            val worker = task.ownThread ?: task.threads.firstOrNull()
            val key = worker?.threadId?.takeIf { it.isNotBlank() } ?: task.taskId
            byKey[key] = GoatBotActiveWorkItem(
                taskId = task.taskId,
                title = task.title,
                worker = worker,
            )
            seenRawIds.add(key)
            worker?.threadId?.takeIf { it.isNotBlank() }?.let {
                seenRawIds.add(LiveGoatBotFullSupport.stripRawThreadId(it))
            }
        }
        for (thread in workspaceThreads) {
            if (!thread.isRunning || thread.isArchived) continue
            val scoped = HostScopedThreadId.parse(thread.id, thread.environmentId)
            val scopedThreadId = scoped.threadId
            val rawId = LiveGoatBotFullSupport.stripRawThreadId(thread.id)
            if (scopedThreadId.isBlank() || rawId.isBlank() || rawId == activeRawThreadId) continue
            val rawParent = thread.parentThreadId?.let(LiveGoatBotFullSupport::stripRawThreadId)
            val envMatches = effectiveEnvId == null || thread.environmentId.isBlank() || thread.environmentId == effectiveEnvId
            val belongsToBot = (activeRawThreadId != null && rawParent == activeRawThreadId) ||
                (thread.botId == botKey && envMatches)
            if (!belongsToBot) continue
            if (scopedThreadId !in seenRawIds && rawId !in seenRawIds) {
                val env = scoped.environmentId.ifBlank { thread.environmentId.ifBlank { effectiveEnvId.orEmpty() } }
                val cleanTitle = thread.title.trim()
                byKey[scopedThreadId] = GoatBotActiveWorkItem(
                    taskId = scopedThreadId,
                    title = cleanTitle,
                    worker = GoatBotWorkThreadRef(
                        environmentId = env,
                        threadId = scopedThreadId,
                        title = cleanTitle.takeIf { it.isNotEmpty() },
                    ),
                )
                seenRawIds.add(scopedThreadId)
                seenRawIds.add(rawId)
            }
        }
        return byKey.values.toList()
    }

    /** Narrow projection of the threads that matter to this chat: those in its Active Work pill, and whether its own card runs. */
    fun activeWorkSignature(
        workspaceThreads: List<ThreadSummary>,
        botKey: String,
        activeRawThreadId: String?,
        effectiveEnvId: String?,
    ): List<String> = buildList {
        for (thread in workspaceThreads) {
            if (!thread.isRunning || thread.isArchived) continue
            val rawId = LiveGoatBotFullSupport.stripRawThreadId(thread.id)
            if (rawId.isBlank()) continue
            val rawParent = thread.parentThreadId?.let(LiveGoatBotFullSupport::stripRawThreadId)
            val envMatches = effectiveEnvId == null || thread.environmentId.isBlank() || thread.environmentId == effectiveEnvId
            if (rawId == activeRawThreadId) {
                // Thinking and Stop follow this card too.
                if (envMatches) add("${thread.id}|own")
                continue
            }
            val belongsToBot = (activeRawThreadId != null && rawParent == activeRawThreadId) ||
                (thread.botId == botKey && envMatches)
            if (belongsToBot) {
                add("${thread.id}|${thread.title.trim()}|${thread.environmentId}")
            }
        }
    }

    private data class RawRoutineErrorOverlay(
        val lastError: String?,
        val lastRunStatus: String?,
        val runErrorsByFiringId: Map<String, String>,
        val recentRunsIncomplete: Boolean,
    )

    fun overlayRawRoutineErrors(rawJson: String, decoded: List<GoatBotRoutine>): List<GoatBotRoutine> {
        val overlays = extractRawRoutineErrorOverlays(rawJson)
        if (overlays.isEmpty()) return decoded
        return decoded.map { known ->
            val ov = overlays[known.id] ?: return@map known
            val routine = if (ov.recentRunsIncomplete) known.copy(recentRunsIncomplete = true) else known
            val mergedError = routine.lastError?.takeIf { it.isNotBlank() } ?: ov.lastError
            val mergedRuns = if (ov.runErrorsByFiringId.isEmpty() || routine.recentRuns.isEmpty()) {
                routine.recentRuns
            } else {
                routine.recentRuns.map { run ->
                    if (!run.error.isNullOrBlank()) run else run.copy(error = ov.runErrorsByFiringId[run.firingId])
                }
            }
            val lowerStatus = ov.lastRunStatus?.trim()?.lowercase().orEmpty()
            val isUnconfirmed = GoatBotRoutineFormat.isUnconfirmedMessage(mergedError?.lowercase().orEmpty()) ||
                lowerStatus in setOf("unconfirmed", "interrupted", "rolled_back", "unknown") ||
                (!mergedError.isNullOrBlank() && (lowerStatus == "succeeded" || lowerStatus == "completed"))
            routine.copy(
                lastError = mergedError,
                lastRunLabel = if (isUnconfirmed) "Unconfirmed" else routine.lastRunLabel,
                lastFailed = if (isUnconfirmed) false else routine.lastFailed,
                recentRuns = mergedRuns,
            )
        }
    }

    private fun extractRawRoutineErrorOverlays(rawJson: String): Map<String, RawRoutineErrorOverlay> {
        val root = runCatching { JSONObject(rawJson) }.getOrNull() ?: return emptyMap()
        val arr = root.optJSONArray("scheduledTasks")
            ?: root.optJSONArray("tasks")
            ?: root.optJSONArray("routines")
            ?: root.optJSONObject("value")?.optJSONArray("scheduledTasks")
            ?: root.optJSONObject("value")?.optJSONArray("tasks")
            ?: return emptyMap()
        val out = HashMap<String, RawRoutineErrorOverlay>(arr.length())
        for (i in 0 until arr.length()) {
            val r = arr.optJSONObject(i) ?: continue
            val id = r.optStr("scheduledTaskId") ?: r.optStr("id") ?: continue
            val lastRun = r.optJSONObject("lastRun")
            val lastError = r.optStr("lastRunError") ?: lastRun?.optStr("error") ?: r.optStr("lastError")
            val lastRunStatus = r.optStr("lastRunStatus") ?: lastRun?.optStr("status")
            val runsArr = r.optJSONArray("recentRuns")
            val runErrors = if (runsArr != null && runsArr.length() > 0) {
                buildMap {
                    for (j in 0 until runsArr.length()) {
                        val run = runsArr.optJSONObject(j) ?: continue
                        val fid = run.optStr("firingId") ?: run.optStr("id") ?: continue
                        val err = run.optStr("error") ?: continue
                        put(fid, err)
                    }
                }
            } else emptyMap()
            val incomplete = r.optBoolean("recentRunsIncomplete", false)
            if (lastError != null || lastRunStatus != null || runErrors.isNotEmpty() || incomplete) {
                out[id] = RawRoutineErrorOverlay(lastError, lastRunStatus, runErrors, incomplete)
            }
        }
        return out
    }

    private fun JSONObject.optStr(key: String): String? =
        if (!has(key) || isNull(key)) null else optString(key).takeIf { it.isNotBlank() }
}
