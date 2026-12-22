package si.goat.mobile.features.prs.detail

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyListScope
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.OpenInNew
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material.icons.rounded.Cloud
import androidx.compose.material.icons.rounded.Layers
import androidx.compose.material.icons.rounded.PlayArrow
import androidx.compose.material.icons.rounded.Refresh
import androidx.compose.material.icons.rounded.Schedule
import androidx.compose.material.icons.rounded.Tune
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import java.util.Locale
import si.goat.mobile.R
import si.goat.mobile.designsystem.components.GoatPrimaryButton
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.prs.data.PullRequestDetail
import si.goat.mobile.features.prs.data.PullRequestForgeActionKind
import si.goat.mobile.features.prs.data.PullRequestWorkflowInput
import si.goat.mobile.features.prs.data.PullRequestWorkflowInputKind
import si.goat.mobile.features.prs.data.StatusGlyph
import si.goat.mobile.features.prs.data.StatusTone
import si.goat.mobile.features.prs.ui.PullRequestMenu
import si.goat.mobile.features.prs.ui.PullRequestMenuItem

/** Re-run rows under Checks (WEB PrRerunFailedChecks and PrRerunAllChecks). */
@Composable
internal fun PullRequestRerunRows(
    allowed: Set<PullRequestForgeActionKind>,
    busy: Boolean,
    onAction: (PullRequestForgeActionKind) -> Unit,
) {
    val locale = forgeLocale()
    for (kind in listOf(PullRequestForgeActionKind.RERUN_FAILED_CHECKS, PullRequestForgeActionKind.RERUN_ALL_CHECKS)) {
        if (kind !in allowed) continue
        val failedOnly = kind == PullRequestForgeActionKind.RERUN_FAILED_CHECKS
        PullRequestCardRow(
            title = if (failedOnly) PullRequestForgeActionStrings.rerunFailed(locale) else PullRequestForgeActionStrings.rerunAll(locale),
            icon = Icons.Rounded.Refresh,
            onClick = if (busy) null else ({ onAction(kind) }),
        )
    }
}

/** Where the pull request is in the merge queue, and the way in or out (WEB PrMergeQueue). Hidden when it has no queue to join. */
@Composable
internal fun PullRequestMergeQueueRow(
    pr: PullRequestDetail,
    allowed: Set<PullRequestForgeActionKind>,
    busy: Boolean,
    onAction: (PullRequestForgeActionKind) -> Unit,
) {
    val locale = forgeLocale()
    val entry = pr.mergeQueue?.takeIf { it.enabled }?.entryState
    val kind = listOf(PullRequestForgeActionKind.DEQUEUE_MERGE_QUEUE, PullRequestForgeActionKind.ENQUEUE_MERGE_QUEUE).firstOrNull { it in allowed }
    if (kind == null && entry == null) return
    HorizontalDivider(thickness = GoatTokens.BorderWidth, color = GoatTheme.colors.divider)
    PullRequestCardRow(
        title = when (kind) {
            PullRequestForgeActionKind.DEQUEUE_MERGE_QUEUE -> PullRequestForgeActionStrings.dequeue(locale)
            PullRequestForgeActionKind.ENQUEUE_MERGE_QUEUE -> PullRequestForgeActionStrings.enqueue(locale)
            else -> PullRequestForgeActionStrings.mergeQueue(locale)
        },
        icon = Icons.Rounded.Layers,
        value = PullRequestForgeActionStrings.state(entry, locale),
        onClick = if (kind == null || busy) null else ({ onAction(kind) }),
    )
}

@Composable
internal fun PullRequestForgeConfirmDialog(pending: PullRequestForgeConfirmation, onConfirm: () -> Unit, onDismiss: () -> Unit) =
    ForgeDialog(
        title = pending.title,
        message = pending.message,
        confirmLabel = pending.confirmLabel,
        destructive = pending.destructive,
        dismissLabel = stringResource(R.string.action_cancel),
        onConfirm = onConfirm,
        onDismiss = onDismiss,
    )

@Composable
private fun ForgeDialog(
    title: String,
    message: String,
    confirmLabel: String,
    destructive: Boolean,
    dismissLabel: String,
    onConfirm: () -> Unit,
    onDismiss: () -> Unit,
) {
    val colors = GoatTheme.colors
    AlertDialog(
        onDismissRequest = onDismiss,
        containerColor = colors.card,
        title = { Text(title, style = MaterialTheme.typography.titleMedium, color = colors.foreground) },
        text = { Text(message, style = MaterialTheme.typography.bodyMedium, color = colors.foregroundMuted) },
        dismissButton = { TextButton(onClick = onDismiss) { Text(dismissLabel, color = colors.foregroundMuted) } },
        confirmButton = {
            TextButton(onClick = onConfirm) { Text(confirmLabel, color = if (destructive) colors.danger else colors.foreground) }
        },
    )
}

private fun outcomeGlyph(outcome: String?): Pair<StatusGlyph, StatusTone> = when (outcome?.lowercase(Locale.ROOT)) {
    "success" -> StatusGlyph.PASSED to StatusTone.SUCCESS
    "failure", "timed_out", "startup_failure", "error" -> StatusGlyph.FAILED to StatusTone.DANGER
    "in_progress", "queued", "requested", "waiting", "pending", "action_required" -> StatusGlyph.PENDING to StatusTone.WARNING
    else -> StatusGlyph.SKIPPED to StatusTone.MUTED
}

internal fun LazyListScope.workflowRunRows(
    state: PullRequestForgeUiState,
    allowed: Set<PullRequestForgeActionKind>,
    locale: Locale,
    holder: PullRequestForgeStateHolder,
) {
    if (PullRequestForgeActionKind.DISPATCH_WORKFLOW in allowed) {
        item(key = "dispatch") {
            PullRequestCardRow(
                title = PullRequestForgeActionStrings.runWorkflow(locale),
                icon = Icons.Rounded.PlayArrow,
                onClick = { holder.open(PullRequestForgePage.DISPATCH) },
            )
        }
    }
    items(state.runs, key = { "run:${it.id}" }) { run ->
        val (glyph, tone) = outcomeGlyph(run.outcome)
        PullRequestCardRow(
            title = run.name,
            icon = statusGlyphIcon(glyph),
            iconTint = statusToneColor(tone),
            detail = listOf("#${run.runNumber}", run.event).filter { it.isNotBlank() }.joinToString(" \u00B7 "),
            value = PullRequestForgeActionStrings.state(run.outcome, locale),
            onClick = { holder.openRun(run) },
        )
    }
}

internal fun LazyListScope.workflowJobRows(
    state: PullRequestForgeUiState,
    allowed: Set<PullRequestForgeActionKind>,
    locale: Locale,
    holder: PullRequestForgeStateHolder,
    onOpenUrl: (String) -> Unit,
) {
    val run = state.run ?: return
    if (run.isRunning && PullRequestForgeActionKind.CANCEL_WORKFLOW_RUN in allowed) {
        item(key = "cancel-run") {
            PullRequestCardRow(
                title = PullRequestForgeActionStrings.cancelRun(locale),
                icon = Icons.Rounded.Close,
                destructive = true,
                onClick = if (state.isSaving) null else ({ holder.askToCancel(true) }),
            )
        }
    }
    run.url?.takeIf { it.startsWith("https://") }?.let { url ->
        item(key = "open-run") {
            PullRequestCardRow(
                title = PullRequestForgeStrings.openOnProvider(locale),
                icon = Icons.AutoMirrored.Rounded.OpenInNew,
                onClick = { onOpenUrl(url) },
            )
        }
    }
    items(state.jobs, key = { "job:${it.id}" }) { job ->
        val outcome = job.conclusion ?: job.status
        val (glyph, tone) = outcomeGlyph(outcome)
        PullRequestCardRow(
            title = job.name,
            icon = statusGlyphIcon(glyph),
            iconTint = statusToneColor(tone),
            value = PullRequestForgeActionStrings.state(outcome, locale),
        )
    }
}

internal fun LazyListScope.dispatchWorkflowRows(state: PullRequestForgeUiState, holder: PullRequestForgeStateHolder) =
    items(state.workflows, key = { "workflow:${it.id}" }) { workflow ->
        PullRequestCardRow(title = workflow.name, icon = Icons.Rounded.PlayArrow, onClick = { holder.openWorkflow(workflow) })
    }

/** The inputs a workflow declares (WEB WorkflowDispatch.tsx). */
internal fun LazyListScope.dispatchFormRows(
    state: PullRequestForgeUiState,
    pr: PullRequestDetail,
    locale: Locale,
    holder: PullRequestForgeStateHolder,
) {
    val workflow = state.workflow ?: return
    items(workflow.inputs, key = { "input:${it.name}" }) { field ->
        WorkflowInputRow(field, state.workflowInputs[field.name], locale) { holder.setWorkflowInput(field.name, it) }
    }
    item(key = "dispatch-run") {
        val head = pr.headSha
        GoatPrimaryButton(
            text = PullRequestForgeActionStrings.dispatch(locale),
            onClick = { if (head != null) holder.runWorkflow(head) },
            enabled = head != null && state.workflowReady && !state.isSaving,
            fullWidth = true,
            modifier = Modifier.padding(horizontal = 16.dp, vertical = 12.dp),
        )
    }
}

@Composable
private fun WorkflowInputRow(field: PullRequestWorkflowInput, value: String?, locale: Locale, onChange: (String) -> Unit) {
    val label = if (field.required) "${field.label} *" else field.label
    val options = when (field.kind) {
        PullRequestWorkflowInputKind.BOOLEAN -> listOf("true", "false")
        PullRequestWorkflowInputKind.CHOICE -> field.options
        else -> null
    }
    if (options == null) {
        OutlinedTextField(
            value = value.orEmpty(),
            onValueChange = onChange,
            label = { Text(label) },
            singleLine = true,
            keyboardOptions = KeyboardOptions(
                keyboardType = if (field.kind == PullRequestWorkflowInputKind.NUMBER) KeyboardType.Decimal else KeyboardType.Text,
            ),
            modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 6.dp),
        )
        return
    }
    var open by remember(field.name) { mutableStateOf(false) }
    Box(Modifier.fillMaxWidth()) {
        PullRequestCardRow(
            title = label,
            icon = Icons.Rounded.Tune,
            value = value?.ifBlank { null } ?: PullRequestForgeActionStrings.choose(locale),
            onClick = { open = true },
        )
        PullRequestMenu(
            expanded = open,
            items = options.map { PullRequestMenuItem(id = it, title = it, checked = it == value) },
            onDismiss = { open = false },
            onSelect = { chosen ->
                open = false
                onChange(chosen.id)
            },
        )
    }
}

/** What waits for a review comes first; the rest only opens its page. */
internal fun LazyListScope.deploymentRows(
    state: PullRequestForgeUiState,
    pr: PullRequestDetail,
    allowed: Set<PullRequestForgeActionKind>,
    locale: Locale,
    holder: PullRequestForgeStateHolder,
    onOpenUrl: (String) -> Unit,
) {
    val page = state.deployments ?: return
    val mayReview = PullRequestForgeActionKind.APPROVE_DEPLOYMENT in allowed && PullRequestForgeActionKind.REJECT_DEPLOYMENT in allowed
    // A person approves the code they looked at, so a list for another head only informs (WEB "stale deployment data").
    val sameHead = page.headSha == pr.headSha
    if (mayReview && !sameHead && page.pending.any { it.canApprove }) {
        item(key = "head-changed") { QuietLine(PullRequestForgeActionStrings.headChanged(locale)) }
    }
    items(page.pending, key = { "pending:${it.runId}:${it.environmentId}" }) { pending ->
        PullRequestCardRow(
            title = pending.environment,
            icon = Icons.Rounded.Schedule,
            iconTint = statusToneColor(StatusTone.WARNING),
            value = PullRequestForgeActionStrings.waiting(locale),
            onClick = if (mayReview && sameHead && pending.canApprove && !state.isSaving) ({ holder.reviewDeployment(pending) }) else null,
        )
    }
    items(page.deployments, key = { "deployment:${it.id}" }) { deployment ->
        // The address comes from the repository; open web pages only.
        val url = deployment.environmentUrl?.takeIf { it.startsWith("https://") || it.startsWith("http://") }
        PullRequestCardRow(
            title = deployment.environment,
            icon = Icons.Rounded.Cloud,
            value = PullRequestForgeActionStrings.state(deployment.state, locale),
            detail = url,
            onClick = url?.let { { onOpenUrl(it) } },
        )
    }
}

/** The questions of the workflow and deployment pages. */
@Composable
internal fun PullRequestWorkflowDialogs(state: PullRequestForgeUiState, pr: PullRequestDetail, locale: Locale, holder: PullRequestForgeStateHolder) {
    val head = pr.headSha ?: return
    if (state.confirmsCancel) {
        ForgeDialog(
            title = PullRequestForgeActionStrings.cancelRunTitle(locale),
            message = PullRequestForgeActionStrings.cancelRunBody(state.run?.name.orEmpty(), locale),
            confirmLabel = PullRequestForgeActionStrings.cancelRun(locale),
            destructive = true,
            dismissLabel = PullRequestForgeActionStrings.keepRunning(locale),
            onConfirm = { holder.cancelRun(head) },
            onDismiss = { holder.askToCancel(false) },
        )
    }
    val pending = state.reviewing ?: return
    val colors = GoatTheme.colors
    var comment by remember(pending) { mutableStateOf("") }
    AlertDialog(
        onDismissRequest = { holder.reviewDeployment(null) },
        containerColor = colors.card,
        title = {
            Text(
                PullRequestForgeActionStrings.reviewDeployment(pending.environment, locale),
                style = MaterialTheme.typography.titleMedium,
                color = colors.foreground,
            )
        },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
                Text(
                    PullRequestForgeActionStrings.reviewDeploymentBody(locale),
                    style = MaterialTheme.typography.bodyMedium,
                    color = colors.foregroundMuted,
                )
                OutlinedTextField(
                    value = comment,
                    onValueChange = { comment = it.take(MAX_COMMENT) },
                    label = { Text(PullRequestForgeActionStrings.comment(locale)) },
                    maxLines = 4,
                    modifier = Modifier.fillMaxWidth(),
                )
            }
        },
        dismissButton = {
            TextButton(onClick = { holder.reviewDeployment(null) }) {
                Text(stringResource(R.string.action_cancel), color = colors.foregroundMuted)
            }
            TextButton(onClick = { holder.submitDeploymentReview(head, approve = false, comment) }) {
                Text(PullRequestForgeActionStrings.reject(locale), color = colors.danger)
            }
        },
        confirmButton = {
            TextButton(onClick = { holder.submitDeploymentReview(head, approve = true, comment) }) {
                Text(PullRequestForgeActionStrings.approve(locale), color = colors.foreground)
            }
        },
    )
}

private const val MAX_COMMENT = 1024
