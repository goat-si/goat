package si.goat.mobile.features.threads.detail

import android.content.res.Resources
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Public
import androidx.compose.material.icons.rounded.Smartphone
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.viewmodel.compose.viewModel
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.launch
import org.json.JSONObject
import si.goat.mobile.R
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.designsystem.components.GoatConfirmDialog
import si.goat.mobile.designsystem.components.GoatPillButton
import si.goat.mobile.designsystem.theme.GoatLayout
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.liveview.overlay.BrowserFloatHiddenCards
import si.goat.mobile.features.liveview.overlay.Wave11FBrowserTab
import si.goat.mobile.features.liveview.overlay.Wave11FThreadSurfaces
import si.goat.mobile.features.liveview.overlay.formatBrowserFloatSubtitle
import si.goat.mobile.features.liveview.overlay.rememberThreadPreviewActivity
import si.goat.mobile.features.liveview.overlay.resolve
import si.goat.mobile.features.liveview.remotebrowser.AUTOMATION_RESUME
import si.goat.mobile.features.liveview.remotebrowser.AUTOMATION_STOPPED
import si.goat.mobile.features.liveview.remotebrowser.AutomationScope
import si.goat.mobile.features.liveview.remotebrowser.AutomationStopStatus
import si.goat.mobile.features.liveview.remotebrowser.AutomationStripViewModel
import si.goat.mobile.features.liveview.remotebrowser.automationRemoteMachine
import si.goat.mobile.features.liveview.remotebrowser.automationStopLabel
import si.goat.mobile.features.liveview.remotebrowser.automationTitle
import si.goat.mobile.features.liveview.remotebrowser.findActiveThreadAutomation
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.LocalGoatNavigator

/** Computer use on the thread's computer, as the status pill shows it. */
internal sealed interface ThreadComputerUse {
    data object Idle : ThreadComputerUse

    /** [target] is what the agent controls when the host named it; [apps] are the apps it may control. */
    data class Active(val target: String? = null, val apps: List<String> = emptyList(), val isStopping: Boolean = false) : ThreadComputerUse

    /** Stopped from this phone. Only the computer turns it on again. */
    data object Stopped : ThreadComputerUse
}

/** A run that did not end on Stop: the host offers to end it by force. */
internal enum class ThreadForceStop { NONE, OFFERED, STOPPING }

/**
 * Everything else that runs for the thread besides its goal and its work: computer use, browser tabs, preview devices and a run
 * that ignores Stop. The goal, the work and all of this share one pill above the composer and one sheet behind it.
 */
internal data class ThreadLiveActivity(
    val computerUse: ThreadComputerUse = ThreadComputerUse.Idle,
    val browserTabs: List<Wave11FBrowserTab> = emptyList(),
    val deviceCount: Int = 0,
    val forceStop: ThreadForceStop = ThreadForceStop.NONE,
) {
    val isShown: Boolean
        get() = computerUse != ThreadComputerUse.Idle || browserTabs.isNotEmpty() || deviceCount > 0 || forceStop != ThreadForceStop.NONE
}

/**
 * The pill's text from the longest to the shortest form. What needs the person comes first (a run that ignores Stop, computer use),
 * then the goal and the work in their own shorter forms, then the tabs and devices.
 */
internal fun threadPillTexts(line: ThreadStatusLineState, activity: ThreadLiveActivity, resources: Resources): List<String> {
    val first = listOfNotNull(
        resources.getString(R.string.b40_pill_not_responding).takeIf { activity.forceStop != ThreadForceStop.NONE },
        when (val use = activity.computerUse) {
            is ThreadComputerUse.Active -> automationTitle(use.target).resolve(resources)
            ThreadComputerUse.Stopped -> AUTOMATION_STOPPED.resolve(resources)
            ThreadComputerUse.Idle -> null
        },
    )
    val last = listOfNotNull(
        activity.browserTabs.size.takeIf { it > 0 }?.let { resources.getString(R.string.secondary_ux_browser_open_status, it) },
        activity.deviceCount.takeIf { it > 0 }?.let { resources.getQuantityString(R.plurals.b40_pill_devices, it, it) },
    )
    val lineForms: List<String?> = if (line.isShown) line.texts(resources).filter(String::isNotBlank).ifEmpty { listOf(null) } else listOf(null)
    val forms = lineForms.map { (first + listOfNotNull(it) + last).joinToString(" · ") }
    // The shortest form leaves out "computer use": the computer icon and the Emergency stop beside the text already say it.
    val withoutComputerUse = if (activity.computerUse is ThreadComputerUse.Active) {
        val parts = listOfNotNull(first.firstOrNull().takeIf { activity.forceStop != ThreadForceStop.NONE }) + listOfNotNull(lineForms.last()) + last
        parts.takeIf { it.isNotEmpty() }?.joinToString(" · ")
    } else {
        null
    }
    return (forms + listOfNotNull(withoutComputerUse)).distinct()
}

/**
 * This phone stopped computer use during run [runId], while [newestUse] was the newest computer use call (iOS
 * ThreadComputerUseStopModel). The notice holds until the run ends or another starts, a later call runs, or the computer says
 * computer use runs again there. A computer reached through a hub never says so, so the run and the calls decide.
 */
internal data class ComputerUseStopMark(val runId: String?, val newestUse: String?) {
    fun stillHolds(isRunning: Boolean, runId: String?, newestUse: String?, hostStopped: Boolean?): Boolean =
        isRunning && runId == this.runId && newestUse == this.newestUse && hostStopped != false
}

/** The pill's activity with what its buttons and its sheet do. */
internal class ThreadLiveActivityControls(
    val activity: ThreadLiveActivity,
    val onEmergencyStop: () -> Unit,
    val onForceStop: () -> Unit,
    val onOpenTab: ((String) -> Unit)?,
    val onCloseTab: ((String) -> Unit)?,
    val onOpenDevices: (() -> Unit)?,
    val hasHiddenBrowserFloat: Boolean = false,
    val onShowBrowserPreview: (() -> Unit)? = null,
)

/**
 * Reads the thread's computer use, browser tabs, preview devices and a run that ignores Stop. Emergency stop takes one tap: a
 * phone cannot take back one app (host-ws phone_policy.rs:761-768), so it stops computer use on the whole computer, and the
 * pill then says it is stopped until somebody resumes it there.
 */
@Composable
internal fun rememberThreadLiveActivity(
    surfaces: Wave11FThreadSurfaces,
    coreClient: GoatCoreClient,
    threadKey: String,
    state: ThreadUiState,
    onForceStop: () -> Unit,
    onProblem: (String) -> Unit,
): ThreadLiveActivityControls {
    val navigator = LocalGoatNavigator.current
    val preview = rememberThreadPreviewActivity(surfaces)
    val granted = rememberComputerUseApps(
        coreClient, threadKey, isActive = state.isStreaming && !state.isOffline, turnEpoch = state.runBoundaries.lastOrNull()?.runId,
        newestUse = remember(state.items) { newestComputerUse(state.items) },
    )
    val feed by surfaces.automationFeed.collectAsStateWithLifecycle()
    val automation = findActiveThreadAutomation(feed)
    val stopClient = surfaces.services.thread?.computerUseStop
    // Without the stop client of the live services, the thread's own host call ends computer use.
    val stripViewModel: AutomationStripViewModel? = stopClient?.let { client ->
        viewModel(key = "automation-strip:" + surfaces.environmentId + ":" + surfaces.threadId + ":" + System.identityHashCode(client)) {
            AutomationStripViewModel(client)
        }
    }
    val stripState = stripViewModel?.state?.collectAsStateWithLifecycle()?.value
    val remote = automationRemoteMachine(null, surfaces.threadId)
    val scope = AutomationScope(surfaces.environmentId, surfaces.threadId, remote?.nodeId)
    val runId = state.runBoundaries.lastOrNull()?.runId
    val newestUse = remember(state.items) { newestComputerUse(state.items) }
    var stopMark by remember(threadKey) { mutableStateOf<ComputerUseStopMark?>(null) }
    var stoppingHere by remember(threadKey) { mutableStateOf(false) }
    val currentRunId by rememberUpdatedState(runId)
    val currentUse by rememberUpdatedState(newestUse)
    // What the computer said before this phone stopped computer use is old news, and nothing is allowed until it lists apps again.
    fun markStopped() {
        granted.forgetHostState()
        granted.clear()
        stopMark = ComputerUseStopMark(currentRunId, currentUse)
    }
    // Only a stop seen here counts: the view model outlives a rotation, and its old stop may belong to an earlier call.
    var seenStatus by remember(threadKey) { mutableStateOf(stripState?.status) }
    LaunchedEffect(stripState?.status, stripState?.stoppedScope) {
        val status = stripState?.status
        if (status == AutomationStopStatus.STOPPED && seenStatus != AutomationStopStatus.STOPPED && stripState?.stoppedScope == scope) markStopped()
        seenStatus = status
    }
    val stopped = stopMark?.stillHolds(state.isStreaming, runId, newestUse, granted.hostStopped) == true
    // Once it no longer holds, a later stop starts over.
    LaunchedEffect(stopped) { if (!stopped) stopMark = null }
    val stopping = (stripState?.status == AutomationStopStatus.STOPPING && stripState.scope == scope) || stoppingHere
    val failure = stripState?.takeIf { it.status == AutomationStopStatus.ERROR && it.scope == scope }?.error?.resolve()
    LaunchedEffect(failure) { failure?.let(onProblem) }
    val uiScope = rememberCoroutineScope()
    val closeFailed = stringResource(R.string.b21_a14_close_tab_failed)
    val computerUse = when {
        stopped -> ThreadComputerUse.Stopped
        automation.active || granted.apps.isNotEmpty() -> ThreadComputerUse.Active(automation.target, granted.apps, stopping)
        else -> ThreadComputerUse.Idle
    }
    val forceStop = when {
        state.isForceStopping -> ThreadForceStop.STOPPING
        state.canForceStop -> ThreadForceStop.OFFERED
        else -> ThreadForceStop.NONE
    }
    val browserRoute = preview.browserRoute
    val hiddenBrowserKeys by BrowserFloatHiddenCards.keys.collectAsStateWithLifecycle()
    val hasHiddenFloat = BrowserFloatHiddenCards.hasHiddenTabs(
        keys = hiddenBrowserKeys,
        threadKey = surfaces.scopedThreadKey,
        tabIds = preview.browserTabs.map { it.tabId },
    )
    return ThreadLiveActivityControls(
        activity = ThreadLiveActivity(computerUse, preview.browserTabs, preview.deviceCount, forceStop),
        onEmergencyStop = {
            if (stripViewModel != null) {
                stripViewModel.requestStop(surfaces.environmentId, remote, surfaces.threadId)
            } else if (!stoppingHere) {
                stoppingHere = true
                uiScope.launch {
                    when (val result = callThreadHost(coreClient, threadKey, "stop_computer_use", JSONObject(), namesThread = false)) {
                        is CoreValueResult.Success -> markStopped()
                        is CoreValueResult.Failure -> onProblem(result.message)
                    }
                    stoppingHere = false
                }
            }
        },
        onForceStop = onForceStop,
        onOpenTab = browserRoute?.let { route -> { tabId -> navigator.navigate(GoatRoute.ThreadBrowserPreview(route.ref, tabId = tabId)) } },
        onCloseTab = surfaces.services.remoteBrowserSource?.let { source ->
            { tabId ->
                uiScope.launch {
                    try {
                        source.client.closeTab(surfaces.scopedThreadKey, tabId)
                    } catch (cancelled: CancellationException) {
                        throw cancelled
                    } catch (failed: Exception) {
                        onProblem(failed.message?.trim()?.ifEmpty { null } ?: closeFailed)
                    }
                }
            }
        },
        onOpenDevices = preview.deviceRoute?.let { route -> { navigator.navigate(route) } },
        hasHiddenBrowserFloat = hasHiddenFloat,
        onShowBrowserPreview = { BrowserFloatHiddenCards.unhideAll(surfaces.scopedThreadKey) },
    )
}

/** The sections of the status sheet for a run that ignores Stop, computer use, the browser tabs and the preview devices. */
@Composable
internal fun ThreadLiveActivitySections(controls: ThreadLiveActivityControls, canOperate: Boolean, onLeave: () -> Unit) {
    val activity = controls.activity
    val resources = LocalContext.current.resources
    val colors = GoatTheme.colors
    // Closing ends the page on its computer, where an agent may still be using it, so the sheet asks first, as the live view does
    // (RemoteBrowserScreen). Only a person who may operate the thread can close, and that and the tab are checked again on confirm;
    // the host still closes only for live control access and says no otherwise.
    var confirmingCloseTabId by remember { mutableStateOf<String?>(null) }
    confirmingCloseTabId?.let { tabId ->
        GoatConfirmDialog(
            title = stringResource(R.string.hb_browser_close_tab_title),
            message = stringResource(R.string.hb_browser_close_tab_message),
            confirmLabel = stringResource(R.string.b21_a14_close_tab),
            dismissLabel = stringResource(R.string.action_cancel),
            onConfirm = {
                confirmingCloseTabId = null
                val close = controls.onCloseTab
                if (close != null && canOperate && activity.browserTabs.any { it.tabId == tabId }) close(tabId)
            },
            onDismiss = { confirmingCloseTabId = null },
        )
    }
    if (activity.forceStop != ThreadForceStop.NONE) {
        WorkSection(stringResource(R.string.b40_pill_not_responding)) {
            GoatPillButton(
                stringResource(if (activity.forceStop == ThreadForceStop.STOPPING) R.string.b40_pill_force_stopping else R.string.b40_pill_force_stop),
                enabled = canOperate && activity.forceStop == ThreadForceStop.OFFERED, destructive = true, onClick = controls.onForceStop,
                modifier = Modifier.testTag("thread_work_force_stop"),
            )
        }
    }
    when (val use = activity.computerUse) {
        is ThreadComputerUse.Active -> WorkSection(automationTitle(use.target).resolve(resources)) {
            if (use.apps.isNotEmpty()) {
                Text(stringResource(R.string.b40_sheet_allowed_apps, use.apps.joinToString(", ")), style = PendingBodyStyle, color = colors.foreground)
            }
            Text(stringResource(R.string.b22t_computer_use_end_detail), style = PendingNoteStyle, color = colors.foregroundMuted)
            GoatPillButton(
                automationStopLabel(use.isStopping).resolve(), enabled = canOperate && !use.isStopping, destructive = true,
                onClick = controls.onEmergencyStop, modifier = Modifier.testTag("thread_work_emergency_stop"),
            )
        }
        ThreadComputerUse.Stopped -> WorkSection(AUTOMATION_STOPPED.resolve()) {
            Text(AUTOMATION_RESUME.resolve(), style = PendingNoteStyle, color = colors.foregroundMuted)
        }
        ThreadComputerUse.Idle -> Unit
    }
    if (activity.browserTabs.isNotEmpty()) {
        WorkSection(stringResource(R.string.b40_sheet_browser)) {
            val inGoatBrowser = stringResource(R.string.w11f_mount_in_goat_browser)
            activity.browserTabs.forEachIndexed { index, tab ->
                val open = controls.onOpenTab
                ActivityRow(
                    title = stringResource(R.string.b40_sheet_tab, index + 1), detail = formatBrowserFloatSubtitle(inGoatBrowser, tab.machine), isBrowser = true,
                    onOpen = open?.let { { onLeave(); it(tab.tabId) } },
                ) {
                    if (controls.onCloseTab != null) {
                        val label = stringResource(R.string.b40_sheet_close_tab, index + 1)
                        GoatPillButton(
                            stringResource(R.string.action_close), onClick = { if (canOperate) confirmingCloseTabId = tab.tabId }, enabled = canOperate,
                            modifier = Modifier.semantics { contentDescription = label },
                        )
                    }
                }
            }
            if (controls.hasHiddenBrowserFloat && controls.onShowBrowserPreview != null) {
                GoatPillButton(
                    text = stringResource(R.string.secondary_ux_show_preview),
                    onClick = { controls.onShowBrowserPreview.invoke(); onLeave() },
                    enabled = true,
                    modifier = Modifier.testTag("thread-status-show-browser-preview"),
                )
            }
        }
    }
    if (activity.deviceCount > 0) {
        WorkSection(stringResource(R.string.b40_sheet_devices)) {
            ActivityRow(
                title = resources.getQuantityString(R.plurals.b40_pill_devices, activity.deviceCount, activity.deviceCount),
                detail = stringResource(R.string.b40_sheet_open_devices), isBrowser = false,
                onOpen = controls.onOpenDevices?.let { open -> { onLeave(); open() } },
            ) {}
        }
    }
}

@Composable
private fun ActivityRow(title: String, detail: String, isBrowser: Boolean, onOpen: (() -> Unit)?, action: @Composable () -> Unit) {
    val colors = GoatTheme.colors
    Row(Modifier.fillMaxWidth().heightIn(min = GoatLayout.MinTouchTarget), verticalAlignment = Alignment.CenterVertically) {
        Row(
            Modifier.weight(1f).heightIn(min = GoatLayout.MinTouchTarget)
                .then(if (onOpen == null) Modifier else Modifier.clickable(role = Role.Button, onClick = onOpen)),
            verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            ThreadBannerIcon(if (isBrowser) Icons.Rounded.Public else Icons.Rounded.Smartphone)
            Column(Modifier.weight(1f)) {
                Text(title, style = PendingBodyStyle, color = colors.foreground, maxLines = 1, overflow = TextOverflow.Ellipsis)
                Text(detail, style = PendingNoteStyle, color = colors.foregroundMuted, maxLines = 1, overflow = TextOverflow.Ellipsis)
            }
        }
        action()
    }
}
