package si.goat.mobile.features.settings.projectoverview.servers

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyListScope
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.KeyboardArrowRight
import androidx.compose.material.icons.rounded.Refresh
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.ViewModel
import androidx.lifecycle.ViewModelProvider
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.viewmodel.compose.viewModel
import java.util.Locale
import si.goat.mobile.designsystem.components.GoatConfirmDialog
import si.goat.mobile.designsystem.components.GoatSecondaryButton
import si.goat.mobile.designsystem.theme.GoatLayout
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatType
import si.goat.mobile.features.settings.LiveSettingsSuiteRuntimeBindings
import si.goat.mobile.features.settings.SettingsEnvironment
import si.goat.mobile.features.settings.bot.AutomationInsetSection
import si.goat.mobile.features.settings.pages.SettingsProjectCheckout
import si.goat.mobile.features.settings.projectoverview.ProjectEditAccess
import si.goat.mobile.features.settings.projectoverview.ProjectRef
import si.goat.mobile.features.settings.projectoverview.RowIcon
import si.goat.mobile.features.settings.projectoverview.SectionDivider
import si.goat.mobile.features.settings.projectoverview.SectionPadding
import si.goat.mobile.features.threads.list.ThreadHostAccessStore

@Composable
internal fun rememberProjectServersStrings(): ProjectServersStrings {
    val configuration = LocalConfiguration.current
    return remember(configuration) { ProjectServersStrings(configuration.locales[0] ?: Locale.getDefault()) }
}

/** The servers of each checkout whose computer this phone reaches itself and that has them. The host takes no such command for another one. */
@Composable
internal fun rememberProjectServers(
    checkouts: List<SettingsProjectCheckout>,
    environments: List<SettingsEnvironment>,
): Map<ProjectRef, ProjectServersViewModel> {
    val rpc = LiveSettingsSuiteRuntimeBindings.liveViewHttp ?: return emptyMap()
    val hosts by ThreadHostAccessStore.snapshot.collectAsStateWithLifecycle()
    val servers = LinkedHashMap<ProjectRef, ProjectServersViewModel>()
    for (checkout in checkouts) {
        if (hosts.byEnvironment[checkout.environmentId]?.runsProjectServers != true) continue
        val ref = ProjectRef(checkout.environmentId, checkout.id)
        key(ref) {
            val viewModel: ProjectServersViewModel = viewModel(
                key = "project-servers-${System.identityHashCode(rpc)}-$ref",
                factory = object : ViewModelProvider.Factory {
                    @Suppress("UNCHECKED_CAST") // Builds only ProjectServersViewModel.
                    override fun <T : ViewModel> create(modelClass: Class<T>): T = ProjectServersViewModel(
                        projectId = ref.projectId,
                        send = { method, params, requestId -> rpc.performLiveViewRpc(ref.environmentId, method, params, requestId) },
                    ) as T
                },
            )
            val access = ProjectEditAccess.of(environments.firstOrNull { it.id == ref.environmentId })
            // Each time the page opens, and when the computer comes back or changes what this phone may do.
            LaunchedEffect(viewModel, access) { viewModel.load(access) }
            servers[ref] = viewModel
        }
    }
    return servers
}

internal fun LazyListScope.projectServerItems(checkouts: List<SettingsProjectCheckout>, servers: Map<ProjectRef, ProjectServersViewModel>) {
    checkouts.forEach { checkout ->
        val ref = ProjectRef(checkout.environmentId, checkout.id)
        val viewModel = servers[ref] ?: return@forEach
        // One computer can hold several checkouts, and Stop all is for one of them.
        val sharesComputer = checkouts.count { it.environmentId == checkout.environmentId } > 1
        val place = if (sharesComputer) "${checkout.environmentLabel} (${checkout.workspaceRoot})" else checkout.environmentLabel
        item(key = "project-servers:$ref") {
            ProjectServersSection(viewModel, checkout.environmentLabel, place, namesPlace = checkouts.size > 1)
        }
    }
}

@Composable
internal fun ProjectServersSection(viewModel: ProjectServersViewModel, computer: String, place: String, namesPlace: Boolean) {
    val state by viewModel.uiState.collectAsStateWithLifecycle()
    if (state.isHidden) return
    val strings = rememberProjectServersStrings()
    AutomationInsetSection(title = strings.title(place.takeIf { namesPlace })) {
        ProjectServersCard(state, strings, viewModel)
    }
    state.open?.let { ProjectServerSheet(it, state, strings, computer, viewModel) }
    state.prompt?.let { prompt ->
        GoatConfirmDialog(
            title = strings.promptTitle(prompt),
            message = strings.promptBody(prompt, computer, place),
            confirmLabel = strings.promptConfirm(prompt),
            dismissLabel = strings.cancel,
            onConfirm = viewModel::agree,
            onDismiss = viewModel::dismissPrompt,
            isDanger = prompt !is ProjectServerPrompt.Keep,
        )
    }
}

@Composable
private fun ProjectServersCard(state: ProjectServersUiState, strings: ProjectServersStrings, viewModel: ProjectServersViewModel) {
    val muted = GoatTheme.colors.foregroundMuted
    val page = state.page
    if (page == null) {
        SectionPadding {
            if (state.problem == null || state.isLoading) {
                Text(strings.loading, style = GoatType.Caption, color = muted)
            } else {
                state.problem?.let { ProjectServersProblemText(it, strings) }
                GoatSecondaryButton(text = strings.retry, onClick = viewModel::refresh)
            }
        }
        return
    }
    page.servers.forEachIndexed { index, server ->
        if (index > 0) SectionDivider()
        ProjectServerRow(server, strings) { viewModel.open(server.id) }
    }
    if (page.servers.isEmpty()) SectionPadding { Text(strings.empty, style = GoatType.Caption, color = muted) }
    // The open sheet shows it beside the step that caused it.
    state.problem?.takeIf { state.open == null }?.let { problem -> SectionPadding { ProjectServersProblemText(problem, strings) } }
    SectionDivider()
    Row(
        Modifier.fillMaxWidth().padding(start = 16.dp, end = 4.dp, top = 4.dp, bottom = 4.dp),
        horizontalArrangement = Arrangement.spacedBy(8.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        if (page.readOnly) {
            Text(strings.readOnly, Modifier.weight(1f), style = GoatType.Caption, color = muted)
        } else {
            GoatSecondaryButton(
                text = strings.stopAll, onClick = viewModel::stopAll, enabled = page.canStopAll && !state.isBusy,
                modifier = Modifier.testTag("project-servers-stop-all"),
            )
            Box(Modifier.weight(1f))
        }
        RowIcon(Icons.Rounded.Refresh, strings.refresh, enabled = !state.isLoading && !state.isBusy, onClick = viewModel::refresh)
    }
}

@Composable
private fun ProjectServerRow(server: ProjectServerItem, strings: ProjectServersStrings, onOpen: () -> Unit) {
    val colors = GoatTheme.colors
    Row(
        Modifier.fillMaxWidth().heightIn(min = GoatLayout.MinTouchTarget).clickable(role = Role.Button, onClick = onOpen)
            .testTag("project-server-${server.id}").padding(horizontal = 16.dp, vertical = 10.dp),
        horizontalArrangement = Arrangement.spacedBy(12.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Text(server.name, style = GoatType.RowTitle, color = colors.foreground, maxLines = 1, overflow = TextOverflow.Ellipsis)
            ProjectServerStatus(server, strings)
            server.address?.let {
                Text(it, style = GoatType.Mono, color = colors.foregroundMuted, maxLines = 1, overflow = TextOverflow.Ellipsis)
            }
        }
        if (server.keepRunning) {
            Text(
                strings.kept, Modifier.background(colors.groupedCard, CircleShape).padding(horizontal = 9.dp, vertical = 4.dp),
                style = GoatType.Badge, color = colors.foreground, maxLines = 1,
            )
        }
        Icon(Icons.AutoMirrored.Rounded.KeyboardArrowRight, contentDescription = null, tint = colors.foregroundTertiary)
    }
}

/** The dot repeats what the word says, so nothing depends on seeing its color. */
@Composable
internal fun ProjectServerStatus(server: ProjectServerItem, strings: ProjectServersStrings) {
    val colors = GoatTheme.colors
    val dot = when (server.tone) {
        "live" -> colors.statusOnline
        "busy" -> colors.attention
        "failed" -> colors.danger
        else -> colors.foregroundTertiary
    }
    Row(horizontalArrangement = Arrangement.spacedBy(6.dp), verticalAlignment = Alignment.CenterVertically) {
        Box(Modifier.size(GoatLayout.AttentionDotSize).background(dot, CircleShape))
        Text(
            strings.status(server.status), style = GoatType.Caption,
            color = if (server.tone == "failed") colors.foreground else colors.foregroundMuted,
        )
    }
}

@Composable
internal fun ProjectServersProblemText(problem: ProjectServersProblem, strings: ProjectServersStrings) = Text(
    strings.problem(problem),
    modifier = Modifier.testTag("project-servers-problem").semantics { liveRegion = LiveRegionMode.Polite },
    style = GoatType.Caption,
    color = GoatTheme.colors.danger,
)
