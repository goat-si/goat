package si.goat.mobile.features.threads.detail

import android.content.res.Resources
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.ContentCopy
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.launch
import org.json.JSONObject
import java.util.UUID
import si.goat.mobile.R
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.designsystem.components.GoatCard
import si.goat.mobile.designsystem.components.GoatPillButton
import si.goat.mobile.designsystem.components.GoatPrimaryButton
import si.goat.mobile.designsystem.components.GoatTextField
import si.goat.mobile.designsystem.l10n.appCopy
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.features.richcontent.LocalRichContentScope
import si.goat.mobile.features.richcontent.markdown.RichMarkdownDocument
import si.goat.mobile.features.richcontent.marks.InlineMarkScanner
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadMessageKind

private val HEADING_REGEX = Regex("""^ {0,3}#{1,6}([ \t].*)?$""")
private val TRAILING_HASH_REGEX = Regex("""[ \t]#+[ \t]*$""")
private val FENCE_OPENER_REGEX = Regex("""^ {0,3}(`{3,}|~{3,})(.*)$""")
private val WINDOWS_DRIVE_PREFIX = Regex("""^[A-Za-z]:""")

internal const val PROPOSED_PLAN_AUTHOR_LABEL = "Plan"
private const val UNTITLED_PLAN = "Proposed plan"

/** True when [item] represents a `proposed_plan` turn item (`LiveGoatCoreClientItemParser.kt`). */
fun isProposedPlanFeedItem(item: ThreadFeedItem): Boolean =
    item.kind == ThreadMessageKind.ASSISTANT && item.authorLabel == PROPOSED_PLAN_AUTHOR_LABEL

private fun headingTextOrNull(line: String): String? {
    val m = HEADING_REGEX.matchEntire(line) ?: return null
    val raw = m.groupValues[1]
    return raw.replace(TRAILING_HASH_REGEX, "").trim()
}

/**
 * Port of `packages/goat2-client/src/shared/proposedPlanText.ts:proposedPlanTitle`:
 * extracts the first markdown heading outside fenced code blocks and HTML comments.
 */
fun extractProposedPlanTitle(planMarkdown: String): String {
    var fence = ""
    var inComment = false
    for (line in planMarkdown.removePrefix("\uFEFF").split(Regex("""\r?\n"""))) {
        val opener = FENCE_OPENER_REGEX.matchEntire(line)
        val marker = opener?.groupValues?.get(1).orEmpty()
        val info = opener?.groupValues?.get(2).orEmpty()
        if (fence.isNotEmpty()) {
            if (marker.isNotEmpty() && marker[0] == fence[0] && marker.length >= fence.length && info.isBlank()) {
                fence = ""
            }
            continue
        }
        if (inComment || line.trimStart().startsWith("<!--")) {
            inComment = !line.contains("-->")
            continue
        }
        if (marker.isNotEmpty() && (marker[0] != '`' || !info.contains('`'))) {
            fence = marker
            continue
        }
        val heading = headingTextOrNull(line)
        if (!heading.isNullOrEmpty()) return heading
    }
    return UNTITLED_PLAN
}

/**
 * Port of `packages/goat2-client/src/shared/proposedPlanText.ts:stripDisplayedPlanMarkdown`:
 * removes the leading title heading (and optional `## Summary` header) already shown in the card chrome.
 */
fun stripDisplayedPlanMarkdown(planMarkdown: String): String {
    val lines = planMarkdown.removePrefix("\uFEFF").trimEnd().split(Regex("""\r?\n"""))
    var start = 0
    var commentStart = -1
    val preambleBlocks = mutableListOf<IntRange>()
    while (start < lines.size) {
        val line = lines[start]
        if (commentStart < 0 && line.trimStart().startsWith("<!--")) commentStart = start
        if (commentStart < 0 && line.isNotBlank() && headingTextOrNull(line) != "") break
        val endIdx = if (commentStart >= 0) line.indexOf("-->") else -1
        if (endIdx >= 0) {
            if (preambleBlocks.isNotEmpty() || line.substring(endIdx + 3).isNotBlank()) {
                preambleBlocks += commentStart..start
            }
            commentStart = -1
        }
        start += 1
    }
    val firstPreamble = preambleBlocks.firstOrNull()
    if (!headingTextOrNull(lines.getOrNull(start).orEmpty()).isNullOrEmpty()) {
        start += 1
    } else if (firstPreamble != null) {
        return lines.drop(firstPreamble.first).joinToString("\n")
    }
    while (start < lines.size && lines[start].isBlank()) start += 1
    if (headingTextOrNull(lines.getOrNull(start).orEmpty())?.equals("summary", ignoreCase = true) == true) {
        start += 1
        while (start < lines.size && lines[start].isBlank()) start += 1
    }
    val body = lines.drop(start).joinToString("\n")
    if (firstPreamble == null) return body
    val preamble = preambleBlocks.joinToString("\n") { range ->
        lines.subList(range.first, range.last + 1).joinToString("\n")
    }
    return if (body.isNotEmpty()) "$preamble\n\n$body" else preamble
}

/** Fail-closed relative path check matching `workspace_write_file` contract constraints. */
fun validateWorkspaceRelativePath(raw: String): String? {
    val trimmed = raw.trim().replace('\\', '/')
    if (trimmed.isEmpty() || trimmed.length > 4096) return null
    if (trimmed.startsWith("/") || WINDOWS_DRIVE_PREFIX.containsMatchIn(trimmed)) return null
    if (trimmed.any { it == '\u0000' || it.isISOControl() }) return null
    val segments = trimmed.split('/')
    if (segments.any { it.isEmpty() || it == "." || it == ".." }) return null
    return trimmed
}

private const val PLAN_BAD_PATH = "Enter a valid relative workspace path (no leading '/' or '..')."
private const val PLAN_NO_WORKSPACE = "Workspace path is unavailable."
private const val PLAN_NEEDS_HOST = "Saving files requires a connected host."

/** Why the plan was not saved, in the phone's language when this app wrote the reason. */
private fun Resources.planSaveError(message: String): String = when (message) {
    PLAN_BAD_PATH -> getString(R.string.b33_plan_bad_path)
    PLAN_NO_WORKSPACE -> getString(R.string.b33_plan_no_workspace)
    PLAN_NEEDS_HOST -> getString(R.string.b33_plan_needs_host)
    else -> message
}

/** Dispatches canonical `workspace_write_file` RPC for `ProposedPlanCard`'s "Save to workspace". */
suspend fun saveProposedPlanToWorkspaceRpc(
    coreClient: GoatCoreClient,
    environmentId: String,
    threadId: String,
    workspaceRoot: String,
    relativePath: String,
    markdown: String,
): CoreActionResult {
    val safePath = validateWorkspaceRelativePath(relativePath)
        ?: return CoreActionResult.Rejected(PLAN_BAD_PATH)
    val cleanRoot = workspaceRoot.trim()
    if (cleanRoot.isEmpty()) return CoreActionResult.Rejected(PLAN_NO_WORKSPACE)
    val rpc = coreClient as? LiveViewHostRpc
        ?: return CoreActionResult.Unavailable(PLAN_NEEDS_HOST)
    val scoped = HostScopedThreadId.parse(threadId, environmentId)
    val (transportEnv, machineRef) = ThreadRequestWireParser.resolveFleetTransportAndMachine(
        coreClient = coreClient,
        targetEnvironmentId = scoped.environmentId.ifBlank { environmentId },
    )
    val contents = markdown.trimEnd() + "\n"
    val params = JSONObject()
        .put("threadId", scoped.threadId)
        .put("cwd", cleanRoot)
        .put("relativePath", safePath)
        .put("contents", contents)
        .apply { machineRef?.let { put("machine", it) } }
    return when (
        val res = rpc.performLiveViewRpc(
            environmentId = transportEnv,
            method = "workspace_write_file",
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

/**
 * Actionable `ProposedPlanCard` (`B18-DTL-02` / `S2-14`, matching RN `ProposedPlanCard.tsx:18`,
 * web `ProposedPlanCard.tsx`, and iOS Build 17):
 * - Header with monochrome `"Plan"` badge, parsed title, and Copy button.
 * - Markdown body with collapse/expand for long plans (>900 chars or >20 lines).
 * - **Approve & Proceed**, **Revise / Reject** (inline feedback editor), and **Save to workspace**
 *   (path prompt + `workspace_write_file` RPC).
 */
@OptIn(ExperimentalLayoutApi::class)
@Composable
fun ThreadProposedPlanCard(
    markdown: String,
    canOperateThread: Boolean,
    workspaceRoot: String?,
    isStreaming: Boolean,
    onApprove: suspend () -> CoreActionResult,
    onRevise: suspend (feedback: String) -> CoreActionResult,
    onSaveToWorkspace: suspend (relativePath: String) -> CoreActionResult,
    onCopy: (String) -> Unit,
    planKey: String = markdown,
    onOpenThreadLink: ((String) -> Unit)? = null,
    modifier: Modifier = Modifier,
    /** False for a plan that was approved, revised or replaced. It can still be read, copied and saved. */
    isActionable: Boolean = true,
    /** The answer the thread keeps for this plan, so it outlives this card. */
    decision: ThreadPlanDecision? = null,
) {
    val colors = GoatTheme.colors
    val tr = appCopy()
    val resources = LocalContext.current.resources
    val copyPlan = stringResource(R.string.b33_plan_copy)
    val scope = rememberCoroutineScope()
    val title = remember(markdown) { extractProposedPlanTitle(markdown) }
    val bodyMarkdown = remember(markdown) { stripDisplayedPlanMarkdown(markdown) }
    val exportContents = remember(markdown) { markdown.trimEnd() + "\n" }
    val lineCount = remember(markdown) { markdown.lines().size }
    val canCollapse = markdown.length > 900 || lineCount > 20

    var expanded by remember(planKey) { mutableStateOf(false) }
    var showReviseEditor by remember(planKey) { mutableStateOf(false) }
    var revisionFeedback by remember(planKey) { mutableStateOf("") }
    var showSaveDialog by remember(planKey) { mutableStateOf(false) }
    var savePath by remember(planKey) { mutableStateOf("plan.md") }
    var saving by remember(planKey) { mutableStateOf(false) }
    var submittingDecision by remember(planKey) { mutableStateOf(false) }
    var actionStatus by remember(planKey) { mutableStateOf<String?>(null) }
    var actionError by remember(planKey) { mutableStateOf<String?>(null) }
    var saveDialogError by remember(planKey) { mutableStateOf<String?>(null) }
    var decided by remember(planKey) { mutableStateOf(false) }

    val isSending = submittingDecision || decision == ThreadPlanDecision.SENDING
    val isAnswered = decided || (decision != null && decision != ThreadPlanDecision.SENDING)
    val canDecide = isActionable && !isAnswered
    val actionsEnabled = canOperateThread && !isStreaming && !saving && !isSending
    val canSave = actionsEnabled && !workspaceRoot.isNullOrBlank()
    val visibleMarkdown = if (canCollapse && !expanded) {
        bodyMarkdown.lineSequence().take(10).joinToString("\n")
    } else {
        bodyMarkdown
    }

    GoatCard(radius = PendingCardRadius, modifier = modifier.fillMaxWidth()) {
        Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Box(
                    modifier = Modifier
                        .clip(CircleShape)
                        .background(colors.groupedCard)
                        .padding(horizontal = 8.dp, vertical = 2.dp),
                ) {
                    Text(
                        text = stringResource(R.string.b33_plan),
                        fontSize = 12.sp,
                        fontWeight = FontWeight.Medium,
                        color = colors.foregroundMuted,
                    )
                }
                Text(
                    text = if (title == UNTITLED_PLAN) stringResource(R.string.b33_plan_proposed) else title,
                    style = PendingTitleStyle,
                    color = colors.foreground,
                    maxLines = 2,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier
                        .weight(1f)
                        .semantics { heading() },
                )
                Box(
                    modifier = Modifier
                        .size(36.dp)
                        .workLogPressable(onTap = { onCopy(InlineMarkScanner.strip(exportContents)) }, onLongPress = null)
                        .semantics { contentDescription = copyPlan },
                    contentAlignment = Alignment.Center,
                ) {
                    Icon(
                        imageVector = Icons.Outlined.ContentCopy,
                        contentDescription = null,
                        tint = colors.foregroundMuted,
                        modifier = Modifier.size(16.dp),
                    )
                }
            }

            if (visibleMarkdown.isNotBlank()) {
                if (LocalRichContentScope.current != null) {
                    RichMarkdownDocument(markdown = visibleMarkdown, streaming = isStreaming)
                } else {
                    MarkdownMessageBody(
                        markdown = visibleMarkdown,
                        onCopyCode = onCopy,
                        onOpenThreadLink = onOpenThreadLink,
                        inCardContainer = true,
                    )
                }
            }

            if (canCollapse) {
                GoatPillButton(
                    text = stringResource(if (expanded) R.string.b33_plan_collapse else R.string.b33_plan_expand),
                    onClick = { expanded = !expanded },
                )
            }

            FlowRow(
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                verticalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                if (canDecide) GoatPrimaryButton(
                    text = stringResource(if (isSending) R.string.b24o_queued_sending else R.string.b33_plan_approve),
                    enabled = actionsEnabled,
                    onClick = {
                        if (submittingDecision || decided) return@GoatPrimaryButton
                        submittingDecision = true
                        showReviseEditor = false
                        actionError = null
                        scope.launch {
                            val result = try {
                                onApprove()
                            } finally {
                                submittingDecision = false
                            }
                            when (result) {
                                CoreActionResult.Accepted -> {
                                    decided = true
                                    actionStatus = resources.getString(R.string.b24f_plan_approved)
                                }
                                is CoreActionResult.QueuedOffline -> {
                                    decided = true
                                    actionStatus = result.message
                                }
                                is CoreActionResult.Rejected -> actionError = result.message
                                is CoreActionResult.Unavailable -> actionError = result.reason
                            }
                        }
                    },
                )
                if (canDecide) GoatPillButton(
                    text = stringResource(R.string.b33_plan_revise),
                    enabled = actionsEnabled,
                    onClick = {
                        showReviseEditor = !showReviseEditor
                        actionError = null
                    },
                )
                GoatPillButton(
                    text = if (saving) tr("Saving…") else stringResource(R.string.b33_plan_save_workspace),
                    enabled = canSave,
                    onClick = {
                        actionError = null
                        saveDialogError = null
                        showSaveDialog = true
                    },
                )
            }

            if (showReviseEditor && canDecide) {
                Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    GoatTextField(
                        value = revisionFeedback,
                        onValueChange = { revisionFeedback = it },
                        placeholder = stringResource(R.string.b33_plan_feedback),
                        enabled = actionsEnabled,
                        singleLine = false,
                        minLines = 2,
                    )
                    FlowRow(
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                        verticalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        GoatPrimaryButton(
                            text = stringResource(if (revisionFeedback.isBlank()) R.string.b33_plan_reject else R.string.b33_plan_send_revision),
                            enabled = actionsEnabled,
                            onClick = {
                                if (submittingDecision) return@GoatPrimaryButton
                                val text = revisionFeedback.trim()
                                submittingDecision = true
                                actionError = null
                                scope.launch {
                                    val result = try {
                                        onRevise(text)
                                    } finally {
                                        submittingDecision = false
                                    }
                                    when (result) {
                                        CoreActionResult.Accepted -> {
                                            revisionFeedback = ""
                                            showReviseEditor = false
                                            actionStatus = resources.getString(if (text.isEmpty()) R.string.b24f_plan_rejected else R.string.b24f_plan_revision_sent)
                                        }
                                        is CoreActionResult.QueuedOffline -> {
                                            revisionFeedback = ""
                                            showReviseEditor = false
                                            actionStatus = result.message
                                        }
                                        is CoreActionResult.Rejected -> actionError = result.message
                                        is CoreActionResult.Unavailable -> actionError = result.reason
                                    }
                                }
                            },
                        )
                        GoatPillButton(
                            text = stringResource(R.string.action_cancel),
                            onClick = { showReviseEditor = false },
                        )
                    }
                }
            }

            val answer = when {
                decision == ThreadPlanDecision.APPROVED || (decided && actionStatus == null) -> stringResource(R.string.b24f_plan_approved)
                decision == ThreadPlanDecision.REVISED -> stringResource(R.string.b24f_plan_revision_sent)
                decision == ThreadPlanDecision.REJECTED -> stringResource(R.string.b24f_plan_rejected)
                else -> null
            }
            (actionStatus ?: answer)?.let { status ->
                Text(
                    text = status,
                    style = PendingNoteStyle,
                    color = colors.foregroundMuted,
                    modifier = Modifier.semantics { liveRegion = LiveRegionMode.Polite },
                )
            }
            actionError?.let { err ->
                Text(
                    text = err,
                    style = PendingNoteStyle,
                    color = colors.danger,
                    modifier = Modifier.semantics { liveRegion = LiveRegionMode.Polite },
                )
            }
        }
    }

    if (showSaveDialog) {
        AlertDialog(
            onDismissRequest = { if (!saving) showSaveDialog = false },
            title = { Text(stringResource(R.string.b33_plan_save_title)) },
            text = {
                Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    Text(
                        text = stringResource(R.string.b33_plan_save_detail),
                        style = PendingNoteStyle,
                        color = colors.foregroundMuted,
                    )
                    GoatTextField(
                        value = savePath,
                        onValueChange = {
                            savePath = it
                            saveDialogError = null
                        },
                        placeholder = "plan.md",
                        enabled = !saving,
                        singleLine = true,
                    )
                    saveDialogError?.let { err ->
                        Text(
                            text = err,
                            style = PendingNoteStyle,
                            color = colors.danger,
                            modifier = Modifier.semantics { liveRegion = LiveRegionMode.Polite },
                        )
                    }
                }
            },
            confirmButton = {
                TextButton(
                    enabled = !saving && validateWorkspaceRelativePath(savePath) != null,
                    onClick = {
                        val targetPath = savePath.trim()
                        saving = true
                        saveDialogError = null
                        scope.launch {
                            val result = try {
                                onSaveToWorkspace(targetPath)
                            } finally {
                                saving = false
                            }
                            when (result) {
                                CoreActionResult.Accepted -> {
                                    showSaveDialog = false
                                    actionStatus = resources.getString(R.string.b33_plan_saved, targetPath)
                                }
                                is CoreActionResult.Rejected -> saveDialogError = resources.planSaveError(result.message)
                                is CoreActionResult.Unavailable -> saveDialogError = resources.planSaveError(result.reason)
                                is CoreActionResult.QueuedOffline -> {
                                    showSaveDialog = false
                                    actionStatus = result.message
                                }
                            }
                        }
                    },
                ) {
                    Text(if (saving) tr("Saving…") else stringResource(R.string.action_save))
                }
            },
            dismissButton = {
                TextButton(enabled = !saving, onClick = { showSaveDialog = false }) {
                    Text(stringResource(R.string.action_cancel))
                }
            },
        )
    }
}
