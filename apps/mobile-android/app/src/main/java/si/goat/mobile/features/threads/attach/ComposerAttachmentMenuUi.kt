package si.goat.mobile.features.threads.attach

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.defaultMinSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Folder
import androidx.compose.material.icons.outlined.Key
import androidx.compose.material.icons.outlined.Photo
import androidx.compose.material.icons.outlined.PhotoCamera
import androidx.compose.material.icons.outlined.PhotoLibrary
import androidx.compose.material.icons.rounded.Add
import androidx.compose.material.icons.rounded.Check
import androidx.compose.material.icons.rounded.Repeat
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.dismiss
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.DpOffset
import androidx.compose.ui.unit.dp
import si.goat.mobile.R
import si.goat.mobile.designsystem.theme.GoatRadius
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.designsystem.theme.GoatType
import si.goat.mobile.features.secrets.rememberSecretVaultText

/** Circular `+` composer trigger matching RN `ComposerAttachmentButton.tsx:60-76`. */
@Composable
fun ComposerPlusButton(
    enabled: Boolean,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val addAttachmentLabel = ADD_ATTACHMENT_A11Y_LABEL.resolve()
    Box(
        modifier = modifier
            .size(GoatTokens.MinTouchTarget)
            .clip(CircleShape)
            .clickable(enabled = enabled, role = Role.Button, onClick = onClick)
            .semantics { contentDescription = addAttachmentLabel },
        contentAlignment = Alignment.Center,
    ) {
        Icon(
            imageVector = Icons.Rounded.Add,
            contentDescription = null,
            tint = if (enabled) colors.foreground else colors.foregroundTertiary,
            modifier = Modifier.size(22.dp),
        )
    }
}

/** Anchored floating menu matching RN `Thread--composer-plus-menu` popover chrome. */
@Composable
fun ComposerAttachmentDropdownMenu(
    expanded: Boolean,
    items: List<ComposerAttachmentMenuItem>,
    onDismissRequest: () -> Unit,
    onSelectAction: (ComposerAttachmentMenuActionId) -> Unit,
    modifier: Modifier = Modifier,
    onAddSecret: (() -> Unit)? = null,
) {
    val colors = GoatTheme.colors
    DropdownMenu(
        expanded = expanded,
        onDismissRequest = onDismissRequest,
        offset = DpOffset(x = 0.dp, y = (-6).dp),
        shape = RoundedCornerShape(GoatRadius.PairingCard),
        containerColor = colors.card,
        tonalElevation = 0.dp,
        shadowElevation = 8.dp,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        modifier = modifier
            .widthIn(min = 232.dp, max = 288.dp)
            // TalkBack's Dismiss closes the menu like the system back gesture (RN's native menu offers both).
            .semantics { dismiss { onDismissRequest(); true } },
    ) {
        ComposerAttachmentMenuRows(
            items = items,
            onSelectAction = onSelectAction,
            onAddSecret = onAddSecret,
        )
    }
}

/** Standalone menu card body used by both [ComposerAttachmentDropdownMenu] and direct renders. */
@Composable
fun ComposerAttachmentMenuCard(
    items: List<ComposerAttachmentMenuItem>,
    onSelectAction: (ComposerAttachmentMenuActionId) -> Unit,
    modifier: Modifier = Modifier,
    onAddSecret: (() -> Unit)? = null,
) {
    val colors = GoatTheme.colors
    Surface(
        shape = RoundedCornerShape(GoatRadius.PairingCard),
        color = colors.card,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        shadowElevation = 8.dp,
        modifier = modifier.widthIn(min = 232.dp, max = 288.dp),
    ) {
        ComposerAttachmentMenuRows(
            items = items,
            onSelectAction = onSelectAction,
            onAddSecret = onAddSecret,
        )
    }
}

@Composable
private fun ComposerAttachmentMenuRows(
    items: List<ComposerAttachmentMenuItem>,
    onSelectAction: (ComposerAttachmentMenuActionId) -> Unit,
    onAddSecret: (() -> Unit)?,
) {
    val colors = GoatTheme.colors
    Column(modifier = Modifier.fillMaxWidth().padding(vertical = 8.dp)) {
        val secretRowIndex = items.indexOfFirst { it.id == ComposerAttachmentMenuActionId.PERSISTENCE }.let { if (it < 0) items.size else it }
        items.forEachIndexed { index, item ->
            if (index == secretRowIndex && onAddSecret != null) AddSecretMenuRow(onAddSecret)
            if (index > 0 && item.id == ComposerAttachmentMenuActionId.PERSISTENCE) {
                HorizontalDivider(
                    color = colors.divider,
                    thickness = 0.5.dp,
                    modifier = Modifier.padding(vertical = 4.dp),
                )
            }
            val rowEnabled = item.enabled
            val titleText = item.title.resolve()
            val subtitleText = item.subtitle?.resolve()
            val stateText = item.checked?.let {
                stringResource(if (it) R.string.a8_composer_state_on else R.string.a8_composer_state_off)
            }
            val spoken = listOfNotNull(
                titleText,
                subtitleText?.takeIf { it.isNotBlank() },
                stateText,
            ).joinToString(", ")
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .defaultMinSize(minHeight = GoatTokens.MinTouchTarget)
                    .alpha(if (rowEnabled) 1f else 0.45f)
                    .clickable(enabled = rowEnabled, role = Role.Button) {
                        onSelectAction(item.id)
                    }
                    .semantics(mergeDescendants = true) { contentDescription = spoken }
                    .padding(horizontal = 18.dp, vertical = 12.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(14.dp),
            ) {
                Icon(
                    imageVector = menuIconFor(item.id),
                    contentDescription = null,
                    tint = colors.foreground,
                    modifier = Modifier.size(22.dp),
                )
                Column(
                    modifier = Modifier.weight(1f),
                    verticalArrangement = Arrangement.spacedBy(2.dp),
                ) {
                    Text(
                        text = titleText,
                        style = GoatType.Input,
                        color = colors.foreground,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                    if (!subtitleText.isNullOrBlank()) {
                        Text(
                            text = subtitleText,
                            style = MaterialTheme.typography.bodySmall,
                            color = colors.foregroundMuted,
                            maxLines = 3,
                            overflow = TextOverflow.Ellipsis,
                        )
                    }
                }
                if (item.checked == true) {
                    Icon(
                        imageVector = Icons.Rounded.Check,
                        contentDescription = null,
                        tint = colors.foreground,
                        modifier = Modifier.size(18.dp),
                    )
                }
            }
        }
        if (secretRowIndex == items.size && onAddSecret != null) AddSecretMenuRow(onAddSecret)
    }
}

/** The secret row after the attachments. It is no [ComposerAttachmentMenuActionId], because it attaches nothing. */
@Composable
private fun AddSecretMenuRow(onClick: () -> Unit) {
    val colors = GoatTheme.colors
    val text = rememberSecretVaultText()
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .defaultMinSize(minHeight = GoatTokens.MinTouchTarget)
            .clickable(role = Role.Button, onClick = onClick)
            .semantics(mergeDescendants = true) { contentDescription = text.addSecret + ", " + text.addSecretSubtitle }
            .padding(horizontal = 18.dp, vertical = 12.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(14.dp),
    ) {
        Icon(Icons.Outlined.Key, contentDescription = null, tint = colors.foreground, modifier = Modifier.size(22.dp))
        Column(modifier = Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Text(text.addSecret, style = GoatType.Input, color = colors.foreground, maxLines = 1, overflow = TextOverflow.Ellipsis)
            Text(text.addSecretSubtitle, style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
        }
    }
}

/** Matches RN ComposerAttachmentButton.tsx icons: photo -> Photo, photo.on.rectangle -> PhotoLibrary. */
internal fun menuIconFor(id: ComposerAttachmentMenuActionId): ImageVector = when (id) {
    ComposerAttachmentMenuActionId.PHOTOS -> Icons.Outlined.Photo
    ComposerAttachmentMenuActionId.CAMERA -> Icons.Outlined.PhotoCamera
    ComposerAttachmentMenuActionId.FILES -> Icons.Outlined.Folder
    ComposerAttachmentMenuActionId.MEDIA_STUDIO -> Icons.Outlined.PhotoLibrary
    ComposerAttachmentMenuActionId.PERSISTENCE -> Icons.Rounded.Repeat
}

/** RN-parity alert dialog for attachment errors and camera permission/availability refusals. */
@Composable
fun ComposerAttachmentAlertDialog(
    dialog: ComposerAttachDialogState,
    onDismiss: () -> Unit,
    onOpenSettings: () -> Unit,
) {
    val colors = GoatTheme.colors
    AlertDialog(
        onDismissRequest = onDismiss,
        containerColor = colors.card,
        titleContentColor = colors.foreground,
        textContentColor = colors.foregroundMuted,
        shape = RoundedCornerShape(GoatTokens.PairingCardRadius),
        title = {
            Text(
                text = dialog.title.resolve(),
                style = MaterialTheme.typography.titleLarge,
                color = colors.foreground,
            )
        },
        text = {
            Text(
                text = dialog.message.resolve(),
                style = MaterialTheme.typography.bodyMedium,
                color = colors.foregroundMuted,
            )
        },
        confirmButton = {
            TextButton(
                onClick = if (dialog.opensAppSettings) onOpenSettings else onDismiss,
                modifier = Modifier.defaultMinSize(minHeight = GoatTokens.MinTouchTarget),
            ) {
                Text(
                    text = dialog.primaryActionLabel.resolve(),
                    style = MaterialTheme.typography.labelLarge,
                    color = colors.foreground,
                )
            }
        },
        dismissButton = dialog.secondaryActionLabel?.let { cancelLabel ->
            {
                TextButton(
                    onClick = onDismiss,
                    modifier = Modifier.defaultMinSize(minHeight = GoatTokens.MinTouchTarget),
                ) {
                    Text(
                        text = cancelLabel.resolve(),
                        style = MaterialTheme.typography.labelLarge,
                        color = colors.foregroundMuted,
                    )
                }
            }
        },
    )
}
