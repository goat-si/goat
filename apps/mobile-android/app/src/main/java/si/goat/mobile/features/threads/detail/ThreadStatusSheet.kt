package si.goat.mobile.features.threads.detail

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Close
import androidx.compose.material.icons.outlined.Info
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import java.text.SimpleDateFormat
import java.util.Date
import java.util.Locale
import java.util.TimeZone
import java.util.UUID
import org.json.JSONObject
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.rpc.LiveGoatCoreClientActions
import si.goat.mobile.designsystem.components.GoatPillButton
import si.goat.mobile.designsystem.theme.GoatLayout
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.features.threads.ComposerModelOption
import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.features.threads.ComposerSuggestion
import si.goat.mobile.features.threads.ThreadDetailSnapshot
import si.goat.mobile.features.threads.ThreadExtendedActionsClient
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadRunBoundary
import si.goat.mobile.features.threads.ThreadsListActionsClient
import si.goat.mobile.features.threads.agents.SubagentPillSegment
import si.goat.mobile.features.threads.openApprovals
import si.goat.mobile.features.usage.UsageSnapshotData
import si.goat.mobile.features.usage.UsageWindowRequest

/**
 * Typed GOAT composer commands intercepted locally before reaching the model provider
 * (RN `composerSendIntercept.ts:4-23`, `composerLocalCommand.ts:7-19`, `threadFeedback.ts:22-28`).
 */
sealed interface ComposerSendIntercept {
    data object Status : ComposerSendIntercept
    data object Board : ComposerSendIntercept
    data object Fork : ComposerSendIntercept
    data object Clear : ComposerSendIntercept
    data object Usage : ComposerSendIntercept
    data class Feedback(val reason: String?) : ComposerSendIntercept
}

data class ParsedFeedbackCommand(val reason: String?)

private val FEEDBACK_COMMAND_REGEX = Regex("^/feedback(?:\\s+([\\s\\S]*))?$", RegexOption.IGNORE_CASE)

/** Parses `/feedback` and `/feedback <reason>` matching RN `parseCodexFeedbackCommand` (`threadFeedback.ts:22-28`). */
fun parseCodexFeedbackCommand(text: String): ParsedFeedbackCommand? {
    val match = FEEDBACK_COMMAND_REGEX.matchEntire(text.trim()) ?: return null
    val reason = match.groupValues.getOrNull(1)?.trim()?.takeIf { it.isNotEmpty() }
    return ParsedFeedbackCommand(reason = reason)
}

/** Matches `/usage` and RN's `/usage-limits` (`packages/shared/src/usageLimitCommands.ts:23-25`). */
fun isUsageLimitsCommand(text: String): Boolean {
    val normalized = text.trim().lowercase(Locale.ROOT)
    return normalized == "/usage" || normalized == "/usage-limits"
}

/**
 * Resolves typed GOAT slash commands that execute locally instead of dispatching to the LLM
 * (matching RN `composerSendIntercept.ts:4-23` + `/usage` + `/feedback`).
 */
fun resolveComposerSendIntercept(
    text: String,
    attachmentCount: Int,
    usageLimitsOffered: Boolean = true,
    inThread: Boolean = true,
    boardOffered: Boolean = false,
    feedbackOffered: Boolean = true,
): ComposerSendIntercept? {
    val trimmedLower = text.trim().lowercase(Locale.ROOT)
    if (trimmedLower == "/status") return ComposerSendIntercept.Status
    if (boardOffered && trimmedLower == "/board" && attachmentCount == 0) return ComposerSendIntercept.Board
    if (usageLimitsOffered && isUsageLimitsCommand(text) && attachmentCount == 0) return ComposerSendIntercept.Usage
    // Attachments stay in the draft for the next message when forking.
    if (inThread && trimmedLower == "/fork") return ComposerSendIntercept.Fork
    if (inThread && trimmedLower == "/clear" && attachmentCount == 0) return ComposerSendIntercept.Clear
    if (feedbackOffered && attachmentCount == 0) {
        parseCodexFeedbackCommand(text)?.let { parsed ->
            return ComposerSendIntercept.Feedback(parsed.reason)
        }
    }
    return null
}

/**
 * Structured snapshot rendered by [ThreadStatusSheet], matching RN `MobileComposerStatusSnapshot`
 * (`ComposerStatusSheet.tsx:16-107`).
 */
data class ThreadSessionStatusSnapshot(
    val providerModel: String,
    val machine: String,
    val workspace: String,
    val contextUsage: String,
    /** Set by /usage only. */
    val usageSummary: String? = null,
    val dispatchModeLabel: String? = null,
    val isStreaming: Boolean = false,
    val runStopPhase: ThreadRunStopPhase = ThreadRunStopPhase.NONE,
    val canForceStop: Boolean = false,
    val isForceStopping: Boolean = false,
)

/** Derives a [ThreadSessionStatusSnapshot] from the active [ThreadUiState]. */
fun buildThreadSessionStatusSnapshot(
    state: ThreadUiState,
    usageSummaryText: String? = null,
): ThreadSessionStatusSnapshot {
    val sel = state.composerSelection
    val matchedModel = ComposerModelOption.resolve(
        models = state.availableModels,
        modelId = sel.modelId,
        providerInstanceId = sel.providerInstanceId,
    )
    val providerLabel = matchedModel?.provider?.trim().orEmpty()
        .ifEmpty { sel.providerInstanceId?.trim().orEmpty() }
    val explicitModelLabel = sel.modelLabel.trim().takeUnless {
        sel.modelId.isBlank() && it.equals("Choose model", ignoreCase = true)
    }.orEmpty()
    val modelSlug = explicitModelLabel
        .ifEmpty { matchedModel?.label?.trim().orEmpty() }
        .ifEmpty { sel.modelId.trim() }
        .ifEmpty { state.modelLabel.trim() }
    val baseModel = when {
        providerLabel.isNotEmpty() && modelSlug.isNotEmpty() &&
            !modelSlug.startsWith(providerLabel, ignoreCase = true) -> "$providerLabel · $modelSlug"
        modelSlug.isNotEmpty() -> modelSlug
        providerLabel.isNotEmpty() -> providerLabel
        else -> "Default model"
    }
    val effortSuffix = sel.effort.trim().takeIf { it.isNotEmpty() && !it.equals("default", ignoreCase = true) }
    val modeSuffix = sel.mode.trim().takeIf {
        it.isNotEmpty() &&
            !it.equals("standard", ignoreCase = true) &&
            !it.equals("code", ignoreCase = true) &&
            !it.equals("default", ignoreCase = true)
    }
    val providerModel = listOfNotNull(baseModel, effortSuffix, modeSuffix).joinToString(" · ")

    val trimmedEnv = state.environmentName.trim()
    val machine = when {
        trimmedEnv.isNotEmpty() && state.isOffline -> "$trimmedEnv (offline)"
        trimmedEnv.isNotEmpty() -> trimmedEnv
        state.isOffline -> "Offline"
        else -> "Connected host"
    }

    val workspace = state.projectName.trim().ifEmpty {
        if (state.localWorkspaceAvailable) "Local workspace" else "No workspace"
    }

    val contextUsage = when {
        state.isStreaming -> "Active turn"
        state.outbox.isNotEmpty() -> "${state.outbox.size} queued"
        else -> "No context usage yet"
    }

    return ThreadSessionStatusSnapshot(
        providerModel = providerModel,
        machine = machine,
        workspace = workspace,
        contextUsage = contextUsage,
        usageSummary = usageSummaryText?.trim()?.takeIf { it.isNotEmpty() },
        dispatchModeLabel = if (state.isStreaming) state.followUpBehavior.label else null,
        isStreaming = state.isStreaming,
        runStopPhase = state.runStopPhase,
        canForceStop = state.canForceStop,
        isForceStopping = state.isForceStopping,
    )
}

/**
 * Opaque Recessed Precision bottom sheet for `/status` (replacing the transient toast flash in
 * `ThreadViewModel`), showing session model/machine/workspace/context plus mid-run Steer/Queue
 * and stuck-run Force Stop controls when active (`DESIGN.md` §1.2–1.3, `INV-06`, `PHIL-03`, `PHIL-05`).
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun ThreadStatusSheet(
    snapshot: ThreadSessionStatusSnapshot,
    followUpBehavior: ComposerDispatchMode = ComposerDispatchMode.STEER,
    canSteerActiveTurn: Boolean = true,
    onSelectFollowUpBehavior: ((ComposerDispatchMode) -> Unit)? = null,
    onForceStop: (() -> Unit)? = null,
    contextFraction: Float? = null,
    onPreCompactFork: (() -> Unit)? = null,
    onDismiss: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)

    ModalBottomSheet(
        onDismissRequest = onDismiss,
        sheetState = sheetState,
        containerColor = colors.card,
        contentColor = colors.foreground,
        shape = RoundedCornerShape(topStart = 20.dp, topEnd = 20.dp),
        modifier = modifier,
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .verticalScroll(rememberScrollState())
                .navigationBarsPadding()
                .padding(horizontal = 20.dp)
                .padding(bottom = 20.dp),
            verticalArrangement = Arrangement.spacedBy(14.dp),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.SpaceBetween,
            ) {
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    Icon(
                        imageVector = Icons.Outlined.Info,
                        contentDescription = null,
                        tint = colors.foregroundMuted,
                        modifier = Modifier.size(18.dp),
                    )
                    Text(
                        text = "Session status",
                        style = MaterialTheme.typography.titleMedium.copy(fontWeight = FontWeight.SemiBold),
                        color = colors.foreground,
                        modifier = Modifier.semantics { heading() },
                    )
                }
                Box(
                    modifier = Modifier
                        .size(GoatTokens.MinTouchTarget)
                        .clip(CircleShape)
                        .clickable(role = Role.Button, onClick = onDismiss)
                        .semantics { contentDescription = "Dismiss status" },
                    contentAlignment = Alignment.Center,
                ) {
                    Icon(
                        imageVector = Icons.Outlined.Close,
                        contentDescription = null,
                        tint = colors.foregroundMuted,
                        modifier = Modifier.size(18.dp),
                    )
                }
            }

            HorizontalDivider(thickness = GoatLayout.HairlineWidth, color = colors.border)

            Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
                StatusSheetField(label = "Model", value = snapshot.providerModel)
                StatusSheetField(label = "Machine", value = snapshot.machine)
                StatusSheetField(label = "Workspace", value = snapshot.workspace)
                StatusSheetField(label = "Context", value = snapshot.contextUsage)
                contextFraction?.let { ThreadContextMeter(it) }
                if (onPreCompactFork != null) {
                    Text(
                        text = ThreadContextUsageCopy.forkHint(),
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.foregroundMuted,
                    )
                    GoatPillButton(text = ThreadContextUsageCopy.fork(), onClick = onPreCompactFork)
                }
                snapshot.usageSummary?.let { StatusSheetField(label = ThreadContextUsageCopy.usage(), value = it) }
            }

            if (snapshot.isStreaming && onSelectFollowUpBehavior != null && canSteerActiveTurn) {
                HorizontalDivider(thickness = GoatLayout.HairlineWidth, color = colors.border)
                Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    Text(
                        text = "Mid-run follow-up",
                        fontSize = 12.sp,
                        fontWeight = FontWeight.Medium,
                        color = colors.foregroundMuted,
                    )
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        StatusDispatchPill(
                            label = ComposerDispatchMode.STEER.label,
                            isSelected = followUpBehavior == ComposerDispatchMode.STEER,
                            onClick = { onSelectFollowUpBehavior(ComposerDispatchMode.STEER) },
                            modifier = Modifier.weight(1f),
                        )
                        StatusDispatchPill(
                            label = ComposerDispatchMode.QUEUE.label,
                            isSelected = followUpBehavior == ComposerDispatchMode.QUEUE,
                            onClick = { onSelectFollowUpBehavior(ComposerDispatchMode.QUEUE) },
                            modifier = Modifier.weight(1f),
                        )
                    }
                }
            }

            if ((snapshot.canForceStop || snapshot.isForceStopping) && onForceStop != null) {
                HorizontalDivider(thickness = GoatLayout.HairlineWidth, color = colors.border)
                Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    Text(
                        text = "Not responding to Stop",
                        fontSize = 12.sp,
                        fontWeight = FontWeight.Medium,
                        color = colors.danger,
                    )
                    Button(
                        onClick = onForceStop,
                        enabled = !snapshot.isForceStopping,
                        shape = CircleShape,
                        colors = ButtonDefaults.buttonColors(
                            containerColor = colors.danger,
                            contentColor = colors.onPrimary,
                        ),
                        modifier = Modifier
                            .fillMaxWidth()
                            .heightIn(min = GoatTokens.MinTouchTarget)
                            .semantics { contentDescription = "Force stop the agent" },
                    ) {
                        if (snapshot.isForceStopping) {
                            CircularProgressIndicator(
                                strokeWidth = 2.dp,
                                color = colors.onPrimary,
                                modifier = Modifier.padding(end = 6.dp).size(16.dp),
                            )
                        }
                        Text(
                            text = if (snapshot.isForceStopping) "Force stopping..." else "Force stop",
                            style = MaterialTheme.typography.labelLarge.copy(fontWeight = FontWeight.SemiBold),
                        )
                    }
                }
            }
        }
    }
}

@Composable
private fun StatusSheetField(
    label: String,
    value: String,
) {
    val colors = GoatTheme.colors
    Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
        Text(
            text = label,
            fontSize = 12.sp,
            fontWeight = FontWeight.Medium,
            color = colors.foregroundMuted,
        )
        Text(
            text = value,
            fontSize = 14.sp,
            color = colors.foreground,
            maxLines = 2,
            overflow = TextOverflow.Ellipsis,
        )
    }
}

@Composable
private fun StatusDispatchPill(
    label: String,
    isSelected: Boolean,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    Surface(
        onClick = onClick,
        shape = CircleShape,
        color = if (isSelected) colors.primary else colors.groupedCard,
        border = if (isSelected) null else BorderStroke(GoatTokens.BorderWidth, colors.border),
        modifier = modifier
            .heightIn(min = GoatTokens.MinTouchTarget)
            .semantics {
                selected = isSelected
                contentDescription = "$label mid-run follow-up"
            },
    ) {
        Box(contentAlignment = Alignment.Center, modifier = Modifier.padding(horizontal = 16.dp)) {
            Text(
                text = label,
                style = MaterialTheme.typography.labelLarge.copy(
                    fontWeight = if (isSelected) FontWeight.SemiBold else FontWeight.Medium,
                ),
                color = if (isSelected) colors.onPrimary else colors.foreground,
                maxLines = 1,
            )
        }
    }
}

/** Dispatches `orchestration_change` `force_stop` over [ThreadForceStopClient] or [LiveViewHostRpc]. */
internal suspend fun dispatchThreadForceStop(
    coreClient: GoatCoreClient,
    threadId: String,
    runId: String?,
    reason: String?,
): CoreActionResult {
    (coreClient as? ThreadForceStopClient)?.let { return it.forceStopThreadRun(threadId, runId, reason) }
    val rpc = coreClient as? LiveViewHostRpc
        ?: return CoreActionResult.Unavailable("Force stop is not supported on this host.")
    val parsed = HostScopedThreadId.parse(threadId)
    val logicalEnvId = parsed.environmentId.ifBlank { coreClient.workspace.value.hosts.firstOrNull { it.isActive }?.id }
    val fleetEnv = logicalEnvId?.let { id ->
        coreClient.newTaskCatalog.value.environments.firstOrNull { it.environmentId == id && it.fleet != null }
    }
    val transportEnv = fleetEnv?.fleet?.transportEnvironmentId?.takeIf { it.isNotBlank() } ?: logicalEnvId
    val remoteHostNodeId = if (fleetEnv != null && transportEnv != logicalEnvId) logicalEnvId else null
    val cid = "crq-${UUID.randomUUID()}"
    val params = LiveGoatCoreClientActions.buildForceStopOrchestrationParams(
        rawThreadId = parsed.threadId,
        runId = runId,
        reason = reason,
        remoteHostNodeId = remoteHostNodeId,
        clientRequestId = cid,
    )
    return when (val res = rpc.performLiveViewRpc(transportEnv, LiveGoatCoreClientActions.METHOD_ORCHESTRATION_CHANGE, params, cid)) {
        is CoreValueResult.Success -> CoreActionResult.Accepted
        is CoreValueResult.Failure -> if (res.isUnavailable) CoreActionResult.Unavailable(res.message) else CoreActionResult.Rejected(res.message)
    }
}

/** Submits `/feedback` via [LiveViewHostRpc] for Codex threads without sending to the LLM. */
internal suspend fun dispatchCodexFeedbackCommand(
    coreClient: GoatCoreClient,
    threadId: String,
    reason: String?,
    isCodexThread: Boolean,
): String {
    if (!isCodexThread) return "Feedback is only available for Codex threads."
    val rpc = coreClient as? LiveViewHostRpc
        ?: return "Feedback upload is not supported on this host."
    val parsed = HostScopedThreadId.parse(threadId)
    val envId = parsed.environmentId.ifBlank { coreClient.workspace.value.hosts.firstOrNull { it.isActive }?.id }
    val params = JSONObject().put("threadId", parsed.threadId).apply {
        reason?.takeIf { it.isNotBlank() }?.let { put("reason", it) }
    }
    return when (val res = rpc.performLiveViewRpc(envId, "provider.uploadFeedback", params, "crq-${UUID.randomUUID()}")) {
        is CoreValueResult.Success -> {
            val feedbackId = runCatching { JSONObject(res.value).optString("feedbackId", "") }.getOrDefault("")
            if (feedbackId.isNotBlank()) "Feedback sent to OpenAI ($feedbackId)." else "Feedback sent to OpenAI."
        }
        is CoreValueResult.Failure -> "Could not send feedback: ${res.message}"
    }
}

/** Formats a compact one-line usage summary for `/usage` inside [ThreadStatusSheet]. */
internal suspend fun loadCompactUsageSummaryForStatus(coreClient: GoatCoreClient): String? {
    val tz = TimeZone.getDefault()
    val fmt = SimpleDateFormat("yyyy-MM-dd", Locale.US).apply { timeZone = tz }
    val nowMs = System.currentTimeMillis()
    val untilDay = fmt.format(Date(nowMs))
    val sinceDay = fmt.format(Date(nowMs - 6L * 86_400_000L))
    val req = UsageWindowRequest(sinceDay = sinceDay, untilDay = untilDay, timeZone = tz.id)
    val result = runCatching { coreClient.loadUsageSummary(req, null, false) }.getOrNull()
    val snapshot: UsageSnapshotData = (result as? CoreValueResult.Success)?.value ?: return null
    val env = snapshot.environments.firstOrNull { it.hasSummary } ?: return null
    val tokens = formatCompactStatusTokens(env.totalTokens)
    val cost = if (env.costUsd > 0.0) String.format(Locale.US, " · $%.2f", env.costUsd) else ""
    return "7d usage: $tokens tokens$cost"
}

internal fun formatCompactStatusTokens(tokens: Long): String {
    if (tokens <= 0L) return "0"
    if (tokens >= 1_000_000L) {
        val m = tokens / 1_000_000.0
        return if (m >= 10.0) String.format(Locale.US, "%.0fM", m) else String.format(Locale.US, "%.1fM", m).replace(".0M", "M")
    }
    if (tokens >= 1_000L) {
        val k = tokens / 1_000.0
        return if (k >= 10.0) String.format(Locale.US, "%.0fK", k) else String.format(Locale.US, "%.1fK", k).replace(".0K", "K")
    }
    return tokens.toString()
}

internal fun isCodexSelection(state: ThreadUiState): Boolean =
    isCodexSelection(state.composerSelection, state.availableModels, state.modelLabel)

internal fun isCodexSelection(
    selection: ComposerSelection,
    availableModels: List<ComposerModelOption>,
    fallbackModelLabel: String = "",
): Boolean {
    val matched = ComposerModelOption.resolve(availableModels, selection.modelId, selection.providerInstanceId)
    val provider = (matched?.provider ?: selection.providerInstanceId).orEmpty().trim().lowercase(Locale.ROOT)
    val explicitLabel = selection.modelLabel.trim().takeUnless {
        selection.modelId.isBlank() && it.equals("Choose model", ignoreCase = true)
    }.orEmpty()
    val model = selection.modelId.ifBlank { explicitLabel }.ifBlank { fallbackModelLabel }.trim().lowercase(Locale.ROOT)
    return provider.contains("codex") || provider.contains("openai") || model.startsWith("gpt-") || model.startsWith("o1") || model.startsWith("o3")
}

internal suspend fun executeThreadForkRpc(
    coreClient: GoatCoreClient,
    threadId: String,
    items: List<ThreadFeedItem>,
): Pair<CoreActionResult, String?> {
    val listActions = coreClient as? ThreadsListActionsClient
    if (listActions != null) return listActions.forkThread(threadId, newWorktree = false)
    val latestMsgId = items.firstOrNull()?.id.orEmpty()
    return if (latestMsgId.isNotEmpty()) coreClient.forkThreadFromMessage(threadId, latestMsgId)
    else CoreActionResult.Unavailable("Connect to a live host to fork this thread.") to null
}

internal suspend fun executeThreadClearRpc(coreClient: GoatCoreClient, threadId: String): Pair<CoreActionResult?, String?> {
    val ext = coreClient as? ThreadExtendedActionsClient ?: return null to "Composer cleared."
    val res = ext.clearThreadSession(threadId)
    return if (res == CoreActionResult.Accepted) res to "Session cleared." else res to null
}

internal fun assembleThreadUiState(
    threadId: String,
    liveSnapshot: ThreadDetailSnapshot?,
    effectiveSnapshot: ThreadDetailSnapshot?,
    draft: ThreadDraftEntry,
    trigger: ActiveTriggerQuery?,
    suggestions: List<ComposerSuggestion>,
    popoverState: ComposerPopoverState?,
    items: List<ThreadFeedItem>,
    runBoundaries: List<ThreadRunBoundary>,
    presentationRows: List<ThreadFeedPresentationRow>,
    subagentPill: SubagentPillSegment?,
    feedLoadState: ThreadFeedLoadState,
    showModelPickerSheet: Boolean,
    showAttachPickerSheet: Boolean,
    showStatusSheet: Boolean,
    statusUsageSummary: String?,
    hasBoard: Boolean,
    followUpBehavior: ComposerDispatchMode,
    runStopPhase: ThreadRunStopPhase,
    isForceStopping: Boolean,
    feedbackMessage: String?,
): ThreadUiState {
    val isStreaming = liveSnapshot?.isStreaming ?: false
    val isOffline = liveSnapshot?.isOffline ?: (effectiveSnapshot != null)
    val outbox = effectiveSnapshot?.outbox.orEmpty()
    val canSteer = ThreadTurnControl.canSteer(
        isOffline = isOffline,
        stopPhase = if (isStreaming) runStopPhase else ThreadRunStopPhase.NONE,
        activeRunId = runBoundaries.lastOrNull { it.finishedAtEpochMs == null }?.runId,
        itemsNewestFirst = items,
        modelOverrideRunIds = ThreadLogFactsStore.modelOverrideRunsFor(HostScopedThreadId.parse(threadId).threadId),
    )
    val effectiveSelection = effectiveSnapshot?.composerSelection ?: ComposerSelection()
    val effectiveModels = effectiveSnapshot?.availableModels.orEmpty()
    val localCommand = resolveComposerSendIntercept(
        text = draft.draftText,
        attachmentCount = draft.attachments.size,
        usageLimitsOffered = true,
        inThread = true,
        boardOffered = hasBoard,
        feedbackOffered = isCodexSelection(effectiveSelection, effectiveModels, effectiveSnapshot?.modelLabel.orEmpty()),
    ) != null
    val sendPresentation = resolveComposerSendPresentation(
        running = isStreaming,
        localCommand = localCommand,
        canSteer = canSteer,
        followUpBehavior = followUpBehavior,
        deliveryDeferred = isOffline || outbox.any { !it.isInternalDelivery },
    )
    val base = ThreadUiState(
        threadId = threadId,
        title = effectiveSnapshot?.title ?: "Thread",
        environmentName = effectiveSnapshot?.environmentName.orEmpty(),
        modelLabel = effectiveSnapshot?.modelLabel.orEmpty(),
        isStreaming = isStreaming,
        isOffline = isOffline,
        isSending = draft.isSending,
        items = items,
        unreadBelowCount = effectiveSnapshot?.unreadBelowCount ?: 0,
        outbox = outbox,
        draftText = draft.draftText,
        attachments = draft.attachments,
        composerSelection = effectiveSnapshot?.composerSelection ?: ComposerSelection(),
        availableModels = effectiveSnapshot?.availableModels.orEmpty(),
        activeTrigger = trigger,
        autocompleteSuggestions = suggestions,
        popoverState = popoverState,
        expandedToolCallIds = draft.expandedToolCallIds,
        expandedRunFoldIds = draft.expandedRunFoldIds,
        expandedWorkGroupIds = draft.expandedWorkGroupIds,
        expandedSubagentGroupIds = draft.expandedSubagentGroupIds,
        runBoundaries = runBoundaries,
        presentationRows = presentationRows,
        subagentPill = subagentPill,
        showModelPickerSheet = showModelPickerSheet,
        showAttachPickerSheet = showAttachPickerSheet,
        showStatusSheet = showStatusSheet,
        followUpBehavior = followUpBehavior,
        canSteerActiveTurn = canSteer,
        sendPresentation = sendPresentation,
        runStopPhase = if (isStreaming) runStopPhase else ThreadRunStopPhase.NONE,
        isForceStopping = isForceStopping,
        feedbackMessage = feedbackMessage,
        hasSnapshot = effectiveSnapshot != null,
        hasPendingApproval = effectiveSnapshot?.openApprovals()?.isNotEmpty() == true,
        localWorkspaceAvailable = threadLocalWorkspaceAvailable(effectiveSnapshot),
        projectName = effectiveSnapshot?.projectName.orEmpty(),
        inFlightActionIds = draft.inFlightActionIds,
        actionErrors = draft.actionErrors,
        feedLoadState = feedLoadState,
    )
    return if (showStatusSheet) base.copy(statusSnapshot = buildThreadSessionStatusSnapshot(base, statusUsageSummary)) else base
}
