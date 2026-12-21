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
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Check
import androidx.compose.material.icons.outlined.Close
import androidx.compose.material.icons.outlined.ErrorOutline
import androidx.compose.material.icons.outlined.RadioButtonUnchecked
import androidx.compose.material.icons.outlined.Remove
import androidx.compose.material.icons.outlined.Schedule
import androidx.compose.material.icons.outlined.WarningAmber
import androidx.compose.material.icons.automirrored.rounded.KeyboardArrowRight
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.lifecycle.compose.LocalLifecycleOwner
import org.json.JSONObject
import java.util.UUID
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.rpc.LiveGoatCoreClientProjections
import si.goat.mobile.designsystem.components.GoatModalSheet
import si.goat.mobile.designsystem.components.GoatSecondaryButton
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadFeedRunStatus
import si.goat.mobile.features.threads.ToolCallStatus

/** Canonical stage IDs (`packages/contracts/src/worktreeSetup.ts:15-22`). */
enum class WorktreeSetupStageId(val wireId: String, val defaultLabel: String) {
    FETCH("fetch", "Fetch base branch"),
    CHECKOUT("checkout", "Check out files"),
    SUBMODULES("submodules", "Init submodules"),
    SETUP_SCRIPT("setup-script", "Run setup script"),
    AGENT("agent", "Start agent"),
    ;

    companion object {
        fun fromWire(raw: String): WorktreeSetupStageId? =
            entries.firstOrNull { it.wireId.equals(raw.trim(), ignoreCase = true) }
    }
}

enum class WorktreeSetupStageStatus(val wireValue: String) {
    PENDING("pending"),
    RUNNING("running"),
    DONE("done"),
    SKIPPED("skipped"),
    WARNING("warning"),
    FAILED("failed"),
    ;

    companion object {
        fun fromWire(raw: String): WorktreeSetupStageStatus =
            entries.firstOrNull { it.wireValue.equals(raw.trim(), ignoreCase = true) } ?: PENDING
    }
}

enum class WorktreeSetupPhase(val wireValue: String) {
    RUNNING("running"),
    DONE("done"),
    FAILED("failed"),
    CANCELLED("cancelled"),
    ;

    companion object {
        fun fromWire(raw: String): WorktreeSetupPhase =
            entries.firstOrNull { it.wireValue.equals(raw.trim(), ignoreCase = true) } ?: RUNNING
    }
}

data class WorktreeSetupScriptInfo(
    val name: String,
    val command: String = "",
    val terminalId: String = "",
)

data class WorktreeSetupStage(
    val id: WorktreeSetupStageId,
    val status: WorktreeSetupStageStatus,
    val startedAtMs: Long? = null,
    val endedAtMs: Long? = null,
    val percent: Int? = null,
    val detail: String? = null,
    val tail: List<String> = emptyList(),
)

data class WorktreeSetupSnapshot(
    val threadId: String,
    val phase: WorktreeSetupPhase,
    val startedAtMs: Long?,
    val endedAtMs: Long?,
    val branch: String?,
    val baseRef: String?,
    val worktreePath: String?,
    val setupScript: WorktreeSetupScriptInfo?,
    val stages: List<WorktreeSetupStage>,
    val error: String?,
    val sequence: Int,
)

private val PREPARING_STAGES: List<WorktreeSetupStage> = listOf(
    WorktreeSetupStage(WorktreeSetupStageId.FETCH, WorktreeSetupStageStatus.PENDING),
    WorktreeSetupStage(WorktreeSetupStageId.CHECKOUT, WorktreeSetupStageStatus.PENDING),
    WorktreeSetupStage(WorktreeSetupStageId.SUBMODULES, WorktreeSetupStageStatus.PENDING),
    WorktreeSetupStage(WorktreeSetupStageId.SETUP_SCRIPT, WorktreeSetupStageStatus.PENDING),
)

/** Port of `apps/mobile/src/features/threads/worktree-setup-state.ts:resolveWorktreeSetupSnapshot`. */
fun resolveWorktreeSetupSnapshot(
    threadId: String?,
    latest: WorktreeSetupSnapshot?,
    held: WorktreeSetupSnapshot?,
): WorktreeSetupSnapshot? {
    val current = latest?.takeIf { it.threadId == threadId }
    val previous = held?.takeIf { it.threadId == threadId }
    return if (current != null && (previous == null || current.sequence >= previous.sequence)) {
        current
    } else {
        previous
    }
}

/** Port of `packages/client-runtime/src/worktreeSetup.ts:worktreeSetupAgentStarted`. */
fun worktreeSetupAgentStarted(snapshot: WorktreeSetupSnapshot): Boolean =
    snapshot.stages.any { it.id == WorktreeSetupStageId.AGENT && it.status == WorktreeSetupStageStatus.DONE }

/** Port of `apps/mobile/src/features/threads/worktree-setup-card.tsx:worktreeSetupHandedOff`. */
fun worktreeSetupHandedOff(snapshot: WorktreeSetupSnapshot, turnStarted: Boolean): Boolean =
    turnStarted && worktreeSetupAgentStarted(snapshot)

fun worktreeSetupWentWrong(snapshot: WorktreeSetupSnapshot): Boolean =
    snapshot.phase == WorktreeSetupPhase.FAILED ||
        snapshot.phase == WorktreeSetupPhase.CANCELLED ||
        (snapshot.phase == WorktreeSetupPhase.DONE &&
            snapshot.stages.any { it.id == WorktreeSetupStageId.SETUP_SCRIPT && it.status == WorktreeSetupStageStatus.FAILED })

/** Parses a canonical `WorktreeSetupSnapshot` JSON payload. */
fun parseWorktreeSetupSnapshot(obj: JSONObject): WorktreeSetupSnapshot? {
    val threadId = obj.optString("threadId", "").trim()
    if (threadId.isEmpty()) return null
    val stagesArr = obj.optJSONArray("stages")
    val stages = buildList {
        if (stagesArr != null) {
            for (i in 0 until stagesArr.length()) {
                val s = stagesArr.optJSONObject(i) ?: continue
                val id = WorktreeSetupStageId.fromWire(s.optString("id", "")) ?: continue
                val tailArr = s.optJSONArray("tail")
                val tail = buildList {
                    if (tailArr != null) {
                        for (k in 0 until tailArr.length()) add(tailArr.optString(k, ""))
                    }
                }
                add(
                    WorktreeSetupStage(
                        id = id,
                        status = WorktreeSetupStageStatus.fromWire(s.optString("status", "")),
                        startedAtMs = LiveGoatCoreClientProjections.parseRfc3339Ms(s.optString("startedAt", "")),
                        endedAtMs = LiveGoatCoreClientProjections.parseRfc3339Ms(s.optString("endedAt", "")),
                        percent = if (s.has("percent") && !s.isNull("percent")) s.optInt("percent") else null,
                        detail = if (s.isNull("detail")) null else s.optString("detail", "").ifBlank { null },
                        tail = tail,
                    ),
                )
            }
        }
    }
    val scriptObj = obj.optJSONObject("setupScript")
    val script = scriptObj?.let {
        WorktreeSetupScriptInfo(
            name = it.optString("name", "").ifBlank { "Setup script" },
            command = it.optString("command", ""),
            terminalId = it.optString("terminalId", ""),
        )
    }
    return WorktreeSetupSnapshot(
        threadId = threadId,
        phase = WorktreeSetupPhase.fromWire(obj.optString("phase", "running")),
        startedAtMs = LiveGoatCoreClientProjections.parseRfc3339Ms(obj.optString("startedAt", "")),
        endedAtMs = LiveGoatCoreClientProjections.parseRfc3339Ms(obj.optString("endedAt", "")),
        branch = if (obj.isNull("branch")) null else obj.optString("branch", "").ifBlank { null },
        baseRef = if (obj.isNull("baseRef")) null else obj.optString("baseRef", "").ifBlank { null },
        worktreePath = if (obj.isNull("worktreePath")) null else obj.optString("worktreePath", "").ifBlank { null },
        setupScript = script,
        stages = stages.ifEmpty { PREPARING_STAGES },
        error = if (obj.isNull("error")) null else obj.optString("error", "").ifBlank { null },
        sequence = obj.optInt("sequence", 0).coerceAtLeast(0),
    )
}

/** Derives a live or failed [WorktreeSetupSnapshot] from thread feed `workspace_preparation` items or `PREPARING` run. */
fun deriveWorktreeSetupFromItems(
    threadId: String,
    items: List<ThreadFeedItem>,
    latestRunStatus: ThreadFeedRunStatus?,
): WorktreeSetupSnapshot? {
    val prepItem = items.firstOrNull { it.toolCall?.itemType == "workspace_preparation" }
    if (prepItem != null) {
        val call = prepItem.toolCall!!
        val isFailed = call.status == ToolCallStatus.FAILED || call.isSevereError
        val isRunning = call.status == ToolCallStatus.RUNNING
        if (!isRunning && !isFailed) return null
        val tailLines = call.errorLog?.lines()?.takeLast(4).orEmpty()
        return WorktreeSetupSnapshot(
            threadId = threadId,
            phase = if (isRunning) WorktreeSetupPhase.RUNNING else WorktreeSetupPhase.FAILED,
            startedAtMs = prepItem.createdAtEpochMs,
            endedAtMs = if (isRunning) null else prepItem.createdAtEpochMs,
            branch = null,
            baseRef = null,
            worktreePath = null,
            setupScript = WorktreeSetupScriptInfo(name = call.commandOrPath.ifBlank { "Setup script" }),
            stages = listOf(
                WorktreeSetupStage(WorktreeSetupStageId.FETCH, WorktreeSetupStageStatus.DONE),
                WorktreeSetupStage(WorktreeSetupStageId.CHECKOUT, WorktreeSetupStageStatus.DONE),
                WorktreeSetupStage(WorktreeSetupStageId.SUBMODULES, WorktreeSetupStageStatus.SKIPPED),
                WorktreeSetupStage(
                    id = WorktreeSetupStageId.SETUP_SCRIPT,
                    status = if (isRunning) WorktreeSetupStageStatus.RUNNING else WorktreeSetupStageStatus.FAILED,
                    detail = call.summary.takeIf { it.isNotBlank() },
                    tail = tailLines,
                ),
            ),
            error = if (isFailed) call.summary.ifBlank { call.outputPreview } else null,
            sequence = 1,
        )
    }
    if (latestRunStatus == ThreadFeedRunStatus.PREPARING) {
        return WorktreeSetupSnapshot(
            threadId = threadId,
            phase = WorktreeSetupPhase.RUNNING,
            startedAtMs = System.currentTimeMillis(),
            endedAtMs = null,
            branch = null,
            baseRef = null,
            worktreePath = null,
            setupScript = null,
            stages = PREPARING_STAGES,
            error = null,
            sequence = 0,
        )
    }
    return null
}

/** Dispatches canonical `cancel_worktree_setup` RPC (`B18-THR-01`) over [LiveViewHostRpc]. */
suspend fun cancelWorktreeSetupRpc(
    coreClient: GoatCoreClient,
    environmentId: String?,
    threadId: String,
): CoreActionResult {
    val cleanThreadId = HostScopedThreadId.parse(threadId, environmentId.orEmpty()).threadId.trim()
    if (cleanThreadId.isEmpty()) return CoreActionResult.Rejected("Thread ID is required to cancel worktree setup.")
    val rpc = coreClient as? LiveViewHostRpc
        ?: return CoreActionResult.Unavailable("Worktree setup cancellation requires a connected host.")
    val (transportEnv, machineRef) = ThreadRequestWireParser.resolveFleetTransportAndMachine(coreClient, environmentId)
    val params = JSONObject()
        .put("threadId", cleanThreadId)
        .apply { machineRef?.let { put("machine", it) } }
    return when (
        val res = rpc.performLiveViewRpc(
            environmentId = transportEnv,
            method = "cancel_worktree_setup",
            params = params,
            clientRequestId = "crq-${UUID.randomUUID()}",
        )
    ) {
        is CoreValueResult.Success -> CoreActionResult.Accepted
        is CoreValueResult.Failure -> if (res.isUnavailable) {
            CoreActionResult.Unavailable(res.message)
        } else {
            CoreActionResult.Rejected(res.message)
        }
    }
}

private fun formatElapsed(startMs: Long?, endMs: Long?, nowMs: Long): String? {
    val start = startMs ?: return null
    val delta = ((endMs ?: nowMs) - start).coerceAtLeast(0L)
    return formatThreadWorkDuration(delta.toDouble())
}

/** Placeholder card while waiting for the first worktree setup snapshot (`WorktreePreparingHeader`). */
@Composable
fun WorktreePreparingHeader(modifier: Modifier = Modifier) {
    val colors = GoatTheme.colors
    Column(modifier = modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 4.dp)) {
        Row(
            modifier = Modifier.fillMaxWidth().heightIn(min = 44.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text(
                text = "Setting up worktree…",
                style = PendingBodyStyle,
                color = colors.foregroundMuted,
            )
        }
        HorizontalDivider(color = colors.border, thickness = GoatTokens.BorderWidth)
        Column(modifier = Modifier.padding(top = 4.dp, bottom = 6.dp)) {
            PREPARING_STAGES.forEach { stage ->
                WorktreeStageRow(stage = stage, scriptName = null, nowMs = 0L, compact = true)
            }
        }
    }
}

/**
 * Worktree setup progress card (`B18-THR-01`, matching RN `worktree-setup-card.tsx`):
 * renders the full progress header card before agent handoff, a compact `"Background setup"` chip
 * while running after handoff, or a failure summary row if setup went wrong.
 */
@Composable
fun WorktreeSetupCard(
    snapshot: WorktreeSetupSnapshot,
    turnStarted: Boolean,
    detailsOpen: Boolean,
    foldAvailable: Boolean,
    onOpenDetails: () -> Unit,
    onCancel: () -> Unit,
    onWorkLocally: (() -> Unit)?,
    modifier: Modifier = Modifier,
) {
    if (worktreeSetupHandedOff(snapshot, turnStarted)) {
        if (snapshot.phase == WorktreeSetupPhase.RUNNING && !foldAvailable) {
            WorktreeSetupFoldChip(
                scriptName = snapshot.setupScript?.name ?: "Setup script",
                onOpenDetails = onOpenDetails,
                modifier = modifier,
            )
        } else if (worktreeSetupWentWrong(snapshot)) {
            WorktreeSetupSummaryRow(snapshot = snapshot, onOpenDetails = onOpenDetails, modifier = modifier)
        }
        return
    }
    WorktreeSetupHeaderCard(
        snapshot = snapshot,
        detailsOpen = detailsOpen,
        onOpenDetails = onOpenDetails,
        modifier = modifier,
    )
}

@Composable
private fun WorktreeSetupHeaderCard(
    snapshot: WorktreeSetupSnapshot,
    detailsOpen: Boolean,
    onOpenDetails: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val running = snapshot.phase == WorktreeSetupPhase.RUNNING
    val lifecycleOwner = LocalLifecycleOwner.current
    var nowMs by remember(snapshot.startedAtMs) { mutableLongStateOf(System.currentTimeMillis()) }
    LaunchedEffect(running, lifecycleOwner) {
        if (!running) return@LaunchedEffect
        runWorkingTicker(lifecycleOwner.lifecycle) { nowMs = System.currentTimeMillis() }
    }
    val failed = snapshot.phase == WorktreeSetupPhase.FAILED ||
        snapshot.stages.any { it.status == WorktreeSetupStageStatus.FAILED }
    val headerLabel = when {
        running -> "Setting up worktree…"
        snapshot.phase == WorktreeSetupPhase.CANCELLED -> "Worktree setup cancelled"
        snapshot.phase == WorktreeSetupPhase.FAILED -> "Worktree setup failed"
        failed -> "Setup script failed"
        else -> "Worktree ready"
    }

    Column(
        modifier = modifier
            .fillMaxWidth()
            .padding(horizontal = 16.dp, vertical = 4.dp)
            .semantics { contentDescription = "Worktree setup" },
    ) {
        Row(
            modifier = Modifier.fillMaxWidth().heightIn(min = 44.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Text(
                text = headerLabel,
                style = PendingBodyStyle,
                color = if (failed) colors.danger else colors.foregroundMuted,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.weight(1f),
            )
            formatElapsed(snapshot.startedAtMs, snapshot.endedAtMs, nowMs)?.let { elapsed ->
                Text(
                    text = elapsed,
                    style = GoatTokens.TabularNumericStyle.copy(fontSize = 12.sp),
                    color = colors.foregroundMuted,
                )
            }
            Row(
                modifier = Modifier
                    .heightIn(min = 44.dp)
                    .clip(RoundedCornerShape(8.dp))
                    .clickable(role = Role.Button, onClickLabel = "Worktree setup details", onClick = onOpenDetails)
                    .padding(horizontal = 6.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(4.dp),
            ) {
                if (failed) {
                    Icon(Icons.Outlined.ErrorOutline, null, tint = colors.danger, modifier = Modifier.size(13.dp))
                }
                Text(text = "Details", style = PendingNoteStyle, color = colors.foregroundMuted)
                Icon(Icons.AutoMirrored.Rounded.KeyboardArrowRight, null, tint = colors.foregroundMuted, modifier = Modifier.size(14.dp))
            }
        }
        HorizontalDivider(color = colors.border, thickness = GoatTokens.BorderWidth)
        Column(modifier = Modifier.padding(top = 4.dp, bottom = 6.dp)) {
            snapshot.stages
                .filter { it.id != WorktreeSetupStageId.AGENT }
                .forEach { stage ->
                    WorktreeStageRow(
                        stage = stage,
                        scriptName = snapshot.setupScript?.name,
                        nowMs = nowMs,
                        compact = true,
                        animate = !detailsOpen,
                    )
                }
        }
    }
}

@Composable
fun WorktreeSetupFoldChip(
    scriptName: String,
    onOpenDetails: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    Surface(
        shape = CircleShape,
        color = colors.card,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        modifier = modifier
            .clip(CircleShape)
            .clickable(
                role = Role.Button,
                onClickLabel = "Background setup is still running: $scriptName. Show setup progress.",
                onClick = onOpenDetails,
            ),
    ) {
        Row(
            modifier = Modifier.padding(horizontal = 10.dp, vertical = 6.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            CircularProgressIndicator(
                modifier = Modifier.size(12.dp),
                strokeWidth = 1.5.dp,
                color = colors.foregroundMuted,
            )
            Text(
                text = "Background setup",
                style = PendingNoteStyle,
                color = colors.foregroundMuted,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
        }
    }
}

@Composable
private fun WorktreeSetupSummaryRow(
    snapshot: WorktreeSetupSnapshot,
    onOpenDetails: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val label = when (snapshot.phase) {
        WorktreeSetupPhase.FAILED -> "Worktree setup failed"
        WorktreeSetupPhase.CANCELLED -> "Worktree setup cancelled"
        else -> "Worktree ready, setup script failed"
    }
    Row(
        modifier = modifier
            .fillMaxWidth()
            .padding(horizontal = 16.dp, vertical = 4.dp)
            .heightIn(min = 36.dp)
            .clip(RoundedCornerShape(8.dp))
            .clickable(role = Role.Button, onClickLabel = "$label. Show setup details.", onClick = onOpenDetails)
            .padding(horizontal = 4.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Icon(Icons.Outlined.Close, null, tint = colors.danger, modifier = Modifier.size(15.dp))
        Text(
            text = label,
            style = PendingBodyStyle,
            color = colors.danger,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier.weight(1f),
        )
        formatElapsed(snapshot.startedAtMs, snapshot.endedAtMs, System.currentTimeMillis())?.let { elapsed ->
            Text(
                text = elapsed,
                style = GoatTokens.TabularNumericStyle.copy(fontSize = 12.sp),
                color = colors.foregroundMuted,
            )
        }
        Icon(Icons.AutoMirrored.Rounded.KeyboardArrowRight, null, tint = colors.foregroundMuted, modifier = Modifier.size(14.dp))
    }
}

/**
 * Worktree setup details modal sheet (`B18-THR-01`, matching RN `worktree-setup-sheet.android.tsx`
 * & `SetupDetailsSheet` in `worktree-setup-card.tsx`).
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun WorktreeSetupDetailsSheet(
    snapshot: WorktreeSetupSnapshot,
    turnStarted: Boolean,
    onCancel: () -> Unit,
    onWorkLocally: (() -> Unit)?,
    onClose: () -> Unit,
) {
    val colors = GoatTheme.colors
    val running = snapshot.phase == WorktreeSetupPhase.RUNNING
    val canCancel = running && !turnStarted
    val lifecycleOwner = LocalLifecycleOwner.current
    var nowMs by remember(snapshot.startedAtMs) { mutableLongStateOf(System.currentTimeMillis()) }
    LaunchedEffect(running, lifecycleOwner) {
        if (!running) return@LaunchedEffect
        runWorkingTicker(lifecycleOwner.lifecycle) { nowMs = System.currentTimeMillis() }
    }

    GoatModalSheet(
        onDismissRequest = onClose,
        title = "Worktree setup",
        onClose = onClose,
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .verticalScroll(rememberScrollState())
                .padding(horizontal = 20.dp, vertical = 12.dp),
            verticalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            snapshot.stages
                .filter { it.id != WorktreeSetupStageId.AGENT }
                .forEach { stage ->
                    WorktreeStageRow(
                        stage = stage,
                        scriptName = snapshot.setupScript?.name,
                        nowMs = nowMs,
                        compact = false,
                    )
                    if (stage.id == WorktreeSetupStageId.SETUP_SCRIPT &&
                        (stage.status == WorktreeSetupStageStatus.RUNNING ||
                            stage.status == WorktreeSetupStageStatus.FAILED ||
                            stage.tail.isNotEmpty())
                    ) {
                        WorktreeOutputTail(
                            lines = stage.tail,
                            failed = stage.status == WorktreeSetupStageStatus.FAILED,
                        )
                    }
                }
            if (snapshot.phase == WorktreeSetupPhase.FAILED && !snapshot.error.isNullOrBlank()) {
                SelectionContainer {
                    Text(
                        text = snapshot.error,
                        style = PendingNoteStyle,
                        color = colors.danger,
                        modifier = Modifier.padding(start = 32.dp, top = 6.dp),
                    )
                }
            }
            if (canCancel) {
                HorizontalDivider(
                    color = colors.border,
                    thickness = GoatTokens.BorderWidth,
                    modifier = Modifier.padding(top = 8.dp),
                )
                Row(
                    modifier = Modifier.fillMaxWidth().padding(top = 8.dp, bottom = 12.dp),
                    horizontalArrangement = Arrangement.spacedBy(12.dp, Alignment.End),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    GoatSecondaryButton(
                        text = "Cancel setup",
                        destructive = true,
                        onClick = {
                            onClose()
                            onCancel()
                        },
                    )
                    if (onWorkLocally != null) {
                        GoatSecondaryButton(
                            text = "Work locally",
                            onClick = {
                                onClose()
                                onWorkLocally()
                            },
                        )
                    }
                }
            }
        }
    }
}

@Composable
private fun WorktreeStageRow(
    stage: WorktreeSetupStage,
    scriptName: String?,
    nowMs: Long,
    compact: Boolean,
    animate: Boolean = true,
) {
    val colors = GoatTheme.colors
    val label = if (stage.id == WorktreeSetupStageId.SETUP_SCRIPT) {
        scriptName?.takeIf { it.isNotBlank() } ?: stage.id.defaultLabel
    } else {
        stage.id.defaultLabel
    }
    val detail = when {
        stage.status == WorktreeSetupStageStatus.PENDING -> null
        stage.status == WorktreeSetupStageStatus.SKIPPED -> stage.detail ?: "skipped"
        stage.id == WorktreeSetupStageId.CHECKOUT &&
            stage.status == WorktreeSetupStageStatus.RUNNING &&
            stage.percent != null -> "${stage.percent}%"
        else -> stage.detail
    }
    val iconColor = when (stage.status) {
        WorktreeSetupStageStatus.FAILED -> colors.danger
        WorktreeSetupStageStatus.WARNING -> colors.warning
        else -> colors.foregroundMuted
    }
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(min = if (compact) 32.dp else 44.dp)
            .alpha(if (stage.status == WorktreeSetupStageStatus.PENDING) 0.4f else 1f)
            .semantics { contentDescription = "$label, ${stage.status.wireValue}" },
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Box(modifier = Modifier.size(24.dp), contentAlignment = Alignment.Center) {
            if (stage.status == WorktreeSetupStageStatus.RUNNING && animate) {
                CircularProgressIndicator(
                    modifier = Modifier.size(14.dp),
                    strokeWidth = 1.6.dp,
                    color = colors.foregroundMuted,
                )
            } else {
                val icon = when (stage.status) {
                    WorktreeSetupStageStatus.PENDING -> Icons.Outlined.RadioButtonUnchecked
                    WorktreeSetupStageStatus.RUNNING -> Icons.Outlined.Schedule
                    WorktreeSetupStageStatus.DONE -> Icons.Outlined.Check
                    WorktreeSetupStageStatus.SKIPPED -> Icons.Outlined.Remove
                    WorktreeSetupStageStatus.FAILED -> Icons.Outlined.Close
                    WorktreeSetupStageStatus.WARNING -> Icons.Outlined.WarningAmber
                }
                Icon(icon, null, tint = iconColor, modifier = Modifier.size(14.dp))
            }
        }
        Text(
            text = label,
            style = PendingBodyStyle,
            color = if (stage.status == WorktreeSetupStageStatus.FAILED) colors.danger else colors.foregroundMuted,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier.weight(1f),
        )
        if (!detail.isNullOrBlank()) {
            Text(
                text = detail,
                style = PendingNoteStyle,
                color = colors.foregroundMuted,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
        }
        if (stage.status != WorktreeSetupStageStatus.PENDING && stage.status != WorktreeSetupStageStatus.SKIPPED) {
            formatElapsed(stage.startedAtMs, stage.endedAtMs, nowMs)?.let { elapsed ->
                Text(
                    text = elapsed,
                    style = GoatTokens.TabularNumericStyle.copy(fontSize = 12.sp),
                    color = colors.foregroundMuted,
                )
            }
        }
    }
}

@Composable
private fun WorktreeOutputTail(lines: List<String>, failed: Boolean) {
    val colors = GoatTheme.colors
    val slots = (0 until 4).map { idx ->
        lines.getOrNull(lines.size - 4 + idx)?.takeIf { it.isNotEmpty() } ?: "\u00A0"
    }
    Surface(
        shape = RoundedCornerShape(8.dp),
        color = if (failed) colors.dangerSurface else colors.groupedCard,
        border = BorderStroke(GoatTokens.BorderWidth, if (failed) colors.dangerBorder else colors.border),
        modifier = Modifier
            .fillMaxWidth()
            .padding(start = 32.dp, bottom = 6.dp)
            .semantics { contentDescription = "Setup script output" },
    ) {
        SelectionContainer {
            Column(modifier = Modifier.padding(horizontal = 10.dp, vertical = 8.dp)) {
                slots.forEach { line ->
                    Text(
                        text = line,
                        style = PendingNoteStyle.copy(fontFamily = FontFamily.Monospace),
                        color = if (failed) colors.danger else colors.foregroundMuted,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
            }
        }
    }
}
