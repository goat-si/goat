package si.goat.mobile.ui.features.library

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
import androidx.compose.material.icons.automirrored.rounded.KeyboardArrowRight
import androidx.compose.material.icons.outlined.Archive
import androidx.compose.material.icons.outlined.Description
import androidx.compose.material.icons.outlined.Dns
import androidx.compose.material.icons.outlined.FolderOpen
import androidx.compose.material.icons.outlined.PermMedia
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import si.goat.mobile.R
import si.goat.mobile.core.HostConnectionSummary
import si.goat.mobile.core.LibrarySectionId
import si.goat.mobile.core.LibrarySectionSummary
import si.goat.mobile.ui.components.GoatSemanticBadge
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

@Composable
internal fun LibrarySectionHeader(title: String) {
    Text(
        text = title,
        style = MaterialTheme.typography.labelLarge,
        color = GoatTheme.colors.foregroundMuted,
        modifier = Modifier.padding(top = 8.dp, bottom = 2.dp, start = 4.dp),
    )
}

@Composable
internal fun LibrarySectionCard(
    section: LibrarySectionSummary,
    selected: Boolean,
    onClick: () -> Unit,
) {
    val colors = GoatTheme.colors
    Surface(
        onClick = onClick,
        shape = RoundedCornerShape(GoatTokens.CardRadius),
        color = if (selected) colors.groupedCard else colors.card,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(min = GoatTokens.MinTouchTarget),
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 16.dp, vertical = 14.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            LibrarySectionIcon(sectionId = section.id)
            Column(
                modifier = Modifier.weight(1f),
                verticalArrangement = Arrangement.spacedBy(2.dp),
            ) {
                Text(
                    text = section.title,
                    style = MaterialTheme.typography.titleMedium,
                    color = colors.foreground,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
                Text(
                    text = section.subtitle,
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.foregroundMuted,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }
            section.itemCount?.let { count ->
                Text(
                    text = count.toString(),
                    style = GoatTokens.TabularNumericStyle,
                    color = colors.foregroundMuted,
                )
            }
            Icon(
                imageVector = Icons.AutoMirrored.Rounded.KeyboardArrowRight,
                contentDescription = null,
                tint = colors.foregroundTertiary,
                modifier = Modifier.size(20.dp),
            )
        }
    }
}

@Composable
internal fun ConnectedMachinesCard(
    hosts: List<HostConnectionSummary>,
    onSwitchHost: (String) -> Unit,
    onDisconnectHost: (String) -> Unit,
    onRemoveHost: (String) -> Unit,
    onOpenPairing: () -> Unit,
) {
    val colors = GoatTheme.colors
    Surface(
        shape = RoundedCornerShape(GoatTokens.CardRadius),
        color = colors.card,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        modifier = Modifier.fillMaxWidth(),
    ) {
        Column(
            modifier = Modifier.padding(16.dp),
            verticalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            if (hosts.isEmpty()) {
                Text(
                    text = "No paired machines saved yet.",
                    style = MaterialTheme.typography.bodyMedium,
                    color = colors.foregroundMuted,
                )
            } else {
                hosts.forEach { host ->
                    ConnectedMachineRow(
                        host = host,
                        onSwitchHost = { onSwitchHost(host.id) },
                        onDisconnectHost = { onDisconnectHost(host.id) },
                        onRemoveHost = { onRemoveHost(host.id) },
                    )
                }
            }

            Button(
                onClick = onOpenPairing,
                shape = RoundedCornerShape(GoatTokens.CardRadius),
                colors = ButtonDefaults.buttonColors(
                    containerColor = colors.primary,
                    contentColor = colors.onPrimary,
                ),
                modifier = Modifier
                    .fillMaxWidth()
                    .height(GoatTokens.MinTouchTarget),
            ) {
                Text(text = "Pair another machine")
            }
        }
    }
}

@Composable
private fun ConnectedMachineRow(
    host: HostConnectionSummary,
    onSwitchHost: () -> Unit,
    onDisconnectHost: () -> Unit,
    onRemoveHost: () -> Unit,
) {
    val colors = GoatTheme.colors
    Surface(
        shape = RoundedCornerShape(12.dp),
        color = if (host.isActive) colors.groupedCard else colors.screen,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        modifier = Modifier.fillMaxWidth(),
    ) {
        Column(
            modifier = Modifier.padding(12.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Icon(
                    imageVector = Icons.Outlined.Dns,
                    contentDescription = null,
                    tint = colors.foreground,
                    modifier = Modifier.size(18.dp),
                )
                Column(modifier = Modifier.weight(1f)) {
                    Text(
                        text = host.name,
                        style = MaterialTheme.typography.titleMedium,
                        color = colors.foreground,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                    Text(
                        text = host.endpointSummary,
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.foregroundMuted,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
                GoatSemanticBadge(
                    label = if (host.isOnline) host.routeKind.label else "Offline",
                    containerColor = if (host.isOnline) colors.statusOnlineSurface else colors.warningSurface,
                    contentColor = if (host.isOnline) colors.statusOnline else colors.warning,
                )
            }
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .horizontalScroll(rememberScrollState()),
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                if (!host.isActive) {
                    OutlinedButton(
                        onClick = onSwitchHost,
                        shape = RoundedCornerShape(10.dp),
                        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                        modifier = Modifier.height(GoatTokens.MinTouchTarget),
                    ) {
                        Text(text = "Set active", color = colors.foreground)
                    }
                }
                if (host.isOnline) {
                    OutlinedButton(
                        onClick = onDisconnectHost,
                        shape = RoundedCornerShape(10.dp),
                        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                        modifier = Modifier.height(GoatTokens.MinTouchTarget),
                    ) {
                        Text(text = "Disconnect", color = colors.foregroundMuted)
                    }
                }
                OutlinedButton(
                    onClick = onRemoveHost,
                    shape = RoundedCornerShape(10.dp),
                    border = BorderStroke(GoatTokens.BorderWidth, colors.dangerBorder),
                    modifier = Modifier.height(GoatTokens.MinTouchTarget),
                ) {
                    Text(text = "Remove", color = colors.danger)
                }
            }
        }
    }
}

@Composable
private fun LibrarySectionIcon(sectionId: LibrarySectionId) {
    val tint = GoatTheme.colors.foreground
    when (sectionId) {
        LibrarySectionId.PULL_REQUESTS -> Icon(
            painter = painterResource(R.drawable.ic_goat_pull_requests),
            contentDescription = null,
            tint = tint,
            modifier = Modifier.size(20.dp),
        )
        LibrarySectionId.USAGE -> Icon(
            painter = painterResource(R.drawable.ic_goat_usage),
            contentDescription = null,
            tint = tint,
            modifier = Modifier.size(20.dp),
        )
        LibrarySectionId.NOTES -> Icon(
            imageVector = Icons.Outlined.Description,
            contentDescription = null,
            tint = tint,
            modifier = Modifier.size(20.dp),
        )
        LibrarySectionId.ARTIFACTS -> Icon(
            imageVector = Icons.Outlined.FolderOpen,
            contentDescription = null,
            tint = tint,
            modifier = Modifier.size(20.dp),
        )
        LibrarySectionId.MEDIA_STUDIO -> Icon(
            imageVector = Icons.Outlined.PermMedia,
            contentDescription = null,
            tint = tint,
            modifier = Modifier.size(20.dp),
        )
        LibrarySectionId.ARCHIVE -> Icon(
            imageVector = Icons.Outlined.Archive,
            contentDescription = null,
            tint = tint,
            modifier = Modifier.size(20.dp),
        )
    }
}
