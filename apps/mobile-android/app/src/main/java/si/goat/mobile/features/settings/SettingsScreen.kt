package si.goat.mobile.features.settings

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBars
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material.icons.rounded.Refresh
import androidx.compose.material.icons.rounded.Settings
import androidx.compose.material.icons.rounded.Warning
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import si.goat.mobile.core.AppThemeMode
import si.goat.mobile.ui.components.GoatFeedbackBanner
import si.goat.mobile.ui.components.GoatStateCard
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

@Composable
fun SettingsScreen(
    service: SettingsService,
    biometricAuthorizer: M4CBiometricAuthorizer = FailClosedM4CBiometricAuthorizer(),
    onNavigateBack: (() -> Unit)? = null,
    onAppearanceApplied: ((AppThemeMode) -> Unit)? = null,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val vmScope = remember(service) {
        CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    }
    DisposableEffect(vmScope) { onDispose { vmScope.cancel() } }
    val viewModel = remember(service, biometricAuthorizer, vmScope) {
        SettingsViewModel(service = service, scope = vmScope, biometricAuthorizer = biometricAuthorizer)
    }
    val state by viewModel.uiState.collectAsStateWithLifecycle()

    LaunchedEffect(viewModel) {
        if (state.loadState is SettingsLoadState.Idle) {
            viewModel.load()
        }
    }

    state.pendingConfirmation?.let { pending ->
        AlertDialog(
            onDismissRequest = viewModel::cancelConfirmation,
            title = { Text(pending.title, color = colors.foreground) },
            text = { Text(pending.message, color = colors.foregroundMuted) },
            containerColor = colors.card,
            confirmButton = {
                TextButton(
                    onClick = viewModel::confirmSignOut,
                    modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                ) {
                    Text(pending.confirmButtonTitle, color = colors.danger)
                }
            },
            dismissButton = {
                TextButton(
                    onClick = viewModel::cancelConfirmation,
                    modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                ) {
                    Text("Cancel", color = colors.foreground)
                }
            },
        )
    }

    Column(
        modifier = modifier
            .fillMaxSize()
            .background(colors.screen)
            .windowInsetsPadding(WindowInsets.statusBars)
            .navigationBarsPadding(),
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .height(GoatTokens.HeaderRowHeight)
                .padding(horizontal = 8.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            if (onNavigateBack != null) {
                IconButton(onClick = onNavigateBack, modifier = Modifier.size(GoatTokens.MinTouchTarget)) {
                    Icon(Icons.AutoMirrored.Rounded.ArrowBack, contentDescription = "Back", tint = colors.foreground)
                }
            }
            Text(
                text = "Settings",
                style = MaterialTheme.typography.titleLarge,
                color = colors.foreground,
                modifier = Modifier.weight(1f).padding(horizontal = 8.dp),
            )
            IconButton(onClick = { viewModel.load() }, modifier = Modifier.size(GoatTokens.MinTouchTarget)) {
                Icon(Icons.Rounded.Refresh, contentDescription = "Refresh settings", tint = colors.foreground)
            }
        }
        HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.divider)

        when (val load = state.loadState) {
            is SettingsLoadState.Idle, is SettingsLoadState.Loading -> Column(modifier = Modifier.padding(16.dp)) {
                GoatStateCard(
                    icon = Icons.Rounded.Settings,
                    headline = "Loading settings",
                    detail = "Fetching appearance, notification privacy, and security toggles.",
                    isLoading = true,
                )
            }
            is SettingsLoadState.Failed -> Column(modifier = Modifier.padding(16.dp)) {
                GoatStateCard(
                    icon = Icons.Rounded.Warning,
                    headline = "Could not load settings",
                    detail = load.message,
                    primaryLabel = "Retry",
                    onPrimaryClick = { viewModel.load() },
                )
            }
            is SettingsLoadState.Loaded -> {
                val snapshot = load.snapshot
                LazyColumn(
                    contentPadding = PaddingValues(16.dp),
                    verticalArrangement = Arrangement.spacedBy(12.dp),
                    modifier = Modifier.fillMaxSize(),
                ) {
                    if (snapshot.isOffline) {
                        item(key = "offline") {
                            GoatFeedbackBanner(
                                message = "Offline mode — changes apply locally and sync once a host reconnects.",
                                isWarning = true,
                            )
                        }
                    }
                    state.actionErrorMessage?.let { err ->
                        item(key = "error") {
                            GoatFeedbackBanner(message = err, isDanger = true)
                        }
                    } ?: state.statusBannerMessage?.let { banner ->
                        item(key = "banner") {
                            GoatFeedbackBanner(message = banner)
                        }
                    }
                    item(key = "appearance") {
                        SettingsAppearanceCard(
                            selected = snapshot.appearance,
                            onSelect = { pref -> viewModel.updateAppearance(pref, onAppearanceApplied) },
                        )
                    }
                    item(key = "notifications") {
                        SettingsNotificationPrefsCard(
                            snapshot = snapshot,
                            onTogglePush = viewModel::setPushNotificationsEnabled,
                            onToggleQuietHours = viewModel::setQuietHoursEnabled,
                            onSelectPrivacy = viewModel::updateNotificationPrivacy,
                        )
                    }
                    item(key = "privacy") {
                        SettingsPrivacySecurityCard(
                            snapshot = snapshot,
                            isBusy = state.isMutating,
                            onToggleAgentCursor = viewModel::setShowAgentCursor,
                            onToggleBiometricLock = viewModel::setRequireBiometricLock,
                            onToggleProtectedApp = viewModel::toggleProtectedApp,
                        )
                    }
                    item(key = "account") {
                        SettingsAccountCard(
                            account = snapshot.account,
                            isBusy = state.isMutating,
                            onRequestSignOut = viewModel::requestSignOutConfirmation,
                            onSignBackIn = viewModel::signBackIn,
                        )
                    }
                }
            }
        }
    }
}
