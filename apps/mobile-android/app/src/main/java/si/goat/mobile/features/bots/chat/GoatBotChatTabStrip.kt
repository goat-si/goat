package si.goat.mobile.features.bots.chat

import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Close
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import si.goat.mobile.R
import si.goat.mobile.designsystem.components.GoatDialogField
import si.goat.mobile.designsystem.l10n.describedAs
import si.goat.mobile.designsystem.theme.GoatTheme

/** Horizontally scrollable chat-tab switcher supporting >32 bot chat tabs with zero client cap and close affordance (`S3-04`). */
@OptIn(ExperimentalFoundationApi::class)
@Composable
internal fun GoatBotChatTabStrip(
    tabs: List<GoatBotChatTab>,
    activeTabId: String?,
    switching: Boolean,
    canClose: Boolean = false,
    onSelect: (tabId: String, threadId: String) -> Unit,
    onCloseTab: ((threadId: String) -> Unit)? = null,
    onRenameTab: ((threadId: String, title: String) -> Unit)? = null,
    modifier: Modifier = Modifier,
) {
    var renaming by remember { mutableStateOf<GoatBotChatTab?>(null) }
    renaming?.let { tab ->
        RenameChatDialog(tab.title, onDismiss = { renaming = null }) { title ->
            renaming = null
            onRenameTab?.invoke(tab.threadId, title)
        }
    }
    val renameLabel = stringResource(R.string.b25_bot_chat_rename)
    val colors = GoatTheme.colors
    val primaryThreadId = tabs.firstOrNull()?.threadId
    LazyRow(
        modifier = modifier.fillMaxWidth().padding(vertical = 4.dp),
        contentPadding = PaddingValues(horizontal = 16.dp),
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        items(items = tabs, key = { it.tabId }) { tab ->
            val selected = tab.tabId == activeTabId
            val closeable = canClose && onCloseTab != null && tab.threadId != primaryThreadId
            Surface(
                shape = CircleShape,
                color = if (selected) colors.primary else colors.groupedCard,
                modifier = Modifier
                    .heightIn(min = 32.dp)
                    .combinedClickable(
                        enabled = !switching,
                        role = Role.Tab,
                        onLongClickLabel = renameLabel.takeIf { onRenameTab != null },
                        onLongClick = onRenameTab?.let { { renaming = tab } },
                    ) { onSelect(tab.tabId, tab.threadId) },
            ) {
                Row(
                    modifier = Modifier.padding(
                        start = 12.dp,
                        end = if (closeable) 6.dp else 12.dp,
                        top = 6.dp,
                        bottom = 6.dp,
                    ),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(4.dp),
                ) {
                    Text(
                        text = tab.title,
                        style = MaterialTheme.typography.labelMedium,
                        color = if (selected) colors.onPrimary else colors.foreground,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                    if (closeable) {
                        Box(
                            modifier = Modifier
                                .size(20.dp)
                                .clickable(enabled = !switching, role = Role.Button) {
                                    onCloseTab?.invoke(tab.threadId)
                                }
                                .describedAs(stringResource(R.string.rich_live_visual_close_a11y, tab.title)),
                            contentAlignment = Alignment.Center,
                        ) {
                            Icon(
                                imageVector = Icons.Outlined.Close,
                                contentDescription = null,
                                tint = if (selected) colors.onPrimary else colors.foregroundMuted,
                                modifier = Modifier.size(14.dp),
                            )
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun RenameChatDialog(title: String, onDismiss: () -> Unit, onRename: (String) -> Unit) {
    var draft by remember(title) { mutableStateOf(title) }
    val next = draft.trim()
    val canRename = next.isNotEmpty() && next != title
    AlertDialog(
        onDismissRequest = onDismiss,
        containerColor = GoatTheme.colors.card,
        title = { Text(stringResource(R.string.b25_bot_chat_rename), color = GoatTheme.colors.foreground) },
        text = {
            GoatDialogField(
                value = draft,
                onValueChange = { draft = it.take(MAX_CHAT_TITLE_LENGTH) },
                onDone = { if (canRename) onRename(next) },
                label = stringResource(R.string.b25_bot_chat_name),
            )
        },
        dismissButton = { TextButton(onClick = onDismiss) { Text(stringResource(R.string.b21_bot_cancel), color = GoatTheme.colors.foregroundMuted) } },
        confirmButton = {
            TextButton(enabled = canRename, onClick = { onRename(next) }) {
                Text(stringResource(R.string.b21_bot_save), color = GoatTheme.colors.foreground)
            }
        },
    )
}

/** crates/goat2-contracts/src/bot.rs BotChatTabAction.Open.title. */
private const val MAX_CHAT_TITLE_LENGTH = 200
