package si.goat.mobile.features.settings.bot.connectapps

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.CloudOff
import androidx.compose.material.icons.outlined.Laptop
import androidx.compose.material.icons.rounded.Search
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import si.goat.mobile.R
import si.goat.mobile.designsystem.components.GoatEmptyState
import si.goat.mobile.designsystem.components.GoatErrorState
import si.goat.mobile.designsystem.components.GoatLoadingSkeleton
import si.goat.mobile.designsystem.theme.GoatLayout
import si.goat.mobile.designsystem.theme.GoatRadius
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatType
import si.goat.mobile.features.settings.provideraccounts.ConnectorBrandChip

/** From this font scale on, the button goes under the text, so neither squeezes the other. */
private const val STACKED_FONT_SCALE = 1.3f

@Composable
internal fun ConnectAppsList(
    state: ConnectAppsUiState, controller: ConnectAppsController, onApp: (ConnectApp) -> Unit, onAction: (ConnectApp) -> Unit,
    /** False when the page a channel is connected on does not exist here. Its row then says its state and offers nothing. */
    channelsOpen: Boolean, contentPadding: PaddingValues, modifier: Modifier = Modifier,
) {
    val computer = state.machine?.label.orEmpty()
    val context = LocalContext.current
    val configuration = LocalConfiguration.current
    val sections = remember(state.view, state.filter, configuration) { state.view.sections(state.filter) { context.getString(it.descriptionRes) } }
    LazyColumn(modifier, contentPadding = contentPadding, verticalArrangement = Arrangement.spacedBy(8.dp)) {
        when (state.phase) {
            ConnectAppsPhase.LOADING -> item(key = "loading") { GoatLoadingSkeleton(stringResource(R.string.connect_apps_loading), rowCount = 5) }
            ConnectAppsPhase.NO_COMPUTER -> item(key = "none") {
                GoatEmptyState(Icons.Outlined.Laptop, stringResource(R.string.connect_apps_no_computer_title), stringResource(R.string.connect_apps_no_computer_detail))
            }
            ConnectAppsPhase.OFFLINE -> item(key = "offline") {
                GoatErrorState(
                    stringResource(R.string.connect_apps_offline_title, computer), stringResource(R.string.connect_apps_offline_detail), controller::refresh,
                    retryLabel = stringResource(R.string.connect_apps_action_retry), icon = Icons.Outlined.CloudOff, iconTint = GoatTheme.colors.foregroundMuted,
                )
            }
            ConnectAppsPhase.RELAYED -> item(key = "relayed") {
                GoatEmptyState(Icons.Outlined.Laptop, stringResource(R.string.connect_apps_relayed_title, computer), stringResource(R.string.connect_apps_relayed_detail))
            }
            ConnectAppsPhase.FAILED -> item(key = "failed") {
                GoatErrorState(
                    stringResource(R.string.connect_apps_failed_title), listOfNotNull(stringResource(R.string.connect_apps_failed_detail, computer), state.failure).joinToString("\n"),
                    controller::refresh, retryLabel = stringResource(R.string.connect_apps_action_retry),
                )
            }
            ConnectAppsPhase.READY -> {
                if (sections.isEmpty()) item(key = "empty") { NothingToShow(state, controller, computer) }
                sections.forEach { section ->
                    item(key = "title-${section.kind}", contentType = "title") {
                        Text(
                            stringResource(section.kind.titleRes(state.filter.topic)), Modifier.padding(start = 4.dp, top = 12.dp).semantics { heading() },
                            style = GoatType.SectionTitle, color = GoatTheme.colors.foregroundMuted,
                        )
                    }
                    items(section.apps, key = { "app-${section.kind}-${it.id}" }, contentType = { "app" }) { app ->
                        val opens = app.channelPlatform == null || channelsOpen
                        ConnectAppRow(app, state.busyAppId != null, onOpen = if (opens) ({ onApp(app) }) else null, onAction = if (opens) ({ onAction(app) }) else null)
                    }
                }
            }
        }
    }
}

@Composable
private fun NothingToShow(state: ConnectAppsUiState, controller: ConnectAppsController, computer: String) = when {
    state.filter.query.isNotBlank() -> GoatEmptyState(
        Icons.Rounded.Search, stringResource(R.string.connect_apps_search_none_title), stringResource(R.string.connect_apps_search_none_detail),
        actionLabel = stringResource(R.string.connect_apps_search_clear), onAction = { controller.setQuery("") },
    )
    state.filter.connectedOnly -> GoatEmptyState(
        Icons.Outlined.Laptop, stringResource(R.string.connect_apps_connected_none_title), stringResource(R.string.connect_apps_connected_none_detail),
        actionLabel = stringResource(R.string.connect_apps_show_all), onAction = { controller.setConnectedOnly(false) },
    )
    else -> GoatEmptyState(
        Icons.Outlined.Laptop, stringResource(R.string.connect_apps_empty_title), stringResource(R.string.connect_apps_empty_detail, computer),
        actionLabel = stringResource(R.string.connect_apps_action_retry), onAction = controller::refresh,
    )
}

@Composable
internal fun ConnectAppRow(app: ConnectApp, busy: Boolean, onOpen: (() -> Unit)?, onAction: (() -> Unit)?) {
    val colors = GoatTheme.colors
    val stacked = LocalDensity.current.fontScale >= STACKED_FONT_SCALE
    val action = stringResource(app.action.labelRes)
    val pressable = app.action.pressable && onAction != null
    Row(
        Modifier.fillMaxWidth().clip(RoundedCornerShape(GoatRadius.Card)).background(colors.card)
            .then(if (onOpen != null) Modifier.clickable(role = Role.Button, onClick = onOpen) else Modifier.semantics(mergeDescendants = true) { })
            .heightIn(min = 64.dp).padding(start = 14.dp, end = if (stacked) 14.dp else 10.dp, top = 8.dp, bottom = 8.dp),
        verticalAlignment = if (stacked) Alignment.Top else Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        ConnectorBrandChip(app.id, size = 40.dp, bordered = false)
        Column(Modifier.weight(1f)) {
            Text(app.name, style = GoatType.RowTitle, color = colors.foreground, maxLines = if (stacked) 2 else 1, overflow = TextOverflow.Ellipsis)
            Text(stringResource(app.descriptionRes), style = GoatType.Caption, color = colors.foregroundMuted, maxLines = if (stacked) 4 else 2, overflow = TextOverflow.Ellipsis)
            if (app.needsOwnClient) Text(stringResource(R.string.connect_apps_needs_client), style = GoatType.Caption, color = colors.foregroundTertiary)
            if (stacked) ConnectAppActionPill(app, action, pressable, busy, inset = 0.dp) { onAction?.invoke() }
        }
        if (!stacked) ConnectAppActionPill(app, action, pressable, busy, inset = 4.dp) { onAction?.invoke() }
    }
}

/** A button when there is something to press, plain words when there is not. */
@Composable
private fun ConnectAppActionPill(app: ConnectApp, label: String, pressable: Boolean, busy: Boolean, inset: Dp, onClick: () -> Unit) {
    val colors = GoatTheme.colors
    if (!pressable) {
        Row(
            Modifier.heightIn(min = ConnectPillHeight).padding(horizontal = inset), verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            if (app.state == ConnectAppState.CONNECTED) Box(Modifier.size(6.dp).clip(CircleShape).background(colors.statusOnline))
            Text(label, style = GoatType.Pill, color = colors.foregroundMuted, maxLines = 1)
        }
        return
    }
    val attention = app.reconfirm || app.needsReauth || app.state == ConnectAppState.SIGN_IN_AGAIN || app.state == ConnectAppState.PENDING_APPROVAL || app.state == ConnectAppState.NEEDS_RECONSENT
    val spoken = stringResource(R.string.connect_apps_row_action, app.name, label)
    Box(
        Modifier.heightIn(min = GoatLayout.MinTouchTarget).clip(CircleShape).semantics { contentDescription = spoken }
            .clickable(enabled = !busy, role = Role.Button, onClick = onClick),
        contentAlignment = Alignment.Center,
    ) {
        Box(
            Modifier.heightIn(min = ConnectPillHeight).clip(CircleShape).background(if (attention) colors.attentionSurface else colors.groupedCard).padding(horizontal = 14.dp, vertical = 6.dp),
            contentAlignment = Alignment.Center,
        ) {
            Text(label, style = GoatType.Pill, color = if (attention) colors.attention else colors.foreground, maxLines = 1)
        }
    }
}
