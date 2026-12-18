package si.goat.mobile.ui.features.thread

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Code
import androidx.compose.material.icons.outlined.Description
import androidx.compose.material.icons.outlined.Image
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.unit.dp
import si.goat.mobile.core.AttachmentKind
import si.goat.mobile.core.ComposerModelOption
import si.goat.mobile.core.ComposerSelection
import si.goat.mobile.ui.components.GoatFilterPill
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun ComposerModelPickerSheet(
    models: List<ComposerModelOption>,
    selection: ComposerSelection,
    onSelect: (ComposerSelection) -> Unit,
    onDismiss: () -> Unit,
) {
    val colors = GoatTheme.colors
    val activeModel = models.find { it.id == selection.modelId } ?: models.firstOrNull()
    ModalBottomSheet(
        onDismissRequest = onDismiss,
        containerColor = colors.card,
        shape = RoundedCornerShape(topStart = GoatTokens.SheetRadius, topEnd = GoatTokens.SheetRadius),
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 16.dp)
                .padding(bottom = 24.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Text(
                text = "Model, effort & mode",
                style = MaterialTheme.typography.titleLarge,
                color = colors.foreground,
            )

            Text(text = "Model", style = MaterialTheme.typography.labelLarge, color = colors.foregroundMuted)
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .horizontalScroll(rememberScrollState()),
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                models.forEach { option ->
                    GoatFilterPill(
                        label = option.label,
                        selected = option.id == selection.modelId,
                        onClick = {
                            onSelect(
                                selection.copy(
                                    modelId = option.id,
                                    modelLabel = option.label,
                                    effort = option.efforts.firstOrNull { it == selection.effort }
                                        ?: option.efforts.firstOrNull()
                                        ?: selection.effort,
                                    mode = option.modes.firstOrNull { it == selection.mode }
                                        ?: option.modes.firstOrNull()
                                        ?: selection.mode,
                                ),
                            )
                        },
                    )
                }
            }

            if (activeModel != null) {
                Text(text = "Effort", style = MaterialTheme.typography.labelLarge, color = colors.foregroundMuted)
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    activeModel.efforts.forEach { effort ->
                        GoatFilterPill(
                            label = effort,
                            selected = effort == selection.effort,
                            onClick = { onSelect(selection.copy(effort = effort)) },
                        )
                    }
                }

                Text(text = "Mode", style = MaterialTheme.typography.labelLarge, color = colors.foregroundMuted)
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    activeModel.modes.forEach { mode ->
                        GoatFilterPill(
                            label = mode,
                            selected = mode == selection.mode,
                            onClick = { onSelect(selection.copy(mode = mode)) },
                        )
                    }
                }
            }
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun ComposerAttachPickerSheet(
    isPreviewDemoActive: Boolean,
    onAddAttachment: (String, AttachmentKind, String) -> Unit,
    onDismiss: () -> Unit,
) {
    val colors = GoatTheme.colors
    ModalBottomSheet(
        onDismissRequest = onDismiss,
        containerColor = colors.card,
        shape = RoundedCornerShape(topStart = GoatTokens.SheetRadius, topEnd = GoatTokens.SheetRadius),
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 16.dp)
                .padding(bottom = 24.dp),
            verticalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            Text(
                text = "Attach context",
                style = MaterialTheme.typography.titleLarge,
                color = colors.foreground,
            )
            if (!isPreviewDemoActive) {
                Text(
                    text = "Native document and photo attachments bind with the live M3-INT core runtime.",
                    style = MaterialTheme.typography.bodyMedium,
                    color = colors.foregroundMuted,
                )
            } else {
                AttachOptionRow(
                    icon = Icons.Outlined.Description,
                    title = "Workspace file (Preview)",
                    subtitle = "Attach sample source file context",
                    onClick = { onAddAttachment("WorkspaceShell.kt", AttachmentKind.FILE, "12 KB") },
                )
                AttachOptionRow(
                    icon = Icons.Outlined.Image,
                    title = "Screenshot / capture (Preview)",
                    subtitle = "Attach sample UI state capture",
                    onClick = { onAddAttachment("compose-layout.png", AttachmentKind.IMAGE, "184 KB") },
                )
                AttachOptionRow(
                    icon = Icons.Outlined.Code,
                    title = "Diff snippet (Preview)",
                    subtitle = "Attach sample staged diff summary",
                    onClick = { onAddAttachment("staged.diff", AttachmentKind.DIFF, "4 KB") },
                )
            }
        }
    }
}

@Composable
private fun AttachOptionRow(
    icon: ImageVector,
    title: String,
    subtitle: String,
    onClick: () -> Unit,
) {
    val colors = GoatTheme.colors
    Surface(
        onClick = onClick,
        shape = RoundedCornerShape(GoatTokens.CardRadius),
        color = colors.groupedCard,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(min = GoatTokens.MinTouchTarget),
    ) {
        Row(
            modifier = Modifier.padding(14.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Icon(imageVector = icon, contentDescription = null, tint = colors.foreground, modifier = Modifier.size(20.dp))
            Column {
                Text(text = title, style = MaterialTheme.typography.titleMedium, color = colors.foreground)
                Text(text = subtitle, style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
            }
        }
    }
}
