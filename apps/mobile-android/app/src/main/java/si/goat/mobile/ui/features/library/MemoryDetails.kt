package si.goat.mobile.ui.features.library

import androidx.compose.foundation.layout.*
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import si.goat.mobile.core.GoatMemoryClient

/** RN features/library/HostMemoryBrowser.tsx:468-501. */
@Composable
internal fun MemoryReadContent(view: MemoryReadView) {
    SelectionContainer {
        Column {
            if (view.lines.isEmpty()) Text("This memory file is empty.") else view.lines.forEach { line ->
                Text(line.text, style = if (line.kind == "heading") MaterialTheme.typography.titleSmall else MaterialTheme.typography.bodyMedium)
                line.meta?.let { meta ->
                    Row(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                        listOfNotNull(meta.observed?.let { it to "Observed $it" }, meta.superseded?.let { "Replaced $it" to "Replaced $it" }, meta.source?.let { it to "Source: $it" }).forEach { (text, label) -> Text(text, modifier = Modifier.semantics { contentDescription = label }, style = MaterialTheme.typography.labelSmall) }
                    }
                }
            }
        }
    }
}

/** RN features/goat-bot/MobileBotMemory.tsx:55-175, 204-212, 313-388. */
@Composable
internal fun BotMemoryFooter(client: GoatMemoryClient?, environmentId: String, connected: Boolean) {
    val scope = rememberCoroutineScope()
    val controller = remember(client, environmentId) { BotMemoryController(client, environmentId, scope) }
    val notes = controller.notes
    val failure = controller.failure
    LaunchedEffect(controller, connected) { if (connected) controller.load() }
    DisposableEffect(controller, connected) { onDispose { controller.cancel() } }
    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Text("GOAT Bot uses notes from its next conversation session. Notes are shared with Slack and iMessage.", style = MaterialTheme.typography.bodyMedium)
        when {
            !connected -> Text("Notes are unavailable while GOAT Bot is offline.")
            failure != null -> { Text(failure.message); if (failure.retry) TextButton(onClick = controller::load) { Text("Try again") } }
            notes == null -> Text("Loading notes…")
            else -> {
                val result = notes
                val current = result.notes.filter { it.replacedBy == null }
                val replaced = result.notes.filter { it.replacedBy != null }
                var showReplaced by remember(environmentId) { mutableStateOf(false) }
                if (result.truncated) Text("memory.md is larger than 64 KB, so this list shows only complete notes from its newest 64 KB. The rest of the file is unchanged.")
                if (result.notes.isEmpty()) {
                    if (result.truncated) Text("No complete note fits in the newest 64 KB of memory.md.")
                    else { Text("No notes yet", style = MaterialTheme.typography.titleMedium); Text("Ask GOAT Bot to remember a standing rule.") }
                } else if (current.isEmpty()) Text("No current notes.")
                current.forEach { note ->
                    Column { Text(note.date ?: "Undated", style = MaterialTheme.typography.bodySmall); note.sourceLabel?.let { Text(it) }; Text(note.text); note.replaces?.let { Text("Replaces: “$it”") }; Row { TextButton(onClick = {}, enabled = false) { Text("Ask to change") }; TextButton(onClick = {}, enabled = false) { Text("Ask to forget") } } }
                }
                if (replaced.isNotEmpty()) TextButton(onClick = { showReplaced = !showReplaced }) { Text(if (showReplaced) "Hide replaced notes" else "Show replaced notes (${replaced.size})") }
                if (showReplaced) replaced.forEach { note ->
                    Column { Text(note.date ?: "Undated"); note.sourceLabel?.let { Text(it) }; Text(note.text); val replacement = result.notes.firstOrNull { it.index == note.replacedBy }; Text(if (replacement == null) "Replaced by a later note" else "Replaced by: “${replacement.text}”") }
                }
            }
        }
    }
}
