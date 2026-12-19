package si.goat.mobile.features.mediastudio

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.Send
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material.icons.rounded.Delete
import androidx.compose.material.icons.rounded.GraphicEq
import androidx.compose.material.icons.rounded.Image
import androidx.compose.material.icons.rounded.IosShare
import androidx.compose.material.icons.rounded.Movie
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.OutlinedTextFieldDefaults
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import si.goat.mobile.ui.components.GoatFilterPill
import si.goat.mobile.ui.components.GoatSemanticBadge
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

internal fun MediaAssetKind.iconVector(): ImageVector = when (this) {
    MediaAssetKind.IMAGE -> Icons.Rounded.Image
    MediaAssetKind.VIDEO -> Icons.Rounded.Movie
    MediaAssetKind.AUDIO -> Icons.Rounded.GraphicEq
}

/** Compact active generation jobs strip with tabular progress bars (`0%..100%`) and status badges. */
@Composable
fun MediaActiveJobsSection(
    jobs: List<MediaGenerationJob>,
    onCancelJob: (String) -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    Column(modifier = modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Text("Active jobs", style = MaterialTheme.typography.titleMedium, color = colors.foreground)
            Text(jobs.size.toString(), style = GoatTokens.TabularNumericStyle, color = colors.foregroundMuted)
        }
        jobs.forEach { job ->
            MediaGenerationJobRow(job = job, onCancel = { onCancelJob(job.jobId) })
        }
    }
}

/** One generation job row showing kind, model, status badge, tabular progress bar, and cancel button. */
@Composable
fun MediaGenerationJobRow(
    job: MediaGenerationJob,
    onCancel: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val statusColor = when (job.status) {
        MediaJobStatus.QUEUED -> colors.foregroundMuted
        MediaJobStatus.RUNNING -> colors.focus
        MediaJobStatus.COMPLETED -> colors.statusOnline
        MediaJobStatus.FAILED -> colors.danger
        MediaJobStatus.CANCELLED -> colors.warning
    }
    val clampedProgress = job.progressPercent.coerceIn(0, 100)

    Surface(
        shape = RoundedCornerShape(GoatTokens.CardRadius),
        color = colors.card,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        modifier = modifier.fillMaxWidth(),
    ) {
        Column(modifier = Modifier.padding(14.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Icon(job.kind.iconVector(), contentDescription = null, tint = colors.foregroundMuted, modifier = Modifier.size(16.dp))
                Text(
                    text = "${job.modelId} · ${job.aspectRatio}",
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.foregroundMuted,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f),
                )
                GoatSemanticBadge(job.status.label, containerColor = colors.groupedCard, contentColor = statusColor)
            }

            Text(
                text = job.prompt,
                style = MaterialTheme.typography.bodyMedium,
                color = colors.foreground,
                maxLines = 2,
                overflow = TextOverflow.Ellipsis,
            )

            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                LinearProgressIndicator(
                    progress = { clampedProgress / 100f },
                    color = statusColor,
                    trackColor = colors.groupedCard,
                    modifier = Modifier.weight(1f).height(6.dp).clip(RoundedCornerShape(3.dp)),
                )
                Text(
                    text = "$clampedProgress%",
                    style = GoatTokens.TabularNumericStyle,
                    color = colors.foreground,
                    textAlign = TextAlign.End,
                    modifier = Modifier.widthIn(min = 38.dp),
                )
                if (!job.status.isTerminal) {
                    IconButton(onClick = onCancel, modifier = Modifier.size(GoatTokens.MinTouchTarget)) {
                        Icon(
                            imageVector = Icons.Rounded.Close,
                            contentDescription = "Cancel generation job ${job.jobId}",
                            tint = colors.foregroundMuted,
                            modifier = Modifier.size(18.dp),
                        )
                    }
                }
            }
        }
    }
}

/** 2-column gallery tile with kind glyph, aspect ratio pill, resolution/size in tabular digits, and export badge. */
@Composable
fun MediaAssetGridCard(
    asset: MediaAsset,
    onSelect: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val exportBadgeColor = when (asset.exportState) {
        MediaExportState.Idle -> colors.foregroundMuted
        is MediaExportState.Exporting -> colors.focus
        is MediaExportState.Exported -> colors.statusOnline
        is MediaExportState.Failed -> colors.danger
    }

    Surface(
        shape = RoundedCornerShape(GoatTokens.CardRadius),
        color = colors.card,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        modifier = modifier
            .fillMaxWidth()
            .semantics { contentDescription = "${asset.kind.label}, ${asset.aspectRatio}, ${asset.formattedResolution}" }
            .clickable(onClick = onSelect),
    ) {
        Column(modifier = Modifier.padding(10.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
            Box(
                modifier = Modifier
                    .fillMaxWidth()
                    .height(112.dp)
                    .clip(RoundedCornerShape(12.dp))
                    .background(colors.groupedCard),
            ) {
                Surface(
                    shape = RoundedCornerShape(12.dp),
                    color = Color.Transparent,
                    border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                    modifier = Modifier.matchParentSize(),
                ) {}

                Icon(
                    imageVector = asset.kind.iconVector(),
                    contentDescription = null,
                    tint = colors.foregroundMuted,
                    modifier = Modifier.size(28.dp).align(Alignment.Center),
                )

                Row(
                    modifier = Modifier.fillMaxWidth().padding(8.dp).align(Alignment.TopCenter),
                    horizontalArrangement = Arrangement.SpaceBetween,
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    GoatSemanticBadge(asset.aspectRatio, containerColor = colors.card, contentColor = colors.foreground)
                    asset.exportState.badgeLabel?.let { badge ->
                        GoatSemanticBadge(badge, containerColor = colors.card, contentColor = exportBadgeColor)
                    }
                }
            }

            Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                Text(
                    text = asset.prompt ?: asset.assetId,
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.foreground,
                    maxLines = 2,
                    overflow = TextOverflow.Ellipsis,
                )
                Row(horizontalArrangement = Arrangement.spacedBy(6.dp), verticalAlignment = Alignment.CenterVertically) {
                    Text(asset.formattedResolution, style = GoatTokens.TabularNumericStyle, color = colors.foregroundMuted, maxLines = 1)
                    Text("·", style = GoatTokens.TabularNumericStyle, color = colors.foregroundMuted)
                    Text(
                        text = MediaByteFormatter.format(asset.byteSize),
                        style = GoatTokens.TabularNumericStyle,
                        color = colors.foregroundMuted,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
            }
        }
    }
}

/** Preview Detail Sheet presenting full asset metadata, Export action, and Delete with confirmation. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun MediaAssetPreviewSheet(
    asset: MediaAsset,
    isDeleting: Boolean,
    onExport: () -> Unit,
    onRequestDelete: () -> Unit,
    onClose: () -> Unit,
) {
    val colors = GoatTheme.colors
    val isExporting = asset.exportState is MediaExportState.Exporting
    val exportStatusLabel = when (val state = asset.exportState) {
        MediaExportState.Idle -> "Not exported"
        is MediaExportState.Exporting -> "Exporting to ${state.destination}..."
        is MediaExportState.Exported -> "Exported to ${state.destination}"
        is MediaExportState.Failed -> "Failed: ${state.reason}"
    }

    ModalBottomSheet(
        onDismissRequest = onClose,
        containerColor = colors.screen,
        shape = RoundedCornerShape(topStart = GoatTokens.SheetRadius, topEnd = GoatTokens.SheetRadius),
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .verticalScroll(rememberScrollState())
                .padding(horizontal = GoatTokens.HeaderEdgePadding)
                .padding(bottom = 28.dp),
            verticalArrangement = Arrangement.spacedBy(14.dp),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.SpaceBetween,
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Text("Asset Preview", style = MaterialTheme.typography.titleLarge, color = colors.foreground)
                TextButton(onClick = onClose, modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget)) {
                    Text("Done", color = colors.foreground)
                }
            }

            Surface(
                shape = RoundedCornerShape(GoatTokens.CardRadius),
                color = colors.groupedCard,
                border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                modifier = Modifier.fillMaxWidth().height(210.dp),
            ) {
                Column(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalAlignment = Alignment.CenterHorizontally,
                    verticalArrangement = Arrangement.Center,
                ) {
                    Icon(asset.kind.iconVector(), contentDescription = null, tint = colors.foreground, modifier = Modifier.size(44.dp))
                    Spacer(modifier = Modifier.height(10.dp))
                    Text("${asset.kind.label} · ${asset.mimeType}", style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
                }
            }

            if (!asset.prompt.isNullOrEmpty()) {
                Surface(
                    shape = RoundedCornerShape(GoatTokens.CardRadius),
                    color = colors.card,
                    border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                    modifier = Modifier.fillMaxWidth(),
                ) {
                    Column(modifier = Modifier.padding(14.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                        Text("Prompt", style = MaterialTheme.typography.titleMedium, color = colors.foreground)
                        Text(asset.prompt, style = MaterialTheme.typography.bodyMedium, color = colors.foreground)
                    }
                }
            }

            Surface(
                shape = RoundedCornerShape(GoatTokens.CardRadius),
                color = colors.card,
                border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                modifier = Modifier.fillMaxWidth(),
            ) {
                Column(modifier = Modifier.padding(14.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    MetadataRow("Asset ID", asset.assetId)
                    MetadataRow("Model", asset.modelId ?: "Uploaded media")
                    MetadataRow("Source", asset.source.label)
                    MetadataRow("Aspect ratio", asset.aspectRatio)
                    MetadataRow("Resolution", asset.formattedResolution)
                    MetadataRow("File size", MediaByteFormatter.format(asset.byteSize))
                    MetadataRow("Export", exportStatusLabel)
                }
            }

            Row(modifier = Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                Button(
                    onClick = onExport,
                    enabled = !isExporting && !isDeleting,
                    shape = RoundedCornerShape(GoatTokens.CardRadius),
                    colors = ButtonDefaults.buttonColors(containerColor = colors.primary, contentColor = colors.onPrimary),
                    modifier = Modifier.weight(1f).heightIn(min = GoatTokens.MinTouchTarget),
                ) {
                    Icon(Icons.Rounded.IosShare, contentDescription = null, modifier = Modifier.size(18.dp))
                    Spacer(modifier = Modifier.width(6.dp))
                    Text(if (isExporting) "Exporting..." else "Export")
                }

                OutlinedButton(
                    onClick = onRequestDelete,
                    enabled = !isDeleting,
                    shape = RoundedCornerShape(GoatTokens.CardRadius),
                    border = BorderStroke(GoatTokens.BorderWidth, colors.dangerBorder),
                    colors = ButtonDefaults.outlinedButtonColors(contentColor = colors.danger),
                    modifier = Modifier.weight(1f).heightIn(min = GoatTokens.MinTouchTarget),
                ) {
                    Icon(Icons.Rounded.Delete, contentDescription = null, modifier = Modifier.size(18.dp))
                    Spacer(modifier = Modifier.width(6.dp))
                    Text(if (isDeleting) "Deleting..." else "Delete")
                }
            }
        }
    }
}

@Composable
private fun MetadataRow(label: String, value: String) {
    val colors = GoatTheme.colors
    Row(
        modifier = Modifier.fillMaxWidth(),
        horizontalArrangement = Arrangement.SpaceBetween,
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(label, style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
        Spacer(modifier = Modifier.width(12.dp))
        Text(
            text = value,
            style = GoatTokens.TabularNumericStyle,
            color = colors.foreground,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
    }
}

/** Sheet for composing and enqueueing a new media generation job. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun MediaGenerateSheet(
    draft: MediaGenerationDraft,
    isSubmitting: Boolean,
    errorMessage: String?,
    onDraftChange: (MediaGenerationDraft) -> Unit,
    onSubmit: () -> Unit,
    onCancel: () -> Unit,
) {
    val colors = GoatTheme.colors
    val overLimit = draft.promptCharacterCount > MAX_MEDIA_PROMPT_CHARS

    ModalBottomSheet(
        onDismissRequest = onCancel,
        containerColor = colors.screen,
        shape = RoundedCornerShape(topStart = GoatTokens.SheetRadius, topEnd = GoatTokens.SheetRadius),
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .verticalScroll(rememberScrollState())
                .padding(horizontal = GoatTokens.HeaderEdgePadding)
                .padding(bottom = 28.dp),
            verticalArrangement = Arrangement.spacedBy(14.dp),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.SpaceBetween,
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Text("Generate Media", style = MaterialTheme.typography.titleLarge, color = colors.foreground)
                TextButton(onClick = onCancel, modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget)) {
                    Text("Cancel", color = colors.foreground)
                }
            }

            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Text("Kind", style = MaterialTheme.typography.titleMedium, color = colors.foreground)
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    MediaAssetKind.entries.forEach { kind ->
                        GoatFilterPill(
                            label = kind.label,
                            selected = draft.kind == kind,
                            onClick = { onDraftChange(draft.copy(kind = kind)) },
                        )
                    }
                }
            }

            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Text("Aspect ratio", style = MaterialTheme.typography.titleMedium, color = colors.foreground)
                Row(
                    modifier = Modifier.horizontalScroll(rememberScrollState()),
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    MediaGenerationDraft.supportedAspectRatios.forEach { ratio ->
                        GoatFilterPill(
                            label = ratio,
                            selected = draft.aspectRatio == ratio,
                            onClick = { onDraftChange(draft.copy(aspectRatio = ratio)) },
                        )
                    }
                }
            }

            Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.SpaceBetween,
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Text("Prompt", style = MaterialTheme.typography.titleMedium, color = colors.foreground)
                    Text(
                        text = "${draft.promptCharacterCount}/$MAX_MEDIA_PROMPT_CHARS",
                        style = GoatTokens.TabularNumericStyle,
                        color = if (overLimit) colors.danger else colors.foregroundMuted,
                    )
                }

                OutlinedTextField(
                    value = draft.prompt,
                    onValueChange = { onDraftChange(draft.copy(prompt = it)) },
                    placeholder = { Text("Describe the image, video, or audio to generate...", color = colors.foregroundTertiary) },
                    minLines = 4,
                    maxLines = 8,
                    shape = RoundedCornerShape(14.dp),
                    colors = OutlinedTextFieldDefaults.colors(
                        focusedBorderColor = colors.focus,
                        unfocusedBorderColor = colors.border,
                        focusedContainerColor = colors.groupedCard,
                        unfocusedContainerColor = colors.groupedCard,
                        focusedTextColor = colors.foreground,
                        unfocusedTextColor = colors.foreground,
                    ),
                    modifier = Modifier.fillMaxWidth(),
                )
            }

            if (errorMessage != null) {
                Text(errorMessage, style = MaterialTheme.typography.bodySmall, color = colors.danger)
            }

            Button(
                onClick = onSubmit,
                enabled = !isSubmitting,
                shape = RoundedCornerShape(GoatTokens.CardRadius),
                colors = ButtonDefaults.buttonColors(containerColor = colors.primary, contentColor = colors.onPrimary),
                modifier = Modifier.fillMaxWidth().heightIn(min = GoatTokens.MinTouchTarget),
            ) {
                Icon(Icons.AutoMirrored.Rounded.Send, contentDescription = null, modifier = Modifier.size(18.dp))
                Spacer(modifier = Modifier.width(6.dp))
                Text(if (isSubmitting) "Queueing..." else "Generate")
            }
        }
    }
}
