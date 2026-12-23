package si.goat.mobile.features.artifacts

import si.goat.mobile.features.richcontent.mermaid.MermaidCodeBlock
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.sizeIn
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.List
import androidx.compose.material.icons.rounded.ChevronLeft
import androidx.compose.material.icons.rounded.MoreHoriz
import androidx.compose.material.icons.rounded.PushPin
import androidx.compose.material.icons.rounded.Share
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import si.goat.mobile.R
import si.goat.mobile.core.media.ArtifactVersionRecord
import si.goat.mobile.features.richcontent.chart.NativeChartCard
import si.goat.mobile.features.richcontent.livehtml.LiveVisualCard
import si.goat.mobile.features.richcontent.livehtml.LiveVisualMode
import si.goat.mobile.features.richcontent.markdown.RichMarkdownDocument
import si.goat.mobile.designsystem.components.GoatHeaderCircleButton
import si.goat.mobile.designsystem.theme.GoatLayout
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.designsystem.theme.GoatType

@Composable
internal fun ArtifactViewerTopBar(
    title: String,
    subtitle: String?,
    onBack: () -> Unit,
) {
    val colors = GoatTheme.colors
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .background(colors.screen)
            .statusBarsPadding()
            .heightIn(min = GoatLayout.HeaderHeight)
            .padding(horizontal = 11.dp, vertical = 4.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        GoatHeaderCircleButton(
            icon = Icons.Rounded.ChevronLeft,
            contentDescription = stringResource(R.string.action_back),
            onClick = onBack,
        )
        Column(
            modifier = Modifier
                .weight(1f)
                .padding(end = 8.dp),
        ) {
            Text(
                text = title,
                style = GoatType.HeaderTitle,
                color = colors.foreground,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.semantics { heading() },
            )
            if (!subtitle.isNullOrBlank()) {
                Text(
                    text = subtitle,
                    style = GoatType.Caption,
                    color = colors.foregroundMuted,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun ArtifactViewerMetaRow(
    viewer: ArtifactViewerState,
    versionCount: Int,
    machineLabel: String,
) {
    val colors = GoatTheme.colors
    val context = LocalContext.current
    val strings = remember(context) { ResourcesArtifactStrings(context.resources) }
    FlowRow(
        horizontalArrangement = Arrangement.spacedBy(8.dp),
        verticalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        Surface(
            shape = RoundedCornerShape(999.dp),
            color = colors.groupedCard,
            modifier = Modifier.align(Alignment.CenterVertically),
        ) {
            Text(
                text = kindLabel(viewer.artifact.kind, strings),
                style = MaterialTheme.typography.labelMedium,
                color = colors.foregroundMuted,
                modifier = Modifier.padding(horizontal = 8.dp, vertical = 4.dp),
            )
        }
        Text(
            text = artifactVersionSummaryLine(
                version = viewer.version ?: viewer.artifact.latestVersion,
                versionCount = versionCount,
                latestVersion = viewer.artifact.latestVersion,
                machineLabel = machineLabel,
                strings = strings,
            ),
            style = MaterialTheme.typography.bodySmall,
            color = colors.foregroundMuted,
            modifier = Modifier.align(Alignment.CenterVertically),
        )
        if (viewer.text is ArtifactTextState.Ready) {
            ArtifactSourceBadge(
                source = viewer.text.source,
                modifier = Modifier.align(Alignment.CenterVertically),
            )
        }
    }
}

@Composable
internal fun ArtifactVersionStrip(
    versions: List<ArtifactVersionRecord>,
    selectedVersion: Int?,
    onSelectVersion: (Int) -> Unit,
) {
    val colors = GoatTheme.colors
    val trackColor = if (colors.isDark) colors.card else colors.groupedCard
    val activeFill = if (colors.isDark) colors.groupedCard else colors.card
    val pillShape = RoundedCornerShape(8.dp)
    Row(
        modifier = Modifier
            .horizontalScroll(rememberScrollState())
            .clip(RoundedCornerShape(12.dp))
            .background(trackColor)
            .border(GoatLayout.BorderWidth, colors.border, RoundedCornerShape(12.dp))
            .padding(horizontal = 3.dp),
        horizontalArrangement = Arrangement.spacedBy(2.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        for (v in versions) {
            val active = v.version == selectedVersion
            val versionA11y = stringResource(R.string.artifacts_version_a11y, v.version)
            Box(
                modifier = Modifier
                    .sizeIn(
                        minWidth = GoatLayout.MinTouchTarget,
                        minHeight = GoatLayout.MinTouchTarget,
                    )
                    .clip(pillShape)
                    .semantics {
                        selected = active
                        contentDescription = versionA11y
                    }
                    .clickable(role = Role.Button) { onSelectVersion(v.version) }
                    .padding(vertical = 4.dp),
                contentAlignment = Alignment.Center,
            ) {
                Row(
                    modifier = Modifier
                        .heightIn(min = GoatLayout.SegmentMinHeight)
                        .clip(pillShape)
                        .background(if (active) activeFill else Color.Transparent, pillShape)
                        .then(
                            if (active) {
                                Modifier.border(GoatLayout.HairlineWidth, colors.border, pillShape)
                            } else {
                                Modifier
                            },
                        )
                        .padding(horizontal = 12.dp, vertical = 6.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(4.dp),
                ) {
                    if (v.pinned) {
                        Icon(
                            imageVector = Icons.Rounded.PushPin,
                            contentDescription = null,
                            tint = if (active) colors.foreground else colors.foregroundMuted,
                            modifier = Modifier.size(12.dp),
                        )
                    }
                    Text(
                        text = stringResource(R.string.artifacts_version_short, v.version),
                        style = GoatTokens.TabularNumericStyle.copy(
                            fontWeight = if (active) FontWeight.SemiBold else FontWeight.Medium,
                        ),
                        color = if (active) colors.foreground else colors.foregroundMuted,
                    )
                }
            }
        }
    }
}

@Composable
internal fun ArtifactPinSection(
    currentVersion: ArtifactVersionRecord,
    toggle: PinToggle,
    pinBusy: Boolean,
    pinMessage: String?,
    machineLabel: String,
    onTogglePin: (Int, Boolean) -> Unit,
) {
    val colors = GoatTheme.colors
    val context = LocalContext.current
    val strings = remember(context) { ResourcesArtifactStrings(context.resources) }
    val pinEnabled = !toggle.disabled && !pinBusy
    val pinLabel = stringResource(
        if (toggle.action == PinAction.PIN) R.string.threads_pin else R.string.threads_unpin,
    )
    val pinA11y = stringResource(
        if (toggle.action == PinAction.PIN) R.string.artifacts_pin_version_a11y else R.string.artifacts_unpin_version_a11y,
    )

    Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
        Row(
            modifier = Modifier.fillMaxWidth(),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Text(
                text = artifactVersionDetailLine(currentVersion, strings),
                style = MaterialTheme.typography.bodySmall,
                color = colors.foregroundMuted,
                modifier = Modifier.weight(1f),
            )
            Surface(
                shape = RoundedCornerShape(999.dp),
                color = colors.groupedCard,
                border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                modifier = Modifier
                    .heightIn(min = GoatTokens.MinTouchTarget)
                    .semantics { contentDescription = pinA11y }
                    .clickable(enabled = pinEnabled, role = Role.Button) {
                        onTogglePin(currentVersion.version, toggle.action == PinAction.PIN)
                    },
            ) {
                Row(
                    modifier = Modifier.padding(horizontal = 14.dp, vertical = 10.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    Icon(
                        imageVector = Icons.Rounded.PushPin,
                        contentDescription = null,
                        tint = if (pinEnabled) colors.foreground else colors.foregroundMuted.copy(alpha = 0.45f),
                        modifier = Modifier.size(14.dp),
                    )
                    Text(
                        text = pinLabel,
                        style = MaterialTheme.typography.labelLarge,
                        color = if (pinEnabled) colors.foreground else colors.foregroundMuted.copy(alpha = 0.45f),
                    )
                }
            }
        }
        if (toggle.disabled) {
            Text(
                text = when (toggle.reason) {
                    PinDisableReason.LIMIT -> artifactPinLimitNoteMessage(strings)
                    PinDisableReason.OFFLINE, null -> artifactPinOfflineNoteMessage(machineLabel, strings)
                },
                style = MaterialTheme.typography.bodySmall,
                color = colors.foregroundMuted,
            )
        }
        if (pinMessage != null) {
            Text(
                text = pinMessage,
                style = MaterialTheme.typography.bodySmall,
                color = colors.danger,
            )
        }
    }
}

@Composable
internal fun ArtifactViewerBody(
    viewer: ArtifactViewerState,
    mode: ArtifactViewerKind,
    showSource: Boolean,
    versionId: String,
    connected: Boolean,
    connecting: Boolean,
    machineLabel: String,
) {
    val colors = GoatTheme.colors
    val content: @Composable () -> Unit = {
        when (val textState = viewer.text) {
            ArtifactTextState.Loading -> {
                Row(
                    modifier = Modifier.padding(vertical = 24.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    CircularProgressIndicator(
                        color = colors.foreground,
                        strokeWidth = 2.dp,
                        modifier = Modifier.size(16.dp),
                    )
                    Text(
                        text = stringResource(R.string.artifacts_opening),
                        style = MaterialTheme.typography.bodyMedium,
                        color = colors.foregroundMuted,
                    )
                }
            }
            is ArtifactTextState.Unavailable -> {
                if (textState.message == null && !connected && connecting) {
                    Row(
                        modifier = Modifier.padding(vertical = 24.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        CircularProgressIndicator(
                            color = colors.foreground,
                            strokeWidth = 2.dp,
                            modifier = Modifier.size(16.dp),
                        )
                        Text(
                            text = stringResource(R.string.artifacts_waiting_for_connection),
                            style = MaterialTheme.typography.bodyMedium,
                            color = colors.foregroundMuted,
                        )
                    }
                } else {
                    Column(
                        modifier = Modifier.padding(vertical = 8.dp),
                        verticalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        ArtifactSourceBadge(source = ArtifactSource.Unavailable)
                        Text(
                            text = textState.message
                                ?: stringResource(R.string.artifacts_version_offline_unavailable, machineLabel),
                            style = MaterialTheme.typography.bodyMedium,
                            color = colors.foregroundMuted,
                        )
                    }
                }
            }
            is ArtifactTextState.Ready -> {
                if (showSource) {
                    ArtifactSourceText(
                        text = textState.text,
                        kind = viewer.artifact.kind,
                        title = viewer.artifact.title,
                    )
                } else {
                    when (mode) {
                        ArtifactViewerKind.SANDBOXED_HTML -> {
                            LiveVisualCard(
                                id = "artifact:$versionId",
                                html = artifactVisualHtml(viewer.artifact.kind, textState.text),
                                isFinal = true,
                                mode = LiveVisualMode.WIDE,
                                title = viewer.artifact.title,
                            )
                        }
                        ArtifactViewerKind.CHART -> {
                            NativeChartCard(
                                rawJson = textState.text,
                                isFinal = true,
                                title = viewer.artifact.title,
                            )
                        }
                        ArtifactViewerKind.MARKDOWN -> {
                            RichMarkdownDocument(
                                markdown = textState.text,
                                visualScopeId = "artifact:$versionId",
                            )
                        }
                        ArtifactViewerKind.MERMAID -> MermaidCodeBlock(code = textState.text)
                        ArtifactViewerKind.SOURCE -> {
                            ArtifactSourceText(
                                text = textState.text,
                                kind = viewer.artifact.kind,
                                title = viewer.artifact.title,
                            )
                        }
                    }
                }
            }
        }
    }

    // Unwrap self-framed renderers (NativeChartCard, LiveVisualCard and MermaidCodeBlock) to avoid card-in-card (PHIL-01).
    val isSelfFramed = (mode == ArtifactViewerKind.CHART || mode == ArtifactViewerKind.SANDBOXED_HTML || mode == ArtifactViewerKind.MERMAID) &&
        !showSource &&
        viewer.text is ArtifactTextState.Ready
    if (isSelfFramed) {
        Box(modifier = Modifier.fillMaxWidth().padding(vertical = 4.dp)) {
            content()
        }
    } else {
        Surface(
            shape = RoundedCornerShape(GoatTokens.CardRadius),
            color = colors.card,
            modifier = Modifier.fillMaxWidth(),
        ) {
            Box(modifier = Modifier.padding(16.dp)) {
                content()
            }
        }
    }
}

@Composable
internal fun ArtifactViewerBottomBar(
    showSource: Boolean,
    shareEnabled: Boolean,
    onToggleShowSource: () -> Unit,
    onOpenVersions: () -> Unit,
    onOpenShare: () -> Unit,
    onOpenMore: () -> Unit,
) {
    val colors = GoatTheme.colors
    val trackColor = if (colors.isDark) colors.card else colors.groupedCard
    val previewLabel = stringResource(R.string.notes_preview)
    val sourceLabel = stringResource(R.string.files_mode_source)
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .background(colors.screen)
            .padding(horizontal = 12.dp, vertical = 10.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.SpaceAround,
    ) {
        Row(
            modifier = Modifier
                .heightIn(min = GoatLayout.MinTouchTarget)
                .clip(RoundedCornerShape(12.dp))
                .background(trackColor)
                .border(GoatLayout.BorderWidth, colors.border, RoundedCornerShape(12.dp))
                .semantics { contentDescription = if (showSource) previewLabel else sourceLabel }
                .clickable(role = Role.Button, onClick = onToggleShowSource)
                .padding(3.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            SegmentPill(label = previewLabel, selected = !showSource)
            SegmentPill(label = sourceLabel, selected = showSource)
        }

        BottomBarAction(
            icon = Icons.AutoMirrored.Rounded.List,
            label = stringResource(R.string.artifacts_versions),
            enabled = true,
            onClick = onOpenVersions,
        )
        BottomBarAction(
            icon = Icons.Rounded.Share,
            label = stringResource(R.string.action_share),
            enabled = shareEnabled,
            onClick = onOpenShare,
        )
        BottomBarAction(
            icon = Icons.Rounded.MoreHoriz,
            label = stringResource(R.string.common_more),
            enabled = true,
            onClick = onOpenMore,
        )
    }
}

@Composable
private fun SegmentPill(label: String, selected: Boolean) {
    val colors = GoatTheme.colors
    val activeFill = if (colors.isDark) colors.groupedCard else colors.card
    val pillShape = RoundedCornerShape(9.dp)
    Box(
        modifier = Modifier
            .heightIn(min = GoatLayout.SegmentMinHeight)
            .clip(pillShape)
            .background(if (selected) activeFill else Color.Transparent, pillShape)
            .then(
                if (selected) {
                    Modifier.border(GoatLayout.HairlineWidth, colors.border, pillShape)
                } else {
                    Modifier
                },
            )
            .padding(horizontal = 10.dp, vertical = 6.dp),
        contentAlignment = Alignment.Center,
    ) {
        Text(
            text = label,
            style = MaterialTheme.typography.labelMedium.copy(
                fontWeight = if (selected) FontWeight.SemiBold else FontWeight.Medium,
            ),
            color = if (selected) colors.foreground else colors.foregroundMuted,
        )
    }
}

@Composable
private fun BottomBarAction(
    icon: ImageVector,
    label: String,
    enabled: Boolean,
    onClick: () -> Unit,
) {
    val colors = GoatTheme.colors
    val tint = if (enabled) colors.foregroundMuted else colors.foregroundMuted.copy(alpha = 0.4f)
    Column(
        modifier = Modifier
            .size(width = 56.dp, height = GoatTokens.MinTouchTarget)
            .clickable(enabled = enabled, role = Role.Button, onClick = onClick),
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.Center,
    ) {
        Icon(
            imageVector = icon,
            contentDescription = null,
            tint = tint,
            modifier = Modifier.size(18.dp),
        )
        Text(
            text = label,
            style = MaterialTheme.typography.labelSmall,
            color = tint,
            maxLines = 1,
        )
    }
}
