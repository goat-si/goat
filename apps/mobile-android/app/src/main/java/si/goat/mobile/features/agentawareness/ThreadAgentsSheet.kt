package si.goat.mobile.features.agentawareness

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.sizeIn
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.ArrowBack
import androidx.compose.material.icons.outlined.ChevronRight
import androidx.compose.material.icons.outlined.Stop
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.ripple
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.launch
import si.goat.mobile.core.ThreadAgentAwarenessSnapshot
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

/**
 * Native sheet for `GoatRouteName.ThreadAgents`.
 * RN truth: apps/mobile/src/features/threads/ThreadAgentsSheet.tsx:62-291,
 * apps/mobile/src/features/threads/SubagentRow.tsx:64-247,
 * apps/mobile/src/features/threads/SubagentStopButton.tsx:18-70.
 */
@Composable
fun ThreadAgentsSheet(
    environmentId: String,
    threadId: String,
    repository: AgentAwarenessRepository,
    onBack: () -> Unit,
    canOpenThread: (SubagentOpenTarget) -> Boolean,
    onOpenThread: (SubagentOpenTarget) -> Unit,
    nowMs: () -> Long = System::currentTimeMillis,
    modifier: Modifier = Modifier,
) {
    var snapshot by remember(threadId) { mutableStateOf<ThreadAgentAwarenessSnapshot?>(null) }
    var loading by remember(threadId) { mutableStateOf(true) }
    var loadError by remember(threadId) { mutableStateOf<String?>(null) }
    var reloadNonce by remember(threadId) { mutableIntStateOf(0) }
    var stoppingIds by remember(threadId) { mutableStateOf(emptySet<String>()) }
    var pendingStop by remember(threadId) { mutableStateOf<Pair<SubagentEntry, SubagentStopTarget>?>(null) }
    var stopErrorAlert by remember(threadId) { mutableStateOf<AgentAlert?>(null) }
    val scope = rememberCoroutineScope()

    LaunchedEffect(repository, threadId, reloadNonce) {
        loading = true
        loadError = null
        repository.loadThreadAwareness(threadId).fold(
            onSuccess = { loaded ->
                snapshot = loaded
                loading = false
            },
            onFailure = { error ->
                loadError = error.message?.takeIf { it.isNotBlank() } ?: "Could not load agents."
                loading = false
            },
        )
    }

    val currentSnapshot = snapshot
    val turn = remember(currentSnapshot) {
        currentSnapshot?.let { SubagentRoster.derive(it.runs, it.subagents) }
    }
    val subagents = turn?.subagents.orEmpty()
    val canOperate = currentSnapshot?.canOperate ?: false

    ThreadAgentsSheetContent(
        environmentId = environmentId,
        threadId = threadId,
        subagents = subagents,
        canOperate = canOperate,
        loading = loading,
        loadError = loadError,
        stoppingIds = stoppingIds,
        nowMs = nowMs(),
        onBack = onBack,
        onRetry = { reloadNonce += 1 },
        canOpenThread = canOpenThread,
        onOpenThread = onOpenThread,
        onRequestStop = { entry, target -> pendingStop = entry to target },
        modifier = modifier,
    )

    pendingStop?.let { (subagent, target) ->
        val colors = GoatTheme.colors
        val label = subagent.workflow ?: ThreadAgentsPresentation.rowTitle(subagent)
        AlertDialog(
            onDismissRequest = { pendingStop = null },
            title = {
                Text(
                    text = ThreadAgentsPresentation.stopConfirmTitle(target.kind),
                    color = colors.foreground,
                    fontSize = 16.sp,
                )
            },
            text = {
                Text(
                    text = ThreadAgentsPresentation.stopConfirmMessage(target.kind, label),
                    color = colors.foregroundMuted,
                    fontSize = 14.sp,
                )
            },
            containerColor = colors.card,
            confirmButton = {
                TextButton(
                    onClick = {
                        pendingStop = null
                        stoppingIds = stoppingIds + subagent.id
                        scope.launch {
                            try {
                                val result = when (target.kind) {
                                    SubagentStopKind.WORKFLOW ->
                                        repository.stopWorkflow(target.threadId, target.subagentId)
                                    SubagentStopKind.SUBAGENT ->
                                        repository.interruptSubagent(
                                            target.threadId,
                                            target.subagentId,
                                            subagent.childThreadId,
                                        )
                                }
                                result.onFailure { error ->
                                    if (error !is CancellationException) {
                                        val detail = error.message?.trim()?.takeIf { it.isNotEmpty() }
                                        stopErrorAlert = AgentAlert(
                                            title = ThreadAgentsPresentation.stopErrorTitle(target.kind),
                                            message = detail,
                                        )
                                    }
                                }
                                if (result.isSuccess) reloadNonce += 1
                            } finally {
                                stoppingIds = stoppingIds - subagent.id
                            }
                        }
                    },
                    modifier = Modifier.heightIn(min = 48.dp),
                ) {
                    Text(text = "Stop", color = colors.danger, fontSize = 14.sp)
                }
            },
            dismissButton = {
                TextButton(
                    onClick = { pendingStop = null },
                    modifier = Modifier.heightIn(min = 48.dp),
                ) {
                    Text(text = "Cancel", color = colors.foreground, fontSize = 14.sp)
                }
            },
        )
    }

    stopErrorAlert?.let { alert ->
        AgentAlertDialog(alert = alert, dismiss = { stopErrorAlert = null })
    }
}

@Composable
internal fun ThreadAgentsSheetContent(
    environmentId: String,
    threadId: String,
    subagents: List<SubagentEntry>,
    canOperate: Boolean,
    loading: Boolean,
    loadError: String?,
    stoppingIds: Set<String>,
    nowMs: Long,
    onBack: () -> Unit,
    onRetry: () -> Unit,
    canOpenThread: (SubagentOpenTarget) -> Boolean,
    onOpenThread: (SubagentOpenTarget) -> Unit,
    onRequestStop: (SubagentEntry, SubagentStopTarget) -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    Column(
        modifier = modifier
            .fillMaxSize()
            .background(colors.card),
    ) {
        SheetHeaderBar(title = "Agents", onBack = onBack)
        when {
            loading -> Box(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(vertical = 32.dp),
                contentAlignment = Alignment.Center,
            ) {
                CircularProgressIndicator(
                    modifier = Modifier.size(24.dp),
                    strokeWidth = 2.dp,
                    color = colors.foregroundMuted,
                )
            }
            loadError != null -> Column(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(horizontal = 20.dp, vertical = 24.dp),
                horizontalAlignment = Alignment.CenterHorizontally,
                verticalArrangement = Arrangement.spacedBy(12.dp),
            ) {
                Text(
                    text = loadError,
                    color = colors.foregroundMuted,
                    fontSize = 14.sp,
                    textAlign = TextAlign.Center,
                )
                TextButton(
                    onClick = onRetry,
                    modifier = Modifier.heightIn(min = 48.dp),
                ) {
                    Text(text = "Retry", color = colors.foreground, fontSize = 14.sp)
                }
            }
            subagents.isEmpty() -> Box(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(horizontal = 20.dp, vertical = 24.dp),
                contentAlignment = Alignment.Center,
            ) {
                Text(
                    text = "No agents in this turn.",
                    color = colors.foregroundMuted,
                    fontSize = 14.sp,
                    textAlign = TextAlign.Center,
                )
            }
            else -> LazyColumn(
                modifier = Modifier
                    .fillMaxWidth()
                    .weight(1f),
            ) {
                items(subagents, key = { it.id }) { subagent ->
                    val openTarget = ThreadAgentsPresentation.resolveOpenTarget(subagent, environmentId)
                        ?.takeIf(canOpenThread)
                    val stopTarget = ThreadAgentsPresentation.resolveStopTarget(subagent, threadId, canOperate)
                    AgentSheetRow(
                        subagent = subagent,
                        openTarget = openTarget,
                        stopTarget = stopTarget,
                        stopping = subagent.id in stoppingIds,
                        nowMs = nowMs,
                        onOpen = { target -> onOpenThread(target) },
                        onStop = { target -> onRequestStop(subagent, target) },
                    )
                    Box(
                        modifier = Modifier
                            .fillMaxWidth()
                            .padding(horizontal = 20.dp)
                            .height(GoatTokens.BorderWidth)
                            .background(colors.border),
                    )
                }
            }
        }
    }
}

@Composable
private fun AgentSheetRow(
    subagent: SubagentEntry,
    openTarget: SubagentOpenTarget?,
    stopTarget: SubagentStopTarget?,
    stopping: Boolean,
    nowMs: Long,
    onOpen: (SubagentOpenTarget) -> Unit,
    onStop: (SubagentStopTarget) -> Unit,
) {
    val colors = GoatTheme.colors
    val title = ThreadAgentsPresentation.rowTitle(subagent)
    val tone = ThreadAgentsPresentation.rowTone(subagent.status)
    val statusText = ThreadAgentsPresentation.statusLabel(subagent.status)
    val elapsed = ThreadAgentsPresentation.elapsedLabel(subagent, nowMs)
    val detail = ThreadAgentsPresentation.detailPreview(subagent.detail)
    val toneColor = when (tone) {
        SubagentRowTone.WORKING -> colors.focus
        SubagentRowTone.COMPLETED -> colors.statusOnline
        SubagentRowTone.FAILED -> colors.danger
        SubagentRowTone.STOPPED -> colors.foregroundMuted
    }
    val metadata = buildList {
        subagent.providerName?.takeIf { it.isNotBlank() }?.let(::add)
        subagent.modelLabel?.takeIf { it.isNotBlank() }?.let(::add)
        subagent.effortLabel?.takeIf { it.isNotBlank() }?.let(::add)
        subagent.branchName?.takeIf { it.isNotBlank() }?.let(::add)
        subagent.folderName?.takeIf { it.isNotBlank() }?.let(::add)
    }.joinToString(" · ")
    val closedHint = if (subagent.remoteHost != null) {
        "Runs on ${subagent.remoteHost}. Connect to it to open this agent's thread."
    } else {
        "Provider-managed agent. Its work appears in the transcript."
    }

    Row(
        modifier = Modifier
            .fillMaxWidth()
            .padding(horizontal = 20.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Row(
            modifier = Modifier
                .weight(1f)
                .heightIn(min = 48.dp)
                .then(
                    if (openTarget != null) {
                        Modifier.clickable(
                            interactionSource = remember(subagent.id) { MutableInteractionSource() },
                            indication = ripple(),
                            onClickLabel = "Opens this agent's thread",
                            role = Role.Button,
                            onClick = { onOpen(openTarget) },
                        )
                    } else {
                        Modifier
                    },
                )
                .semantics(mergeDescendants = true) {
                    if (openTarget == null) {
                        contentDescription = "$title, $statusText. $closedHint"
                    }
                }
                .padding(vertical = 14.dp),
            horizontalArrangement = Arrangement.spacedBy(12.dp),
            verticalAlignment = Alignment.Top,
        ) {
            Box(
                modifier = Modifier
                    .padding(top = 6.dp)
                    .size(8.dp)
                    .background(toneColor, CircleShape),
            )
            Column(
                modifier = Modifier.weight(1f),
                verticalArrangement = Arrangement.spacedBy(4.dp),
            ) {
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    Text(
                        text = title,
                        modifier = Modifier.weight(1f, fill = false),
                        color = colors.foreground,
                        fontSize = 14.sp,
                        fontWeight = FontWeight.Medium,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                    Text(text = "·", color = colors.foregroundMuted, fontSize = 12.sp)
                    Text(
                        text = statusText,
                        color = toneColor,
                        fontSize = 12.sp,
                        fontWeight = FontWeight.Medium,
                        maxLines = 1,
                    )
                    if (elapsed != null) {
                        Text(
                            text = elapsed,
                            color = colors.foregroundMuted,
                            fontSize = 12.sp,
                            style = GoatTokens.TabularNumericStyle,
                        )
                    }
                    if (openTarget != null) {
                        Icon(
                            imageVector = Icons.Outlined.ChevronRight,
                            contentDescription = null,
                            modifier = Modifier.size(16.dp),
                            tint = colors.foregroundTertiary,
                        )
                    }
                }
                if (metadata.isNotEmpty()) {
                    Text(
                        text = metadata,
                        color = colors.foregroundMuted,
                        fontSize = 12.sp,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
                subagent.memoryAccessLabel?.takeIf { it.isNotBlank() }?.let { memory ->
                    Text(
                        text = memory,
                        color = colors.foregroundMuted,
                        fontSize = 12.sp,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
                if (detail != null) {
                    Text(
                        text = detail,
                        color = if (tone == SubagentRowTone.FAILED) colors.danger else colors.foregroundMuted,
                        fontSize = 12.sp,
                        maxLines = 3,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
            }
        }
        if (stopTarget != null) {
            val stopLabel = subagent.workflow ?: title
            val kindWord = if (stopTarget.kind == SubagentStopKind.WORKFLOW) "workflow" else "agent"
            val verb = if (stopping) "Stopping" else "Stop"
            IconButton(
                onClick = { onStop(stopTarget) },
                enabled = !stopping,
                modifier = Modifier
                    .sizeIn(minWidth = 48.dp, minHeight = 48.dp)
                    .semantics { contentDescription = "$verb $kindWord $stopLabel" },
            ) {
                Icon(
                    imageVector = Icons.Outlined.Stop,
                    contentDescription = null,
                    tint = colors.danger,
                    modifier = Modifier.size(20.dp),
                )
            }
        }
    }
}

/** Shared sheet header matching RN `AndroidSheetHeader` (AndroidScreenHeader.tsx:205-237,334-338). */
@Composable
internal fun SheetHeaderBar(
    title: String,
    onBack: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    Column(modifier = modifier.fillMaxWidth()) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .heightIn(min = GoatTokens.HeaderRowHeight)
                .padding(horizontal = 4.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            IconButton(
                onClick = onBack,
                modifier = Modifier
                    .sizeIn(minWidth = 48.dp, minHeight = 48.dp)
                    .semantics { contentDescription = "Navigate up" },
            ) {
                Icon(
                    imageVector = Icons.AutoMirrored.Outlined.ArrowBack,
                    contentDescription = null,
                    tint = colors.foreground,
                )
            }
            Text(
                text = title,
                modifier = Modifier
                    .weight(1f)
                    .padding(end = 16.dp),
                color = colors.foreground,
                fontSize = 18.sp,
                fontWeight = FontWeight.SemiBold,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
        }
        Box(
            modifier = Modifier
                .fillMaxWidth()
                .height(GoatTokens.BorderWidth)
                .background(colors.border),
        )
    }
}
