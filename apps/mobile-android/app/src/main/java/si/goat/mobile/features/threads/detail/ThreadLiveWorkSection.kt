package si.goat.mobile.features.threads.detail

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import java.util.concurrent.ConcurrentHashMap
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.launch
import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.R
import si.goat.mobile.core.ffi.RustLiveWork
import si.goat.mobile.core.ffi.RustNativeStopTarget
import si.goat.mobile.core.ffi.RustWorkflowAgent
import si.goat.mobile.core.ffi.RustWorkflowRun
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.rpc.LiveGoatCoreClientFeedParser
import si.goat.mobile.core.rpc.LiveThreadWorkStore
import si.goat.mobile.core.rpc.ThreadLiveWork
import si.goat.mobile.core.rpc.ThreadWakeTrigger
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadFeedSubagent
import si.goat.mobile.features.threads.agents.NativeStopProblem
import si.goat.mobile.features.threads.agents.nativeStopProblem

/** What a Stop button shows and does. */
internal data class ThreadStopState(val isStopping: Boolean, val problem: String?, val onStop: () -> Unit)

/** Where a thread recorded the work of one agent. */
internal data class WorkflowAgentItem(val itemId: String, val runId: String?)

/** The running work of one thread, and what a person can ask of it. */
internal class ThreadLiveWorkActions(private val coreClient: GoatCoreClient, private val threadKey: String, val store: LiveThreadWorkStore = LiveThreadWorkStore.shared) {
    fun of(all: Map<String, ThreadLiveWork>): ThreadLiveWork = all[threadKey] ?: ThreadLiveWork()

    /** Stops one task by the target the core made for its live row. Returns why it keeps running, or null. */
    suspend fun stop(target: RustNativeStopTarget): NativeStopProblem? {
        val params = JSONObject().put("targets", JSONArray().put(JSONObject(target.targetJson)))
        return when (val answer = callThreadHost(coreClient, threadKey, "stop_agents", params)) {
            is CoreValueResult.Failure -> NativeStopProblem(message = answer.message)
            is CoreValueResult.Success -> nativeStopProblem(answer.value)
        }
    }

    /** The items the open thread shows, running ones too. */
    @Volatile var items: List<ThreadFeedItem> = emptyList()
    private val found = ConcurrentHashMap<String, WorkflowAgentItem>()
    /** The newest line a search for an agent has seen. The next one reads only what came after. */
    private val searchedTo = ConcurrentHashMap<String, Long>()

    private fun itemOf(agentId: String, items: List<ThreadFeedItem>): WorkflowAgentItem? =
        items.lastOrNull { it.subagent?.subagentId == agentId }?.let { WorkflowAgentItem(it.id, it.runId) }

    /**
     * The item with [agentId]'s work: one the open thread shows, or one on an older page of this thread. Null when none is recorded.
     * The host records some agents only when they end.
     */
    suspend fun findAgent(agentId: String): CoreValueResult<WorkflowAgentItem?> {
        (found[agentId] ?: itemOf(agentId, items))?.let { return CoreValueResult.Success(it) }
        val after = searchedTo[agentId] ?: 0L
        var newest = after
        var before = NEWEST
        for (count in 1..MAX_PAGES) {
            val params = JSONObject().put("before", before).put("limit", PAGE_LINES)
            val page = when (val answer = callThreadHost(coreClient, threadKey, "read_page", params)) {
                is CoreValueResult.Failure -> return answer
                is CoreValueResult.Success -> LiveGoatCoreClientFeedParser.parseThreadPage(answer.value.toString())
            }
            itemOf(agentId, page.items)?.let { item ->
                found[agentId] = item
                return CoreValueResult.Success(item)
            }
            newest = maxOf(newest, page.maxSeq)
            val oldest = page.oldestSeq ?: page.minSeq.takeIf { it > 0L }
            if (!page.hasMore || oldest == null || oldest !in (after + 2) until before) break
            before = oldest
        }
        searchedTo[agentId] = newest
        return CoreValueResult.Success(null)
    }

    private companion object {
        const val PAGE_LINES = 100
        const val MAX_PAGES = 20

        /** Number.MAX_SAFE_INTEGER, the largest line number the wire takes. */
        const val NEWEST = 9_007_199_254_740_991L
    }
}

@Composable
internal fun rememberStopState(target: RustNativeStopTarget?, live: ThreadLiveWorkActions?): ThreadStopState? {
    val key = target?.subagentId
    var isStopping by remember(key) { mutableStateOf(false) }
    var problem by remember(key) { mutableStateOf<String?>(null) }
    val scope = rememberCoroutineScope()
    val resources = LocalContext.current.resources
    // The work ended, and its problem with it.
    LaunchedEffect(target == null) { if (target == null) { isStopping = false; problem = null } }
    if (target == null || live == null) return null
    return ThreadStopState(isStopping, problem) {
        isStopping = true
        problem = null
        scope.launch {
            val refused = try {
                live.stop(target)
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (_: Exception) {
                NativeStopProblem()
            }
            if (refused != null) {
                isStopping = false
                problem = refused.text(resources)
            }
        }
    }
}

private fun agentIds(run: RustWorkflowRun): List<String> = run.listedAgents.mapNotNull { it.agentId }

/** One row of agents: its workflows, which draw as cards, and the agents that are no part of them. */
internal data class WorkflowRowParts(val runs: List<RustWorkflowRun>, val agents: List<ThreadFeedSubagent>) {
    companion object {
        /** The live state of a run replaces the one its item has. */
        fun of(subagents: List<ThreadFeedSubagent>, work: ThreadLiveWork): WorkflowRowParts {
            val live = work.items.mapNotNull { item -> item.workflow?.let { item.taskId to it } }.toMap()
            val (workflows, others) = subagents.map { it to (live[it.id] ?: it.workflowRun) }.partition { it.second != null }
            val runs = workflows.mapNotNull { it.second }
            val members = runs.flatMapTo(HashSet(), ::agentIds)
            return WorkflowRowParts(runs, others.map { it.first }.filterNot { it.id in members })
        }
    }
}

/** A task the feed shows, or one agent of a workflow that has a card, needs no row of its own. */
internal fun ThreadLiveWork.unshown(shownIds: Set<String>): List<RustLiveWork> {
    val members = items.mapNotNull { it.workflow }.flatMapTo(HashSet(), ::agentIds)
    return items.filterNot { it.taskId in shownIds || it.taskId in members }
}

@Composable
internal fun rememberLiveWork(live: ThreadLiveWorkActions?): ThreadLiveWork {
    val all by (live?.store ?: LiveThreadWorkStore.shared).work.collectAsStateWithLifecycle()
    return live?.of(all) ?: ThreadLiveWork()
}

@Composable
internal fun ThreadWorkflowCardHost(run: RustWorkflowRun, live: ThreadLiveWorkActions?, controller: ThreadFeedExtrasController?) {
    var openedIndex by remember(run.taskId) { mutableStateOf<Int?>(null) }
    ThreadWorkflowCardView(run, rememberStopState(run.stopTarget, live), onOpenAgent = { agent: RustWorkflowAgent -> openedIndex = agent.index })
    openedIndex?.let { index ->
        WorkflowAgentTranscriptSheet(run, index, live, controller?.let { it::fetchTurnItem }, onSelect = { openedIndex = it }, onClose = { openedIndex = null })
    }
}

/** The agents of one feed row: a card for each workflow, then the others as before. */
@Composable
internal fun ThreadSubagentsRow(
    row: ThreadFeedRow.Subagents,
    controller: ThreadFeedExtrasController?,
    onToggle: () -> Unit,
    onOpenChild: ((String) -> Unit)?,
    onOpenWork: ((ThreadFeedSubagent) -> Unit)?,
) {
    val live = controller?.liveWork
    val parts = WorkflowRowParts.of(row.subagents, rememberLiveWork(live))
    Column {
        parts.runs.forEach { ThreadWorkflowCardHost(it, live, controller) }
        if (parts.agents.isNotEmpty()) {
            ThreadSubagentGroup(
                parts.agents, subagentStatusSummary(row.copy(subagents = parts.agents).statusCounts), row.expanded, onToggle, onOpenChild, onOpenWork,
            )
        }
    }
}

/** Running work that no row of the feed shows, such as a workflow that outlived its folded turn. */
@Composable
internal fun ThreadLiveWorkSection(rows: List<ThreadFeedRow>, controller: ThreadFeedExtrasController?) {
    val live = controller?.liveWork ?: return
    val shownIds = remember(rows) { rows.filterIsInstance<ThreadFeedRow.Subagents>().flatMapTo(HashSet()) { row -> row.subagents.map { it.id } } }
    val work = rememberLiveWork(live)
    val items = work.unshown(shownIds)
    if (items.isEmpty() && work.hiddenCount == 0) return
    Column(Modifier.padding(top = 8.dp)) {
        items.forEach { task ->
            val run = task.workflow
            if (run != null) ThreadWorkflowCardHost(run, live, controller) else ThreadLiveTaskRow(task, rememberStopState(task.stopTarget, live))
        }
        if (work.hiddenCount > 0) {
            Text(
                stringResource(R.string.wf_other_tasks, work.hiddenCount), style = ThreadWorkLogMetrics.NoteStyle, color = GoatTheme.colors.foregroundMuted,
                modifier = Modifier.padding(start = 12.dp, top = 8.dp, bottom = 8.dp),
            )
        }
    }
}

/** A subagent that runs now: what it does and a way to stop it. */
@Composable
internal fun ThreadLiveTaskRow(task: RustLiveWork, stop: ThreadStopState?) {
    val colors = GoatTheme.colors
    val mark = if (task.isPending) WorkflowMark.QUEUED else WorkflowMark.RUNNING
    val title = task.title ?: stringResource(R.string.wf_subagent)
    Row(
        Modifier.fillMaxWidth().heightIn(min = 56.dp).padding(start = 12.dp), verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        Icon(mark.icon, contentDescription = null, tint = mark.ink, modifier = Modifier.size(20.dp))
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Text(title, style = ThreadWorkLogMetrics.NoteStyle, color = colors.foreground, maxLines = 1, overflow = TextOverflow.Ellipsis)
            Text(
                listOfNotNull(stringResource(mark.label), task.progress ?: task.lastToolSummary ?: task.lastToolName).joinToString(" · "),
                style = ThreadWorkLogMetrics.NoteStyle, color = colors.foregroundMuted, maxLines = 2, overflow = TextOverflow.Ellipsis,
            )
            stop?.problem?.let { Text(it, style = ThreadWorkLogMetrics.NoteStyle, color = colors.danger) }
        }
        if (stop != null) WorkflowStopButton(title, stop)
    }
}

private val INSIDE_KOREAN_WORD = Regex("(?<=[0-9가-힣])(?=[가-힣])")
private const val WORD_JOINER = "\u2060"

/** Android may end a line between any two Korean or Chinese letters. Here it keeps the words of [name] whole, and each state on one line. */
internal fun wakeText(name: String, states: List<String>): String {
    val whole = states.map { state -> state.replace(' ', '\u00A0').toList().joinToString(WORD_JOINER) }
    return (listOf(name.replace(INSIDE_KOREAN_WORD, WORD_JOINER)) + whole).joinToString("\u00A0· ")
}

/** Says why a turn began that nobody asked for. */
@Composable
internal fun ThreadWakeDividerRow(trigger: ThreadWakeTrigger) {
    val colors = GoatTheme.colors
    val mark = WorkflowMark.of(trigger.status)
    val name = stringResource(R.string.wf_continued_after, trigger.workflowName ?: stringResource(R.string.wf_background_work))
    val states = listOfNotNull(
        stringResource(mark.label),
        if (trigger.failedAgents > 0) stringResource(R.string.wf_failed_count, trigger.failedAgents) else null,
    )
    val label = (listOf(name) + states).joinToString("\u00A0· ")
    Row(
        Modifier.fillMaxWidth().padding(vertical = 10.dp).clearAndSetSemantics { contentDescription = label },
        verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        HorizontalDivider(Modifier.weight(1f), thickness = GoatTokens.BorderWidth, color = colors.divider)
        Icon(mark.icon, contentDescription = null, tint = colors.foregroundMuted, modifier = Modifier.size(16.dp))
        Text(
            wakeText(name, states), style = ThreadWorkLogMetrics.NoteStyle, color = colors.foregroundMuted, textAlign = TextAlign.Center,
            modifier = Modifier.weight(6f, fill = false),
        )
        HorizontalDivider(Modifier.weight(1f), thickness = GoatTokens.BorderWidth, color = colors.divider)
    }
}
