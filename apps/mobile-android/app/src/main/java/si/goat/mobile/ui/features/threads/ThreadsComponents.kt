package si.goat.mobile.ui.features.threads

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.NotificationsActive
import androidx.compose.material.icons.outlined.PushPin
import androidx.compose.material.icons.automirrored.outlined.ScheduleSend
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.ui.theme.GoatColorTokens
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

private const val ROW_NESTING_INDENT_DP = 16

/**
 * Flat full-width Android thread row matching RN `thread-list-v2-row-appearance.android.ts:5-6`,
 * `thread-list-v2-items.tsx:1045-1365`, and `thread-list-v2-row-meta.tsx:23-126`.
 *
 * Replaces the legacy bordered card, status dot, overflow button, two-line preview, monochrome
 * number badge, and unread count pill.
 */
@Composable
internal fun ThreadListV2Row(
    entry: ThreadListV2Entry.ThreadRow,
    onOpenThread: () -> Unit,
    onOpenPullRequest: (GoatRoute) -> Unit,
    onDismissWoke: (() -> Unit)?,
    modifier: Modifier = Modifier,
) {
    when (entry.variant) {
        ThreadListV2RowVariant.CARD -> ThreadListV2CardRow(
            entry = entry,
            onOpenThread = onOpenThread,
            onOpenPullRequest = onOpenPullRequest,
            onDismissWoke = onDismissWoke,
            modifier = modifier,
        )
        ThreadListV2RowVariant.SLIM -> ThreadListV2SlimRow(
            entry = entry,
            onOpenThread = onOpenThread,
            modifier = modifier,
        )
    }
}

@Composable
private fun ThreadListV2CardRow(
    entry: ThreadListV2Entry.ThreadRow,
    onOpenThread: () -> Unit,
    onOpenPullRequest: (GoatRoute) -> Unit,
    onDismissWoke: (() -> Unit)?,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val navigator = LocalGoatNavigator.current
    val nestPad = (entry.depth * ROW_NESTING_INDENT_DP).dp
    val prControl = entry.prControl?.takeIf { navigator.canOpen(it.route.name) }

    Column(
        modifier = modifier
            .fillMaxWidth()
            .background(colors.screen)
            .padding(start = nestPad),
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .heightIn(min = GoatTokens.MinTouchTarget)
                .clickable(role = Role.Button, onClick = onOpenThread)
                .padding(horizontal = 20.dp, vertical = 10.dp),
            verticalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                ProviderMark(
                    providerId = entry.providerId,
                    providerHistory = entry.providerHistory,
                    tint = colors.foregroundMuted,
                )
                Text(
                    text = entry.thread.title,
                    style = MaterialTheme.typography.bodyLarge.copy(
                        fontWeight = if (entry.isUnread) FontWeight.SemiBold else FontWeight.Medium,
                    ),
                    color = colors.foreground,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f),
                )
                CardTrailingCluster(
                    entry = entry,
                    colors = colors,
                    onDismissWoke = onDismissWoke,
                )
            }

            CardMetadataLine(
                entry = entry,
                prControl = prControl,
                colors = colors,
                onOpenPullRequest = onOpenPullRequest,
            )
        }
        if (entry.showTrailingDivider) {
            HorizontalDivider(
                modifier = Modifier.padding(start = 20.dp),
                thickness = GoatTokens.BorderWidth,
                color = colors.divider,
            )
        }
    }
}

@Composable
private fun CardTrailingCluster(
    entry: ThreadListV2Entry.ThreadRow,
    colors: GoatColorTokens,
    onDismissWoke: (() -> Unit)?,
) {
    Row(
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        if (entry.hasQueuedMessages) {
            Icon(
                imageVector = Icons.AutoMirrored.Outlined.ScheduleSend,
                contentDescription = "Queued message",
                tint = colors.foregroundMuted,
                modifier = Modifier.size(13.dp),
            )
        }
        if (entry.isPinned) {
            Icon(
                imageVector = Icons.Outlined.PushPin,
                contentDescription = "Pinned",
                tint = colors.foregroundMuted,
                modifier = Modifier.size(12.dp),
            )
        }
        when {
            entry.isWoke -> {
                val wokeMod = if (onDismissWoke != null) {
                    Modifier
                        .clickable(role = Role.Button, onClick = onDismissWoke)
                        .semantics(mergeDescendants = true) {
                            contentDescription = "Dismiss Woke notification"
                        }
                } else {
                    Modifier
                }
                Row(
                    modifier = wokeMod,
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(3.dp),
                ) {
                    Icon(
                        imageVector = Icons.Outlined.NotificationsActive,
                        contentDescription = null,
                        tint = colors.warning,
                        modifier = Modifier.size(13.dp),
                    )
                    Text(
                        text = "Woke",
                        style = MaterialTheme.typography.labelMedium.copy(
                            fontSize = 12.sp,
                            fontWeight = FontWeight.Bold,
                        ),
                        color = colors.warning,
                        maxLines = 1,
                    )
                }
            }

            entry.statusWord != null -> StatusWordBadge(
                word = entry.statusWord,
                durationLabel = entry.workingDurationLabel,
                colors = colors,
            )

            entry.timeLabel.isNotEmpty() -> Text(
                text = entry.timeLabel,
                style = GoatTokens.TabularNumericStyle,
                color = colors.foregroundTertiary,
                maxLines = 1,
            )
        }
    }
}

/** Compact slim row for Snoozed and Settled shelves (`thread-list-v2-items.tsx:1311-1365`). */
@Composable
private fun ThreadListV2SlimRow(
    entry: ThreadListV2Entry.ThreadRow,
    onOpenThread: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val nestPad = (entry.depth * ROW_NESTING_INDENT_DP).dp
    val trailingText = entry.snoozeWakeLabel ?: entry.timeLabel

    Column(
        modifier = modifier
            .fillMaxWidth()
            .background(colors.screen)
            .padding(start = nestPad),
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .heightIn(min = GoatTokens.MinTouchTarget)
                .clickable(role = Role.Button, onClick = onOpenThread)
                .padding(horizontal = 20.dp, vertical = 8.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            ProviderMark(
                providerId = entry.providerId,
                providerHistory = entry.providerHistory,
                tint = colors.foregroundMuted,
            )
            Text(
                text = entry.thread.title,
                style = MaterialTheme.typography.bodyLarge,
                color = colors.foregroundMuted,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.weight(1f),
            )
            if (entry.hasQueuedMessages) {
                Icon(
                    imageVector = Icons.AutoMirrored.Outlined.ScheduleSend,
                    contentDescription = "Queued message",
                    tint = colors.foregroundMuted,
                    modifier = Modifier.size(13.dp),
                )
            }
            if (trailingText.isNotEmpty()) {
                Text(
                    text = trailingText,
                    style = GoatTokens.MonoStyle.copy(fontSize = 12.sp, lineHeight = 16.sp),
                    color = if (entry.isSnoozed) colors.foregroundMuted else colors.foregroundTertiary,
                    maxLines = 1,
                )
            }
        }
        if (entry.showTrailingDivider) {
            HorizontalDivider(
                modifier = Modifier.padding(start = 20.dp),
                thickness = GoatTokens.BorderWidth,
                color = colors.divider,
            )
        }
    }
}
