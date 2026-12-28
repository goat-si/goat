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
import androidx.compose.runtime.compositionLocalOf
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
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.lifecycle.compose.LocalLifecycleOwner
import si.goat.mobile.R
import si.goat.mobile.designsystem.components.GoatModalSheet
import si.goat.mobile.designsystem.components.GoatSecondaryButton
import si.goat.mobile.designsystem.components.GoatSelectionContainer
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens

private fun formatElapsed(startMs: Long?, endMs: Long?, nowMs: Long): String? {
    val start = startMs ?: return null
    val delta = ((endMs ?: nowMs) - start).coerceAtLeast(0L)
    return formatThreadWorkDuration(delta.toDouble())
}

/** What the person can do about a failed setup, for its details sheet. */
internal class PreparationActions(val state: ThreadPreparationState, val enabled: Boolean, val onRetry: (skipSetup: Boolean) -> Unit)

internal val LocalPreparationActions = compositionLocalOf<PreparationActions?> { null }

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
                text = stringResource(R.string.l10n_wt_setting_up),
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
 * renders the full progress header card before agent handoff, a compact background setup chip (`l10n_wt_background`)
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
                scriptName = snapshot.setupScript?.name ?: stringResource(R.string.l10n_wt_setup_script),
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
        running -> stringResource(R.string.l10n_wt_setting_up)
        snapshot.phase == WorktreeSetupPhase.CANCELLED -> stringResource(R.string.l10n_wt_cancelled)
        snapshot.phase == WorktreeSetupPhase.FAILED -> stringResource(R.string.l10n_wt_failed)
        failed -> stringResource(R.string.l10n_wt_script_failed)
        else -> stringResource(R.string.l10n_wt_ready)
    }

    val setupDescription = stringResource(R.string.l10n_wt_title)
    val detailsLabel = stringResource(R.string.l10n_wt_details_a11y)
    Column(
        modifier = modifier
            .fillMaxWidth()
            .padding(horizontal = 16.dp, vertical = 4.dp)
            .semantics { contentDescription = setupDescription },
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
                    .clickable(role = Role.Button, onClickLabel = detailsLabel, onClick = onOpenDetails)
                    .padding(horizontal = 6.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(4.dp),
            ) {
                if (failed) {
                    Icon(Icons.Outlined.ErrorOutline, null, tint = colors.danger, modifier = Modifier.size(13.dp))
                }
                Text(text = stringResource(R.string.l10n_wt_details), style = PendingNoteStyle, color = colors.foregroundMuted)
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
    val progressLabel = stringResource(R.string.l10n_wt_background_a11y, scriptName)
    Surface(
        shape = CircleShape,
        color = colors.card,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        modifier = modifier
            .clip(CircleShape)
            .clickable(
                role = Role.Button,
                onClickLabel = progressLabel,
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
                text = stringResource(R.string.l10n_wt_background),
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
        WorktreeSetupPhase.FAILED -> stringResource(R.string.l10n_wt_failed)
        WorktreeSetupPhase.CANCELLED -> stringResource(R.string.l10n_wt_cancelled)
        else -> stringResource(R.string.l10n_wt_ready_script_failed)
    }
    val showDetailsLabel = stringResource(R.string.l10n_wt_show_details_a11y, label)
    Row(
        modifier = modifier
            .fillMaxWidth()
            .padding(horizontal = 16.dp, vertical = 4.dp)
            .heightIn(min = 36.dp)
            .clip(RoundedCornerShape(8.dp))
            .clickable(role = Role.Button, onClickLabel = showDetailsLabel, onClick = onOpenDetails)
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
        title = stringResource(R.string.l10n_wt_title),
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
                GoatSelectionContainer {
                    Text(
                        text = snapshot.error,
                        style = PendingNoteStyle,
                        color = colors.danger,
                        modifier = Modifier.padding(start = 32.dp, top = 6.dp),
                    )
                }
            }
            LocalPreparationActions.current?.takeIf { snapshot.phase == WorktreeSetupPhase.FAILED }?.let { actions ->
                ThreadPreparationActions(
                    actions.state, actions.enabled, onRetry = { skip -> onClose(); actions.onRetry(skip) },
                    modifier = Modifier.padding(start = 32.dp, top = 8.dp, bottom = 12.dp),
                )
            }
            val offersLocal = onWorkLocally != null && (canCancel || snapshot.phase == WorktreeSetupPhase.FAILED)
            if (canCancel || offersLocal) {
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
                    if (canCancel) GoatSecondaryButton(
                        text = stringResource(R.string.l10n_wt_cancel_setup),
                        destructive = true,
                        onClick = {
                            onClose()
                            onCancel()
                        },
                    )
                    if (offersLocal && onWorkLocally != null) {
                        GoatSecondaryButton(
                            text = stringResource(R.string.l10n_wt_work_locally),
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
        scriptName?.takeIf { it.isNotBlank() } ?: worktreeStageLabel(stage.id)
    } else {
        worktreeStageLabel(stage.id)
    }
    val detail = when {
        stage.status == WorktreeSetupStageStatus.PENDING -> null
        stage.status == WorktreeSetupStageStatus.SKIPPED -> stage.detail ?: stringResource(R.string.l10n_wt_status_skipped)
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
    val rowDescription = stringResource(R.string.l10n_wt_stage_a11y, label, worktreeStatusWord(stage.status))
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(min = if (compact) 32.dp else 44.dp)
            .alpha(if (stage.status == WorktreeSetupStageStatus.PENDING) 0.4f else 1f)
            .semantics { contentDescription = rowDescription },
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
    val outputDescription = stringResource(R.string.l10n_wt_output_a11y)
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
            .semantics { contentDescription = outputDescription },
    ) {
        GoatSelectionContainer {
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

/** The name of a stage in the phone's language. [WorktreeSetupStageId.defaultLabel] stays the canonical English. */
@Composable
private fun worktreeStageLabel(id: WorktreeSetupStageId): String = stringResource(
    when (id) {
        WorktreeSetupStageId.FETCH -> R.string.l10n_wt_stage_fetch
        WorktreeSetupStageId.CHECKOUT -> R.string.l10n_wt_stage_checkout
        WorktreeSetupStageId.SUBMODULES -> R.string.l10n_wt_stage_submodules
        WorktreeSetupStageId.SETUP_SCRIPT -> R.string.l10n_wt_stage_setup_script
        WorktreeSetupStageId.AGENT -> R.string.l10n_wt_stage_agent
    },
)

/** What a screen reader says after the stage name; in English the wire word itself. */
@Composable
private fun worktreeStatusWord(status: WorktreeSetupStageStatus): String = stringResource(
    when (status) {
        WorktreeSetupStageStatus.PENDING -> R.string.l10n_wt_status_pending
        WorktreeSetupStageStatus.RUNNING -> R.string.l10n_wt_status_running
        WorktreeSetupStageStatus.DONE -> R.string.l10n_wt_status_done
        WorktreeSetupStageStatus.SKIPPED -> R.string.l10n_wt_status_skipped
        WorktreeSetupStageStatus.WARNING -> R.string.l10n_wt_status_warning
        WorktreeSetupStageStatus.FAILED -> R.string.l10n_wt_status_failed
    },
)
