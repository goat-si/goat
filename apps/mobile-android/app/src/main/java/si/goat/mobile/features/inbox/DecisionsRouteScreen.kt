package si.goat.mobile.features.inbox

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.statusBars
import androidx.compose.foundation.layout.navigationBars
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import androidx.lifecycle.ViewModel
import androidx.lifecycle.ViewModelProvider
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.viewModelScope
import androidx.lifecycle.viewmodel.compose.viewModel
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.R
import si.goat.mobile.features.prs.review.ReviewAndDecisionsViewModel
import si.goat.mobile.features.settings.SettingsRoute
import si.goat.mobile.features.settings.pages.SettingsSubScreen
import si.goat.mobile.features.settings.rememberSettingsActions
import si.goat.mobile.features.settings.rememberSettingsSuiteViewModel
import si.goat.mobile.navigation.DecisionTargetRoute
import si.goat.mobile.navigation.GoatDecisionTarget
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.navigation.GoatThreadTarget
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.designsystem.components.GoatInboxActionCard
import si.goat.mobile.designsystem.components.GoatInboxActionPill
import si.goat.mobile.designsystem.components.GoatInboxLoadingSkeleton
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.navigation.WorkspaceHeaderIconButton
import si.goat.mobile.features.bots.LocalMarkdownClient
import androidx.compose.runtime.CompositionLocalProvider

/** RN Stack.tsx:708-712, DecisionsRouteScreen.tsx:44-302, and SettingsDecisionInboxRouteScreen.tsx:61-245. */
internal fun GoatDestinationRegistry.registerInboxDestinations(client: GoatCoreClient) {
    register(GoatRouteName.Decisions) { route ->
        CompositionLocalProvider(LocalMarkdownClient provides client) { DecisionsRouteScreen(client, (route as? DecisionTargetRoute)?.target) }
    }
    register(GoatRouteName.SettingsDecisionInbox) {
        CompositionLocalProvider(LocalMarkdownClient provides client) { LiveDecisionHistoryRoute(client) }
    }
}

@Composable
private fun LiveDecisionHistoryRoute(coreClient: GoatCoreClient) {
    val navigator = LocalGoatNavigator.current
    val workspace by coreClient.workspace.collectAsStateWithLifecycle()
    val environments = remember(workspace.hosts) {
        workspace.hosts.map { host ->
            DecisionEnvironment(
                environmentId = host.id,
                label = host.name.ifBlank { host.id },
                connected = host.isOnline,
            )
        }
    }
    val repository = remember(coreClient) { LiveReviewDecisionsRepository(coreClient) }
    val factory = remember(repository) {
        object : ViewModelProvider.Factory {
            @Suppress("UNCHECKED_CAST")
            override fun <T : ViewModel> create(modelClass: Class<T>): T =
                ReviewAndDecisionsViewModel(repository = repository, environments = environments) as T
        }
    }
    val viewModel: ReviewAndDecisionsViewModel = viewModel(factory = factory)
    LaunchedEffect(environments) {
        viewModel.setHistoryEnvironments(environments)
    }
    DecisionHistoryScreen(
        viewModel = viewModel,
        onBack = { navigator.goBack() },
        onPairMachine = {
            if (navigator.canOpen(GoatRouteName.Settings) && navigator.canOpen(GoatRouteName.SettingsEnvironmentNew)) {
                navigator.openSettings(requireNotNull(GoatRoute.settingsPageRoute(GoatRouteName.SettingsEnvironmentNew)))
            }
        },
    )
}

/** RN features/decisions/useDecisionInbox.ts:80-102,137-149 retains drafts and skip order while covered. */
private class DecisionsSession(
    client: InboxQueueClient?,
    biometricAuthorizer: InboxBiometricAuthorizer,
) : ViewModel() {
    val actions = client?.let { InboxQueueViewModel(it, viewModelScope, biometricAuthorizer = biometricAuthorizer) }
    var skipped by mutableStateOf<List<String>>(emptyList())
    var selectedId by mutableStateOf<String?>(null)

    /** The link whose request was found, and that request. The link moves the page once; Skip works after that. */
    var shownTarget by mutableStateOf<GoatDecisionTarget?>(null)
        private set
    var targetId by mutableStateOf<String?>(null)
        private set

    fun show(item: InboxQueueItem) {
        skipped = skipped - item.id
        selectedId = item.id
    }

    fun showTarget(target: GoatDecisionTarget, item: InboxQueueItem) {
        if (shownTarget == target) return
        shownTarget = target
        targetId = item.id
        show(item)
    }

    fun skip(item: InboxQueueItem, items: List<InboxQueueItem>) {
        skipped = skipped.filterNot { it == item.id } + item.id
        selectedId = (items.filterNot { it.id in skipped } + skipped.mapNotNull { id -> items.find { it.id == id } })
            .firstOrNull()?.id
    }
}

/** RN features/decisions/DecisionsRouteScreen.tsx:44-302; session survives a covering route. */
@Composable
internal fun DecisionsRouteScreen(coreClient: GoatCoreClient, target: GoatDecisionTarget? = null) {
    val navigator = LocalGoatNavigator.current
    val biometricAuthorizer = LocalInboxBiometricAuthorizer.current
    val client = coreClient as? InboxQueueClient
    val factory = remember(client, biometricAuthorizer) {
        object : ViewModelProvider.Factory {
            @Suppress("UNCHECKED_CAST")
            override fun <T : ViewModel> create(modelClass: Class<T>): T =
                DecisionsSession(client, biometricAuthorizer) as T
        }
    }
    val session: DecisionsSession = viewModel(factory = factory)
    val workspace by coreClient.workspace.collectAsStateWithLifecycle()
    val emptyQueue = remember { mutableStateOf(InboxQueueSnapshot()) }
    val rawQueue by (client?.inboxQueue?.collectAsStateWithLifecycle() ?: emptyQueue)
    // S3-02 + #6417: Exclude stale items from offline/connecting/auth-expired hosts and deduplicate fleet fan-in.
    val queue = remember(rawQueue, workspace.hosts) {
        val liveItems = inboxLiveQueueItems(rawQueue.items, workspace.hosts)
        rawQueue.copy(
            items = InboxFleetFanInDedup.deduplicateQueueItems(liveItems),
            checkingItem = rawQueue.checkingItem?.let { item -> inboxLiveQueueItems(listOf(item), workspace.hosts).firstOrNull() },
        )
    }
    val emptyActions = remember { mutableStateOf(InboxActionState()) }
    val actionState by (session.actions?.actions?.collectAsStateWithLifecycle() ?: emptyActions)
    val ordered = queue.items.filterNot { it.id in session.skipped } +
        session.skipped.mapNotNull { id -> queue.items.find { it.id == id } }
    val targetItem = target?.let { wanted -> (listOfNotNull(queue.checkingItem) + queue.items).firstOrNull { it.isRequestOf(wanted) } }
    val item = if (target != null && targetItem != null && session.shownTarget != target) targetItem
        else if (queue.isLoading && session.selectedId == null && queue.checkingItem == null) null else {
        queue.checkingItem?.takeUnless { it.id in session.skipped }
            ?: session.selectedId?.let { id -> ordered.find { it.id == id } }
            ?: ordered.firstOrNull()
    }
    LaunchedEffect(item?.id) { session.selectedId = item?.id }
    LaunchedEffect(target, targetItem?.id) { if (target != null && targetItem != null) session.showTarget(target, targetItem) }
    val targetMissing = rememberDecisionTargetMissing(target, targetItem != null || session.shownTarget == target, queue.isLoading, workspace)
    val notices = rememberDecisionNotices(coreClient, workspace, queue, actionState, item?.id)
    val canOpenThread = navigator.canOpen(GoatRouteName.Thread)
    val colors = GoatTheme.colors
    Column(Modifier.fillMaxSize().background(colors.screen).windowInsetsPadding(WindowInsets.statusBars)) {
        Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            WorkspaceHeaderIconButton(Icons.AutoMirrored.Rounded.ArrowBack, stringResource(R.string.action_back), onClick = { navigator.goBack() })
            Text(stringResource(R.string.decisions_route_title), Modifier.padding(vertical = 12.dp), style = MaterialTheme.typography.titleLarge, color = colors.foreground)
        }
        Column(Modifier.fillMaxSize().windowInsetsPadding(WindowInsets.navigationBars).verticalScroll(rememberScrollState()).padding(16.dp),
            verticalArrangement = Arrangement.spacedBy(16.dp)) {
            Text(stringResource(R.string.decisions_route_intro), color = colors.foregroundMuted)
            if (navigator.canOpen(GoatRouteName.Settings) && navigator.canOpen(GoatRouteName.SettingsDecisionInbox)) {
                GoatInboxActionPill(stringResource(R.string.decisions_route_history), false, true) {
                    navigator.navigate(requireNotNull(GoatRoute.settingsPageRoute(GoatRouteName.SettingsDecisionInbox)))
                }
            }
            if (queue.isLoading) {
                Text(stringResource(if (item == null) R.string.decisions_route_loading else R.string.decisions_route_checking_more), color = colors.foregroundMuted)
                if (item == null) GoatInboxLoadingSkeleton(stringResource(R.string.decisions_route_loading))
            }
            if (targetMissing && target != null) {
                DecisionTargetMissing(target.originRoute?.takeIf(navigator::canDraw)?.let { origin -> { navigator.selectDetail(origin); Unit } })
            }
            DecisionNoticesSection(
                notices = notices,
                onOpenThread = if (canOpenThread) navigator::openInboxThread else null,
                onOpenMachine = decisionMachineOpener(navigator, workspace.hosts.map { it.id }),
                onCheckMachine = { session.actions?.clearError(it.id) },
                onShowRequest = session::show,
                refresh = coreClient::refreshWorkspace,
            )
            if (item == null && !queue.isLoading && queue.unreachable.isEmpty() && notices.isEmpty && !targetMissing) {
                Text(stringResource(R.string.decisions_route_empty), style = MaterialTheme.typography.titleMedium, color = colors.foreground)
                Text(stringResource(R.string.decisions_route_empty_detail), color = colors.foregroundMuted)
            }
            if (queue.unreachable.isNotEmpty()) Text(stringResource(R.string.decisions_route_error), color = colors.foregroundMuted)
            queue.unreachable.forEach { Text(it.message, color = colors.foregroundMuted) }
            if (item != null && session.actions != null) {
                val actions = session.actions
                if (item.paused || item == queue.checkingItem) Text(stringResource(R.string.decisions_route_checking), color = colors.foregroundMuted)
                val countLine = if (queue.isLoading) stringResource(R.string.decisions_route_loaded, ordered.size)
                    else if (ordered.size == 1) stringResource(R.string.decisions_route_one_waiting)
                    else stringResource(R.string.decisions_route_waiting, ordered.size)
                Text(countLine, color = colors.foregroundMuted)
                Text(item.threadTitle, style = MaterialTheme.typography.titleMedium, color = colors.foreground)
                item.routing.parent?.let { Text(stringResource(R.string.decisions_route_asked_by, it), color = colors.foregroundMuted) }
                val position = ordered.indexOfFirst { it.id == item.id } + 1
                val status = if (position > 0) stringResource(R.string.decisions_route_position, position, ordered.size)
                    else stringResource(R.string.decisions_route_checking_decision)
                Text(stringResource(R.string.decisions_route_status, item.machineLabel, status), color = colors.foregroundMuted)
                if (item.routedToAgent) Text(item.routing.parent?.let { stringResource(R.string.decisions_route_parent_handling, it) }
                    ?: stringResource(R.string.decisions_route_parent_default), color = colors.foregroundMuted)
                if (item.routing.escalationBy != null && item.routing.reason != null) Text(
                    stringResource(R.string.decisions_route_handed_by, item.routing.escalationBy, item.routing.reason), color = colors.foregroundMuted)
                DecisionTargetHighlight(highlighted = target != null && session.shownTarget == target && item.id == session.targetId) {
                    GoatInboxActionCard {
                        InboxRequestBody(item.copy(paused = item.paused || item == queue.checkingItem), true, actions, actionState,
                            onApprove = { actions.approve(item, it, grouped = false) }, onOpenThread = null, decisionsRoute = true,
                            onOpenSideChat = navigator.inboxSideChatOpener())
                    }
                }
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    GoatInboxActionPill(stringResource(R.string.decisions_route_skip), false, item.id !in actionState.busy && !item.responding) { session.skip(item, queue.items) }
                    if (canOpenThread && !item.environmentId.isNullOrBlank() && item.threadId.isNotBlank()) {
                        GoatInboxActionPill(stringResource(R.string.decisions_route_thread), false, true) {
                            navigator.selectDetail(GoatRoute.Thread(GoatThreadTarget.Existing(GoatThreadRef(item.environmentId, item.threadId))))
                        }
                    }
                }
                Text(stringResource(R.string.decisions_route_attachments), style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
            }
        }
    }
}
