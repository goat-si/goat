package si.goat.mobile.features.liveview.devicepreview

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.defaultMinSize
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material.icons.outlined.Info
import androidx.compose.material.icons.rounded.Check
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material.icons.rounded.FilterNone
import androidx.compose.material.icons.rounded.MoreHoriz
import androidx.compose.material.icons.rounded.PowerSettingsNew
import androidx.compose.material.icons.rounded.Refresh
import androidx.compose.material.icons.rounded.RotateRight
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import si.goat.mobile.R
import si.goat.mobile.designsystem.components.GoatSelectionContainer
import si.goat.mobile.features.liveview.overlay.resolve
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens

private val MenuIconSize: Dp = 18.dp

/**
 * RN `DeviceOptionsMenu` + `controls` (`DevicePreviewRouteScreen.tsx:167-286`).
 */
@Composable
internal fun DeviceOptions(state: DevicePreviewUiState, viewModel: DevicePreviewViewModel) {
    var expanded by remember { mutableStateOf(false) }
    val colors = GoatTheme.colors
    val capabilities = state.selected?.capabilities

    Box {
        DevicePreviewBarButton(
            Icons.Rounded.MoreHoriz,
            stringResource(R.string.w11f_device_options),
            enabled = true,
        ) { expanded = true }
        DropdownMenu(
            expanded = expanded,
            onDismissRequest = { expanded = false },
            shape = RoundedCornerShape(GoatTokens.CardRadius),
            containerColor = colors.card,
            border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        ) {
            if (state.previews.size > 1) {
                Text(
                    text = stringResource(R.string.w11f_device_devices),
                    fontSize = 12.sp,
                    lineHeight = 16.sp,
                    fontWeight = FontWeight.Medium,
                    color = colors.foregroundMuted,
                    modifier = Modifier.padding(horizontal = 16.dp, vertical = 6.dp),
                )
                state.previews.forEach { preview ->
                    DevicePickerMenuItem(
                        preview = preview,
                        selected = preview.key == state.selected?.key,
                        onClick = {
                            expanded = false
                            viewModel.selectDevice(preview.key)
                        },
                    )
                }
                HorizontalDivider(color = colors.divider)
            }
            // RN DevicePreviewRouteScreen.tsx:168-180: Retry {label} for each failed host when supported.
            state.failedHostsToRetry.forEach { host ->
                DeviceMenuItem(
                    label = stringResource(R.string.w11f_device_retry_host, host.label),
                    icon = Icons.Rounded.Refresh,
                    enabled = true,
                ) {
                    expanded = false
                    viewModel.retryHost(host.id)
                }
            }
            // RN DevicePreviewRouteScreen.tsx:181-192: Check device tool versions when supported.
            if (state.canCheckDeviceToolVersions) {
                DeviceMenuItem(
                    label = stringResource(R.string.w11f_device_check_tool_versions),
                    icon = Icons.Rounded.Refresh,
                    enabled = true,
                ) {
                    expanded = false
                    viewModel.checkDeviceToolVersions()
                }
            }
            // RN DevicePreviewRouteScreen.tsx:193-215: Device tool versions inspection alert.
            DeviceMenuItem(
                label = stringResource(R.string.w11f_device_tool_versions),
                icon = Icons.Outlined.Info,
                enabled = true,
            ) {
                expanded = false
                viewModel.openToolVersions()
            }
            // RN DevicePreviewRouteScreen.tsx:216-225: Reload stream, disabled when !preview || shuttingDown.
            DeviceMenuItem(
                label = stringResource(R.string.w11f_device_reload_stream),
                icon = Icons.Rounded.Refresh,
                enabled = state.canReloadStream,
            ) {
                expanded = false
                viewModel.reloadStream()
            }
            if (capabilities?.canBack == true) {
                DeviceMenuItem(
                    stringResource(R.string.w11f_device_back),
                    Icons.AutoMirrored.Rounded.ArrowBack,
                    state.canControl,
                ) {
                    expanded = false
                    viewModel.pressButton(DeviceHardwareButton.BACK)
                }
            }
            DeviceMenuItem(
                stringResource(R.string.w11f_device_app_switcher),
                Icons.Rounded.FilterNone,
                state.canControl,
            ) {
                expanded = false
                viewModel.pressButton(DeviceHardwareButton.APP_SWITCHER)
            }
            if (capabilities?.canRotate == true) {
                DeviceMenuItem(
                    stringResource(R.string.w11f_device_rotate),
                    Icons.Rounded.RotateRight,
                    state.canControl,
                ) {
                    expanded = false
                    viewModel.pressButton(DeviceHardwareButton.ROTATE)
                }
            }
            if (state.selected != null && state.canRemoveFromThread) {
                HorizontalDivider(color = colors.divider)
                DeviceMenuItem(
                    label = stringResource(R.string.b26_device_remove_from_thread),
                    icon = Icons.Rounded.Close,
                    enabled = !state.removing && !state.isViewOnly && state.blockReason == null,
                ) {
                    expanded = false
                    viewModel.removeFromThread()
                }
            }
            if (capabilities?.canShutdown == true) {
                DeviceMenuItem(
                    label = stringResource(
                        if (state.shuttingDown) R.string.w11f_device_shutting_down else R.string.w11f_device_shut_down,
                    ),
                    icon = Icons.Rounded.PowerSettingsNew,
                    enabled = !state.shuttingDown && !state.isViewOnly && state.blockReason == null,
                ) {
                    expanded = false
                    viewModel.shutdown()
                }
            }
        }
    }
}

@Composable
internal fun DeviceToolVersionsDialog(
    report: DeviceToolVersionsReport,
    onDismiss: () -> Unit,
) {
    val colors = GoatTheme.colors
    val title = stringResource(R.string.w11f_device_tool_versions)
    val okLabel = stringResource(R.string.w11f_device_ok)
    val body = report.resolveMessage()

    AlertDialog(
        onDismissRequest = onDismiss,
        containerColor = colors.card,
        titleContentColor = colors.foreground,
        textContentColor = colors.foregroundMuted,
        title = {
            Text(
                text = title,
                fontSize = 18.sp,
                lineHeight = 24.sp,
                fontWeight = FontWeight.SemiBold,
                color = colors.foreground,
                modifier = Modifier.semantics { heading() },
            )
        },
        text = {
            GoatSelectionContainer(
                modifier = Modifier.verticalScroll(rememberScrollState()),
            ) {
                Text(
                    text = body,
                    fontSize = 14.sp,
                    lineHeight = 20.sp,
                    color = colors.foregroundMuted,
                )
            }
        },
        confirmButton = {
            TextButton(
                onClick = onDismiss,
                modifier = Modifier
                    .defaultMinSize(
                        minWidth = GoatTokens.MinTouchTarget,
                        minHeight = GoatTokens.MinTouchTarget,
                    )
                    .semantics {
                        role = Role.Button
                        contentDescription = okLabel
                    },
            ) {
                Text(
                    text = okLabel,
                    fontSize = 14.sp,
                    lineHeight = 20.sp,
                    fontWeight = FontWeight.Medium,
                    color = colors.foreground,
                )
            }
        },
    )
}

@Composable
private fun DevicePickerMenuItem(preview: DevicePreview, selected: Boolean, onClick: () -> Unit) {
    val colors = GoatTheme.colors
    val displayName = preview.displayName.resolve()
    DropdownMenuItem(
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
                Text(
                    text = displayName,
                    fontSize = 15.sp,
                    lineHeight = 20.sp,
                    fontWeight = FontWeight.Medium,
                    color = colors.foreground,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
                if (preview.description.isNotEmpty()) {
                    Text(
                        text = preview.description,
                        fontSize = 13.sp,
                        lineHeight = 18.sp,
                        color = colors.foregroundMuted,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
            }
        },
        trailingIcon = if (selected) {
            { Icon(Icons.Rounded.Check, contentDescription = null, tint = colors.foreground, modifier = Modifier.size(MenuIconSize)) }
        } else {
            null
        },
        onClick = onClick,
        modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget).semantics { contentDescription = displayName },
    )
}

@Composable
private fun DeviceMenuItem(label: String, icon: ImageVector, enabled: Boolean, onClick: () -> Unit) {
    val colors = GoatTheme.colors
    val contentTint = if (enabled) colors.foreground else colors.foregroundTertiary
    DropdownMenuItem(
        text = {
            Text(
                text = label,
                fontSize = 15.sp,
                lineHeight = 20.sp,
                color = contentTint,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
        },
        leadingIcon = { Icon(icon, contentDescription = null, tint = contentTint, modifier = Modifier.size(MenuIconSize)) },
        onClick = onClick,
        enabled = enabled,
        modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget).semantics { contentDescription = label },
    )
}
