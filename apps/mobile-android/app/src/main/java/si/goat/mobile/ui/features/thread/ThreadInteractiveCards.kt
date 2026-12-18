package si.goat.mobile.ui.features.thread

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Build
import androidx.compose.material.icons.outlined.Difference
import androidx.compose.material.icons.rounded.ExpandLess
import androidx.compose.material.icons.rounded.ExpandMore
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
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
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import si.goat.mobile.core.DiffPayload
import si.goat.mobile.core.InlineApprovalPayload
import si.goat.mobile.core.InlineAskPayload
import si.goat.mobile.core.InlineDecisionState
import si.goat.mobile.core.ThreadFeedItem
import si.goat.mobile.core.ToolCallPayload
import si.goat.mobile.core.ToolCallStatus
import si.goat.mobile.ui.components.GoatSemanticBadge
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

@Composable
internal fun ToolCallCard(
    tool: ToolCallPayload,
    expanded: Boolean,
    onToggleExpanded: () -> Unit,
) {
    val colors = GoatTheme.colors
    val (statusBg, statusFg, statusText) = when (tool.status) {
        ToolCallStatus.RUNNING -> Triple(colors.attentionSurface, colors.attention, "Running")
        ToolCallStatus.SUCCEEDED -> Triple(colors.statusOnlineSurface, colors.statusOnline, "Done")
        ToolCallStatus.FAILED -> Triple(colors.dangerSurface, colors.danger, "Failed")
    }

    Surface(
        onClick = onToggleExpanded,
        shape = RoundedCornerShape(GoatTokens.CardRadius),
        color = colors.groupedCard,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(min = GoatTokens.MinTouchTarget),
    ) {
        Column(
            modifier = Modifier.padding(14.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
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
                    )
                    Text(
                        text = tool.summary,
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.foregroundMuted,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
                GoatSemanticBadge(
                    label = "$statusText · ${tool.durationLabel}",
                    containerColor = statusBg,
                    contentColor = statusFg,
                )
                Icon(
                    imageVector = if (expanded) Icons.Rounded.ExpandLess else Icons.Rounded.ExpandMore,
                    contentDescription = if (expanded) "Collapse tool output" else "Expand tool output",
                    tint = colors.foregroundMuted,
                    modifier = Modifier.size(20.dp),
                )
            }

            if (expanded) {
                Surface(
                    shape = RoundedCornerShape(10.dp),
                    color = colors.card,
                    border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                    modifier = Modifier.fillMaxWidth(),
                ) {
                    Column(
                        modifier = Modifier.padding(10.dp),
                        verticalArrangement = Arrangement.spacedBy(6.dp),
                    ) {
                        Text(
                            text = "$ ${tool.commandOrPath}",
                            style = MaterialTheme.typography.bodySmall.copy(fontFamily = FontFamily.Monospace),
                            color = colors.foregroundMuted,
                        )
                        Text(
                            text = tool.outputPreview,
                            style = MaterialTheme.typography.bodySmall.copy(fontFamily = FontFamily.Monospace),
                            color = colors.foreground,
                            modifier = Modifier.horizontalScroll(rememberScrollState()),
                        )
                    }
                }
            }
        }
    }
}

@Composable
internal fun DiffPreviewCard(diff: DiffPayload) {
    val colors = GoatTheme.colors
    Surface(
        shape = RoundedCornerShape(GoatTokens.CardRadius),
        color = colors.card,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        modifier = Modifier.fillMaxWidth(),
    ) {
        Column(
            modifier = Modifier.padding(14.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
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
                    color = colors.statusOnline,
                )
                Text(
                    text = "-${diff.deletions}",
                    style = GoatTokens.TabularNumericStyle,
                    color = colors.danger,
                )
            }

            Surface(
                shape = RoundedCornerShape(10.dp),
                color = colors.groupedCard,
                border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                modifier = Modifier.fillMaxWidth(),
            ) {
                Column(
                    modifier = Modifier
                        .padding(10.dp)
                        .horizontalScroll(rememberScrollState()),
                    verticalArrangement = Arrangement.spacedBy(2.dp),
                ) {
                    diff.hunkLines.forEach { line ->
                        val lineColor = when {
                            line.startsWith("+") -> colors.statusOnline
                            line.startsWith("-") -> colors.danger
                            line.startsWith("@@") -> colors.focus
                            else -> colors.foregroundMuted
                        }
                        Text(
                            text = line,
                            style = MaterialTheme.typography.bodySmall.copy(fontFamily = FontFamily.Monospace),
                            color = lineColor,
                        )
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
) {
    val colors = GoatTheme.colors
    Surface(
        shape = RoundedCornerShape(GoatTokens.CardRadius),
        color = colors.card,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        modifier = Modifier.fillMaxWidth(),
    ) {
        Column(
            modifier = Modifier.padding(14.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.SpaceBetween,
                verticalAlignment = Alignment.CenterVertically,
            ) {
                GoatSemanticBadge(
                    label = approval.riskLabel,
                    containerColor = colors.attentionSurface,
                    contentColor = colors.attention,
                )
                Text(
                    text = item.timestampLabel,
                    style = GoatTokens.TabularNumericStyle,
                    color = colors.foregroundTertiary,
                )
            }
            Text(
                text = approval.title,
                style = MaterialTheme.typography.titleMedium,
                color = colors.foreground,
            )
            Surface(
                shape = RoundedCornerShape(10.dp),
                color = colors.groupedCard,
                modifier = Modifier.fillMaxWidth(),
            ) {
                Text(
                    text = approval.command,
                    style = MaterialTheme.typography.bodySmall.copy(fontFamily = FontFamily.Monospace),
                    color = colors.foreground,
                    modifier = Modifier.padding(10.dp),
                )
            }

            when (approval.decisionState) {
                InlineDecisionState.PENDING -> Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    Button(
                        onClick = { onRespond(true) },
                        shape = RoundedCornerShape(12.dp),
                        colors = ButtonDefaults.buttonColors(
                            containerColor = colors.primary,
                            contentColor = colors.onPrimary,
                        ),
                        modifier = Modifier.height(GoatTokens.MinTouchTarget),
                    ) {
                        Text(text = "Approve")
                    }
                    OutlinedButton(
                        onClick = { onRespond(false) },
                        shape = RoundedCornerShape(12.dp),
                        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                        modifier = Modifier.height(GoatTokens.MinTouchTarget),
                    ) {
                        Text(text = "Deny", color = colors.foreground)
                    }
                }
                InlineDecisionState.APPROVED -> GoatSemanticBadge(
                    label = "Approved",
                    containerColor = colors.statusOnlineSurface,
                    contentColor = colors.statusOnline,
                )
                InlineDecisionState.DENIED -> GoatSemanticBadge(
                    label = "Denied",
                    containerColor = colors.dangerSurface,
                    contentColor = colors.danger,
                )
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
) {
    val colors = GoatTheme.colors
    Surface(
        shape = RoundedCornerShape(GoatTokens.CardRadius),
        color = colors.card,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        modifier = Modifier.fillMaxWidth(),
    ) {
        Column(
            modifier = Modifier.padding(14.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.SpaceBetween,
                verticalAlignment = Alignment.CenterVertically,
            ) {
                GoatSemanticBadge(
                    label = "Request input",
                    containerColor = colors.attentionSurface,
                    contentColor = colors.attention,
                )
                Text(
                    text = item.timestampLabel,
                    style = GoatTokens.TabularNumericStyle,
                    color = colors.foregroundTertiary,
                )
            }
            Text(
                text = ask.question,
                style = MaterialTheme.typography.titleMedium,
                color = colors.foreground,
            )

            val answered = ask.selectedAnswer
            if (answered != null) {
                GoatSemanticBadge(
                    label = "Answered: $answered",
                    containerColor = colors.statusOnlineSurface,
                    contentColor = colors.statusOnline,
                )
            } else {
                if (ask.options.isNotEmpty()) {
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .horizontalScroll(rememberScrollState()),
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        ask.options.forEach { option ->
                            OutlinedButton(
                                onClick = { onSubmit(option) },
                                shape = RoundedCornerShape(12.dp),
                                border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                                modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                            ) {
                                Text(text = option, color = colors.foreground)
                            }
                        }
                    }
                }
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    OutlinedTextField(
                        value = draftAnswer,
                        onValueChange = onDraftChange,
                        placeholder = { Text("Custom answer") },
                        singleLine = true,
                        colors = OutlinedTextFieldDefaults.colors(
                            focusedBorderColor = colors.focus,
                            unfocusedBorderColor = colors.border,
                            focusedTextColor = colors.foreground,
                            unfocusedTextColor = colors.foreground,
                        ),
                        modifier = Modifier.weight(1f),
                    )
                    Button(
                        onClick = { onSubmit(null) },
                        shape = RoundedCornerShape(12.dp),
                        colors = ButtonDefaults.buttonColors(
                            containerColor = colors.primary,
                            contentColor = colors.onPrimary,
                        ),
                        modifier = Modifier.height(GoatTokens.MinTouchTarget),
                    ) {
                        Text(text = "Submit")
                    }
                }
            }
        }
    }
}
