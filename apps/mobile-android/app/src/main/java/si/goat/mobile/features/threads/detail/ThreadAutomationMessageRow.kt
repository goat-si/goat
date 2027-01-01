package si.goat.mobile.features.threads.detail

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
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.ContentCopy
import androidx.compose.material.icons.outlined.EventRepeat
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.layout.layout
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import kotlin.math.roundToInt
import si.goat.mobile.R
import si.goat.mobile.designsystem.components.rememberGoatHaptics
import si.goat.mobile.designsystem.l10n.describedAs
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.richcontent.marks.InlineMarkScanner
import si.goat.mobile.features.threads.ThreadFeedItem

private val AutomationBubbleRadius = 20.dp
private const val AutomationBubbleMaxWidthFraction = 0.85f
private val AutomationHeaderStyle: TextStyle get() = ThreadWorkLogMetrics.LabelStyle.copy(fontWeight = FontWeight.Medium)
private val AutomationFooterStyle: TextStyle get() = ThreadWorkLogMetrics.NoteStyle.copy(fontWeight = FontWeight.Medium)

/** Extracts the 1-line summary shown in the collapsed Automation bubble header. */
fun resolveAutomationSummary(item: ThreadFeedItem, taskTitle: String? = null): String {
    val explicit = taskTitle?.trim()?.takeIf { it.isNotEmpty() }
        ?: item.deliverySenderLabel?.trim()?.takeIf { it.isNotEmpty() }
    if (explicit != null) return explicit
    return item.body
        .replace("\r\n", "\n")
        .lineSequence()
        .map { it.trim() }
        .firstOrNull { it.isNotEmpty() }
        .orEmpty()
}

/**
 * JUN Screenshot Fix (`RN ThreadAutomationMessageRow.tsx`, `ThreadFeed.tsx:606-715, 1151-1180`):
 * right-aligned collapsible `"Automation"` bubble, collapsed by default with calendar icon +
 * `"Automation"` + 1-line summary + disclosure chevron; tap expands the full prompt +
 * `"Open automation"` + timestamp + copy.
 */
@Composable
fun ThreadAutomationMessageRow(
    item: ThreadFeedItem,
    scheduledTaskId: String?,
    taskTitle: String?,
    onCopy: (String) -> Unit,
    onOpenAutomation: ((scheduledTaskId: String) -> Unit)?,
    onOpenThreadLink: ((String) -> Unit)?,
    initialExpanded: Boolean = false,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val haptics = rememberGoatHaptics()
    var expanded by rememberSaveable(item.id) { mutableStateOf(initialExpanded) }
    val summary = resolveAutomationSummary(item, taskTitle)

    Column(
        modifier = modifier
            .fillMaxWidth()
            .padding(vertical = 4.dp),
        horizontalAlignment = Alignment.End,
    ) {
        Box(
            modifier = Modifier.fillMaxWidth(),
            contentAlignment = Alignment.CenterEnd,
        ) {
            Column(
                modifier = Modifier
                    .automationMaxWidthFraction(AutomationBubbleMaxWidthFraction)
                    .clip(RoundedCornerShape(AutomationBubbleRadius))
                    .background(colors.groupedCard, RoundedCornerShape(AutomationBubbleRadius)),
            ) {
                Row(
                    modifier = Modifier
                        .heightIn(min = 40.dp)
                        .clickable(
                            role = Role.Button,
                            onClickLabel = stringResource(if (expanded) R.string.label_hide_prompt else R.string.label_show_prompt),
                        ) {
                            haptics.selection()
                            expanded = !expanded
                        }
                        .describedAs(state = stringResource(if (expanded) R.string.rich_details_expanded else R.string.rich_details_collapsed))
                        .semantics {
                            contentDescription = if (summary.isNotEmpty()) {
                                "Automation: $summary"
                            } else {
                                "Automation"
                            }
                        }
                        .padding(horizontal = 14.dp, vertical = 8.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    Icon(
                        imageVector = Icons.Outlined.EventRepeat,
                        contentDescription = null,
                        tint = colors.foregroundMuted,
                        modifier = Modifier.size(14.dp),
                    )
                    Text(
                        text = AUTOMATION_AUTHOR_LABEL,
                        style = AutomationHeaderStyle,
                        color = colors.foregroundMuted,
                        maxLines = 1,
                    )
                    if (summary.isNotEmpty()) {
                        Text(
                            text = summary,
                            style = AutomationHeaderStyle.copy(fontWeight = FontWeight.Normal),
                            color = colors.foreground,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                            modifier = Modifier.weight(1f, fill = false),
                        )
                    }
                    ThreadDisclosureChevron(
                        expanded = expanded,
                        pointsRight = false,
                        size = 11.dp,
                        color = colors.foregroundMuted,
                    )
                }

                if (expanded) {
                    Column(
                        modifier = Modifier.padding(start = 14.dp, end = 14.dp, bottom = 10.dp),
                        verticalArrangement = Arrangement.spacedBy(6.dp),
                    ) {
                        if (item.body.isNotBlank()) {
                            MarkdownMessageBody(
                                markdown = item.body,
                                onCopyCode = onCopy,
                                onOpenThreadLink = onOpenThreadLink,
                                inCardContainer = true,
                            )
                        }
                        if (item.attachments.isNotEmpty()) {
                            ThreadAttachmentStrip(item.attachments)
                        }
                    }
                }
            }
        }

        if (expanded) {
            Row(
                modifier = Modifier.padding(top = 4.dp, end = 2.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                if (!scheduledTaskId.isNullOrBlank() && onOpenAutomation != null) {
                    Text(
                        text = if (ComposerCopy.isKorean()) "자동화 열기" else "Open automation",
                        style = AutomationFooterStyle,
                        color = colors.foregroundMuted,
                        modifier = Modifier
                            .clip(RoundedCornerShape(6.dp))
                            .clickable(role = Role.Button) { onOpenAutomation(scheduledTaskId) }
                            .padding(horizontal = 4.dp, vertical = 4.dp),
                    )
                }
                if (item.timestampLabel.isNotBlank()) {
                    Text(
                        text = item.timestampLabel,
                        style = GoatTokens.TabularNumericStyle,
                        color = colors.foregroundMuted,
                    )
                }
                if (item.body.isNotBlank()) {
                    Box(
                        modifier = Modifier
                            .size(32.dp)
                            .workLogPressable(onTap = { onCopy(InlineMarkScanner.strip(item.body)) }, onLongPress = null)
                            .describedAs(stringResource(R.string.label_copy_prompt)),
                        contentAlignment = Alignment.Center,
                    ) {
                        Icon(
                            imageVector = Icons.Outlined.ContentCopy,
                            contentDescription = null,
                            tint = colors.foregroundMuted,
                            modifier = Modifier.size(15.dp),
                        )
                    }
                }
            }
        }
    }
}

private fun Modifier.automationMaxWidthFraction(fraction: Float): Modifier = layout { measurable, constraints ->
    val maxW = if (constraints.hasBoundedWidth) {
        (constraints.maxWidth * fraction).roundToInt().coerceAtLeast(0)
    } else {
        constraints.maxWidth
    }
    val placeable = measurable.measure(
        constraints.copy(
            minWidth = constraints.minWidth.coerceAtMost(maxW),
            maxWidth = maxW,
        ),
    )
    layout(placeable.width, placeable.height) {
        placeable.placeRelative(0, 0)
    }
}
