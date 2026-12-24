package si.goat.mobile.features.settings.memory

import android.text.format.DateUtils
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.unit.dp
import si.goat.mobile.R
import si.goat.mobile.designsystem.theme.GoatLayout
import si.goat.mobile.designsystem.theme.GoatRadius
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.settings.scheduledtasks.taskInstantMs

@Composable
private fun MemoryFactsCard(title: String, footer: String? = null, content: @Composable () -> Unit) {
    val colors = GoatTheme.colors
    Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
        Text(title, Modifier.padding(horizontal = 4.dp), style = MaterialTheme.typography.labelLarge, color = colors.foregroundMuted)
        Surface(
            shape = RoundedCornerShape(GoatRadius.InsetSection),
            color = colors.card,
            border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        ) { Column(Modifier.fillMaxWidth()) { content() } }
        footer?.let { Text(it, Modifier.padding(horizontal = 4.dp), style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted) }
    }
}

@Composable
private fun MemoryFactRow(first: Boolean, label: String, value: String, note: String? = null, noteIsError: Boolean = false) {
    val colors = GoatTheme.colors
    if (!first) HorizontalDivider(thickness = GoatLayout.HairlineWidth, color = colors.divider)
    Column(Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 10.dp), verticalArrangement = Arrangement.spacedBy(2.dp)) {
        Text(label, style = MaterialTheme.typography.bodyMedium, color = colors.foreground)
        if (value.isNotEmpty()) Text(value, style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
        note?.let { Text(it, style = MaterialTheme.typography.bodySmall, color = if (noteIsError) colors.danger else colors.foregroundMuted) }
    }
}

@Composable
internal fun memoryDateLabel(raw: String?): String =
    taskInstantMs(raw)?.let { DateUtils.getRelativeTimeSpanString(it, System.currentTimeMillis(), DateUtils.MINUTE_IN_MILLIS).toString() }
        ?: raw?.takeIf { it.isNotBlank() } ?: stringResource(R.string.b22_memory_never)

/** What a search returned, when the matches alone do not say it. */
@Composable
internal fun MemorySearchOutcome(hits: List<SettingsMemoryV2SearchHit>) {
    val colors = GoatTheme.colors
    Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
        if (hits.isEmpty()) Text(stringResource(R.string.b22_memory_search_none), style = MaterialTheme.typography.bodyMedium, color = colors.foreground)
        if ((hits as? SettingsMemoryV2SearchResults)?.incomplete == true) {
            Text(stringResource(R.string.b22_memory_search_incomplete), style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
        }
    }
}

@Composable
internal fun MemoryPromptAndSources(facts: SettingsMemoryFacts) {
    Column(verticalArrangement = Arrangement.spacedBy(16.dp)) {
        facts.promptSlots?.takeIf { it.isNotEmpty() }?.let { slots ->
            MemoryFactsCard(stringResource(R.string.b22_memory_prompt_title), stringResource(R.string.b22_memory_prompt_footer)) {
                slots.forEachIndexed { index, slot ->
                    MemoryFactRow(
                        first = index == 0,
                        label = listOfNotNull(slot.slot, slot.path?.takeIf { it != slot.slot }).joinToString(" · "),
                        value = if (slot.included) {
                            stringResource(R.string.b22_memory_prompt_chars, "%,d".format(slot.charsUsed), "%,d".format(slot.charsBudget))
                        } else {
                            slotReason(slot.reason)
                        },
                        note = if (slot.truncatedChars > 0) {
                            stringResource(R.string.b22_memory_prompt_omits, "%,d".format(slot.truncatedChars))
                        } else {
                            null
                        },
                    )
                }
            }
        }
        MemoryFactsCard(stringResource(R.string.b22_memory_sources_title), stringResource(R.string.b22_memory_sources_footer)) {
            val sources = facts.sources
            when {
                sources == null -> MemoryFactRow(true, stringResource(R.string.b22_memory_sources_failed), "")
                sources.isEmpty() -> MemoryFactRow(true, stringResource(R.string.b22_memory_sources_none), "")
                else -> sources.forEachIndexed { index, source ->
                    MemoryFactRow(
                        first = index == 0,
                        label = source.label,
                        value = stringResource(
                            R.string.b22_memory_source_row, sourceState(source.state), source.fileCount.toString(), memoryDateLabel(source.lastIndexedAt),
                        ),
                        note = source.error,
                        noteIsError = true,
                    )
                }
            }
        }
    }
}

@Composable
private fun slotReason(reason: String?): String = when (reason) {
    null, "missing" -> stringResource(R.string.b22_memory_slot_missing)
    "empty" -> stringResource(R.string.b22_memory_slot_empty)
    "unverified" -> stringResource(R.string.b22_memory_slot_unverified)
    "read_error" -> stringResource(R.string.b22_memory_slot_read_error)
    "excluded_shared_memory" -> stringResource(R.string.b22_memory_slot_excluded)
    else -> reason
}

@Composable
private fun sourceState(state: String): String = when (state) {
    "ready" -> stringResource(R.string.b22_memory_source_ready)
    "indexing" -> stringResource(R.string.b22_memory_source_indexing)
    "error" -> stringResource(R.string.b22_memory_source_error)
    "missing" -> stringResource(R.string.b22_memory_source_missing)
    else -> state
}

/** Dreaming and sync are read only here: the host takes "Dream now" and "Sync now" from the desktop only. */
@Composable
internal fun MemoryDreamAndSync(status: SettingsMemoryStatus) {
    Column(verticalArrangement = Arrangement.spacedBy(16.dp)) {
        MemoryFactsCard(stringResource(R.string.b22_memory_dream_title)) {
            MemoryFactRow(true, stringResource(R.string.b22_memory_dream_leader), status.dreamLeader ?: stringResource(R.string.b22_memory_dream_unassigned))
            MemoryFactRow(false, stringResource(R.string.b22_memory_dream_last), memoryDateLabel(status.dreamLastRunAt))
            MemoryFactRow(false, stringResource(R.string.b22_memory_dream_pending), status.dreamPendingSessions.toString())
            status.dreamStage?.let { MemoryFactRow(false, stringResource(R.string.b22_memory_dream_stage), dreamStage(it)) }
        }
        MemoryFactsCard(stringResource(R.string.b22_memory_sync_title)) {
            MemoryFactRow(
                true, stringResource(R.string.b22_memory_sync_enabled),
                stringResource(if (status.syncEnabled) R.string.b22_memory_on else R.string.b22_memory_off),
            )
            MemoryFactRow(false, stringResource(R.string.b22_memory_sync_removals), status.pendingRemovals.toString())
            if (status.peers.isEmpty()) MemoryFactRow(false, stringResource(R.string.b22_memory_sync_none), "")
            status.peers.forEach { peer ->
                val state = stringResource(if (peer.connected) R.string.b22_memory_peer_connected else R.string.b22_memory_peer_offline)
                MemoryFactRow(false, peer.name, "$state · ${memoryDateLabel(peer.lastSyncedAt)}")
            }
        }
    }
}

@Composable
private fun dreamStage(stage: String): String = when (stage) {
    "collect" -> stringResource(R.string.b22_memory_stage_collect)
    "consolidate" -> stringResource(R.string.b22_memory_stage_consolidate)
    "gate" -> stringResource(R.string.b22_memory_stage_gate)
    "commit" -> stringResource(R.string.b22_memory_stage_commit)
    else -> stage
}

/** The facts each file gained or lost in a run, and the diff itself on request. */
@Composable
internal fun MemoryHistoryRunFiles(run: SettingsMemoryV2HistoryRun) {
    val colors = GoatTheme.colors
    var expanded by rememberSaveable(run.runId) { mutableStateOf(false) }
    Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
        if (run.revertedBy != null) {
            Text(stringResource(R.string.b22_memory_reverted), style = MaterialTheme.typography.labelMedium, color = colors.foregroundMuted)
        }
        run.files.forEach { file ->
            Text(file.path, style = MaterialTheme.typography.bodySmall, color = colors.foreground)
            Text(
                stringResource(
                    R.string.b22_memory_diff_facts, file.factsAdded.toString(), file.factsMovedToHistory.toString(), file.factsRemoved.toString(),
                ),
                style = MaterialTheme.typography.bodySmall,
                color = colors.foregroundMuted,
            )
            if (expanded && file.unifiedDiff.isNotBlank()) MemoryDiff(file.unifiedDiff)
        }
        if (run.files.any { it.unifiedDiff.isNotBlank() }) {
            TextButton(onClick = { expanded = !expanded }, modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget)) {
                Text(
                    stringResource(if (expanded) R.string.b22_memory_diff_hide else R.string.b22_memory_diff_show),
                    color = colors.foreground,
                )
            }
        }
    }
}

@Composable
private fun MemoryDiff(diff: String) {
    val colors = GoatTheme.colors
    Column(Modifier.fillMaxWidth().background(colors.secondarySurface).horizontalScroll(rememberScrollState()).padding(8.dp)) {
        diff.lineSequence().filterNot { it.startsWith("--- ") || it.startsWith("+++ ") }.take(MAX_DIFF_LINES).forEach { line ->
            Text(
                line,
                style = MaterialTheme.typography.bodySmall,
                fontFamily = FontFamily.Monospace,
                softWrap = false,
                color = if (line.startsWith("+") || line.startsWith("-")) colors.foreground else colors.foregroundMuted,
            )
        }
    }
}

/** Earlier versions of the open file, and the one way to remove it for good. */
@Composable
internal fun MemoryFileHistoryAndForget(draft: SettingsMemoryV2FileDraft, onForget: () -> Unit) {
    val colors = GoatTheme.colors
    Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
        if (draft.history.isNotEmpty()) {
            Text(stringResource(R.string.b22_memory_history_entries), style = MaterialTheme.typography.labelLarge, color = colors.foregroundMuted)
            draft.history.take(MAX_HISTORY_ENTRIES).forEach { entry ->
                Text(
                    listOf(memoryDateLabel(entry.at), entry.actor).filter { it.isNotBlank() }.joinToString(" · "),
                    style = MaterialTheme.typography.labelMedium,
                    color = colors.foregroundMuted,
                )
                Text(entry.content.trim(), style = MaterialTheme.typography.bodySmall, color = colors.foreground, maxLines = 6)
            }
        }
        TextButton(onClick = onForget, modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget)) {
            Text(stringResource(R.string.b22_memory_forget_action), color = colors.danger)
        }
    }
}

private const val MAX_DIFF_LINES = 400
private const val MAX_HISTORY_ENTRIES = 10
