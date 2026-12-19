package si.goat.mobile.ui.features.inbox

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Lock
import androidx.compose.material.icons.outlined.NotificationsActive
import androidx.compose.material.icons.outlined.Snooze
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.OutlinedTextFieldDefaults
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import si.goat.mobile.core.InboxBucket
import si.goat.mobile.core.InboxItem
import si.goat.mobile.core.InboxItemKind
import si.goat.mobile.ui.components.GoatFilterPill
import si.goat.mobile.ui.components.GoatSemanticBadge
import si.goat.mobile.ui.theme.GoatColorTokens
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

internal data class InboxKindBadgeSpec(
    val label: String,
    val containerColor: Color,
    val contentColor: Color,
)

/**
 * Pure badge mapping obeying `PHIL-02` (Default Is Silent) & `PHIL-03` (Tactile Monochrome):
 * - Finished (`RUN_DONE`) rows omit any completion badge (unread emphasis uses SemiBold 600 title).
 * - Running (`RUN_ACTIVE`) rows stay monochrome ink/surface (zero green status tint).
 * - Actionable live signals (`APPROVAL`, `DECISION`, `QUESTION`) use `attention`; `FAILURE` uses `danger`.
 */
internal fun inboxKindBadgeSpec(
    kind: InboxItemKind,
    colors: GoatColorTokens,
    isResolved: Boolean = false,
): InboxKindBadgeSpec? = when (kind) {
    InboxItemKind.APPROVAL -> if (isResolved) {
        InboxKindBadgeSpec("Approval", colors.groupedCard, colors.foregroundMuted)
    } else {
        InboxKindBadgeSpec("Approval", colors.attentionSurface, colors.attention)
    }
    InboxItemKind.DECISION -> if (isResolved) {
        InboxKindBadgeSpec("Decision", colors.groupedCard, colors.foregroundMuted)
    } else {
        InboxKindBadgeSpec("Decision", colors.attentionSurface, colors.attention)
    }
    InboxItemKind.QUESTION -> if (isResolved) {
        InboxKindBadgeSpec("Question", colors.groupedCard, colors.foregroundMuted)
    } else {
        InboxKindBadgeSpec("Question", colors.attentionSurface, colors.attention)
    }
    InboxItemKind.FAILURE -> if (isResolved) {
        InboxKindBadgeSpec("Failed", colors.groupedCard, colors.foregroundMuted)
    } else {
        InboxKindBadgeSpec("Failed", colors.dangerSurface, colors.danger)
    }
    InboxItemKind.RUN_ACTIVE -> InboxKindBadgeSpec("Running", colors.groupedCard, colors.foregroundMuted)
    InboxItemKind.RUN_DONE -> null
    InboxItemKind.MENTION -> InboxKindBadgeSpec("Update", colors.groupedCard, colors.foregroundMuted)
}

@Composable
internal fun InboxBucketBar(
    state: InboxUiState,
    onSelectBucket: (InboxBucket?) -> Unit,
) {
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
}

@Composable
internal fun InboxBucketHeader(
    bucket: InboxBucket,
    count: Int,
) {
    val colors = GoatTheme.colors
    val headerColor = when (bucket) {
        InboxBucket.NEEDS_YOU -> colors.attention
        InboxBucket.RUNNING -> colors.foregroundMuted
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
            color = headerColor,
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
    isInFlight: Boolean = false,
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
    val badgeSpec = inboxKindBadgeSpec(
        kind = item.kind,
        colors = colors,
        isResolved = item.resolvedLabel != null,
    )
    val isUnreadFinished = item.bucket == InboxBucket.UNREAD_DONE && !item.isRead
    val titleWeight = when {
        item.requiresAction || isUnreadFinished -> FontWeight.SemiBold
        item.isRead -> FontWeight.Normal
        else -> FontWeight.Medium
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
                if (badgeSpec != null) {
                    GoatSemanticBadge(
                        label = badgeSpec.label,
                        containerColor = badgeSpec.containerColor,
                        contentColor = badgeSpec.contentColor,
                    )
                }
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
                style = MaterialTheme.typography.titleMedium.copy(fontWeight = titleWeight),
                color = colors.foreground,
            )
            Text(
                text = item.summary,
                style = MaterialTheme.typography.bodyMedium,
                color = colors.foregroundMuted,
            )

            val commandPreview = item.commandPreview
            if (!commandPreview.isNullOrBlank()) {
                // Borderless recessed code well inside the card (PHIL-01: no box-in-box border soup).
                Surface(
                    shape = RoundedCornerShape(10.dp),
                    color = colors.groupedCard,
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
                    containerColor = colors.groupedCard,
                    contentColor = colors.foregroundMuted,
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
                    Button(
                        onClick = onUnsnooze,
                        enabled = !isInFlight,
                        shape = RoundedCornerShape(12.dp),
                        colors = ButtonDefaults.buttonColors(
                            containerColor = colors.secondarySurface,
                            contentColor = colors.onSecondarySurface,
                        ),
                        elevation = ButtonDefaults.buttonElevation(0.dp, 0.dp),
                        modifier = Modifier.height(GoatTokens.MinTouchTarget),
                    ) {
                        Icon(
                            imageVector = Icons.Outlined.NotificationsActive,
                            contentDescription = null,
                            tint = colors.onSecondarySurface,
                            modifier = Modifier.size(16.dp),
                        )
                        Text(
                            text = "Unsnooze",
                            color = colors.onSecondarySurface,
                            modifier = Modifier.padding(start = 6.dp),
                        )
                    }
                }
            } else if (item.requiresAction && item.kind == InboxItemKind.QUESTION) {
                InboxQuestionActionBlock(
                    item = item,
                    draftAnswer = draftAnswer,
                    isInFlight = isInFlight,
                    onDraftAnswerChange = onDraftAnswerChange,
                    onSubmitAnswer = onSubmitAnswer,
                    onSnooze = onSnooze,
                )
            } else if (item.requiresAction) {
                Row(
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    modifier = Modifier.padding(top = 4.dp),
                ) {
                    Button(
                        onClick = { onRespond(true) },
                        enabled = !isInFlight,
                        shape = RoundedCornerShape(12.dp),
                        colors = ButtonDefaults.buttonColors(
                            containerColor = colors.primary,
                            contentColor = colors.onPrimary,
                        ),
                        modifier = Modifier.height(GoatTokens.MinTouchTarget),
                    ) {
                        if (item.requiresBiometricProtection()) {
                            Icon(
                                imageVector = Icons.Outlined.Lock,
                                contentDescription = null,
                                tint = colors.onPrimary,
                                modifier = Modifier
                                    .padding(end = 6.dp)
                                    .size(15.dp),
                            )
                        }
                        Text(text = if (isInFlight) "Working..." else "Approve")
                    }
                    Button(
                        onClick = { onRespond(false) },
                        enabled = !isInFlight,
                        shape = RoundedCornerShape(12.dp),
                        colors = ButtonDefaults.buttonColors(
                            containerColor = colors.secondarySurface,
                            contentColor = colors.onSecondarySurface,
                        ),
                        elevation = ButtonDefaults.buttonElevation(0.dp, 0.dp),
                        modifier = Modifier.height(GoatTokens.MinTouchTarget),
                    ) {
                        Text(text = "Deny", color = colors.onSecondarySurface)
                    }
                    Button(
                        onClick = onSnooze,
                        enabled = !isInFlight,
                        shape = RoundedCornerShape(12.dp),
                        colors = ButtonDefaults.buttonColors(
                            containerColor = colors.secondarySurface,
                            contentColor = colors.foregroundMuted,
                        ),
                        elevation = ButtonDefaults.buttonElevation(0.dp, 0.dp),
                        contentPadding = PaddingValues(0.dp),
                        modifier = Modifier
                            .size(GoatTokens.MinTouchTarget)
                            .widthIn(min = GoatTokens.MinTouchTarget)
                            .semantics { contentDescription = "Snooze item" },
                    ) {
                        Icon(
                            imageVector = Icons.Outlined.Snooze,
                            contentDescription = null,
                            tint = colors.foregroundMuted,
                            modifier = Modifier.size(18.dp),
                        )
                    }
                }
            } else if (item.bucket == InboxBucket.UNREAD_DONE && !item.isRead) {
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    Button(
                        onClick = onMarkRead,
                        enabled = !isInFlight,
                        shape = RoundedCornerShape(12.dp),
                        colors = ButtonDefaults.buttonColors(
                            containerColor = colors.secondarySurface,
                            contentColor = colors.onSecondarySurface,
                        ),
                        elevation = ButtonDefaults.buttonElevation(0.dp, 0.dp),
                        modifier = Modifier.height(GoatTokens.MinTouchTarget),
                    ) {
                        Text(text = "Mark read", color = colors.onSecondarySurface)
                    }
                    Button(
                        onClick = onSnooze,
                        enabled = !isInFlight,
                        shape = RoundedCornerShape(12.dp),
                        colors = ButtonDefaults.buttonColors(
                            containerColor = colors.secondarySurface,
                            contentColor = colors.onSecondarySurface,
                        ),
                        elevation = ButtonDefaults.buttonElevation(0.dp, 0.dp),
                        modifier = Modifier.height(GoatTokens.MinTouchTarget),
                    ) {
                        Text(text = "Snooze", color = colors.onSecondarySurface)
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
    isInFlight: Boolean,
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
                    Button(
                        onClick = { onSubmitAnswer(option) },
                        enabled = !isInFlight,
                        shape = RoundedCornerShape(12.dp),
                        colors = ButtonDefaults.buttonColors(
                            containerColor = colors.secondarySurface,
                            contentColor = colors.onSecondarySurface,
                        ),
                        elevation = ButtonDefaults.buttonElevation(0.dp, 0.dp),
                        modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                    ) {
                        Text(
                            text = option,
                            color = colors.onSecondarySurface,
                            style = MaterialTheme.typography.labelMedium,
                        )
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
                enabled = !isInFlight,
                placeholder = { Text("Type custom answer") },
                singleLine = true,
                colors = OutlinedTextFieldDefaults.colors(
                    focusedBorderColor = colors.focus,
                    unfocusedBorderColor = colors.border,
                    focusedTextColor = colors.foreground,
                    unfocusedTextColor = colors.foreground,
                ),
                modifier = Modifier
                    .weight(1f)
                    .heightIn(min = GoatTokens.MinTouchTarget),
            )
            Button(
                onClick = { onSubmitAnswer(null) },
                enabled = !isInFlight,
                shape = RoundedCornerShape(12.dp),
                colors = ButtonDefaults.buttonColors(
                    containerColor = colors.primary,
                    contentColor = colors.onPrimary,
                ),
                modifier = Modifier.height(GoatTokens.MinTouchTarget),
            ) {
                Text(text = "Answer")
            }
            Button(
                onClick = onSnooze,
                enabled = !isInFlight,
                shape = RoundedCornerShape(12.dp),
                colors = ButtonDefaults.buttonColors(
                    containerColor = colors.secondarySurface,
                    contentColor = colors.foregroundMuted,
                ),
                elevation = ButtonDefaults.buttonElevation(0.dp, 0.dp),
                contentPadding = PaddingValues(0.dp),
                modifier = Modifier
                    .size(GoatTokens.MinTouchTarget)
                    .widthIn(min = GoatTokens.MinTouchTarget)
                    .semantics { contentDescription = "Snooze question" },
            ) {
                Icon(
                    imageVector = Icons.Outlined.Snooze,
                    contentDescription = null,
                    tint = colors.foregroundMuted,
                    modifier = Modifier.size(18.dp),
                )
            }
        }
    }
}
