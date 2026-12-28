package si.goat.mobile.features.settings.machines

import androidx.compose.ui.res.stringResource
import si.goat.mobile.R

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.AccountCircle
import androidx.compose.material.icons.outlined.ArrowCircleUp
import androidx.compose.material.icons.outlined.Refresh
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import si.goat.mobile.designsystem.components.GoatSelectionContainer
import si.goat.mobile.designsystem.theme.GoatRadius
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.settings.SettingsActions
import si.goat.mobile.features.settings.SettingsRoute
import si.goat.mobile.features.settings.SettingsTarget
import si.goat.mobile.features.settings.localizedSettingsText
import si.goat.mobile.features.settings.pages.providers
import si.goat.mobile.features.settings.pages.SettingsSwitch

/**
 * Sections extracted from SettingsEnvironmentDetailScreen to keep files <= 600 lines:
 * - WorktreeCleanupSectionContent (RN WorktreeCleanupSection.tsx:37-199)
 * - EnvironmentGoatSection (RN SettingsEnvironmentDetailRouteScreen.tsx:409-470)
 * - EnvironmentProvidersSection (RN SettingsEnvironmentDetailRouteScreen.tsx:471-589)
 */

@Composable
internal fun DetailSectionCard(
    title: String,
    content: @Composable () -> Unit,
) {
    val colors = GoatTheme.colors
    Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
        Text(
            title,
            style = MaterialTheme.typography.labelLarge,
            color = colors.foregroundMuted,
            modifier = Modifier.padding(horizontal = 8.dp),
        )
        Surface(color = colors.card, shape = RoundedCornerShape(GoatRadius.InsetSection)) {
            Column(Modifier.fillMaxWidth()) { content() }
        }
    }
}

@Composable
internal fun DetailActionRow(
    label: String,
    disabled: Boolean = false,
    loading: Boolean = false,
    destructive: Boolean = false,
    leadingIcon: ImageVector? = null,
    onClick: () -> Unit,
) {
    val colors = GoatTheme.colors
    Row(
        Modifier
            .fillMaxWidth()
            .heightIn(min = 54.dp)
            .alpha(if (disabled) 0.45f else 1f)
            .clickable(enabled = !disabled && !loading, role = Role.Button, onClick = onClick)
            .padding(horizontal = 16.dp, vertical = 12.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        if (leadingIcon != null) {
            Icon(
                imageVector = leadingIcon,
                contentDescription = null,
                tint = if (destructive) colors.danger else colors.foreground,
                modifier = Modifier.size(20.dp),
            )
        }
        Text(
            label,
            modifier = Modifier.weight(1f),
            style = MaterialTheme.typography.bodyLarge,
            color = if (destructive) colors.danger else colors.foreground,
        )
        if (loading) CircularProgressIndicator(Modifier.size(18.dp), strokeWidth = 2.dp)
    }
}

@Composable
internal fun WorktreeCleanupSectionContent(
    detail: EnvironmentDetailData,
    viewModel: SettingsEnvironmentDetailViewModel,
) {
    val settings = detail.worktreeCleanup
    val allowed = detail.canUpdateSettings
    val preview = detail.worktreePreview
    val colors = GoatTheme.colors
    DetailSectionCard(stringResource(R.string.settings_suite_worktree_cleanup)) {
        val offLabel = stringResource(R.string.settings_suite_off)
        CleanupNumberRow(
            label = localizedSettingsText("Keep most recent worktrees"),
            value = settings.worktreeKeepRecent,
            emptyLabel = offLabel,
            enabled = allowed,
            onCommit = viewModel::updateWorktreeKeepRecent,
        )
        HorizontalDivider(color = colors.divider)
        CleanupNumberRow(
            label = localizedSettingsText("Clean up after unused days"),
            value = settings.worktreeAfterDays,
            emptyLabel = offLabel,
            enabled = allowed,
            onCommit = viewModel::updateWorktreeAfterDays,
        )
        HorizontalDivider(color = colors.divider)
        CleanupSwitchRow(
            label = localizedSettingsText("Clean up when archived"),
            subtitle = null,
            checked = settings.worktreeOnArchive,
            enabled = allowed,
            onCheckedChange = viewModel::setWorktreeOnArchive,
        )
        HorizontalDivider(color = colors.divider)
        CleanupSwitchRow(
            label = localizedSettingsText("Clean up worktrees with uncommitted changes"),
            subtitle = localizedSettingsText("A snapshot is saved first."),
            checked = settings.worktreeSnapshotChanges,
            enabled = allowed,
            onCheckedChange = viewModel::setWorktreeSnapshotChanges,
        )
        HorizontalDivider(color = colors.divider)
        CleanupNumberRow(
            label = localizedSettingsText("Keep snapshots for days"),
            value = settings.worktreeSnapshotDays,
            emptyLabel = localizedSettingsText("Until the thread is deleted"),
            enabled = allowed,
            onCommit = viewModel::updateWorktreeSnapshotDays,
        )
        HorizontalDivider(color = colors.divider)
        CleanupSwitchRow(
            label = localizedSettingsText("Preview before automatic cleanup"),
            subtitle = localizedSettingsText("Cleanup waits until you have seen what it would remove."),
            checked = settings.worktreeCleanupPreview,
            enabled = allowed,
            onCheckedChange = viewModel::setWorktreeCleanupPreview,
        )
        if (preview != null) {
            HorizontalDivider(color = colors.divider)
            Text(
                localizedSettingsText(
                    if (preview.plannedCount == 1) "1 worktree is ready to clean up."
                    else "${preview.plannedCount} worktrees are ready to clean up.",
                ),
                modifier = Modifier.padding(16.dp),
                style = MaterialTheme.typography.bodyMedium,
                color = colors.foreground,
            )
            HorizontalDivider(color = colors.divider)
            DetailActionRow(
                label = localizedSettingsText("Clean up now"),
                disabled = !allowed,
                onClick = viewModel::confirmWorktreeCleanupNow,
            )
            HorizontalDivider(color = colors.divider)
            DetailActionRow(
                label = localizedSettingsText("Turn off"),
                disabled = !allowed,
                onClick = viewModel::turnOffWorktreeCleanup,
            )
        }
    }
}

@Composable
private fun CleanupNumberRow(
    label: String,
    value: Int?,
    emptyLabel: String,
    enabled: Boolean,
    onCommit: (String) -> Boolean,
) {
    val colors = GoatTheme.colors
    var text by remember { mutableStateOf(value?.toString().orEmpty()) }
    var focused by remember { mutableStateOf(false) }
    LaunchedEffect(value, focused) {
        if (!focused) text = value?.toString().orEmpty()
    }
    fun commit() {
        if (!onCommit(text)) text = value?.toString().orEmpty()
    }
    Column(Modifier.fillMaxWidth().padding(16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Text(label, style = MaterialTheme.typography.bodyLarge, color = colors.foreground)
        OutlinedTextField(
            value = text,
            onValueChange = { text = it },
            enabled = enabled,
            singleLine = true,
            placeholder = { Text(emptyLabel) },
            keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Number, imeAction = ImeAction.Done),
            keyboardActions = KeyboardActions(onDone = { commit() }),
            modifier = Modifier
                .fillMaxWidth()
                .semantics { contentDescription = label }
                .onFocusChanged { state ->
                    if (focused && !state.isFocused) commit()
                    focused = state.isFocused
                },
        )
    }
}

@Composable
private fun CleanupSwitchRow(
    label: String,
    subtitle: String?,
    checked: Boolean,
    enabled: Boolean,
    onCheckedChange: (Boolean) -> Unit,
) {
    val colors = GoatTheme.colors
    Row(
        Modifier
            .fillMaxWidth()
            .heightIn(min = GoatTokens.MinTouchTarget)
            .toggleable(value = checked, enabled = enabled, role = Role.Switch, onValueChange = onCheckedChange)
            .padding(horizontal = 16.dp, vertical = 10.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Column(Modifier.weight(1f).padding(end = 12.dp)) {
            Text(label, style = MaterialTheme.typography.bodyLarge, color = colors.foreground)
            subtitle?.let { Text(it, style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted) }
        }
        SettingsSwitch(checked = checked, onCheckedChange = null, enabled = enabled)
    }
}

/** Host GOAT version and host-update flow (RN SettingsEnvironmentDetailRouteScreen.tsx:409-470). */
@Composable
internal fun EnvironmentGoatSection(
    state: SettingsEnvironmentDetailUiState,
    detail: EnvironmentDetailData,
    viewModel: SettingsEnvironmentDetailViewModel,
) {
    val colors = GoatTheme.colors
    val checked = state.matchingCheckedRelease
    val targetVersion = checked?.targetVersion
    val canSelfUpdate = supportsEnvironmentUpdate(detail.capabilities)
    DetailSectionCard("GOAT") {
        Column(Modifier.fillMaxWidth().padding(16.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
            Text(localizedSettingsText("Version ${detail.serverVersion}"), style = MaterialTheme.typography.bodyLarge, color = colors.foreground)
            if (state.isRunningUpdate) {
                Text(
                    localizedSettingsText(if (detail.updateState.stage == "resuming") "Restarting and reconnecting\u2026" else "Downloading update\u2026"),
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.foregroundMuted,
                )
            } else if (detail.updateState.status == "failed" && !detail.updateState.message.isNullOrBlank()) {
                Text(detail.updateState.message, style = MaterialTheme.typography.bodySmall, color = colors.danger)
            }
            if (checked != null) {
                EnvironmentUpdateResult(targetVersion, checked.report, detail.label)
            }
            if (targetVersion != null && !canSelfUpdate) {
                Text(
                    localizedSettingsText(
                        if (detail.capabilities.serverSelfUpdate == "desktop-managed") {
                            "Update the desktop app on this machine."
                        } else {
                            "Update and restart GOAT on this machine."
                        },
                    ),
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.foregroundMuted,
                )
            }
        }
        HorizontalDivider(color = colors.divider)
        DetailActionRow(
            label = stringResource(R.string.settings_suite_check_for_updates),
            disabled = state.isDisabled,
            loading = state.pendingAction == "check",
            leadingIcon = Icons.Outlined.Refresh,
            onClick = viewModel::checkForUpdates,
        )
        if (targetVersion != null && canSelfUpdate) {
            HorizontalDivider(color = colors.divider)
            DetailActionRow(
                label = localizedSettingsText("Update to $targetVersion"),
                disabled = state.isDisabled,
                loading = state.pendingAction == "server" || state.isRunningUpdate,
                leadingIcon = Icons.Outlined.ArrowCircleUp,
                onClick = viewModel::requestServerUpdate,
            )
        }
    }
}

/** What the check found. "Up to date" is shown only when the computer checked GOAT and its runtimes and found nothing. */
@Composable
private fun EnvironmentUpdateResult(targetVersion: String?, report: EnvironmentUpdateReport?, machine: String) {
    val colors = GoatTheme.colors
    val lines = buildList {
        targetVersion?.let { add(stringResource(R.string.b22_update_available, it) to false) }
        report?.runtimeUpdates?.takeIf { it.isNotEmpty() }?.let {
            add(stringResource(R.string.b22_update_runtimes, it.joinToString(", ")) to false)
        }
        report?.problem?.let { add(environmentUpdateProblemText(it, machine) to true) }
        report?.uncheckedRuntimes?.takeIf { it.isNotEmpty() }?.let {
            add(stringResource(R.string.b22_update_runtime_failed, it.joinToString(", ")) to true)
        }
        if (isEmpty()) add(stringResource(R.string.b22_update_up_to_date) to false)
    }
    lines.forEach { (text, isProblem) ->
        Text(text, style = MaterialTheme.typography.bodySmall, color = if (isProblem) colors.danger else colors.foregroundMuted)
    }
}

/** Providers section with refresh and per-provider maintenance (RN SettingsEnvironmentDetailRouteScreen.tsx:471-589). */
@Composable
internal fun EnvironmentProvidersSection(
    state: SettingsEnvironmentDetailUiState,
    detail: EnvironmentDetailData,
    viewModel: SettingsEnvironmentDetailViewModel,
    actions: SettingsActions,
) {
    val colors = GoatTheme.colors
    val providerAccountsTarget = SettingsTarget.Page(SettingsRoute.PROVIDER_ACCOUNTS)
    DetailSectionCard(stringResource(R.string.settings_suite_providers)) {
        DetailActionRow(
            label = stringResource(R.string.settings_suite_refresh_providers),
            disabled = state.isBusy || !detail.canRead,
            loading = state.pendingAction == "refresh",
            leadingIcon = Icons.Outlined.Refresh,
            onClick = viewModel::refreshProviders,
        )
        if (detail.connected && detail.providers.none { it.enabled }) {
            val allOff = detail.providers.isNotEmpty()
            HorizontalDivider(color = colors.divider)
            Text(
                stringResource(if (allOff) R.string.b22_providers_all_off else R.string.b22_providers_not_reported),
                Modifier.padding(16.dp),
                style = MaterialTheme.typography.bodyMedium,
                color = colors.foregroundMuted,
            )
        }
        detail.providers.filter { it.enabled }.forEach { provider ->
            val authSource = provider.authSourceInstanceId?.let { id ->
                detail.providers.firstOrNull { it.instanceId == id }
            }
            val siblingName = authSource?.displayName ?: authSource?.driver ?: provider.authSourceInstanceId.orEmpty()
            val name = provider.displayName ?: provider.driver
            val sharesSignIn = provider.authSourceInstanceId != null
            val signInName = if (sharesSignIn) siblingName else name
            val versionUnknown = stringResource(R.string.b22_provider_version_unknown)
            val notInstalled = stringResource(R.string.b22_provider_not_installed)
            val latest = provider.versionAdvisory?.latestVersion?.let { localizedSettingsText("Latest $it") }
            val versionLine = buildString {
                append(if (provider.installed) provider.version ?: versionUnknown else notInstalled)
                latest?.let { append(" \u00b7 $it") }
            }
            HorizontalDivider(color = colors.divider)
            Column(Modifier.fillMaxWidth().padding(16.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                Text(name, style = MaterialTheme.typography.bodyLarge.copy(fontWeight = FontWeight.Medium), color = colors.foreground)
                Text(versionLine, style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
                val updateState = provider.updateState
                if (updateState != null && updateState.status != "idle") {
                    GoatSelectionContainer {
                        Text(
                            updateState.message ?: localizedSettingsText("Update ${updateState.status}"),
                            style = MaterialTheme.typography.bodySmall,
                            color = if (updateState.status == "failed") colors.danger else colors.foregroundMuted,
                        )
                    }
                }
                provider.compatibilityMessage?.let {
                    GoatSelectionContainer {
                        Text(it, style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
                    }
                }
                (provider.unavailableReason ?: provider.message)?.let {
                    GoatSelectionContainer {
                        Text(it, style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
                    }
                }
                if (provider.needsSignIn) {
                    Text(
                        stringResource(R.string.b22_provider_sign_in_needed),
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.danger,
                    )
                }
                if (provider.needsSignIn && sharesSignIn) {
                    Text(stringResource(R.string.b22_provider_signs_in_with, siblingName), style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
                }
                if (provider.versionAdvisory?.status == "behind_latest" && !provider.versionAdvisory.canUpdate) {
                    Text(
                        localizedSettingsText("Update this provider on the environment's machine."),
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.foregroundMuted,
                    )
                }
            }
            if (provider.needsSignIn && actions.canOpen(providerAccountsTarget)) {
                HorizontalDivider(color = colors.divider)
                DetailActionRow(
                    label = stringResource(R.string.b22_provider_open_sign_in, signInName),
                    leadingIcon = Icons.Outlined.AccountCircle,
                    onClick = { actions.open(providerAccountsTarget) },
                )
            }
            if (canUpdateEnvironmentProvider(provider)) {
                HorizontalDivider(color = colors.divider)
                DetailActionRow(
                    label = localizedSettingsText("Update $name"),
                    disabled = state.isBusy || !detail.canManageProviders,
                    loading = state.pendingAction == provider.instanceId,
                    leadingIcon = Icons.Outlined.ArrowCircleUp,
                    onClick = { viewModel.updateProvider(provider) },
                )
            }
        }
    }
}
