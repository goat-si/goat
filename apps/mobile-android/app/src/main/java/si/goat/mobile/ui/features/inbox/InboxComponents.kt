package si.goat.mobile.ui.features.inbox

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.DoneAll
import androidx.compose.material.icons.outlined.NotificationsActive
import androidx.compose.material.icons.outlined.Snooze
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.OutlinedTextFieldDefaults
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import si.goat.mobile.core.InboxBucket
import si.goat.mobile.core.InboxItem
import si.goat.mobile.core.InboxItemKind
import si.goat.mobile.ui.components.GoatFilterPill
import si.goat.mobile.ui.components.GoatSemanticBadge
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

@Composable
internal fun InboxBucketBar(
    state: InboxUiState,
    onSelectBucket: (InboxBucket?) -> Unit,
    onMarkAllRead: () -> Unit,
) {
    val colors = GoatTheme.colors
    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .horizontalScroll(rememberScrollState()),
            horizontalArrangement = Arrangement.spacedBy(8.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            GoatFilterPill(
                label = "All",
                selected = state.selectedBucketFilter == null,
                onClick = { onSelectBucket(null) },
                count = state.allItems.size,
            )
            INBOX_BUCKET_ORDER.forEach { bucket ->
                GoatFilterPill(
                    label = bucket.label,
                    selected = state.selectedBucketFilter == bucket,
                    onClick = { onSelectBucket(bucket) },
                    count = state.countForBucket(bucket),
                )
            }
        }

        if (state.hasUnreadDone) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.End,
            ) {
                OutlinedButton(
                    onClick = onMarkAllRead,
                    shape = RoundedCornerShape(12.dp),
                    border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                    modifier = Modifier.height(GoatTokens.MinTouchTarget),
                ) {
                    Icon(
                        imageVector = Icons.Outlined.DoneAll,
                        contentDescription = null,
                        tint = colors.foreground,
                        modifier = Modifier.size(16.dp),
                    )
                    Text(
                        text = "Mark all read",
                        color = colors.foreground,
                        style = MaterialTheme.typography.labelMedium,
                        modifier = Modifier.padding(start = 6.dp),
                    )
                }
            }
        }
    }
}

@Composable
internal fun InboxBucketHeader(
    bucket: InboxBucket,
    count: Int,
) {
    val colors = GoatTheme.colors
    val accentColor = when (bucket) {
        InboxBucket.NEEDS_YOU -> colors.attention
        InboxBucket.RUNNING -> colors.statusOnline
        InboxBucket.UNREAD_DONE -> colors.foregroundMuted
        InboxBucket.SNOOZED -> colors.foregroundTertiary
    }
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .padding(top = 6.dp, bottom = 2.dp, start = 4.dp, end = 4.dp),
        horizontalArrangement = Arrangement.SpaceBetween,
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(
            text = bucket.label,
            style = MaterialTheme.typography.labelLarge,
            color = accentColor,
        )
        Text(
            text = count.toString(),
            style = GoatTokens.TabularNumericStyle,
            color = colors.foregroundTertiary,
        )
    }
}

@Composable
internal fun InboxItemCard(
    item: InboxItem,
    draftAnswer: String,
    onOpen: () -> Unit,
    onRespond: (Boolean) -> Unit,
    onDraftAnswerChange: (String) -> Unit,
    onSubmitAnswer: (String?) -> Unit,
    onSnooze: () -> Unit,
    onUnsnooze: () -> Unit,
    onMarkRead: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val (badgeSurface, badgeText, badgeLabel) = when (item.kind) {
        InboxItemKind.APPROVAL -> Triple(colors.attentionSurface, colors.attention, "Approval")
        InboxItemKind.DECISION -> Triple(colors.attentionSurface, colors.attention, "Decision")
        InboxItemKind.QUESTION -> Triple(colors.attentionSurface, colors.attention, "Question")
        InboxItemKind.FAILURE -> Triple(colors.dangerSurface, colors.danger, "Failed")
        InboxItemKind.RUN_ACTIVE -> Triple(colors.statusOnlineSurface, colors.statusOnline, "Running")
        InboxItemKind.RUN_DONE -> Triple(colors.groupedCard, colors.foreground, "Completed")
        InboxItemKind.MENTION -> Triple(colors.groupedCard, colors.foreground, "Update")
    }

    Surface(
        onClick = onOpen,
        shape = RoundedCornerShape(GoatTokens.CardRadius),
        color = colors.card,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        modifier = modifier.fillMaxWidth(),
    ) {
        Column(
            modifier = Modifier.padding(16.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                GoatSemanticBadge(
                    label = badgeLabel,
                    containerColor = badgeSurface,
                    contentColor = badgeText,
                )
                Text(
                    text = item.environmentName,
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.foregroundMuted,
                    modifier = Modifier.weight(1f),
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
                Text(
                    text = item.createdRelativeLabel,
                    style = GoatTokens.TabularNumericStyle,
                    color = colors.foregroundTertiary,
                )
            }

            Text(
                text = item.title,
                style = MaterialTheme.typography.titleMedium,
                color = colors.foreground,
            )
            Text(
                text = item.summary,
                style = MaterialTheme.typography.bodyMedium,
                color = colors.foregroundMuted,
            )

            val commandPreview = item.commandPreview
            if (!commandPreview.isNullOrBlank()) {
                Surface(
                    shape = RoundedCornerShape(10.dp),
                    color = colors.groupedCard,
                    border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                    modifier = Modifier.fillMaxWidth(),
                ) {
                    Text(
                        text = commandPreview,
                        style = MaterialTheme.typography.bodySmall.copy(fontFamily = FontFamily.Monospace),
                        color = colors.foreground,
                        maxLines = 2,
                        overflow = TextOverflow.Ellipsis,
                        modifier = Modifier.padding(10.dp),
                    )
                }
            }

            if (item.resolvedLabel != null) {
                GoatSemanticBadge(
                    label = item.resolvedLabel,
                    containerColor = colors.statusOnlineSurface,
                    contentColor = colors.statusOnline,
                )
            }

            if (item.bucket == InboxBucket.SNOOZED) {
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.SpaceBetween,
                ) {
                    Text(
                        text = "Snoozed until ${item.snoozedUntilLabel ?: "later"}",
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.foregroundTertiary,
                    )
                    OutlinedButton(
                        onClick = onUnsnooze,
                        shape = RoundedCornerShape(12.dp),
                        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                        modifier = Modifier.height(GoatTokens.MinTouchTarget),
                    ) {
                        Icon(
                            imageVector = Icons.Outlined.NotificationsActive,
                            contentDescription = null,
                            tint = colors.foreground,
                            modifier = Modifier.size(16.dp),
                        )
                        Text(
                            text = "Unsnooze",
                            color = colors.foreground,
                            modifier = Modifier.padding(start = 6.dp),
                        )
                    }
                }
            } else if (item.requiresAction && item.kind == InboxItemKind.QUESTION) {
                InboxQuestionActionBlock(
                    item = item,
                    draftAnswer = draftAnswer,
                    onDraftAnswerChange = onDraftAnswerChange,
                    onSubmitAnswer = onSubmitAnswer,
                    onSnooze = onSnooze,
                )
            } else if (item.requiresAction) {
                Row(
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                    modifier = Modifier.padding(top = 4.dp),
                ) {
                    Button(
                        onClick = { onRespond(true) },
                        shape = RoundedCornerShape(12.dp),
                        colors = ButtonDefaults.buttonColors(
                            containerColor = colors.primary,
                            contentColor = colors.onPrimary,
                        ),
                        modifier = Modifier.height(GoatTokens.MinTouchTarget),
                    ) {
                        Text(text = "Approve")
                    }
                    OutlinedButton(
                        onClick = { onRespond(false) },
                        shape = RoundedCornerShape(12.dp),
                        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                        modifier = Modifier.height(GoatTokens.MinTouchTarget),
                    ) {
                        Text(text = "Deny", color = colors.foreground)
                    }
                    OutlinedButton(
                        onClick = onSnooze,
                        shape = RoundedCornerShape(12.dp),
                        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                        modifier = Modifier.height(GoatTokens.MinTouchTarget),
                    ) {
                        Icon(
                            imageVector = Icons.Outlined.Snooze,
                            contentDescription = "Snooze item",
                            tint = colors.foregroundMuted,
                            modifier = Modifier.size(16.dp),
                        )
                    }
                }
            } else if (item.bucket == InboxBucket.UNREAD_DONE && !item.isRead) {
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    OutlinedButton(
                        onClick = onMarkRead,
                        shape = RoundedCornerShape(12.dp),
                        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                        modifier = Modifier.height(GoatTokens.MinTouchTarget),
                    ) {
                        Text(text = "Mark read", color = colors.foreground)
                    }
                    OutlinedButton(
                        onClick = onSnooze,
                        shape = RoundedCornerShape(12.dp),
                        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                        modifier = Modifier.height(GoatTokens.MinTouchTarget),
                    ) {
                        Text(text = "Snooze", color = colors.foreground)
                    }
                }
            }
        }
    }
}

@Composable
private fun InboxQuestionActionBlock(
    item: InboxItem,
    draftAnswer: String,
    onDraftAnswerChange: (String) -> Unit,
    onSubmitAnswer: (String?) -> Unit,
    onSnooze: () -> Unit,
) {
    val colors = GoatTheme.colors
    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        if (item.answerOptions.isNotEmpty()) {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .horizontalScroll(rememberScrollState()),
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                item.answerOptions.forEach { option ->
                    OutlinedButton(
                        onClick = { onSubmitAnswer(option) },
                        shape = RoundedCornerShape(12.dp),
                        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                        modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                    ) {
                        Text(text = option, color = colors.foreground, style = MaterialTheme.typography.labelMedium)
                    }
                }
            }
        }
        Row(
            modifier = Modifier.fillMaxWidth(),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            OutlinedTextField(
                value = draftAnswer,
                onValueChange = onDraftAnswerChange,
                placeholder = { Text("Type custom answer") },
                singleLine = true,
                colors = OutlinedTextFieldDefaults.colors(
                    focusedBorderColor = colors.focus,
                    unfocusedBorderColor = colors.border,
                    focusedTextColor = colors.foreground,
                    unfocusedTextColor = colors.foreground,
                ),
                modifier = Modifier.weight(1f),
            )
            Button(
                onClick = { onSubmitAnswer(null) },
                shape = RoundedCornerShape(12.dp),
                colors = ButtonDefaults.buttonColors(
                    containerColor = colors.primary,
                    contentColor = colors.onPrimary,
                ),
                modifier = Modifier.height(GoatTokens.MinTouchTarget),
            ) {
                Text(text = "Answer")
            }
            OutlinedButton(
                onClick = onSnooze,
                shape = RoundedCornerShape(12.dp),
                border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                modifier = Modifier.height(GoatTokens.MinTouchTarget),
            ) {
                Icon(
                    imageVector = Icons.Outlined.Snooze,
                    contentDescription = "Snooze question",
                    tint = colors.foregroundMuted,
                    modifier = Modifier.size(16.dp),
                )
            }
        }
    }
}
