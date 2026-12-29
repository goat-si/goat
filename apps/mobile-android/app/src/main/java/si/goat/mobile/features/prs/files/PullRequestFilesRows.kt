package si.goat.mobile.features.prs.files

import si.goat.mobile.features.prs.ui.pullRequestTranslator
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.RadioButtonUnchecked
import androidx.compose.material.icons.rounded.CheckCircle
import androidx.compose.material.icons.rounded.ChevronRight
import androidx.compose.material.icons.rounded.Description
import androidx.compose.material.icons.rounded.Folder
import androidx.compose.material.icons.rounded.KeyboardArrowDown
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import java.text.NumberFormat
import java.util.Locale
import si.goat.mobile.features.prs.data.PullRequestChangeBreakdown
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens

/**
 * Row composables for [PullRequestFilesSheet] and [PullRequestFilesSection].
 * Ports FileRow, DirectoryRow, FileRowSkeleton, ChangeBreakdownLine, and PullRequestDiffStats
 * (PullRequestFiles.tsx:128-285, 397-423; PullRequestPresentation.tsx:73-95).
 */
@Composable
internal fun DirectoryRow(
    directory: String,
    collapsed: Boolean,
    onClick: () -> Unit,
) {
    val tr = pullRequestTranslator()
    val colors = GoatTheme.colors
    val label = directory.ifEmpty { tr("Repository root") }
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(min = GoatTokens.MinTouchTarget)
            .clickable(role = Role.Button, onClick = onClick)
            .padding(top = 12.dp, bottom = 6.dp)
            .semantics(mergeDescendants = true) {
                contentDescription = label
                stateDescription = if (collapsed) tr("Collapsed") else tr("Expanded")
            },
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Icon(
            imageVector = if (collapsed) Icons.Rounded.ChevronRight else Icons.Rounded.KeyboardArrowDown,
            contentDescription = null,
            tint = colors.foregroundMuted,
            modifier = Modifier.size(16.dp),
        )
        Icon(
            imageVector = Icons.Rounded.Folder,
            contentDescription = null,
            tint = colors.foregroundMuted,
            modifier = Modifier.size(16.dp),
        )
        Text(
            text = label,
            style = MaterialTheme.typography.labelMedium,
            color = colors.foregroundMuted,
            maxLines = 2,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier.weight(1f),
        )
    }
}

@Composable
internal fun PullRequestFileRow(
    file: PullRequestDiffFile,
    viewed: Boolean,
    directory: String?,
    enabled: Boolean,
    onClick: () -> Unit,
    onToggleViewed: (() -> Unit)? = null,
) {
    val tr = pullRequestTranslator()
    val colors = GoatTheme.colors
    val fileName = file.path.substringAfterLast('/')
    val a11yLabel = if (viewed) {
        tr("View diff for ${file.path}, ${file.additions} additions, ${file.deletions} deletions, viewed")
    } else {
        tr("View diff for ${file.path}, ${file.additions} additions, ${file.deletions} deletions")
    }
    Column(Modifier.fillMaxWidth()) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .heightIn(min = 56.dp)
                .alpha(if (enabled) 1f else 0.5f)
                .clickable(enabled = enabled, role = Role.Button, onClick = onClick)
                .padding(vertical = 12.dp)
                .semantics(mergeDescendants = true) { contentDescription = a11yLabel },
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Icon(
                imageVector = Icons.Rounded.Description,
                contentDescription = null,
                tint = colors.foregroundMuted,
                modifier = Modifier.size(20.dp),
            )
            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                Text(
                    text = fileName,
                    style = MaterialTheme.typography.bodyMedium.copy(fontWeight = FontWeight.Medium),
                    color = colors.foreground,
                    maxLines = 2,
                    overflow = TextOverflow.Ellipsis,
                )
                if (!directory.isNullOrEmpty()) {
                    Text(
                        text = directory,
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.foregroundMuted,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
                if (file.previousPath != null) {
                    Text(
                        text = tr("Renamed from ${file.previousPath}"),
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.foregroundMuted,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
            }
            PullRequestDiffStats(additions = file.additions, deletions = file.deletions, compact = true)
            if (onToggleViewed != null) {
                val toggleLabel = if (viewed) {
                    tr("Viewed, ${file.path}")
                } else {
                    tr("Mark ${file.path} as viewed")
                }
                Box(
                    modifier = Modifier
                        .size(GoatTokens.MinTouchTarget)
                        .clip(RoundedCornerShape(10.dp))
                        .clickable(role = Role.Checkbox, onClick = onToggleViewed)
                        .semantics { contentDescription = toggleLabel },
                    contentAlignment = Alignment.Center,
                ) {
                    Icon(
                        imageVector = if (viewed) Icons.Rounded.CheckCircle else Icons.Outlined.RadioButtonUnchecked,
                        contentDescription = null,
                        tint = if (viewed) colors.statusOnline else colors.foregroundMuted,
                        modifier = Modifier.size(18.dp),
                    )
                }
            } else if (viewed) {
                Icon(
                    imageVector = Icons.Rounded.CheckCircle,
                    contentDescription = null,
                    tint = colors.statusOnline,
                    modifier = Modifier.size(18.dp),
                )
            }
            if (enabled) {
                Icon(
                    imageVector = Icons.Rounded.ChevronRight,
                    contentDescription = null,
                    tint = colors.foregroundMuted,
                    modifier = Modifier.size(16.dp),
                )
            }
        }
        HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.divider)
    }
}

@Composable
internal fun FileRowSkeleton(index: Int) {
    val colors = GoatTheme.colors
    Column(Modifier.fillMaxWidth().clearAndSetSemantics {}) {
        Row(
            Modifier.fillMaxWidth().heightIn(min = 56.dp).padding(vertical = 12.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Box(Modifier.size(20.dp).clip(RoundedCornerShape(6.dp)).background(colors.groupedCard))
            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                Box(
                    Modifier
                        .fillMaxWidth(if (index % 2 == 1) 0.65f else 0.8f)
                        .height(14.dp)
                        .clip(RoundedCornerShape(4.dp))
                        .background(colors.groupedCard),
                )
                Box(
                    Modifier
                        .fillMaxWidth(0.4f)
                        .height(12.dp)
                        .clip(RoundedCornerShape(4.dp))
                        .background(colors.groupedCard),
                )
            }
            Box(Modifier.size(width = 28.dp, height = 12.dp).clip(RoundedCornerShape(4.dp)).background(colors.groupedCard))
        }
        HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.divider)
    }
}

/** PullRequestDiffStats (PullRequestPresentation.tsx:73-95). */
@Composable
internal fun PullRequestDiffStats(
    additions: Int,
    deletions: Int,
    compact: Boolean = false,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val formatter = remember { NumberFormat.getIntegerInstance(Locale.getDefault()) }
    Row(
        modifier = modifier,
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        if (!compact || additions > 0) {
            Text(
                text = "+${formatter.format(additions)}",
                style = GoatTokens.TabularNumericStyle,
                color = colors.diffAddForeground,
                maxLines = 1,
            )
        }
        if (!compact || deletions > 0) {
            Text(
                text = "\u2212${formatter.format(deletions)}",
                style = GoatTokens.TabularNumericStyle,
                color = colors.diffRemoveForeground,
                maxLines = 1,
            )
        }
    }
}

/** ChangeBreakdownLine (PullRequestFiles.tsx:266-285). */
@Composable
internal fun ChangeBreakdownLine(breakdown: PullRequestChangeBreakdown) {
    val tr = pullRequestTranslator()
    val formatter = remember { NumberFormat.getIntegerInstance(Locale.getDefault()) }
    val parts = listOf(
        tr("Code") to breakdown.code,
        tr("Tests") to breakdown.tests,
        tr("Mocks") to breakdown.mocks,
        tr("Generated") to breakdown.generated,
        tr("Docs") to breakdown.docs,
    ).mapNotNull { (label, count) ->
        if (count.additions == 0 && count.deletions == 0) {
            null
        } else {
            "$label +${formatter.format(count.additions)} \u2212${formatter.format(count.deletions)}"
        }
    }
    if (parts.isEmpty()) return
    Text(
        text = parts.joinToString(" · "),
        style = GoatTokens.TabularNumericStyle,
        color = GoatTheme.colors.foregroundMuted,
        maxLines = 2,
        overflow = TextOverflow.Ellipsis,
    )
}
