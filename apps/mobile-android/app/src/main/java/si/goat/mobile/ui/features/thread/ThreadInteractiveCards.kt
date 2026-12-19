package si.goat.mobile.ui.features.thread

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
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
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Build
import androidx.compose.material.icons.outlined.Difference
import androidx.compose.material.icons.outlined.Fingerprint
import androidx.compose.material.icons.rounded.Check
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material.icons.rounded.ExpandLess
import androidx.compose.material.icons.rounded.ExpandMore
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.OutlinedTextFieldDefaults
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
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
        label = "Approval required",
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

@Composable
internal fun InlineApprovalCard(
    item: ThreadFeedItem,
    approval: InlineApprovalPayload,
    onRespond: (Boolean) -> Unit,
    isSubmitting: Boolean = false,
    errorMessage: String? = null,
    requiresBiometric: Boolean = approvalRequiresBiometric(approval),
    onRetry: (() -> Unit)? = null,
) {
    val colors = GoatTheme.colors
    val decisionStyle = approvalDecisionVisualStyle(approval.decisionState, colors)
    val headerLabel = approval.riskLabel.ifBlank { decisionStyle.label }
    val headerColor = if (approval.decisionState == InlineDecisionState.PENDING) {
        colors.attention
    } else {
        colors.foregroundMuted
    }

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
                    .padding(horizontal = 14.dp, vertical = 10.dp),
                horizontalArrangement = Arrangement.SpaceBetween,
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                    modifier = Modifier.weight(1f),
                ) {
                    Text(
                        text = headerLabel,
                        style = MaterialTheme.typography.labelMedium,
                        color = headerColor,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                    if (requiresBiometric && approval.decisionState == InlineDecisionState.PENDING) {
                        Icon(
                            imageVector = Icons.Outlined.Fingerprint,
                            contentDescription = "Requires biometric verification",
                            tint = colors.foregroundMuted,
                            modifier = Modifier.size(16.dp),
                        )
                    }
                }
                Text(
                    text = item.timestampLabel,
                    style = GoatTokens.TabularNumericStyle,
                    color = colors.foregroundTertiary,
                )
            }

            HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.divider)

            Column(
                modifier = Modifier.padding(14.dp),
                verticalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                Text(
                    text = approval.title,
                    style = MaterialTheme.typography.titleMedium,
                    color = colors.foreground,
                )

                // Flat borderless tonal command tray (no nested bordered Surface).
                Box(
                    modifier = Modifier
                        .fillMaxWidth()
                        .background(colors.groupedCard, RoundedCornerShape(8.dp))
                        .horizontalScroll(rememberScrollState())
                        .padding(10.dp),
                ) {
                    Text(
                        text = approval.command,
                        style = GoatTokens.MonoStyle,
                        color = colors.foreground,
                    )
                }

                when (approval.decisionState) {
                    InlineDecisionState.PENDING -> {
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
                                    text = "Submitting decision…",
                                    style = MaterialTheme.typography.labelMedium,
                                    color = colors.foregroundMuted,
                                )
                            }
                        }
                        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                            Button(
                                onClick = { onRespond(true) },
                                enabled = !isSubmitting,
                                shape = RoundedCornerShape(10.dp),
                                colors = ButtonDefaults.buttonColors(
                                    containerColor = colors.primary,
                                    contentColor = colors.onPrimary,
                                ),
                                modifier = Modifier
                                    .sizeIn(minWidth = GoatTokens.MinTouchTarget, minHeight = GoatTokens.MinTouchTarget)
                                    .semantics {
                                        contentDescription = "Approve ${approval.title}"
                                    },
                            ) {
                                Text(
                                    text = if (requiresBiometric) "Verify & Approve" else "Approve",
                                    style = MaterialTheme.typography.labelLarge,
                                )
                            }
                            OutlinedButton(
                                onClick = { onRespond(false) },
                                enabled = !isSubmitting,
                                shape = RoundedCornerShape(10.dp),
                                border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                                modifier = Modifier
                                    .sizeIn(minWidth = GoatTokens.MinTouchTarget, minHeight = GoatTokens.MinTouchTarget)
                                    .semantics {
                                        contentDescription = "Deny ${approval.title}"
                                    },
                            ) {
                                Text(
                                    text = "Deny",
                                    style = MaterialTheme.typography.labelLarge,
                                    color = colors.foreground,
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
) {
    val colors = GoatTheme.colors
    val answered = ask.selectedAnswer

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
                    .padding(horizontal = 14.dp, vertical = 10.dp),
                horizontalArrangement = Arrangement.SpaceBetween,
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Text(
                    text = if (answered != null) "Answered" else "Input requested",
                    style = MaterialTheme.typography.labelMedium,
                    color = if (answered != null) colors.foregroundMuted else colors.attention,
                )
                Text(
                    text = item.timestampLabel,
                    style = GoatTokens.TabularNumericStyle,
                    color = colors.foregroundTertiary,
                )
            }

            HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.divider)

            Column(
                modifier = Modifier.padding(14.dp),
                verticalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                Text(
                    text = ask.question,
                    style = MaterialTheme.typography.titleMedium,
                    color = colors.foreground,
                )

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
                        Row(
                            modifier = Modifier
                                .fillMaxWidth()
                                .horizontalScroll(rememberScrollState()),
                            horizontalArrangement = Arrangement.spacedBy(8.dp),
                        ) {
                            ask.options.forEach { option ->
                                // Borderless tonal option inside the single bordered card (PHIL-01)
                                // with full 48x48dp touch target bounds.
                                Box(
                                    contentAlignment = Alignment.Center,
                                    modifier = Modifier
                                        .sizeIn(
                                            minWidth = GoatTokens.MinTouchTarget,
                                            minHeight = GoatTokens.MinTouchTarget,
                                        )
                                        .clip(RoundedCornerShape(10.dp))
                                        .background(colors.groupedCard)
                                        .clickable(
                                            enabled = !isSubmitting,
                                            role = Role.Button,
                                            onClick = { onSubmit(option) },
                                        )
                                        .padding(horizontal = 12.dp, vertical = 10.dp)
                                        .semantics {
                                            contentDescription = "Select answer: $option"
                                        },
                                ) {
                                    Text(
                                        text = option,
                                        style = MaterialTheme.typography.labelLarge,
                                        color = if (isSubmitting) colors.foregroundTertiary else colors.foreground,
                                    )
                                }
                            }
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

                    if (ask.allowCustomAnswer) {
                        val customAnswerPlaceholder = stringResource(R.string.a8_composer_question_custom_answer)
                        val submitLabel = stringResource(R.string.a8_composer_question_submit)
                        val submitDescription = stringResource(R.string.a8_composer_question_submit_a11y, ask.question)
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
                                OutlinedTextField(
                                    value = draftAnswer,
                                    onValueChange = onDraftChange,
                                    enabled = !isSubmitting,
                                    placeholder = {
                                        Text(
                                            text = customAnswerPlaceholder,
                                            style = MaterialTheme.typography.bodyMedium,
                                            color = colors.foregroundTertiary,
                                        )
                                    },
                                    singleLine = true,
                                    colors = OutlinedTextFieldDefaults.colors(
                                        focusedBorderColor = colors.focus,
                                        unfocusedBorderColor = colors.border,
                                        focusedTextColor = colors.foreground,
                                        unfocusedTextColor = colors.foreground,
                                    ),
                                    modifier = Modifier
                                        .weight(1f)
                                        .heightIn(min = GoatTokens.MinTouchTarget),
                                )
                                Button(
                                    onClick = { onSubmit(null) },
                                    enabled = !isSubmitting,
                                    shape = RoundedCornerShape(10.dp),
                                    colors = ButtonDefaults.buttonColors(
                                        containerColor = colors.primary,
                                        contentColor = colors.onPrimary,
                                    ),
                                    modifier = Modifier
                                        .sizeIn(minWidth = GoatTokens.MinTouchTarget, minHeight = GoatTokens.MinTouchTarget)
                                        .semantics {
                                            contentDescription = submitDescription
                                        },
                                ) {
                                    Text(text = submitLabel, style = MaterialTheme.typography.labelLarge)
                                }
                            }
                        } else {
                            if (attachments.isNotEmpty()) {
                                ComposerAttachmentStrip(
                                    attachments = attachments,
                                    onRemove = { id -> if (!isSubmitting) onRemoveAttachment(id) },
                                    decodeDispatcher = decodeDispatcher,
                                )
                            }
                            Row(
                                modifier = Modifier.fillMaxWidth(),
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(8.dp),
                            ) {
                                OutlinedTextField(
                                    value = draftAnswer,
                                    onValueChange = onDraftChange,
                                    enabled = !isSubmitting,
                                    placeholder = {
                                        Text(
                                            text = customAnswerPlaceholder,
                                            style = MaterialTheme.typography.bodyMedium,
                                            color = colors.foregroundTertiary,
                                        )
                                    },
                                    singleLine = true,
                                    colors = OutlinedTextFieldDefaults.colors(
                                        focusedBorderColor = colors.focus,
                                        unfocusedBorderColor = colors.border,
                                        focusedTextColor = colors.foreground,
                                        unfocusedTextColor = colors.foreground,
                                    ),
                                    modifier = Modifier
                                        .weight(1f)
                                        .heightIn(min = GoatTokens.MinTouchTarget),
                                )
                                Button(
                                    onClick = { onSubmit(null) },
                                    enabled = !isSubmitting,
                                    shape = RoundedCornerShape(10.dp),
                                    colors = ButtonDefaults.buttonColors(
                                        containerColor = colors.primary,
                                        contentColor = colors.onPrimary,
                                    ),
                                    modifier = Modifier
                                        .sizeIn(minWidth = GoatTokens.MinTouchTarget, minHeight = GoatTokens.MinTouchTarget)
                                        .semantics {
                                            contentDescription = submitDescription
                                        },
                                ) {
                                    Text(text = submitLabel, style = MaterialTheme.typography.labelLarge)
                                }
                            }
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
