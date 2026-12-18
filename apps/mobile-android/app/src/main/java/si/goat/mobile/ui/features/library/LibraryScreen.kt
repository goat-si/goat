package si.goat.mobile.ui.features.library

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.KeyboardArrowRight
import androidx.compose.material.icons.outlined.Archive
import androidx.compose.material.icons.outlined.Description
import androidx.compose.material.icons.outlined.FolderOpen
import androidx.compose.material.icons.outlined.PermMedia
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
import si.goat.mobile.core.CoreConnectionState
import si.goat.mobile.core.LibrarySectionId
import si.goat.mobile.core.LibrarySectionSummary
import si.goat.mobile.core.WorkspaceSnapshot
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

@Composable
fun LibraryScreen(
    snapshot: WorkspaceSnapshot,
    selectedSection: LibrarySectionId?,
    onSelectSection: (LibrarySectionId) -> Unit,
    onOpenPairing: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors

    LazyColumn(
        modifier = modifier
            .fillMaxSize()
            .background(colors.screen),
        contentPadding = PaddingValues(16.dp),
        verticalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        if (snapshot.connectionState is CoreConnectionState.Unbound) {
            item(key = "library-unbound-notice", contentType = "notice") {
                Surface(
                    onClick = onOpenPairing,
                    shape = RoundedCornerShape(GoatTokens.CardRadius),
                    color = colors.groupedCard,
                    border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                    modifier = Modifier.fillMaxWidth(),
                ) {
                    Column(
                        modifier = Modifier.padding(16.dp),
                        verticalArrangement = Arrangement.spacedBy(4.dp),
                    ) {
                        Text(
                            text = "Local preview shell",
                            style = MaterialTheme.typography.titleMedium,
                            color = colors.foreground,
                        )
                        Text(
                            text = snapshot.connectionState.reason,
                            style = MaterialTheme.typography.bodySmall,
                            color = colors.foregroundMuted,
                        )
                    }
                }
            }
        }

        items(
            items = snapshot.librarySections,
            key = { section -> "library:${section.id.name}" },
            contentType = { "library-section" },
        ) { section ->
            LibrarySectionCard(
                section = section,
                selected = section.id == selectedSection,
                onClick = { onSelectSection(section.id) },
            )
        }
    }
}

@Composable
private fun LibrarySectionCard(
    section: LibrarySectionSummary,
    selected: Boolean,
    onClick: () -> Unit,
) {
    val colors = GoatTheme.colors
    val containerColor = if (selected) colors.groupedCard else colors.card

    Surface(
        onClick = onClick,
        shape = RoundedCornerShape(GoatTokens.CardRadius),
        color = containerColor,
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
