package si.goat.mobile.features.settings.bot.connectapps

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.WindowInsetsSides
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.only
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawing
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material.icons.outlined.ExpandMore
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material3.Icon
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LifecycleEventEffect
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import si.goat.mobile.R
import si.goat.mobile.core.transport.FleetStatus
import si.goat.mobile.designsystem.components.GoatWorkspaceSearchField
import si.goat.mobile.designsystem.components.fleet.FleetSwitcherSheet
import si.goat.mobile.designsystem.components.goatFloatingSurface
import si.goat.mobile.designsystem.theme.GoatLayout
import si.goat.mobile.designsystem.theme.GoatRadius
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatType
import si.goat.mobile.designsystem.theme.iconMuted
import si.goat.mobile.features.settings.SettingsRoute
import si.goat.mobile.features.settings.bot.ConnectorOAuthReturns
import si.goat.mobile.features.threads.list.ThreadsSearchFieldState

/** The visual height of a pill inside its 48dp touch box. */
internal val ConnectPillHeight = 34.dp

/**
 * Connect apps over the whole window, the same from Settings and from the Bots tab. [onOpenSettings] opens the page a channel is
 * connected on; null when that page does not exist here, and then nothing offers it.
 */
@Composable
internal fun ConnectAppsSheet(controller: ConnectAppsController, onClose: () -> Unit, onOpenSettings: ((SettingsRoute) -> Unit)?) {
    val close = {
        controller.closed()
        onClose()
    }
    Dialog(onDismissRequest = { if (!controller.back()) close() }, properties = DialogProperties(usePlatformDefaultWidth = false, decorFitsSystemWindows = false)) {
        Surface(Modifier.fillMaxSize(), color = GoatTheme.colors.screen, tonalElevation = 0.dp) {
            ConnectAppsScreen(controller, close, onOpenSettings?.let { open -> { route -> close(); open(route) } })
        }
    }
}

@Composable
internal fun ConnectAppsScreen(controller: ConnectAppsController, onClose: () -> Unit, onOpenSettings: ((SettingsRoute) -> Unit)?) {
    val state by controller.state.collectAsStateWithLifecycle()
    var pickingComputer by remember { mutableStateOf(false) }
    LaunchedEffect(controller, state.machineId) { controller.refresh() }
    LaunchedEffect(controller) {
        ConnectorOAuthReturns.result.collect { returned ->
            if (returned != null) {
                controller.signInReturned(returned.outcome)
                ConnectorOAuthReturns.consume(returned)
            }
        }
    }
    LifecycleEventEffect(Lifecycle.Event.ON_RESUME) { controller.resumed() }
    BackHandler(enabled = state.openAppId != null || state.setupAppId != null || state.filter.connectedOnly) { controller.back() }

    val onApp: (ConnectApp) -> Unit = { app -> if (app.channelPlatform != null) onOpenSettings?.invoke(app.settingsRoute) else controller.open(app.id) }
    val onAction: (ConnectApp) -> Unit = { app -> if (app.channelPlatform != null) onOpenSettings?.invoke(app.settingsRoute) else controller.act(app) }
    val setup = state.setupApp
    val open = state.openApp
    Column(Modifier.fillMaxSize().windowInsetsPadding(WindowInsets.safeDrawing.only(WindowInsetsSides.Top + WindowInsetsSides.Horizontal))) {
        when {
            setup != null -> {
                ConnectAppsTopBar(setup.name, back = true, onBack = { controller.back() })
                ConnectAppsNoticeLine(state.notice)
                OwnClientSetup(setup, state.machine?.label.orEmpty(), state.busyAppId != null, controller, Modifier.weight(1f))
            }
            open != null -> {
                ConnectAppsTopBar(open.name, back = true, onBack = { controller.back() })
                ConnectAppsNoticeLine(state.notice)
                ConnectAppPage(open, state, controller, onOpenSettings, Modifier.weight(1f))
            }
            else -> {
                ConnectAppsTopBar(stringResource(R.string.connect_apps_title), back = false, onBack = onClose) {
                    if (state.phase == ConnectAppsPhase.READY) ConnectedCount(state.view.connectedCount, state.filter.connectedOnly) { controller.setConnectedOnly(!state.filter.connectedOnly) }
                }
                ConnectAppsNarrowing(state, onPickComputer = { pickingComputer = true }, onTopic = controller::setTopic)
                ConnectAppsNoticeLine(state.notice)
                Box(Modifier.weight(1f).fillMaxWidth()) {
                    val searchable = state.phase == ConnectAppsPhase.READY && state.view.apps.isNotEmpty()
                    ConnectAppsList(
                        state, controller, onApp, onAction, onOpenSettings != null,
                        contentPadding = PaddingValues(start = 16.dp, end = 16.dp, top = 4.dp, bottom = 16.dp + if (searchable) SearchBarClearance else 0.dp),
                        // The list ends above the keyboard and the navigation bar, and its last row clears the search field.
                        modifier = Modifier.fillMaxSize().imePadding().navigationBarsPadding(),
                    )
                    if (searchable) {
                        ConnectAppsSearchBar(
                            query = state.filter.query, onQuery = controller::setQuery,
                            modifier = Modifier.align(Alignment.BottomCenter).imePadding().navigationBarsPadding().padding(horizontal = 16.dp, vertical = 8.dp),
                        )
                    }
                }
            }
        }
    }
    if (pickingComputer) {
        FleetSwitcherSheet(
            machines = state.machines, selectedId = state.machineId, onPair = null, onClose = { pickingComputer = false },
            onSelect = { id ->
                pickingComputer = false
                if (id != null) controller.selectMachine(id)
            },
        )
    }
    val consentApp = state.consentApp
    val recipient = state.consentRecipient
    if (consentApp != null && recipient != null) {
        GoogleDataConsent(
            consentApp, recipient, onAgree = controller::agree, onCancel = controller::declineConsent, onPaidKey = controller::confirmPaidKey,
            onChooseAi = onOpenSettings?.let { open -> { controller.declineConsent(); open(SettingsRoute.GOAT_BOT) } },
        )
    }
}

/** Where a channel is connected: GitHub with the computer's source control, the messengers with the channels. */
internal val ConnectApp.settingsRoute: SettingsRoute get() = if (channelPlatform == "github") SettingsRoute.SOURCE_CONTROL else SettingsRoute.CHANNELS

private val SearchBarClearance = 64.dp

@Composable
private fun ConnectAppsTopBar(title: String, back: Boolean, onBack: () -> Unit, trailing: @Composable () -> Unit = {}) {
    val colors = GoatTheme.colors
    val label = stringResource(if (back) R.string.connect_apps_back else R.string.connect_apps_close)
    Row(
        Modifier.fillMaxWidth().heightIn(min = GoatLayout.HeaderHeight).padding(start = 4.dp, end = 16.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(4.dp),
    ) {
        Box(
            Modifier.size(GoatLayout.MinTouchTarget).clip(CircleShape).semantics { contentDescription = label }.clickable(role = Role.Button, onClick = onBack),
            contentAlignment = Alignment.Center,
        ) {
            Icon(if (back) Icons.AutoMirrored.Rounded.ArrowBack else Icons.Rounded.Close, null, Modifier.size(22.dp), tint = colors.foreground)
        }
        Text(
            title, Modifier.weight(1f).semantics { heading() }, style = GoatType.HeaderTitle, color = colors.foreground,
            maxLines = 1, overflow = TextOverflow.Ellipsis,
        )
        trailing()
    }
}

/** How many apps work, and the way to see only those. */
@Composable
private fun ConnectedCount(count: Int, on: Boolean, onClick: () -> Unit) = ConnectPill(stringResource(R.string.connect_apps_connected_count, count), selected = on, onClick = onClick)

/** A 34dp pill in a 48dp touch box. */
@Composable
internal fun ConnectPill(label: String, selected: Boolean, onClick: () -> Unit, modifier: Modifier = Modifier, role: Role = Role.Button) {
    val colors = GoatTheme.colors
    Box(
        modifier.heightIn(min = GoatLayout.MinTouchTarget).clip(RoundedCornerShape(GoatRadius.Chip)).semantics { this.selected = selected }
            .clickable(role = role, onClick = onClick),
        contentAlignment = Alignment.Center,
    ) {
        Box(
            Modifier.heightIn(min = ConnectPillHeight).clip(CircleShape).background(if (selected) colors.primary else colors.groupedCard).padding(horizontal = 14.dp, vertical = 6.dp),
            contentAlignment = Alignment.Center,
        ) {
            Text(label, style = GoatType.Chip, color = if (selected) colors.onPrimary else colors.foreground, maxLines = 1)
        }
    }
}

/** The computer these connections belong to, then what the apps are for. */
@Composable
private fun ConnectAppsNarrowing(state: ConnectAppsUiState, onPickComputer: () -> Unit, onTopic: (ConnectAppTopic?) -> Unit) {
    state.machine?.let { machine -> ComputerPill(machine.label, machine.status == FleetStatus.ONLINE, state.machines.size > 1, onPickComputer) }
    if (state.phase != ConnectAppsPhase.READY || state.view.topics.size < 2) return
    LazyRow(
        Modifier.fillMaxWidth().selectableGroup(), contentPadding = PaddingValues(horizontal = 16.dp), horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        item(key = "all") {
            ConnectPill(
                stringResource(R.string.connect_apps_topic_all), selected = state.filter.topic == null && !state.filter.connectedOnly,
                onClick = { onTopic(null) }, role = Role.RadioButton,
            )
        }
        items(state.view.topics, key = { it.wire }) { topic ->
            ConnectPill(stringResource(topic.labelRes), selected = state.filter.topic == topic, onClick = { onTopic(topic) }, role = Role.RadioButton)
        }
    }
}

@Composable
private fun ComputerPill(name: String, online: Boolean, canChange: Boolean, onClick: () -> Unit) {
    val colors = GoatTheme.colors
    val label = stringResource(if (canChange) R.string.connect_apps_computer_change else R.string.connect_apps_computer, name)
    Row(
        Modifier.padding(horizontal = 16.dp).heightIn(min = GoatLayout.MinTouchTarget).clip(CircleShape)
            .then(if (canChange) Modifier.clickable(role = Role.Button, onClick = onClick) else Modifier)
            .semantics(mergeDescendants = true) { contentDescription = label },
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Box(Modifier.size(GoatLayout.AttentionDotSize).clip(CircleShape).background(if (online) colors.statusOnline else colors.iconMuted))
        Text(name, Modifier.weight(1f, fill = false), style = GoatType.Chip, color = colors.foregroundMuted, maxLines = 1, overflow = TextOverflow.Ellipsis)
        if (canChange) Icon(Icons.Outlined.ExpandMore, null, Modifier.size(16.dp), tint = colors.foregroundMuted)
    }
}

@Composable
private fun ConnectAppsNoticeLine(notice: ConnectAppsNotice?) {
    if (notice == null) return
    val colors = GoatTheme.colors
    Column(
        Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 4.dp).clip(RoundedCornerShape(GoatRadius.SegmentedTrack))
            .background(if (notice.isError) colors.dangerSurface else colors.groupedCard).padding(horizontal = 14.dp, vertical = 10.dp)
            .semantics(mergeDescendants = true) { liveRegion = if (notice.isError) LiveRegionMode.Assertive else LiveRegionMode.Polite },
    ) {
        Text(notice.text(), style = GoatType.Chip, color = if (notice.isError) colors.danger else colors.foreground)
        notice.detail?.let { Text(it, style = GoatType.Caption, color = colors.foregroundMuted) }
    }
}

/** The search field floats over the end of the list. The keyboard edits its own copy, so a Korean syllable in the making is never replaced. */
@Composable
private fun ConnectAppsSearchBar(query: String, onQuery: (String) -> Unit, modifier: Modifier = Modifier) {
    val field = remember { ThreadsSearchFieldState(query) }
    LaunchedEffect(query) { field.queryChanged(query) }
    Box(modifier.fillMaxWidth().widthIn(max = 640.dp).goatFloatingSurface(GoatTheme.colors, RoundedCornerShape(GoatRadius.SearchField))) {
        GoatWorkspaceSearchField(
            query = field.text, placeholder = stringResource(R.string.connect_apps_search), clearContentDescription = stringResource(R.string.connect_apps_search_clear),
            onQueryChange = { field.typed(it); onQuery(it) }, onClear = { field.cleared(); onQuery("") },
        )
    }
}
