package si.goat.mobile.ui.features.thread

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.IntrinsicSize
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.sizeIn
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.LiveHelp
import androidx.compose.material.icons.outlined.Build
import androidx.compose.material.icons.outlined.Difference
import androidx.compose.material.icons.outlined.Fingerprint
import androidx.compose.material.icons.outlined.GppMaybe
import androidx.compose.material.icons.rounded.Check
import androidx.compose.material.icons.rounded.CheckCircle
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material.icons.rounded.ExpandLess
import androidx.compose.material.icons.rounded.ExpandMore
import androidx.compose.material.icons.rounded.KeyboardArrowDown
import androidx.compose.material.icons.rounded.KeyboardArrowUp
import androidx.compose.material.icons.rounded.Stop
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.Dispatchers
import si.goat.mobile.R
import si.goat.mobile.core.ComposerAttachHostCalls
import si.goat.mobile.core.ComposerAttachment
import si.goat.mobile.core.DiffPayload
import si.goat.mobile.core.InlineApprovalPayload
import si.goat.mobile.core.InlineAskPayload
import si.goat.mobile.core.InlineDecisionState
import si.goat.mobile.core.ThreadFeedItem
import si.goat.mobile.core.ToolCallPayload
import si.goat.mobile.core.ToolCallStatus
import si.goat.mobile.features.composerattach.ComposerAttachmentStrip
import si.goat.mobile.features.composerattach.QuestionAttachments
import si.goat.mobile.ui.theme.GoatColorTokens
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

private val INTERACTIVE_CARD_RADIUS = 12.dp
private val PENDING_CARD_RADIUS = 20.dp

/**
 * Semantic diff line washes derived directly from DESIGN.md §9 AA Diff Washes
 * (`rgba(22, 163, 74, 0.11)` / `rgba(34, 197, 94, 0.12)` added;
 * `rgba(220, 38, 38, 0.10)` / `rgba(239, 68, 68, 0.13)` removed) scoped here while
 * `ui/theme/GoatTokens.kt` is owned by Wave 7B.
 */
private object ThreadDiffWashTokens {
    val lightAdd = Color(0x1C16A34A)
    val darkAdd = Color(0x1F22C55E)
    val lightRemove = Color(0x1ADC2626)
    val darkRemove = Color(0x21EF4444)

    fun addWash(isDark: Boolean): Color = if (isDark) darkAdd else lightAdd
    fun removeWash(isDark: Boolean): Color = if (isDark) darkRemove else lightRemove
    fun hunkWash(colors: GoatColorTokens): Color = colors.focus.copy(alpha = if (colors.isDark) 0.12f else 0.08f)
}

internal enum class DiffLineKind {
    FILE_HEADER,
    HUNK_HEADER,
    ADDED,
    REMOVED,
    CONTEXT,
}

internal data class DiffLineVisualStyle(
    val foreground: Color,
    val background: Color,
    val isBold: Boolean = false,
)

internal data class DecisionVisualStyle(
    val label: String,
    val foreground: Color,
)

private fun isUnifiedDiffFileHeader(line: String): Boolean =
    line == "+++" ||
        line == "---" ||
        line.startsWith("+++ ") ||
        line.startsWith("+++\t") ||
        line.startsWith("--- ") ||
        line.startsWith("---\t") ||
        line.startsWith("diff --git ") ||
        line.startsWith("index ")

/**
 * Classifies unified diff lines so `+++`/`---` file headers outside a hunk are never misclassified
 * as content additions/deletions, while in-hunk lines like `--- SQL comment`, `+++counter;`, and
 * `---counter;` stay classified accurately as content lines (Audit-N2 P0-6).
 */
internal fun classifyDiffLine(line: String, inHunk: Boolean = false): DiffLineKind = when {
    line.startsWith("diff --git ") || line.startsWith("index ") -> DiffLineKind.FILE_HEADER
    !inHunk && isUnifiedDiffFileHeader(line) -> DiffLineKind.FILE_HEADER
    line.startsWith("@@") -> DiffLineKind.HUNK_HEADER
    line.startsWith("+") -> DiffLineKind.ADDED
    line.startsWith("-") -> DiffLineKind.REMOVED
    else -> DiffLineKind.CONTEXT
}

internal fun classifyDiffLines(lines: List<String>): List<DiffLineKind> {
    var inHunk = false
    return lines.map { line ->
        val kind = classifyDiffLine(line, inHunk = inHunk)
        when (kind) {
            DiffLineKind.HUNK_HEADER -> inHunk = true
            DiffLineKind.FILE_HEADER -> inHunk = false
            else -> Unit
        }
        kind
    }
}

internal fun diffLineVisualStyle(
    kind: DiffLineKind,
    colors: GoatColorTokens,
): DiffLineVisualStyle = when (kind) {
    DiffLineKind.FILE_HEADER -> DiffLineVisualStyle(
        foreground = colors.foreground,
        background = Color.Transparent,
        isBold = true,
    )
    DiffLineKind.HUNK_HEADER -> DiffLineVisualStyle(
        foreground = colors.focus,
        background = ThreadDiffWashTokens.hunkWash(colors),
    )
    DiffLineKind.ADDED -> DiffLineVisualStyle(
        foreground = if (colors.isDark) colors.diffAddForeground else colors.statusOnline,
        background = ThreadDiffWashTokens.addWash(colors.isDark),
    )
    DiffLineKind.REMOVED -> DiffLineVisualStyle(
        foreground = if (colors.isDark) colors.diffRemoveForeground else colors.danger,
        background = ThreadDiffWashTokens.removeWash(colors.isDark),
    )
    DiffLineKind.CONTEXT -> DiffLineVisualStyle(
        foreground = colors.foregroundMuted,
        background = Color.Transparent,
    )
}

/**
 * Resolved approval states stay neutral monochrome per DESIGN.md §1.2 & PHIL-02/03 (never green
 * for Denied, and reserving chromatic danger strictly for actionable error states).
 */
internal fun approvalDecisionVisualStyle(
    state: InlineDecisionState,
    colors: GoatColorTokens,
): DecisionVisualStyle = when (state) {
    InlineDecisionState.PENDING -> DecisionVisualStyle(
        label = "Approval needed",
        foreground = colors.attention,
    )
    InlineDecisionState.APPROVED -> DecisionVisualStyle(
        label = "Approved",
        foreground = colors.foregroundMuted,
    )
    InlineDecisionState.DENIED -> DecisionVisualStyle(
        label = "Denied",
        foreground = colors.foreground,
    )
}

internal fun approvalPrimaryLabel(requiresBiometric: Boolean): String =
    if (requiresBiometric) "Verify & Allow" else "Allow once"

/**
 * `"Allow session"` is shown only when the approval permits session scope, does NOT require
 * biometric verification for high-risk/protected actions (fail closed), and has a dedicated
 * session-approval handler so it never misrepresents a single-use approval.
 */
internal fun showsAllowSessionButton(
    allowsSessionApproval: Boolean,
    requiresBiometric: Boolean,
    hasAllowSessionHandler: Boolean,
): Boolean = allowsSessionApproval && !requiresBiometric && hasAllowSessionHandler

internal fun toggleAskOptionSelection(
    current: List<String>,
    option: String,
    multiSelect: Boolean,
): List<String> = if (multiSelect) {
    if (option in current) current - option else current + option
} else {
    if (option in current) emptyList() else listOf(option)
}

internal fun resolvePendingAskSubmission(
    selectedOptions: List<String>,
    draftAnswer: String,
    hasAttachments: Boolean,
): String? {
    val trimmedDraft = draftAnswer.trim()
    val combined = buildList {
        addAll(selectedOptions.filter { it.isNotBlank() })
        if (trimmedDraft.isNotEmpty() && trimmedDraft !in selectedOptions) add(trimmedDraft)
    }
    return when {
        combined.isNotEmpty() -> combined.joinToString(", ")
        hasAttachments -> ""
        else -> null
    }
}

/**
 * Tool call status metadata stays monochrome ink/grey per DESIGN.md §1.2 ("Failed and done thread
 * states remain neutral ink/grey, never red/green") and PHIL-02/03.
 */
internal fun toolCallStatusVisualStyle(
    status: ToolCallStatus,
    colors: GoatColorTokens,
): DecisionVisualStyle = when (status) {
    ToolCallStatus.RUNNING -> DecisionVisualStyle(
        label = "Running",
        foreground = colors.foreground,
    )
    ToolCallStatus.SUCCEEDED -> DecisionVisualStyle(
        label = "Done",
        foreground = colors.foregroundMuted,
    )
    ToolCallStatus.FAILED -> DecisionVisualStyle(
        label = "Failed",
        foreground = colors.foreground,
    )
}

@Composable
internal fun ToolCallCard(
    tool: ToolCallPayload,
    expanded: Boolean,
    onToggleExpanded: () -> Unit,
) {
    val colors = GoatTheme.colors
    val statusStyle = toolCallStatusVisualStyle(tool.status, colors)
    val metaText = when (tool.status) {
        // PHIL-02: Default/succeeded completion stays quiet monochrome without loud status pills.
        ToolCallStatus.SUCCEEDED -> tool.durationLabel
        ToolCallStatus.RUNNING -> "${statusStyle.label} · ${tool.durationLabel}"
        ToolCallStatus.FAILED -> "${statusStyle.label} · ${tool.durationLabel}"
    }

    Surface(
        shape = RoundedCornerShape(INTERACTIVE_CARD_RADIUS),
        color = colors.card,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        modifier = Modifier.fillMaxWidth(),
    ) {
        Column(modifier = Modifier.fillMaxWidth()) {
            // Keep merged toggle semantics strictly on the header so expanded command/output
            // remains independently readable and navigable for TalkBack users.
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .heightIn(min = GoatTokens.MinTouchTarget)
                    .clickable(role = Role.Button, onClick = onToggleExpanded)
                    .padding(horizontal = 14.dp, vertical = 10.dp)
                    .semantics(mergeDescendants = true) {
                        stateDescription = if (expanded) "Expanded" else "Collapsed"
                        contentDescription =
                            "${tool.toolName}, ${statusStyle.label}, ${tool.durationLabel}. ${tool.summary}"
                    },
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Icon(
                    imageVector = Icons.Outlined.Build,
                    contentDescription = null,
                    tint = colors.foregroundMuted,
                    modifier = Modifier.size(16.dp),
                )
                Column(modifier = Modifier.weight(1f)) {
                    Text(
                        text = tool.toolName,
                        style = MaterialTheme.typography.labelLarge,
                        color = colors.foreground,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                    Text(
                        text = tool.summary,
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.foregroundMuted,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
                Text(
                    text = metaText,
                    style = GoatTokens.TabularNumericStyle,
                    color = statusStyle.foreground,
                    maxLines = 1,
                )
                Icon(
                    imageVector = if (expanded) Icons.Rounded.ExpandLess else Icons.Rounded.ExpandMore,
                    contentDescription = null,
                    tint = colors.foregroundMuted,
                    modifier = Modifier.size(20.dp),
                )
            }

            if (expanded) {
                HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.divider)
                Column(
                    modifier = Modifier
                        .fillMaxWidth()
                        .background(colors.groupedCard)
                        .padding(12.dp),
                    verticalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    Text(
                        text = "$ ${tool.commandOrPath}",
                        style = GoatTokens.MonoStyle,
                        color = colors.foregroundMuted,
                    )
                    Text(
                        text = tool.outputPreview,
                        style = GoatTokens.MonoStyle,
                        color = colors.foreground,
                        modifier = Modifier.horizontalScroll(rememberScrollState()),
                    )
                }
            }
        }
    }
}

@Composable
internal fun DiffPreviewCard(diff: DiffPayload) {
    val colors = GoatTheme.colors
    val addedColor = if (colors.isDark) colors.diffAddForeground else colors.statusOnline
    val removedColor = if (colors.isDark) colors.diffRemoveForeground else colors.danger

    Surface(
        shape = RoundedCornerShape(INTERACTIVE_CARD_RADIUS),
        color = colors.card,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        modifier = Modifier.fillMaxWidth(),
    ) {
        Column(modifier = Modifier.fillMaxWidth()) {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .heightIn(min = GoatTokens.MinTouchTarget)
                    .padding(horizontal = 14.dp, vertical = 10.dp)
                    .semantics(mergeDescendants = true) {
                        contentDescription =
                            "Diff for ${diff.filePath}, ${diff.additions} additions, ${diff.deletions} deletions"
                    },
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Icon(
                    imageVector = Icons.Outlined.Difference,
                    contentDescription = null,
                    tint = colors.foregroundMuted,
                    modifier = Modifier.size(16.dp),
                )
                Text(
                    text = diff.filePath,
                    style = MaterialTheme.typography.labelMedium,
                    color = colors.foreground,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f),
                )
                Text(
                    text = "+${diff.additions}",
                    style = GoatTokens.TabularNumericStyle,
                    color = addedColor,
                )
                Text(
                    text = "-${diff.deletions}",
                    style = GoatTokens.TabularNumericStyle,
                    color = removedColor,
                )
            }

            HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.divider)

            BoxWithConstraints(modifier = Modifier.fillMaxWidth()) {
                val minContentWidth = maxWidth
                Column(
                    modifier = Modifier
                        .fillMaxWidth()
                        .horizontalScroll(rememberScrollState())
                        .padding(vertical = 8.dp),
                ) {
                    Column(
                        modifier = Modifier
                            .widthIn(min = minContentWidth)
                            .width(IntrinsicSize.Max),
                        verticalArrangement = Arrangement.spacedBy(1.dp),
                    ) {
                        val lineKinds = classifyDiffLines(diff.hunkLines)
                        diff.hunkLines.forEachIndexed { index, line ->
                            val style = diffLineVisualStyle(lineKinds[index], colors)
                            Text(
                                text = line,
                                style = if (style.isBold) {
                                    GoatTokens.MonoStyle.copy(fontWeight = FontWeight.SemiBold)
                                } else {
                                    GoatTokens.MonoStyle
                                },
                                color = style.foreground,
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .background(style.background)
                                    .padding(horizontal = 12.dp, vertical = 1.dp),
                            )
                        }
                    }
                }
            }
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun InlineApprovalCard(
    item: ThreadFeedItem,
    approval: InlineApprovalPayload,
    onRespond: (Boolean) -> Unit,
    isSubmitting: Boolean = false,
    errorMessage: String? = null,
    requiresBiometric: Boolean = approvalRequiresBiometric(approval),
    onRetry: (() -> Unit)? = null,
    onAllowSession: (() -> Unit)? = null,
) {
    val colors = GoatTheme.colors
    val decisionStyle = approvalDecisionVisualStyle(approval.decisionState, colors)
    val isPending = approval.decisionState == InlineDecisionState.PENDING
    val badgeLabel = if (isPending) {
        approval.riskLabel.ifBlank { decisionStyle.label }
    } else {
        decisionStyle.label
    }
    val badgeColor = if (isPending) colors.attention else colors.foregroundMuted
    val primaryLabel = approvalPrimaryLabel(requiresBiometric)

    // RN PendingApprovalCard.tsx (`Thread--pending-approval-card-running-turn.png`):
    // 20dp single-surface card, warning shield + "Approval needed" eyebrow, bold 18sp title,
    // clean readable detail lines, and 3 wrapping capsule CTAs ("Allow once", "Allow session", "Decline").
    Surface(
        shape = RoundedCornerShape(PENDING_CARD_RADIUS),
        color = colors.card,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        modifier = Modifier.fillMaxWidth(),
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(16.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.SpaceBetween,
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                    modifier = Modifier.weight(1f),
                ) {
                    if (isPending) {
                        Icon(
                            imageVector = Icons.Outlined.GppMaybe,
                            contentDescription = null,
                            tint = badgeColor,
                            modifier = Modifier.size(15.dp),
                        )
                    }
                    Text(
                        text = badgeLabel,
                        fontSize = 12.sp,
                        lineHeight = 16.sp,
                        fontWeight = FontWeight.Medium,
                        color = badgeColor,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                        modifier = Modifier.semantics { heading() },
                    )
                    if (requiresBiometric && isPending) {
                        Icon(
                            imageVector = Icons.Outlined.Fingerprint,
                            contentDescription = "Requires biometric verification",
                            tint = colors.foregroundMuted,
                            modifier = Modifier.size(16.dp),
                        )
                    }
                }
                if (!isPending && item.timestampLabel.isNotBlank()) {
                    Text(
                        text = item.timestampLabel,
                        style = GoatTokens.TabularNumericStyle,
                        color = colors.foregroundTertiary,
                    )
                }
            }

            Text(
                text = approval.title,
                fontSize = 18.sp,
                lineHeight = 24.sp,
                fontWeight = FontWeight.Bold,
                color = colors.foreground,
            )

            if (approval.command.isNotBlank()) {
                Text(
                    text = approval.command,
                    fontSize = 14.sp,
                    lineHeight = 21.sp,
                    color = colors.foregroundMuted,
                    modifier = Modifier.fillMaxWidth(),
                )
            }

            if (!approval.reason.isNullOrBlank()) {
                Text(
                    text = approval.reason,
                    fontSize = 12.sp,
                    lineHeight = 18.sp,
                    color = colors.attention,
                    modifier = Modifier.fillMaxWidth(),
                )
            }

            when (approval.decisionState) {
                InlineDecisionState.PENDING -> {
                    FlowRow(
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                        verticalArrangement = Arrangement.spacedBy(8.dp),
                        modifier = Modifier.fillMaxWidth(),
                    ) {
                        ApprovalActionPill(
                            label = primaryLabel,
                            primary = true,
                            enabled = !isSubmitting,
                            accessibilityDescription = "Approve ${approval.title}",
                            onClick = { onRespond(true) },
                        )
                        if (showsAllowSessionButton(
                                allowsSessionApproval = approval.allowsSessionApproval,
                                requiresBiometric = requiresBiometric,
                                hasAllowSessionHandler = onAllowSession != null,
                            )
                        ) {
                            ApprovalActionPill(
                                label = "Allow session",
                                primary = false,
                                enabled = !isSubmitting,
                                accessibilityDescription = "Allow session for ${approval.title}",
                                onClick = { onAllowSession?.invoke() },
                            )
                        }
                        ApprovalActionPill(
                            label = "Decline",
                            primary = false,
                            enabled = !isSubmitting,
                            accessibilityDescription = "Decline ${approval.title}",
                            onClick = { onRespond(false) },
                        )
                    }

                    if (isSubmitting) {
                        Row(
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(8.dp),
                            modifier = Modifier.semantics { liveRegion = LiveRegionMode.Polite },
                        ) {
                            CircularProgressIndicator(
                                color = colors.foreground,
                                strokeWidth = 2.dp,
                                modifier = Modifier.size(16.dp),
                            )
                            Text(
                                text = "Waiting for thread update…",
                                style = MaterialTheme.typography.labelMedium,
                                color = colors.foregroundMuted,
                            )
                        }
                    }
                }
                InlineDecisionState.APPROVED, InlineDecisionState.DENIED -> {
                    val icon = if (approval.decisionState == InlineDecisionState.APPROVED) {
                        Icons.Rounded.Check
                    } else {
                        Icons.Rounded.Close
                    }
                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(6.dp),
                        modifier = Modifier.semantics(mergeDescendants = true) {
                            contentDescription = "${approval.title}: ${decisionStyle.label}"
                        },
                    ) {
                        Icon(
                            imageVector = icon,
                            contentDescription = null,
                            tint = decisionStyle.foreground,
                            modifier = Modifier.size(16.dp),
                        )
                        Text(
                            text = decisionStyle.label,
                            style = MaterialTheme.typography.labelMedium,
                            color = decisionStyle.foreground,
                        )
                    }
                }
            }

            if (errorMessage != null) {
                // Retry exclusively uses the ViewModel's reservation-backed callback so an
                // in-flight tap race can never reverse Deny into Approve.
                InlineActionErrorRow(
                    errorMessage = errorMessage,
                    retryDescription = "Retry approval decision",
                    enabled = !isSubmitting,
                    onRetry = onRetry,
                )
            }
        }
    }
}

@Composable
private fun ApprovalActionPill(
    label: String,
    primary: Boolean,
    enabled: Boolean,
    accessibilityDescription: String,
    onClick: () -> Unit,
) {
    val colors = GoatTheme.colors
    val container = when {
        primary && enabled -> colors.primary
        primary -> colors.primary.copy(alpha = 0.5f)
        else -> colors.groupedCard
    }
    val content = when {
        primary -> colors.onPrimary
        enabled -> colors.foreground
        else -> colors.foregroundTertiary
    }
    Box(
        contentAlignment = Alignment.Center,
        modifier = Modifier
            .sizeIn(minWidth = GoatTokens.MinTouchTarget, minHeight = GoatTokens.MinTouchTarget)
            .clip(CircleShape)
            .background(container)
            .clickable(enabled = enabled, role = Role.Button, onClick = onClick)
            .padding(horizontal = 18.dp, vertical = 10.dp)
            .semantics { contentDescription = accessibilityDescription },
    ) {
        Text(
            text = label,
            fontSize = 14.sp,
            lineHeight = 20.sp,
            fontWeight = if (primary) FontWeight.SemiBold else FontWeight.Medium,
            color = content,
            maxLines = 1,
        )
    }
}

@Composable
internal fun InlineAskCard(
    item: ThreadFeedItem,
    ask: InlineAskPayload,
    draftAnswer: String,
    onDraftChange: (String) -> Unit,
    onSubmit: (String?) -> Unit,
    isSubmitting: Boolean = false,
    errorMessage: String? = null,
    onRetry: (() -> Unit)? = null,
    environmentId: String = "",
    hostCalls: ComposerAttachHostCalls? = null,
    attachments: List<ComposerAttachment> = emptyList(),
    otherQuestionsAttachmentCount: Int = 0,
    onAttachmentsAdded: (List<ComposerAttachment>) -> Int = { 0 },
    onRemoveAttachment: (String) -> Unit = {},
    decodeDispatcher: CoroutineDispatcher = Dispatchers.IO,
    onStopThread: (() -> Unit)? = null,
    onDismiss: (() -> Unit)? = null,
) {
    val colors = GoatTheme.colors
    val answered = ask.selectedAnswer
    var collapsed by rememberSaveable(ask.askId) { mutableStateOf(false) }
    var selectedOptions by rememberSaveable(ask.askId) { mutableStateOf<List<String>>(emptyList()) }

    // Collapsed floating pill bar matching RN PendingUserInputCard.tsx:107-146.
    if (answered == null && collapsed) {
        CollapsedAskBar(
            onExpand = { collapsed = false },
            onStopThread = onStopThread,
        )
        return
    }

    // RN PendingUserInputCard.tsx + PendingUserInputBody.tsx (`Thread--pending-question-card.png`):
    // 20dp single-surface card, "User input needed" eyebrow + "Fill in the pending answers" title,
    // circular collapse chevron + circular danger Stop button, vertical 16dp rounded option stack
    // with descriptions, rounded custom answer box, and full-width "Submit answers" pill CTA.
    Surface(
        shape = RoundedCornerShape(PENDING_CARD_RADIUS),
        color = colors.card,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        modifier = Modifier.fillMaxWidth(),
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(16.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.Top,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Column(
                    modifier = Modifier.weight(1f),
                    verticalArrangement = Arrangement.spacedBy(4.dp),
                ) {
                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(6.dp),
                    ) {
                        Icon(
                            imageVector = Icons.AutoMirrored.Outlined.LiveHelp,
                            contentDescription = null,
                            tint = colors.foregroundMuted,
                            modifier = Modifier.size(14.dp),
                        )
                        Text(
                            text = if (answered != null) "Answered" else "User input needed",
                            fontSize = 12.sp,
                            lineHeight = 16.sp,
                            fontWeight = FontWeight.Medium,
                            color = colors.foregroundMuted,
                        )
                    }
                    if (answered == null) {
                        Text(
                            text = "Fill in the pending answers",
                            fontSize = 18.sp,
                            lineHeight = 24.sp,
                            fontWeight = FontWeight.Bold,
                            color = colors.foreground,
                            modifier = Modifier.semantics { heading() },
                        )
                    }
                }
                if (answered == null) {
                    Box(
                        modifier = Modifier
                            .size(GoatTokens.MinTouchTarget)
                            .clickable(role = Role.Button) { collapsed = true }
                            .semantics { contentDescription = "Collapse user input" },
                        contentAlignment = Alignment.Center,
                    ) {
                        Box(
                            modifier = Modifier
                                .size(32.dp)
                                .clip(CircleShape)
                                .background(colors.groupedCard),
                            contentAlignment = Alignment.Center,
                        ) {
                            Icon(
                                imageVector = Icons.Rounded.KeyboardArrowDown,
                                contentDescription = null,
                                tint = colors.foregroundMuted,
                                modifier = Modifier.size(18.dp),
                            )
                        }
                    }
                    if (onStopThread != null) {
                        PendingCardStopButton(onClick = onStopThread)
                    }
                } else if (item.timestampLabel.isNotBlank()) {
                    Text(
                        text = item.timestampLabel,
                        style = GoatTokens.TabularNumericStyle,
                        color = colors.foregroundTertiary,
                    )
                }
            }

            Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                if (!ask.header.isNullOrBlank()) {
                    Text(
                        text = ask.header,
                        fontSize = 12.sp,
                        lineHeight = 16.sp,
                        fontWeight = FontWeight.Medium,
                        color = colors.foregroundMuted,
                    )
                }
                Text(
                    text = ask.question,
                    fontSize = 15.sp,
                    lineHeight = 22.sp,
                    color = colors.foreground,
                )
            }

            if (answered != null) {
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    Icon(
                        imageVector = Icons.Rounded.Check,
                        contentDescription = null,
                        tint = colors.foregroundMuted,
                        modifier = Modifier.size(16.dp),
                    )
                    Text(
                        text = "Answered: $answered",
                        style = MaterialTheme.typography.labelMedium,
                        color = colors.foregroundMuted,
                    )
                }
            } else {
                if (ask.options.isNotEmpty()) {
                    val optionsColumnModifier = if (ask.multiSelect) {
                        Modifier.fillMaxWidth()
                    } else {
                        Modifier.fillMaxWidth().selectableGroup()
                    }
                    Column(
                        modifier = optionsColumnModifier,
                        verticalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        ask.options.forEach { option ->
                            val isSelected = option in selectedOptions && (ask.multiSelect || draftAnswer.isBlank())
                            val description = ask.optionDescriptions[option]
                                ?.takeIf { it.isNotBlank() && it != option }
                            QuestionOptionRow(
                                label = option,
                                description = description,
                                selected = isSelected,
                                multiSelect = ask.multiSelect,
                                enabled = !isSubmitting,
                                onClick = {
                                    selectedOptions = toggleAskOptionSelection(
                                        current = selectedOptions,
                                        option = option,
                                        multiSelect = ask.multiSelect,
                                    )
                                    if (!ask.multiSelect && draftAnswer.isNotEmpty()) onDraftChange("")
                                },
                            )
                        }
                    }
                }

                if (ask.allowCustomAnswer) {
                    val customAnswerPlaceholder = "Or type a custom answer"
                    if (hostCalls != null) {
                        QuestionAttachments(
                            askId = ask.askId,
                            questionId = ask.questionId,
                            allowCustomAnswer = ask.allowCustomAnswer,
                            environmentId = environmentId,
                            attachments = attachments,
                            otherQuestionsAttachmentCount = otherQuestionsAttachmentCount,
                            disabled = isSubmitting,
                            hostCalls = hostCalls,
                            onAttachmentsAdded = onAttachmentsAdded,
                            onRemoveAttachment = onRemoveAttachment,
                            decodeDispatcher = decodeDispatcher,
                        ) {
                            QuestionCustomAnswerField(
                                value = draftAnswer,
                                onValueChange = { next ->
                                    if (!ask.multiSelect && next.isNotBlank()) selectedOptions = emptyList()
                                    onDraftChange(next)
                                },
                                placeholder = customAnswerPlaceholder,
                                enabled = !isSubmitting,
                                modifier = Modifier.weight(1f),
                            )
                        }
                    } else {
                        if (attachments.isNotEmpty()) {
                            ComposerAttachmentStrip(
                                attachments = attachments,
                                onRemove = { id -> if (!isSubmitting) onRemoveAttachment(id) },
                                decodeDispatcher = decodeDispatcher,
                            )
                        }
                        QuestionCustomAnswerField(
                            value = draftAnswer,
                            onValueChange = { next ->
                                if (!ask.multiSelect && next.isNotBlank()) selectedOptions = emptyList()
                                onDraftChange(next)
                            },
                            placeholder = customAnswerPlaceholder,
                            enabled = !isSubmitting,
                            modifier = Modifier.fillMaxWidth(),
                        )
                    }
                }

                if (isSubmitting) {
                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                        modifier = Modifier.semantics { liveRegion = LiveRegionMode.Polite },
                    ) {
                        CircularProgressIndicator(
                            color = colors.foreground,
                            strokeWidth = 2.dp,
                            modifier = Modifier.size(16.dp),
                        )
                        Text(
                            text = "Submitting answer…",
                            style = MaterialTheme.typography.labelMedium,
                            color = colors.foregroundMuted,
                        )
                    }
                }

                val effectiveOptions = if (!ask.multiSelect && draftAnswer.isNotBlank()) emptyList() else selectedOptions
                val pendingSubmission = resolvePendingAskSubmission(
                    selectedOptions = effectiveOptions,
                    draftAnswer = draftAnswer,
                    hasAttachments = attachments.isNotEmpty(),
                )
                val canSubmit = !isSubmitting && pendingSubmission != null
                val submitDescription = stringResource(R.string.a8_composer_question_submit_a11y, ask.question)
                Box(
                    contentAlignment = Alignment.Center,
                    modifier = Modifier
                        .fillMaxWidth()
                        .sizeIn(minWidth = GoatTokens.MinTouchTarget, minHeight = GoatTokens.MinTouchTarget)
                        .clip(CircleShape)
                        .background(if (canSubmit) colors.primary else colors.groupedCard)
                        .clickable(
                            enabled = canSubmit,
                            role = Role.Button,
                            onClick = {
                                val explicit = if (effectiveOptions.isEmpty() && draftAnswer.trim().isNotEmpty()) {
                                    null
                                } else {
                                    pendingSubmission
                                }
                                onSubmit(explicit)
                            },
                        )
                        .padding(horizontal = 20.dp, vertical = 12.dp)
                        .semantics { contentDescription = submitDescription },
                ) {
                    Text(
                        text = "Submit answers",
                        fontSize = 15.sp,
                        lineHeight = 20.sp,
                        fontWeight = FontWeight.SemiBold,
                        color = if (canSubmit) colors.onPrimary else colors.foregroundMuted,
                    )
                }

                if (ask.dismissible && onDismiss != null) {
                    Box(
                        contentAlignment = Alignment.Center,
                        modifier = Modifier
                            .fillMaxWidth()
                            .heightIn(min = GoatTokens.MinTouchTarget)
                            .clip(CircleShape)
                            .clickable(enabled = !isSubmitting, role = Role.Button, onClick = onDismiss),
                    ) {
                        Text(
                            text = "Dismiss without answering",
                            fontSize = 13.sp,
                            lineHeight = 18.sp,
                            fontWeight = FontWeight.Medium,
                            color = colors.foregroundMuted,
                        )
                    }
                }
            }

            if (errorMessage != null) {
                InlineActionErrorRow(
                    errorMessage = errorMessage,
                    retryDescription = "Retry submitting answer",
                    enabled = !isSubmitting,
                    onRetry = onRetry,
                )
            }
        }
    }
}

@Composable
private fun CollapsedAskBar(
    onExpand: () -> Unit,
    onStopThread: (() -> Unit)?,
) {
    val colors = GoatTheme.colors
    Surface(
        shape = CircleShape,
        color = colors.card,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        modifier = Modifier.fillMaxWidth(),
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(start = 16.dp, end = 6.dp, top = 4.dp, bottom = 4.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Row(
                modifier = Modifier
                    .weight(1f)
                    .heightIn(min = GoatTokens.MinTouchTarget)
                    .clickable(role = Role.Button, onClick = onExpand)
                    .semantics { contentDescription = "Expand user input, 1 question" },
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Icon(
                    imageVector = Icons.AutoMirrored.Outlined.LiveHelp,
                    contentDescription = null,
                    tint = colors.foregroundMuted,
                    modifier = Modifier.size(15.dp),
                )
                Text(
                    text = "User input needed",
                    fontSize = 12.sp,
                    lineHeight = 16.sp,
                    fontWeight = FontWeight.Medium,
                    color = colors.foreground,
                )
                Text(
                    text = "1 question",
                    fontSize = 12.sp,
                    lineHeight = 16.sp,
                    color = colors.foregroundMuted,
                    modifier = Modifier.weight(1f),
                )
                Icon(
                    imageVector = Icons.Rounded.KeyboardArrowUp,
                    contentDescription = null,
                    tint = colors.foregroundTertiary,
                    modifier = Modifier.size(18.dp),
                )
            }
            if (onStopThread != null) {
                PendingCardStopButton(onClick = onStopThread)
            }
        }
    }
}

@Composable
private fun PendingCardStopButton(onClick: () -> Unit) {
    val colors = GoatTheme.colors
    Box(
        modifier = Modifier
            .size(GoatTokens.MinTouchTarget)
            .clickable(role = Role.Button, onClick = onClick)
            .semantics { contentDescription = "Stop" },
        contentAlignment = Alignment.Center,
    ) {
        Box(
            modifier = Modifier
                .size(44.dp)
                .clip(CircleShape)
                .background(colors.dangerSurface),
            contentAlignment = Alignment.Center,
        ) {
            Icon(
                imageVector = Icons.Rounded.Stop,
                contentDescription = null,
                tint = colors.danger,
                modifier = Modifier.size(18.dp),
            )
        }
    }
}

@Composable
private fun QuestionOptionRow(
    label: String,
    description: String?,
    selected: Boolean,
    multiSelect: Boolean,
    enabled: Boolean,
    onClick: () -> Unit,
) {
    val colors = GoatTheme.colors
    val shape = RoundedCornerShape(16.dp)
    val bg = if (selected) colors.primary.copy(alpha = 0.08f) else colors.groupedCard
    val outline = if (selected) colors.primary else colors.border
    val selectionModifier = if (multiSelect) {
        Modifier.toggleable(
            value = selected,
            enabled = enabled,
            role = Role.Checkbox,
            onValueChange = { onClick() },
        )
    } else {
        Modifier.selectable(
            selected = selected,
            enabled = enabled,
            role = Role.RadioButton,
            onClick = onClick,
        )
    }
    Row(
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
        modifier = Modifier
            .fillMaxWidth()
            .sizeIn(minWidth = GoatTokens.MinTouchTarget, minHeight = GoatTokens.MinTouchTarget)
            .clip(shape)
            .background(bg)
            .border(GoatTokens.BorderWidth, outline, shape)
            .then(selectionModifier)
            .padding(horizontal = 14.dp, vertical = 12.dp),
    ) {
        Column(
            modifier = Modifier.weight(1f),
            verticalArrangement = Arrangement.spacedBy(2.dp),
        ) {
            Text(
                text = label,
                fontSize = 14.sp,
                lineHeight = 20.sp,
                fontWeight = if (selected) FontWeight.Bold else FontWeight.SemiBold,
                color = if (enabled) colors.foreground else colors.foregroundTertiary,
            )
            if (description != null) {
                Text(
                    text = description,
                    fontSize = 14.sp,
                    lineHeight = 20.sp,
                    color = colors.foregroundMuted,
                )
            }
        }
        if (selected) {
            Icon(
                imageVector = Icons.Rounded.CheckCircle,
                contentDescription = null,
                tint = colors.primary,
                modifier = Modifier.size(18.dp),
            )
        }
    }
}

@Composable
private fun QuestionCustomAnswerField(
    value: String,
    onValueChange: (String) -> Unit,
    placeholder: String,
    enabled: Boolean,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val shape = RoundedCornerShape(16.dp)
    Box(
        modifier = modifier
            .heightIn(min = 52.dp)
            .clip(shape)
            .background(colors.groupedCard)
            .border(GoatTokens.BorderWidth, colors.border, shape)
            .padding(horizontal = 14.dp, vertical = 12.dp),
        contentAlignment = Alignment.CenterStart,
    ) {
        BasicTextField(
            value = value,
            onValueChange = onValueChange,
            enabled = enabled,
            singleLine = true,
            textStyle = MaterialTheme.typography.bodyLarge.copy(color = colors.foreground),
            cursorBrush = SolidColor(colors.foreground),
            modifier = Modifier
                .fillMaxWidth()
                .semantics { contentDescription = placeholder },
            decorationBox = { inner ->
                if (value.isEmpty()) {
                    Text(
                        text = placeholder,
                        style = MaterialTheme.typography.bodyLarge,
                        color = colors.foregroundTertiary,
                    )
                }
                inner()
            },
        )
    }
}

@Composable
private fun InlineActionErrorRow(
    errorMessage: String,
    retryDescription: String,
    enabled: Boolean,
    onRetry: (() -> Unit)?,
) {
    val colors = GoatTheme.colors
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .semantics { liveRegion = LiveRegionMode.Polite },
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Text(
            text = errorMessage,
            style = MaterialTheme.typography.bodySmall,
            color = colors.danger,
            modifier = Modifier.weight(1f),
        )
        if (onRetry != null) {
            Box(
                contentAlignment = Alignment.Center,
                modifier = Modifier
                    .sizeIn(minWidth = GoatTokens.MinTouchTarget, minHeight = GoatTokens.MinTouchTarget)
                    .clip(RoundedCornerShape(8.dp))
                    .background(colors.groupedCard)
                    .clickable(
                        enabled = enabled,
                        role = Role.Button,
                        onClick = onRetry,
                    )
                    .padding(horizontal = 12.dp, vertical = 10.dp)
                    .semantics { contentDescription = retryDescription },
            ) {
                Text(
                    text = "Retry",
                    style = MaterialTheme.typography.labelMedium,
                    color = colors.foreground,
                )
            }
        }
    }
}
