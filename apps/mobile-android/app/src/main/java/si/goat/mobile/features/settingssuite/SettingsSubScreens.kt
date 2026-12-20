package si.goat.mobile.features.settingssuite

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.statusBars
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material.icons.rounded.Add
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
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
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

/**
 * One Settings page, drawn for its navigator route. Back pops the route (RN SettingsScreen.tsx:90); the host's
 * back router handles the system gesture.
 */
@Composable
fun SettingsSubScreen(
    viewModel: SettingsSuiteViewModel,
    route: SettingsRoute,
    actions: SettingsActions,
    modifier: Modifier = Modifier,
    environmentId: String? = null,
    headerTrailing: (@Composable () -> Unit)? = null,
) {
    val state by viewModel.uiState.collectAsStateWithLifecycle()
    val colors = GoatTheme.colors
    val lifecycleOwner = LocalLifecycleOwner.current
    LaunchedEffect(viewModel) { if (viewModel.uiState.value.loadState is SettingsSuiteLoadState.Idle) viewModel.load() }
    if (route == SettingsRoute.NOTIFICATIONS) {
        DisposableEffect(lifecycleOwner, viewModel) {
            val observer = LifecycleEventObserver { _, event ->
                if (event == Lifecycle.Event.ON_RESUME && viewModel.uiState.value.loadState is SettingsSuiteLoadState.Loaded) {
                    viewModel.load(preserveStatus = true)
                }
            }
            lifecycleOwner.lifecycle.addObserver(observer)
            onDispose { lifecycleOwner.lifecycle.removeObserver(observer) }
        }
    }
    val loadedSnapshot = (state.loadState as? SettingsSuiteLoadState.Loaded)?.snapshot
    val page = if (route == SettingsRoute.ACCOUNT_DELETE) null else state.page(route, environmentId)
    val title = when (route) {
        SettingsRoute.ACCOUNT_DELETE -> {
            SettingsAccountDeletion.title(loadedSnapshot?.account?.deletionPending == true)
        }
        else -> page?.title ?: route.title
    }
    val suppressTopError = route == SettingsRoute.ACCOUNT_DELETE
    val suppressTopStatus = (route == SettingsRoute.ACCOUNT && loadedSnapshot?.account?.deleted == true) ||
        (route == SettingsRoute.NOTIFICATIONS && state.testNotificationSent)
    Column(modifier.fillMaxSize().windowInsetsPadding(WindowInsets.statusBars).navigationBarsPadding().imePadding()) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .heightIn(min = GoatTokens.HeaderRowHeight)
                .padding(end = 8.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            IconButton(onClick = actions.back) {
                Icon(Icons.AutoMirrored.Rounded.ArrowBack, contentDescription = "Back", tint = colors.foreground)
            }
            Text(title, Modifier.weight(1f), style = MaterialTheme.typography.titleLarge, color = colors.foreground)
            val trailing = headerTrailing ?: if (SettingsScopeHeader.isScopedRoute(route)) {
                { SettingsScopeHeaderButton(viewModel, state) }
            } else {
                null
            }
            trailing?.invoke()
            if (route == SettingsRoute.SCHEDULED_TASKS && actions.canOpen(SettingsTarget.ScheduledTaskNew)) {
                // RN header + (SettingsScheduledTasksRouteScreen.tsx:248-259): disabled with no environment to target.
                IconButton(
                    onClick = { actions.open(SettingsTarget.ScheduledTaskNew) },
                    enabled = loadedSnapshot != null && scheduledTaskTargets(loadedSnapshot, state.effectiveScope).isNotEmpty(),
                ) { Icon(Icons.Rounded.Add, contentDescription = "New task") }
            }
        }
        SettingsScopeSubHeaderHint(route, state)
        if (!suppressTopError) {
            state.actionErrorMessage?.let { message ->
                Surface(color = colors.dangerSurface) {
                    Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                        Text(message, Modifier.weight(1f).padding(16.dp), color = colors.danger)
                        IconButton(onClick = viewModel::dismissBanners) { Icon(Icons.Rounded.Close, contentDescription = "Dismiss") }
                    }
                }
            }
        }
        if (!suppressTopStatus) {
            state.statusBannerMessage?.let { message ->
                Surface(color = colors.groupedCard) {
                    Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                        Text(message, Modifier.weight(1f).padding(16.dp), color = colors.foreground)
                        IconButton(onClick = viewModel::dismissBanners) { Icon(Icons.Rounded.Close, contentDescription = "Dismiss") }
                    }
                }
            }
        }
        when (val body = settingsSubScreenBody(state)) {
            SettingsSubScreenBody.Loading -> Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                CircularProgressIndicator()
                Text("Loading settings", style = MaterialTheme.typography.bodyMedium, color = colors.foregroundMuted)
            }
            is SettingsSubScreenBody.Failed -> Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                Text("Could not load settings", style = MaterialTheme.typography.titleMedium, color = colors.foreground)
                Text(body.message, style = MaterialTheme.typography.bodyMedium, color = colors.foregroundMuted)
                TextButton(onClick = { viewModel.load() }) { Text("Retry") }
            }
            SettingsSubScreenBody.Ready -> SettingsSubScreenContent(route, page, viewModel, state, actions)
        }
    }
    state.pendingConfirmation?.let { SettingsConfirmationDialog(viewModel, it) }
}

/**
 * What a Settings page draws under its header. Before the snapshot loads it shows the Settings list's loading
 * and error-with-Retry states (SettingsHubScreen), never a blank page (pass-7 N8-202).
 */
internal sealed interface SettingsSubScreenBody {
    data object Loading : SettingsSubScreenBody
    data class Failed(val message: String) : SettingsSubScreenBody
    data object Ready : SettingsSubScreenBody
}

internal fun settingsSubScreenBody(state: SettingsSuiteUiState): SettingsSubScreenBody = when (val load = state.loadState) {
    SettingsSuiteLoadState.Idle, SettingsSuiteLoadState.Loading -> SettingsSubScreenBody.Loading
    is SettingsSuiteLoadState.Failed -> SettingsSubScreenBody.Failed(load.message)
    is SettingsSuiteLoadState.Loaded -> SettingsSubScreenBody.Ready
}

@Composable
private fun SettingsSubScreenContent(
    route: SettingsRoute,
    page: SettingsPage?,
    viewModel: SettingsSuiteViewModel,
    state: SettingsSuiteUiState,
    actions: SettingsActions,
) {
    run {
        if (route == SettingsRoute.ACCOUNT_DELETE) {
            // RN goes back after a completed deletion; leave once per completion seen on this page.
            val seen = remember { state.deletionCompletions }
            LaunchedEffect(state.deletionCompletions) { if (state.deletionCompletions > seen) actions.back() }
            SettingsAccountDeleteForm(viewModel, state)
        } else if (isCustomAutomationOrProjectRoute(route)) {
            SettingsAutomationOrProjectBody(route, viewModel, state, actions)
        } else {
            page?.let { SettingsPageContent(it, viewModel, actions) }
        }
    }
}

@Composable
internal fun SettingsConfirmationDialog(viewModel: SettingsSuiteViewModel, confirmation: SettingsConfirmation) {
    val colors = GoatTheme.colors
    AlertDialog(
        onDismissRequest = viewModel::cancelConfirmation,
        title = { Text(confirmation.title) },
        text = { Text(confirmation.message) },
        confirmButton = {
            TextButton(onClick = { viewModel.confirm(confirmation) }) {
                Text(confirmation.confirmLabel, color = if (confirmation.destructive) colors.danger else colors.foreground)
            }
        },
        dismissButton = { TextButton(onClick = viewModel::cancelConfirmation) { Text(confirmation.cancelLabel) } },
        containerColor = colors.card,
    )
}

