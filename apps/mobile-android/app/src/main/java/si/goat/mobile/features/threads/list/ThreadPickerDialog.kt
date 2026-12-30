package si.goat.mobile.features.threads.list

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.designsystem.l10n.appCopy

internal data class ThreadPickerOption(val id: String, val title: String, val subtitle: String = "")

internal fun filterThreadPickerOptions(options: List<ThreadPickerOption>, query: String): List<ThreadPickerOption> {
    val term = query.trim()
    if (term.isEmpty()) return options
    return options.filter {
        it.title.contains(term, ignoreCase = true) || rawThreadIdOf(it.id).contains(term, ignoreCase = true)
    }
}

/** Searchable list for picking one thread. Used to choose a parent and to add or remove group members. */
@Composable
internal fun ThreadPickerDialog(
    title: String,
    detail: String,
    options: List<ThreadPickerOption>,
    emptyText: String,
    onDismiss: () -> Unit,
    onPick: (id: String) -> Unit,
) {
    val tr = appCopy()
    val colors = GoatTheme.colors
    val ko = rememberGroupsKorean()
    var query by remember { mutableStateOf("") }
    val matches = remember(options, query) { filterThreadPickerOptions(options, query).distinctBy { it.id } }
    AlertDialog(
        onDismissRequest = onDismiss,
        containerColor = colors.card,
        tonalElevation = 0.dp,
        titleContentColor = colors.foreground,
        textContentColor = colors.foreground,
        title = { Text(title, style = MaterialTheme.typography.titleMedium) },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Text(
                    text = detail,
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.foregroundMuted,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
                if (options.isNotEmpty()) {
                    OutlinedTextField(
                        value = query,
                        onValueChange = { query = it },
                        label = { Text(if (ko) "스레드 검색" else tr("Search threads")) },
                        singleLine = true,
                        modifier = Modifier.fillMaxWidth(),
                    )
                }
                if (matches.isEmpty()) {
                    Text(
                        text = if (options.isEmpty()) emptyText else if (ko) "검색 결과가 없습니다." else tr("No results"),
                        style = MaterialTheme.typography.bodyMedium,
                        color = colors.foregroundMuted,
                    )
                } else {
                    LazyColumn(Modifier.heightIn(max = 360.dp)) {
                        items(matches, key = { "thread:${it.id}" }) { option ->
                            Column(
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .heightIn(min = GoatTokens.MinTouchTarget)
                                    .clickable(role = Role.Button) { onPick(option.id) }
                                    .padding(vertical = 8.dp),
                                verticalArrangement = Arrangement.spacedBy(2.dp, androidx.compose.ui.Alignment.CenterVertically),
                            ) {
                                Text(
                                    text = option.title.ifBlank { if (ko) "제목 없는 스레드" else tr("Untitled thread") },
                                    style = MaterialTheme.typography.bodyMedium,
                                    color = colors.foreground,
                                    maxLines = 1,
                                    overflow = TextOverflow.Ellipsis,
                                )
                                if (option.subtitle.isNotBlank()) {
                                    Text(
                                        text = option.subtitle,
                                        style = MaterialTheme.typography.bodySmall,
                                        color = colors.foregroundMuted,
                                        maxLines = 1,
                                        overflow = TextOverflow.Ellipsis,
                                    )
                                }
                            }
                        }
                    }
                }
            }
        },
        confirmButton = {},
        dismissButton = {
            TextButton(onClick = onDismiss, modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget)) {
                Text(if (ko) "취소" else tr("Cancel"), color = colors.foregroundMuted)
            }
        },
    )
}
