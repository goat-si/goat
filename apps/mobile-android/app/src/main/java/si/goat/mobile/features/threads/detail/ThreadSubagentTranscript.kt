package si.goat.mobile.features.threads.detail

import si.goat.mobile.features.richcontent.rememberMessageLinkHandler
import si.goat.mobile.designsystem.components.GoatSelectionContainer
import si.goat.mobile.designsystem.components.rememberBoundedClipboard
import si.goat.mobile.features.threads.agents.SubagentStatus
import si.goat.mobile.features.threads.agents.SubagentEntry
import si.goat.mobile.features.threads.ThreadFeedSubagentStatus
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import java.util.Locale
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.delay
import org.json.JSONObject
import si.goat.mobile.R
import si.goat.mobile.core.rpc.FeedRowFactsStore
import si.goat.mobile.core.rpc.FeedSubagentFacts
import si.goat.mobile.core.rpc.GoatToolNames
import si.goat.mobile.designsystem.components.GoatModalSheet
import si.goat.mobile.designsystem.components.GoatPillButton
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.features.threads.ThreadFeedSubagent

internal sealed interface SubagentStep {
    data class Instruction(val text: String) : SubagentStep
    data class Reply(val text: String, val failed: Boolean) : SubagentStep
    /** [name] is null when the provider recorded an output without saying which tool made it. */
    data class Tool(val name: String?, val output: String?, val failed: Boolean) : SubagentStep
}

/** What a provider's own subagent did. It has no thread, so its steps come with its turn item. */
internal data class SubagentTranscript(val prompt: String, val steps: List<SubagentStep>, val result: String, val isTruncated: Boolean) {
    companion object {
        /** Web `agents/AgentTranscript.tsx` nativeLines, from a `get_turn_item` answer. */
        fun of(answer: JSONObject): SubagentTranscript {
            val value = answer.optJSONObject("value") ?: answer
            val item = value.optJSONObject("turnItem") ?: value.optJSONObject("item") ?: value
            val prompt = item.text("prompt")
            val result = item.text("result")
            val activity = value.optJSONObject("subagentActivity")
            val wire = activity?.optJSONArray("steps")
            val steps = mutableListOf<SubagentStep>()
            // A model step names its tools. Their outputs follow in the same order.
            val waiting = mutableListOf<Int>()
            for (index in 0 until (wire?.length() ?: 0)) {
                val step = wire?.optJSONObject(index) ?: continue
                val text = step.text("text")
                val failed = step.optBoolean("error", false)
                val tools = step.optJSONArray("tools").let { names -> (0 until (names?.length() ?: 0)).map { names!!.optString(it).trim() }.filter(String::isNotEmpty) }
                when (step.text("kind").lowercase(Locale.ROOT)) {
                    "input" -> {
                        waiting.clear()
                        if (text.isNotEmpty() && !(steps.isEmpty() && text == prompt)) steps += SubagentStep.Instruction(text)
                    }
                    "tool_output" -> {
                        val at = if (tools.size == 1) waiting.indexOfFirst { (steps[it] as? SubagentStep.Tool)?.name == toolName(tools[0]) }.takeIf { it >= 0 }
                        else waiting.indices.firstOrNull()
                        val output = text.ifEmpty { null }
                        if (at == null) steps += SubagentStep.Tool(tools.takeIf { it.isNotEmpty() }?.joinToString(", ", transform = ::toolName), output, failed)
                        else {
                            val place = waiting.removeAt(at)
                            val call = steps[place] as SubagentStep.Tool
                            steps[place] = call.copy(output = output, failed = call.failed || failed)
                        }
                    }
                    else -> {
                        waiting.clear()
                        val repeatsResult = index == wire.length() - 1 && text == result
                        if (text.isNotEmpty() && !repeatsResult) steps += SubagentStep.Reply(text, failed)
                        for (tool in tools) {
                            steps += SubagentStep.Tool(toolName(tool), null, failed)
                            waiting += steps.lastIndex
                        }
                    }
                }
            }
            return SubagentTranscript(prompt, steps, result, activity?.optBoolean("truncated", false) == true)
        }

        /** What the row already knows, for a computer that keeps no steps. */
        fun of(facts: FeedSubagentFacts) = SubagentTranscript(facts.prompt, emptyList(), facts.result, isTruncated = false)

        private fun toolName(raw: String): String = GoatToolNames.displayName(raw)
            ?: if ('_' !in raw && raw != raw.lowercase(Locale.ROOT)) raw
            else raw.split('_', '-').filter(String::isNotEmpty).joinToString(" ").replaceFirstChar { it.uppercase() }

        private fun JSONObject.text(key: String): String = if (isNull(key)) "" else optString(key, "").trim()
    }
}

/** A subagent's work can open when its provider ran it and it has no thread of its own. */
internal fun ThreadFeedSubagent.hasOwnTranscript(): Boolean = childThreadId.isNullOrBlank() && FeedRowFactsStore.subagent(id) != null

/** This Agents sheet entry as the transcript reads it, or null when it has a thread of its own or nothing recorded. */
internal fun SubagentEntry.asTranscriptAgent(): ThreadFeedSubagent? {
    if (!isProviderNative || !childThreadId.isNullOrBlank()) return null
    val state = when (status) {
        SubagentStatus.PENDING -> ThreadFeedSubagentStatus.PENDING
        SubagentStatus.RUNNING -> ThreadFeedSubagentStatus.RUNNING
        SubagentStatus.WAITING -> ThreadFeedSubagentStatus.WAITING
        SubagentStatus.COMPLETED -> ThreadFeedSubagentStatus.COMPLETED
        SubagentStatus.FAILED -> ThreadFeedSubagentStatus.FAILED
        SubagentStatus.IDLE -> ThreadFeedSubagentStatus.IDLE
        SubagentStatus.CANCELLED, SubagentStatus.INTERRUPTED -> ThreadFeedSubagentStatus.STOPPED
    }
    return ThreadFeedSubagent(
        id = id, title = label, status = state, statusLabel = "", providerId = providerName, modelLabel = modelLabel, detail = detail,
        startedAt = startedAtMs, completedAt = completedAtMs, isProviderNative = true,
    ).takeIf { it.hasOwnTranscript() }
}

internal const val TRANSCRIPT_REFRESH_MS = 3_000L

private sealed interface TranscriptLoad {
    data object Loading : TranscriptLoad
    data class Ready(val transcript: SubagentTranscript) : TranscriptLoad
    data class Failed(val message: String) : TranscriptLoad
}

/** The recorded work of one provider subagent: its task, each step and the result. Nothing in it can be changed. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun ThreadSubagentTranscriptSheet(
    agent: ThreadFeedSubagent,
    fetch: ((itemId: String, runId: String?, onFailed: (String) -> Unit, onLoaded: (JSONObject) -> Unit) -> Unit)?,
    onClose: () -> Unit,
    refreshMs: Long = TRANSCRIPT_REFRESH_MS,
) {
    val facts = remember(agent.id) { FeedRowFactsStore.subagent(agent.id) } ?: return
    var load by remember(agent.id) { mutableStateOf<TranscriptLoad>(TranscriptLoad.Loading) }
    var attempt by remember(agent.id) { mutableIntStateOf(0) }
    // Its status changes when the agent goes on or ends, and then there is more to read. While it works, more comes all the time.
    LaunchedEffect(facts.itemId, attempt, agent.status) {
        if (fetch == null) load = TranscriptLoad.Ready(SubagentTranscript.of(facts))
        else do {
            val answered = CompletableDeferred<Unit>()
            fetch(
                facts.itemId, facts.runId,
                { message -> if (load !is TranscriptLoad.Ready) load = TranscriptLoad.Failed(message); answered.complete(Unit) },
                { answer -> load = TranscriptLoad.Ready(SubagentTranscript.of(answer)); answered.complete(Unit) },
            )
            answered.await()
            delay(refreshMs)
        } while (agent.status.isActive)
    }
    GoatModalSheet(onDismissRequest = onClose, title = agent.title, onClose = onClose) {
        SubagentTranscriptBody(
            transcript = (load as? TranscriptLoad.Ready)?.transcript ?: SubagentTranscript.of(facts),
            note = when (val state = load) {
                TranscriptLoad.Loading -> stringResource(R.string.b24f_subagent_loading)
                is TranscriptLoad.Failed -> state.message
                is TranscriptLoad.Ready -> if (state.transcript.steps.isEmpty()) stringResource(R.string.b24f_subagent_no_steps) else null
            },
            onRetry = if (load is TranscriptLoad.Failed) ({ load = TranscriptLoad.Loading; attempt += 1 }) else null,
        )
    }
}

@Composable
internal fun SubagentTranscriptBody(transcript: SubagentTranscript, note: String?, onRetry: (() -> Unit)?) {
    val colors = GoatTheme.colors
    GoatSelectionContainer {
        LazyColumn(
            modifier = Modifier.fillMaxWidth().testTag("subagent_transcript").heightIn(max = 640.dp).padding(horizontal = 20.dp),
            verticalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            if (transcript.prompt.isNotEmpty()) {
                item("task") { TranscriptSection(R.string.b24f_subagent_task) { Prose(transcript.prompt, muted = true) } }
            }
            item("work") {
                Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    TranscriptHeading(R.string.b24f_subagent_work)
                    if (transcript.isTruncated) Text(stringResource(R.string.b24f_subagent_truncated), style = ThreadWorkLogMetrics.NoteStyle, color = colors.foregroundTertiary)
                    if (note != null) Text(note, style = ThreadWorkLogMetrics.LabelStyle, color = colors.foregroundMuted)
                    if (onRetry != null) GoatPillButton(text = stringResource(R.string.b24f_retry), onClick = onRetry)
                }
            }
            itemsIndexed(transcript.steps, key = { index, _ -> "step:$index" }) { _, step ->
                when (step) {
                    is SubagentStep.Instruction -> Prose(step.text, muted = true)
                    is SubagentStep.Reply -> if (step.failed) Text(step.text, style = ThreadWorkLogMetrics.LabelStyle, color = colors.danger) else Prose(step.text)
                    is SubagentStep.Tool -> TranscriptTool(step)
                }
            }
            if (transcript.result.isNotEmpty()) {
                item("result") { TranscriptSection(R.string.b24f_subagent_result) { Prose(transcript.result) } }
            }
            item("end") { Text("", Modifier.padding(bottom = 12.dp)) }
        }
    }
}

@Composable
private fun TranscriptSection(title: Int, content: @Composable () -> Unit) = Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
    TranscriptHeading(title)
    content()
}

@Composable
private fun TranscriptHeading(title: Int) = Text(
    stringResource(title), style = ThreadWorkLogMetrics.NoteStyle.copy(fontWeight = FontWeight.Medium), color = GoatTheme.colors.foregroundTertiary,
    modifier = Modifier.semantics { heading() },
)

@Composable
private fun Prose(text: String, muted: Boolean = false) {
    val clipboard = rememberBoundedClipboard()
    MarkdownMessageBody(markdown = text, onCopyCode = { clipboard.copy(it) }, onOpenThreadLink = rememberThreadLinkOpener(), inCardContainer = true, mutedProse = muted)
}

/** One tool step. A long output opens with a tap, as in the feed. */
@Composable
private fun TranscriptTool(step: SubagentStep.Tool) {
    val colors = GoatTheme.colors
    var isOpen by remember(step) { mutableStateOf(false) }
    val label = step.name ?: stringResource(if (step.failed) R.string.b24f_tool_failed else R.string.b24f_tool_output)
    Column(Modifier.fillMaxWidth()) {
        Row(
            Modifier.fillMaxWidth().heightIn(min = ThreadWorkLogMetrics.ExpandableRowMinHeight)
                .workLogPressable(onTap = step.output?.let { { isOpen = !isOpen } }, onLongPress = null),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Box(Modifier.weight(1f)) {
                ThreadWorkLabelLine(
                    glyph = ThreadWorkGlyph.COMMAND, glyphColor = if (step.failed) colors.danger.copy(alpha = 0.4f) else colors.foregroundTertiary,
                    label = label, labelColor = colors.foregroundMuted, live = false,
                )
            }
            if (step.failed && step.name != null) {
                Text(stringResource(R.string.b24f_call_failed), style = ThreadWorkLogMetrics.NoteStyle, color = colors.danger)
            }
            if (step.output != null) ThreadDisclosureChevron(isOpen, pointsRight = false, size = 11.dp, color = colors.foregroundTertiary)
        }
        if (isOpen) ThreadWorkRowDetails(callText = null, detail = step.output, answer = null)
    }
}

/** Opens a thread named in text that has no feed around it, such as a subagent's recorded work. */
@Composable
internal fun rememberThreadLinkOpener(): (String) -> Unit {
    val links = rememberMessageLinkHandler()
    return remember(links) { { threadId -> links.openUri("goat-thread://v1/$threadId") } }
}
