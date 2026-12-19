package si.goat.mobile.features.notifications

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.AlternateEmail
import androidx.compose.material.icons.rounded.Fingerprint
import androidx.compose.material.icons.rounded.Notifications
import androidx.compose.material.icons.rounded.VerifiedUser
import androidx.compose.material.icons.rounded.Warning
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

@Composable
internal fun NotificationInboxCard(
    item: NotificationInboxItem,
    isBusy: Boolean,
    onOpen: () -> Unit,
    onToggleRead: () -> Unit,
    onToggleMute: () -> Unit,
) {
    val colors = GoatTheme.colors
    val icon = when (item.category) {
        NotificationCategory.APPROVAL -> Icons.Rounded.VerifiedUser
        NotificationCategory.MENTION -> Icons.Rounded.AlternateEmail
        NotificationCategory.RUN_ALERT -> Icons.Rounded.Warning
        NotificationCategory.SYSTEM -> Icons.Rounded.Notifications
    }
    // PHIL-03: Tactile monochrome by default; semantic hue reserved for needs-you approval and alerts.
    val categoryColor = when (item.category) {
        NotificationCategory.APPROVAL -> colors.focus
        NotificationCategory.RUN_ALERT -> colors.warning
        NotificationCategory.MENTION, NotificationCategory.SYSTEM -> colors.foreground
    }

    Surface(
        shape = RoundedCornerShape(GoatTokens.CardRadius),
        color = colors.card,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        modifier = Modifier
            .fillMaxWidth()
            .semantics {
                stateDescription = buildString {
                    append(if (item.isRead) "Read" else "Unread")
                    if (item.isMuted) append(", Muted")
                    if (item.requiresBiometricApproval) append(", Biometric approval required")
                }
            },
    ) {
        Column(
            modifier = Modifier.padding(14.dp),
            verticalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            Row(
                verticalAlignment = Alignment.Top,
                horizontalArrangement = Arrangement.spacedBy(10.dp),
                modifier = Modifier.fillMaxWidth(),
            ) {
                Box(
                    modifier = Modifier
                        .size(32.dp)
                        .clip(RoundedCornerShape(8.dp))
                        .background(colors.groupedCard),
                    contentAlignment = Alignment.Center,
                ) {
                    Icon(
                        imageVector = icon,
                        contentDescription = item.category.label,
                        tint = categoryColor,
                        modifier = Modifier.size(18.dp),
                    )
                }

                Column(modifier = Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(3.dp)) {
                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(6.dp),
                    ) {
                        if (!item.isRead) {
                            Box(
                                modifier = Modifier
                                    .size(7.dp)
                                    .clip(CircleShape)
                                    .background(colors.focus)
                                    .semantics { contentDescription = "Unread" },
                            )
                        }
                        Text(
                            text = item.title,
                            style = MaterialTheme.typography.titleMedium,
                            color = colors.foreground,
                            maxLines = 2,
                            overflow = TextOverflow.Ellipsis,
                        )
                    }
                    Text(
                        text = item.body,
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.foregroundMuted,
                        maxLines = 3,
                        overflow = TextOverflow.Ellipsis,
                    )
                }

                Text(
                    text = item.ageLabel,
                    style = GoatTokens.TabularNumericStyle,
                    color = colors.foregroundMuted,
                )
            }

            Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                Text(
                    text = "${item.category.label} · ${item.sourceLabel} · ${item.machineName}",
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.foregroundMuted,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f, fill = false),
                )
                if (item.requiresBiometricApproval) {
                    Icon(
                        imageVector = Icons.Rounded.Fingerprint,
                        contentDescription = "Requires biometric approval",
                        tint = colors.focus,
                        modifier = Modifier.size(14.dp),
                    )
                }
            }

            // PHIL-01 & PHIL-04: Equal-weight borderless tonal action bar — zero nested borders and
            // invariant button widths across Read/Unread and Mute/Unmute transitions.
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Button(
                    onClick = onOpen,
                    enabled = !isBusy,
                    shape = RoundedCornerShape(12.dp),
                    colors = ButtonDefaults.buttonColors(
                        containerColor = colors.primary,
                        contentColor = colors.onPrimary,
                        disabledContainerColor = colors.groupedCard,
                        disabledContentColor = colors.foregroundMuted,
                    ),
                    elevation = ButtonDefaults.buttonElevation(defaultElevation = 0.dp, pressedElevation = 0.dp),
                    modifier = Modifier
                        .weight(1f)
                        .heightIn(min = GoatTokens.MinTouchTarget)
                        .semantics { contentDescription = "Open ${item.title}" },
                ) {
                    Text("Open", style = MaterialTheme.typography.labelLarge, maxLines = 1)
                }
                Button(
                    onClick = onToggleRead,
                    enabled = !isBusy,
                    shape = RoundedCornerShape(12.dp),
                    colors = ButtonDefaults.buttonColors(
                        containerColor = colors.groupedCard,
                        contentColor = colors.foreground,
                        disabledContainerColor = colors.groupedCard,
                        disabledContentColor = colors.foregroundMuted,
                    ),
                    elevation = ButtonDefaults.buttonElevation(defaultElevation = 0.dp, pressedElevation = 0.dp),
                    modifier = Modifier
                        .weight(1f)
                        .heightIn(min = GoatTokens.MinTouchTarget)
                        .semantics {
                            contentDescription = if (item.isRead) {
                                "Mark ${item.title} as unread"
                            } else {
                                "Mark ${item.title} as read"
                            }
                        },
                ) {
                    Text(
                        text = if (item.isRead) "Unread" else "Read",
                        style = MaterialTheme.typography.labelLarge,
                        maxLines = 1,
                    )
                }
                Button(
                    onClick = onToggleMute,
                    enabled = !isBusy,
                    shape = RoundedCornerShape(12.dp),
                    colors = ButtonDefaults.buttonColors(
                        containerColor = colors.groupedCard,
                        contentColor = colors.foreground,
                        disabledContainerColor = colors.groupedCard,
                        disabledContentColor = colors.foregroundMuted,
                    ),
                    elevation = ButtonDefaults.buttonElevation(defaultElevation = 0.dp, pressedElevation = 0.dp),
                    modifier = Modifier
                        .weight(1f)
                        .heightIn(min = GoatTokens.MinTouchTarget)
                        .semantics {
                            contentDescription = if (item.isMuted) {
                                "Unmute alerts from ${item.sourceLabel}"
                            } else {
                                "Mute alerts from ${item.sourceLabel}"
                            }
                        },
                ) {
                    Text(
                        text = if (item.isMuted) "Unmute" else "Mute",
                        style = MaterialTheme.typography.labelLarge,
                        maxLines = 1,
                    )
                }
            }
        }
    }
}
