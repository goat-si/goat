package si.goat.mobile.features.library.memory

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.unit.dp
import org.json.JSONObject
import si.goat.mobile.features.bots.chat.GoatBotPendingDraftBridge
import si.goat.mobile.features.library.BotNote
import si.goat.mobile.features.library.GoatMemoryClient
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.designsystem.l10n.appCopy

enum class BotNoteHeldBackReason { ALIKE, TRUNCATED }

private val whitespaceCollapseRegex = Regex("\\s+")

private fun collapseNoteWords(text: String): String =
    text.replace(whitespaceCollapseRegex, " ").trim()

/** 1:1 port of RN `goatBotNotesHeldBack` (`packages/goat2-client/runtime/goatBot/botNotes.ts:43-57`). */
fun computeBotNotesHeldBack(
    notes: List<BotNote>,
    truncated: Boolean,
): Map<Int, BotNoteHeldBackReason> {
    val current = notes.filter { it.replacedBy == null }
    val counts = HashMap<String, Int>(current.size)
    for (note in current) {
        val words = collapseNoteWords(note.text)
        counts[words] = (counts[words] ?: 0) + 1
    }
    val held = HashMap<Int, BotNoteHeldBackReason>()
    for (note in current) {
        when {
            (counts[collapseNoteWords(note.text)] ?: 0) > 1 -> held[note.index] = BotNoteHeldBackReason.ALIKE
            truncated -> held[note.index] = BotNoteHeldBackReason.TRUNCATED
        }
    }
    return held
}

/** 1:1 port of RN `goatBotForgetNoteMessage` (`packages/contracts/src/channelBotNotes.ts:60-61`). */
fun formatBotMemoryForgetDraft(note: BotNote): String =
    "Please forget this note: ${JSONObject.quote(note.text)}"

/** 1:1 port of RN `changeNoteDraft` / `goatBotChangeNoteMessage` (`channelBotNotes.ts:63-73`). */
fun formatBotMemoryChangeDraft(note: BotNote, newText: String): String? {
    val wording = newText.trim()
    if (wording.isEmpty() || wording == note.text.trim()) return null
    return "Please change this note: ${JSONObject.quote(note.text)} to: ${JSONObject.quote(wording)}"
}

internal fun botNoteHeldBackCopy(
    reason: BotNoteHeldBackReason,
    noteText: String,
    botName: String = "GOAT Bot",
): String = when (reason) {
    BotNoteHeldBackReason.ALIKE ->
        "More than one note reads “$noteText”, so $botName can't tell which one you mean."
    BotNoteHeldBackReason.TRUNCATED ->
        "This list shows only the newest part of memory.md, so another note may also read “$noteText” and $botName can't tell which one you mean."
}

/** RN features/library/HostMemoryBrowser.tsx:468-501. */
@Composable
internal fun MemoryReadContent(view: MemoryReadView) {
    SelectionContainer {
        Column {
            if (view.lines.isEmpty()) Text(libraryText("This memory file is empty.")) else view.lines.forEach { line ->
                Text(line.text, style = if (line.kind == "heading") MaterialTheme.typography.titleSmall else MaterialTheme.typography.bodyMedium)
                line.meta?.let { meta ->
                    Row(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                        listOfNotNull(
                            meta.observed?.let { it to libraryFormat("Observed {date}", "date" to it) },
                            meta.superseded?.let {
                                val label = libraryFormat("Replaced {date}", "date" to it)
                                label to label
                            },
                            meta.source?.let { it to libraryFormat("Source: {source}", "source" to it) },
                        ).forEach { (text, label) ->
                            Text(text, modifier = Modifier.semantics { contentDescription = label }, style = MaterialTheme.typography.labelSmall)
                        }
                    }
                }
            }
        }
    }
}

/** RN features/goat-bot/MobileBotMemory.tsx:55-175, 204-212, 313-440 (`W5-P1-7`). */
@Composable
internal fun BotMemoryFooter(
    client: GoatMemoryClient?,
    environmentId: String,
    connected: Boolean,
    onDraftToBot: ((String) -> Unit)? = null,
) {
    val tr = appCopy()
    val scope = rememberCoroutineScope()
    val navigator = LocalGoatNavigator.current
    val clipboard = LocalClipboardManager.current
    val controller = remember(client, environmentId) { BotMemoryController(client, environmentId, scope) }
    val notes = controller.notes
    val failure = controller.failure
    var feedback by remember(environmentId) { mutableStateOf<String?>(null) }

    val sendDraft: (String) -> Unit = { draft ->
        if (onDraftToBot != null) {
            onDraftToBot(draft)
        } else if (navigator.canOpen(GoatRouteName.GoatBot)) {
            GoatBotPendingDraftBridge.stage(environmentId, draft)
            navigator.navigate(GoatRoute.GoatBot(botId = null, rosterEnvironmentId = environmentId))
        } else {
            clipboard.setText(AnnotatedString(draft))
            feedback = tr("Copied request for GOAT Bot.")
        }
    }

    LaunchedEffect(controller, connected) { if (connected) controller.load() }
    DisposableEffect(controller, connected) { onDispose { controller.cancel() } }

    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Text(tr("GOAT Bot uses notes from its next conversation session. Notes are shared with Slack and iMessage."), style = MaterialTheme.typography.bodyMedium)
        feedback?.let { msg ->
            Text(msg, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.primary)
        }
        when {
            !connected -> Text(libraryFormat("Notes are unavailable while {botName} is offline.", "botName" to "GOAT Bot"))
            failure != null -> {
                Text(libraryText(failure.message))
                if (failure.retry) TextButton(onClick = controller::load) { Text(libraryText("Try again")) }
            }
            notes == null -> Text(libraryText("Loading notes…"))
            else -> {
                val result = notes
                val current = result.notes.filter { it.replacedBy == null }
                val replaced = result.notes.filter { it.replacedBy != null }
                val heldBackByIndex = remember(result) { computeBotNotesHeldBack(result.notes, result.truncated) }
                var showReplaced by remember(environmentId) { mutableStateOf(false) }
                if (result.truncated) {
                    Text(tr("memory.md is larger than 64 KB, so this list shows only complete notes from its newest 64 KB. The rest of the file is unchanged."))
                }
                if (result.notes.isEmpty()) {
                    if (result.truncated) Text(libraryText("No complete note fits in the newest 64 KB of memory.md."))
                    else {
                        Text(libraryText("No notes yet"), style = MaterialTheme.typography.titleMedium)
                        Text(tr("Ask GOAT Bot to remember a standing rule."))
                    }
                } else if (current.isEmpty()) {
                    Text(libraryText("No current notes."))
                }
                current.forEach { note ->
                    BotMemoryNoteRow(
                        note = note,
                        heldBack = heldBackByIndex[note.index],
                        onDraft = sendDraft,
                        onCopy = { copied ->
                            clipboard.setText(AnnotatedString(copied))
                            feedback = tr("Copied note text.")
                        },
                    )
                }
                if (replaced.isNotEmpty()) {
                    TextButton(onClick = { showReplaced = !showReplaced }) {
                        Text(
                            if (showReplaced) libraryText("Hide replaced notes")
                            else libraryFormat("Show replaced notes ({count})", "count" to replaced.size.toString()),
                        )
                    }
                }
                if (showReplaced) {
                    replaced.forEach { note ->
                        Column {
                            Text(note.date ?: tr("Undated"))
                            note.sourceLabel?.let { Text(it) }
                            Text(note.text)
                            val replacement = result.notes.firstOrNull { it.index == note.replacedBy }
                            Text(
                                if (replacement == null) libraryText("Replaced by a later note")
                                else libraryFormat("Replaced by: “{text}”", "text" to replacement.text),
                            )
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun BotMemoryNoteRow(
    note: BotNote,
    heldBack: BotNoteHeldBackReason?,
    onDraft: (String) -> Unit,
    onCopy: (String) -> Unit,
) {
    val tr = appCopy()
    var editingWording by remember(note.index, note.text) { mutableStateOf<String?>(null) }
    var forgettingHeldBack by remember(note.index, note.text) { mutableStateOf(false) }
    Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
        Text(note.date ?: tr("Undated"), style = MaterialTheme.typography.bodySmall)
        note.sourceLabel?.let { Text(it) }
        Text(note.text)
        note.replaces?.let { Text(libraryFormat("Replaces: “{text}”", "text" to it)) }
        when {
            editingWording == null && forgettingHeldBack && heldBack != null -> {
                Text(botNoteHeldBackCopy(heldBack, note.text), style = MaterialTheme.typography.bodySmall)
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    TextButton(onClick = { onCopy(note.text) }) { Text(libraryText("Copy")) }
                    TextButton(onClick = { forgettingHeldBack = false }) { Text(libraryText("Discard")) }
                }
            }
            editingWording == null -> {
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    TextButton(onClick = { editingWording = note.text }) {
                        Text(libraryText("Ask to change"))
                    }
                    TextButton(
                        onClick = {
                            if (heldBack != null) {
                                forgettingHeldBack = true
                            } else {
                                onDraft(formatBotMemoryForgetDraft(note))
                            }
                        },
                    ) {
                        Text(libraryText("Ask to forget"))
                    }
                }
            }
            else -> {
                val wording = editingWording.orEmpty()
                val draft = formatBotMemoryChangeDraft(note, wording)
                OutlinedTextField(
                    value = wording,
                    onValueChange = { editingWording = it },
                    modifier = Modifier
                        .fillMaxWidth()
                        .semantics { contentDescription = tr("New wording") },
                    minLines = 1,
                    maxLines = 4,
                )
                if (heldBack != null) {
                    Text(botNoteHeldBackCopy(heldBack, note.text), style = MaterialTheme.typography.bodySmall)
                    Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        TextButton(onClick = { onCopy(wording) }) { Text(libraryText("Copy")) }
                        TextButton(onClick = { editingWording = null }) { Text(libraryText("Discard")) }
                    }
                } else {
                    Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        TextButton(
                            enabled = draft != null,
                            onClick = {
                                if (draft != null) {
                                    onDraft(draft)
                                    editingWording = null
                                }
                            },
                        ) {
                            Text(libraryText("Fill message"))
                        }
                        TextButton(onClick = { editingWording = null }) {
                            Text(libraryText("Cancel"))
                        }
                    }
                }
            }
        }
    }
}
