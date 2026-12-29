package si.goat.mobile.features.settings.pages

import android.Manifest
import android.app.NotificationManager
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.platform.LocalContext
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import androidx.lifecycle.compose.LocalLifecycleOwner
import si.goat.mobile.core.push.PhoneAlertPreferences
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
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
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import si.goat.mobile.R
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.features.settings.scheduledtasks.ScheduledList
import si.goat.mobile.features.settings.account.SettingsAccountDeleteForm
import si.goat.mobile.features.settings.SettingsAccountDeletion
import si.goat.mobile.features.settings.SettingsActions
import si.goat.mobile.features.settings.bot.SettingsAutomationOrProjectBody
import si.goat.mobile.features.settings.SettingsConfirmation
import si.goat.mobile.features.settings.SettingsNotificationPermission
import si.goat.mobile.features.settings.SettingsNotificationPrefs
import si.goat.mobile.features.settings.notifications.SettingsNotificationsCopy
import si.goat.mobile.features.settings.notifications.SettingsNotificationsModel
import si.goat.mobile.features.settings.notifications.SettingsNotificationsPlatform
import si.goat.mobile.features.settings.SettingsRoute
import si.goat.mobile.features.settings.SettingsScopeHeader
import si.goat.mobile.features.settings.SettingsScopeHeaderButton
import si.goat.mobile.features.settings.SettingsScopeSubHeaderHint
import si.goat.mobile.features.settings.SettingsSuiteLoadState
import si.goat.mobile.features.settings.SettingsSuiteUiState
import si.goat.mobile.features.settings.SettingsSuiteViewModel
import si.goat.mobile.features.settings.SettingsTarget
import si.goat.mobile.features.settings.scheduledtasks.TaskCreateButton
import si.goat.mobile.features.settings.account.account
import si.goat.mobile.features.settings.scheduledtasks.canManageTasks
import si.goat.mobile.features.settings.bot.isCustomAutomationOrProjectRoute
import si.goat.mobile.features.settings.localizedSettingsText
import si.goat.mobile.features.settings.snapshotFor
import si.goat.mobile.features.settings.memory.SettingsMemoryV2Screen
import si.goat.mobile.features.settings.notifications.rememberSettingsNotificationsCopy
import si.goat.mobile.features.settings.provideraccounts.SettingsProviderAccountsScreen
import si.goat.mobile.features.settings.bot.scheduledTaskTargets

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
    waitingCount: Int = 0,
    headerTrailing: (@Composable () -> Unit)? = null,
) {
    val state by viewModel.uiState.collectAsStateWithLifecycle()
    val colors = GoatTheme.colors
    val lifecycleOwner = LocalLifecycleOwner.current
    DisposableEffect(lifecycleOwner, viewModel) {
        var countedVisible = false
        fun setVisible(visible: Boolean) {
            if (countedVisible == visible) return
            countedVisible = visible
            viewModel.setScreenVisible(visible)
        }
        if (lifecycleOwner.lifecycle.currentState.isAtLeast(Lifecycle.State.STARTED)) {
            setVisible(true)
        }
        val observer = LifecycleEventObserver { _, event ->
            when (event) {
                Lifecycle.Event.ON_START -> setVisible(true)
                Lifecycle.Event.ON_STOP -> setVisible(false)
                else -> Unit
            }
        }
        lifecycleOwner.lifecycle.addObserver(observer)
        onDispose {
            lifecycleOwner.lifecycle.removeObserver(observer)
            setVisible(false)
        }
    }
    // Both pages show something the person may just have changed outside the app: the permission or a browser sign-in.
    if (route == SettingsRoute.NOTIFICATIONS || route == SettingsRoute.CONNECTORS || route == SettingsRoute.AGENT_APPROVALS) {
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
    val local = if (route == SettingsRoute.NOTIFICATIONS && viewModel.useDeviceAlertPreferences) {
        rememberLocalNotifications(onChanged = { viewModel.refreshIfLoaded(reloadRemote = false) })
    } else null
    LaunchedEffect(viewModel, route) {
        if (viewModel.uiState.value.loadState is SettingsSuiteLoadState.Idle) viewModel.load()
        else viewModel.refreshIfLoaded(
            reloadRemote = route == SettingsRoute.PAIRED_HOSTS || route == SettingsRoute.HUB_DEVICES,
        )
    }
    val notificationsCopy = if (route == SettingsRoute.NOTIFICATIONS) rememberSettingsNotificationsCopy() else SettingsNotificationsCopy.ENGLISH
    val page = if (route == SettingsRoute.ACCOUNT_DELETE) null else state.page(route, environmentId, notificationsCopy)
    val loadedSnapshot = state.snapshotFor(route)
    val suppressTopError = route == SettingsRoute.ACCOUNT_DELETE
    val suppressTopStatus = (route == SettingsRoute.ACCOUNT && loadedSnapshot?.account?.deleted == true) ||
        (route == SettingsRoute.NOTIFICATIONS && state.testNotificationSent)
    val title = when (route) {
        SettingsRoute.ACCOUNT_DELETE -> {
            val snapshot = (state.loadState as? SettingsSuiteLoadState.Loaded)?.snapshot
            localizedSettingsText(SettingsAccountDeletion.title(snapshot?.account?.deletionPending == true))
        }
        else -> localizedSettingsText(page?.title ?: route.title)
    }
    Column(modifier.fillMaxSize().windowInsetsPadding(WindowInsets.statusBars).navigationBarsPadding().imePadding()) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            IconButton(onClick = actions.back) {
                Icon(Icons.AutoMirrored.Rounded.ArrowBack, contentDescription = stringResource(R.string.settings_suite_back))
            }
            Text(title, Modifier.weight(1f), style = MaterialTheme.typography.titleLarge, color = colors.foreground)
            val trailing = headerTrailing ?: if (SettingsScopeHeader.isScopedRoute(route)) {
                { SettingsScopeHeaderButton(viewModel, state) }
            } else {
                null
            }
            trailing?.invoke()
            if (route == SettingsRoute.SCHEDULED_TASKS && actions.canOpen(SettingsTarget.ScheduledTaskNew)) {
                val snapshot = state.snapshotFor(route)
                if (snapshot != null) {
                    TaskCreateButton(scheduledTaskTargets(snapshot, state.effectiveScope).filter { it.canManageTasks }, actions)
                }
            }
        }
        SettingsScopeSubHeaderHint(route, state)
        // A refusal without a message reads as RN's not-saved text, never as an empty banner (N17-302).
        val notSaved = stringResource(R.string.settings_host_setting_not_saved)
        if (!suppressTopError) state.actionErrorMessage?.let { message ->
            Surface(color = colors.dangerSurface) {
                Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                    Text(localizedSettingsText(message).ifBlank { notSaved }, Modifier.weight(1f).padding(16.dp), color = colors.danger)
                    IconButton(onClick = viewModel::dismissBanners) {
                        Icon(Icons.Rounded.Close, contentDescription = stringResource(R.string.settings_suite_dismiss))
                    }
                }
            }
        }
        if (!suppressTopStatus) state.statusBannerMessage?.let { message ->
            Surface(color = colors.groupedCard) {
                Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                    Text(localizedSettingsText(message), Modifier.weight(1f).padding(16.dp), color = colors.foreground)
                    IconButton(onClick = viewModel::dismissBanners) {
                        Icon(Icons.Rounded.Close, contentDescription = stringResource(R.string.settings_suite_dismiss))
                    }
                }
            }
        }
        when (val body = settingsSubScreenBody(state, route)) {
            SettingsSubScreenBody.Loading -> Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                CircularProgressIndicator()
                Text(stringResource(R.string.settings_suite_loading_settings), style = MaterialTheme.typography.bodyMedium, color = colors.foregroundMuted)
            }
            is SettingsSubScreenBody.Failed -> Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                Text(stringResource(R.string.settings_suite_load_failed), style = MaterialTheme.typography.titleMedium, color = colors.foreground)
                Text(localizedSettingsText(body.message), style = MaterialTheme.typography.bodyMedium, color = colors.foregroundMuted)
                TextButton(onClick = { viewModel.load() }) { Text(stringResource(R.string.settings_suite_retry)) }
            }
            SettingsSubScreenBody.Ready -> if (local == null) SettingsSubScreenContent(route, page, viewModel, state, actions, environmentId, waitingCount)
        }
        if (local != null && (page != null || state.loadState !is SettingsSuiteLoadState.Loading)) {
            val ui = state.pageUi().copy(notificationsCopy = notificationsCopy, testNotificationSent = local.testSent)
            val controls = localNotificationControls(local.prefs, ui)
            val sections = listOf(section(*controls.toTypedArray(), title = "GOAT Bot")) + page?.sections.orEmpty().drop(1)
            if (local.testFailed) Text(localizedSettingsText(SettingsNotificationsModel.TEST_FAILED_MESSAGE), color = colors.danger)
            SettingsPageContent(SettingsPage(route, title, sections), viewModel, actions, local)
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

internal fun settingsSubScreenBody(state: SettingsSuiteUiState, route: SettingsRoute? = null): SettingsSubScreenBody {
    // This phone's own pages need no computer, so they are drawn during the load and after a failed one.
    if (route != null && state.snapshotFor(route) != null) return SettingsSubScreenBody.Ready
    return when (val load = state.loadState) {
        SettingsSuiteLoadState.Idle, SettingsSuiteLoadState.Loading -> SettingsSubScreenBody.Loading
        is SettingsSuiteLoadState.Failed -> SettingsSubScreenBody.Failed(load.message)
        is SettingsSuiteLoadState.Loaded -> if (route == null) SettingsSubScreenBody.Ready else SettingsSubScreenBody.Loading
    }
}

@Composable
private fun SettingsSubScreenContent(
    route: SettingsRoute,
    page: SettingsPage?,
    viewModel: SettingsSuiteViewModel,
    state: SettingsSuiteUiState,
    actions: SettingsActions,
    environmentId: String? = null,
    waitingCount: Int = 0,
) {
    run {
        if (route == SettingsRoute.ACCOUNT_DELETE) {
            // RN goes back after a completed deletion; leave once per completion seen on this page.
            val seen = remember { state.deletionCompletions }
            LaunchedEffect(state.deletionCompletions) { if (state.deletionCompletions > seen) actions.back() }
            SettingsAccountDeleteForm(viewModel, state, actions)
        } else if (route == SettingsRoute.MEMORY) {
            SettingsMemoryV2Screen(viewModel = viewModel, routeEnvironmentId = environmentId)
        } else if (route == SettingsRoute.PROVIDER_ACCOUNTS) {
            SettingsProviderAccountsScreen(viewModel = viewModel, suiteState = state, routeEnvironmentId = environmentId)
        } else if (route == SettingsRoute.SCHEDULED_TASKS) {
            ScheduledList(viewModel.scheduledList, state, actions)
        } else if (isCustomAutomationOrProjectRoute(route)) {
            SettingsAutomationOrProjectBody(route, viewModel, state, actions, waitingCount)
        } else {
            page?.let { SettingsPageContent(it, viewModel, actions, routeEnvironmentId = environmentId) }
        }
    }
}

@Composable
internal fun SettingsConfirmationDialog(viewModel: SettingsSuiteViewModel, confirmation: SettingsConfirmation) {
    val colors = GoatTheme.colors
    AlertDialog(
        onDismissRequest = viewModel::cancelConfirmation,
        title = { Text(localizedSettingsText(confirmation.title)) },
        text = { Text(localizedSettingsText(confirmation.message)) },
        confirmButton = {
            TextButton(onClick = { viewModel.confirm(confirmation) }) {
                Text(localizedSettingsText(confirmation.confirmLabel), color = if (confirmation.destructive) colors.danger else colors.foreground)
            }
        },
        dismissButton = { TextButton(onClick = viewModel::cancelConfirmation) { Text(localizedSettingsText(confirmation.cancelLabel)) } },
        containerColor = colors.card,
    )
}


internal data class LocalNotifications(
    val prefs: SettingsNotificationPrefs,
    val toggle: (Boolean) -> Unit,
    val sendTest: () -> Unit,
    val testSent: Boolean,
    val testFailed: Boolean,
)

@Composable
private fun rememberLocalNotifications(onChanged: () -> Unit = {}): LocalNotifications {
    val context = LocalContext.current
    val lifecycle = LocalLifecycleOwner.current.lifecycle
    val preferences = remember(context) { PhoneAlertPreferences(context) }
    var localEnabled by remember(preferences) { mutableStateOf(preferences.enabled) }
    fun permissionGranted(): Boolean = context.getSystemService(NotificationManager::class.java)?.areNotificationsEnabled() == true
    var granted by remember { mutableStateOf(permissionGranted()) }
    val launcher = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) {
        granted = permissionGranted()
        if (granted) { preferences.enabled = true; localEnabled = true }
        onChanged()
    }
    DisposableEffect(lifecycle) {
        val observer = LifecycleEventObserver { _, event ->
            if (event == Lifecycle.Event.ON_RESUME) {
                val nextLocal = preferences.enabled
                val nextGranted = permissionGranted()
                val changed = nextLocal != localEnabled || nextGranted != granted
                localEnabled = nextLocal
                granted = nextGranted
                if (changed) onChanged()
            }
        }
        lifecycle.addObserver(observer)
        onDispose { lifecycle.removeObserver(observer) }
    }
    val onLocalAlerts: (Boolean) -> Unit = { enabled ->
        if (!enabled) { preferences.enabled = false; localEnabled = false; onChanged() }
        else if (permissionGranted()) { preferences.enabled = true; localEnabled = true; granted = true; onChanged() }
        else if (si.goat.mobile.core.push.prepareAlertPermission(context, automatic = false)) {
            launcher.launch(Manifest.permission.POST_NOTIFICATIONS)
        }
        else SettingsNotificationsPlatform.openSystemNotificationSettings(context)
    }
    var test by remember { mutableStateOf<Boolean?>(null) }
    return LocalNotifications(
        prefs = SettingsNotificationPrefs(
            botAlertsOnDevice = localEnabled,
            permission = if (granted) SettingsNotificationPermission.ENABLED else SettingsNotificationPermission.DISABLED,
        ),
        toggle = onLocalAlerts,
        sendTest = { test = si.goat.mobile.core.push.postSettingsTest(context) },
        testSent = test == true,
        testFailed = test == false,
    )
}
