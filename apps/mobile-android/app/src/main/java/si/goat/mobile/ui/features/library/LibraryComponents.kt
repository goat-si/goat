package si.goat.mobile.ui.features.library

import si.goat.mobile.core.pairing.ConnectHubIntent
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
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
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

/**
 * Workspace library row. Only navigable destinations (`navigable == true`) are clickable and
 * display a disclosure chevron (`Audit-N1 P0-7`, `PHIL-04`: non-navigable summary rows stay in
 * place dimmed without misleading affordances).
 */
@Composable
internal fun LibrarySectionCard(
    section: LibrarySectionSummary,
    selected: Boolean,
    navigable: Boolean,
    onClick: (() -> Unit)?,
) {
    val colors = GoatTheme.colors
    val rowContent: @Composable () -> Unit = {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 16.dp, vertical = 14.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            LibrarySectionIcon(
                sectionId = section.id,
                tint = if (navigable) colors.foreground else colors.foregroundTertiary,
            )
            Column(
                modifier = Modifier.weight(1f),
                verticalArrangement = Arrangement.spacedBy(2.dp),
            ) {
                Text(
                    text = section.title,
                    style = MaterialTheme.typography.titleMedium,
                    color = if (navigable) colors.foreground else colors.foregroundMuted,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
                Text(
                    text = section.subtitle,
                    style = MaterialTheme.typography.bodySmall,
                    color = if (navigable) colors.foregroundMuted else colors.foregroundTertiary,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }
            section.itemCount?.let { count ->
                Text(
                    text = count.toString(),
                    style = GoatTokens.TabularNumericStyle,
                    color = if (navigable) colors.foregroundMuted else colors.foregroundTertiary,
                )
            }
            if (navigable) {
                Icon(
                    imageVector = Icons.AutoMirrored.Rounded.KeyboardArrowRight,
                    contentDescription = null,
                    tint = colors.foregroundTertiary,
                    modifier = Modifier.size(20.dp),
                )
            }
        }
    }

    if (navigable && onClick != null) {
        Surface(
            onClick = onClick,
            shape = RoundedCornerShape(GoatTokens.CardRadius),
            color = if (selected) colors.groupedCard else colors.card,
            border = BorderStroke(GoatTokens.BorderWidth, colors.border),
            modifier = Modifier
                .fillMaxWidth()
                .heightIn(min = GoatTokens.MinTouchTarget),
            content = rowContent,
        )
    } else {
        Surface(
            shape = RoundedCornerShape(GoatTokens.CardRadius),
            color = colors.card,
            border = BorderStroke(GoatTokens.BorderWidth, colors.border),
            modifier = Modifier
                .fillMaxWidth()
                .heightIn(min = GoatTokens.MinTouchTarget),
            content = rowContent,
        )
    }
}

@Composable
internal fun ConnectedMachinesCard(
    hosts: List<HostConnectionSummary>,
    onSwitchHost: (String) -> Unit,
    onDisconnectHost: (String) -> Unit,
    onRemoveHost: (String) -> Unit,
    onOpenPairing: ((intent: ConnectHubIntent?) -> Unit)?,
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
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            if (hosts.isEmpty()) {
                Text(
                    text = "No paired machines saved yet.",
                    style = MaterialTheme.typography.bodyMedium,
                    color = colors.foregroundMuted,
                )
            } else {
                hosts.forEachIndexed { index, host ->
                    if (index > 0) {
                        HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.divider)
                    }
                    ConnectedMachineRow(
                        host = host,
                        onSwitchHost = { onSwitchHost(host.id) },
                        onDisconnectHost = { onDisconnectHost(host.id) },
                        onRemoveHost = { onRemoveHost(host.id) },
                    )
                }
            }

            // Shown only while the pairing route is registered.
            if (onOpenPairing != null) {
                Button(
                    // RN "Pair another machine" adds a machine (SettingsEnvironmentsRouteScreen.tsx:271).
                    onClick = { onOpenPairing(ConnectHubIntent.ADD_SERVER) },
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
}

/**
 * Flat divider-separated machine row inside [ConnectedMachinesCard] (`PHIL-01` zero card-in-card,
 * `PHIL-02` silent healthy online state — badges appear only for exceptions or active designation).
 */
@Composable
private fun ConnectedMachineRow(
    host: HostConnectionSummary,
    onSwitchHost: () -> Unit,
    onDisconnectHost: () -> Unit,
    onRemoveHost: () -> Unit,
) {
    val colors = GoatTheme.colors
    Column(
        modifier = Modifier.fillMaxWidth(),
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
            when {
                host.authExpired -> GoatSemanticBadge(
                    label = "Auth expired",
                    containerColor = colors.dangerSurface,
                    contentColor = colors.danger,
                )
                !host.isOnline -> GoatSemanticBadge(
                    label = "Offline",
                    containerColor = colors.warningSurface,
                    contentColor = colors.warning,
                )
                host.isActive -> GoatSemanticBadge(
                    label = "Active",
                    containerColor = colors.groupedCard,
                    contentColor = colors.foreground,
                )
            }
        }
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .horizontalScroll(rememberScrollState()),
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            if (!host.isActive) {
                Button(
                    onClick = onSwitchHost,
                    shape = RoundedCornerShape(10.dp),
                    colors = ButtonDefaults.buttonColors(
                        containerColor = colors.secondarySurface,
                        contentColor = colors.onSecondarySurface,
                    ),
                    elevation = ButtonDefaults.buttonElevation(0.dp, 0.dp),
                    modifier = Modifier.height(GoatTokens.MinTouchTarget),
                ) {
                    Text(text = "Set active", color = colors.onSecondarySurface)
                }
            }
            if (host.isOnline) {
                Button(
                    onClick = onDisconnectHost,
                    shape = RoundedCornerShape(10.dp),
                    colors = ButtonDefaults.buttonColors(
                        containerColor = colors.secondarySurface,
                        contentColor = colors.foregroundMuted,
                    ),
                    elevation = ButtonDefaults.buttonElevation(0.dp, 0.dp),
                    modifier = Modifier.height(GoatTokens.MinTouchTarget),
                ) {
                    Text(text = "Disconnect", color = colors.foregroundMuted)
                }
            }
            Button(
                onClick = onRemoveHost,
                shape = RoundedCornerShape(10.dp),
                colors = ButtonDefaults.buttonColors(
                    containerColor = colors.dangerSurface,
                    contentColor = colors.danger,
                ),
                elevation = ButtonDefaults.buttonElevation(0.dp, 0.dp),
                modifier = Modifier.height(GoatTokens.MinTouchTarget),
            ) {
                Text(text = "Remove", color = colors.danger)
            }
        }
    }
}

@Composable
private fun LibrarySectionIcon(
    sectionId: LibrarySectionId,
    tint: androidx.compose.ui.graphics.Color,
) {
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
