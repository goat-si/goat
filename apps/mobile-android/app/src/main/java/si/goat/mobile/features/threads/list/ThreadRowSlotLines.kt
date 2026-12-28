package si.goat.mobile.features.threads.list

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.RowScope
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Folder
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.semantics.CustomAccessibilityAction
import androidx.compose.ui.semantics.customActions
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import si.goat.mobile.designsystem.l10n.appCopy
import si.goat.mobile.designsystem.theme.GoatColorTokens
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.threads.ThreadChildKindBadge
import si.goat.mobile.features.threads.detail.ThreadAutoReviewBadge
import si.goat.mobile.navigation.GoatRoute

/** The lines of a card row in the computer's arrangement (iOS ThreadRowView+Slots.swift). A line with nothing to show takes no space. */
@Composable
internal fun SlottedThreadRowLines(
    slots: ThreadRowSlots,
    entry: ThreadListV2Entry.ThreadRow,
    prControl: ThreadListV2PrControl?,
    colors: GoatColorTokens,
    onOpenPullRequest: (GoatRoute) -> Unit,
    /** The status, and the queued, pinned and woke marks. */
    trailing: @Composable () -> Unit,
) {
    val showsTime = entry.timeLabel.isNotEmpty() && entry.statusWord == null && !entry.isWoke
    fun isShown(item: ThreadRowSlots.Item): Boolean = when (item) {
        ThreadRowSlots.Item.TITLE -> true
        ThreadRowSlots.Item.TIME -> showsTime
        ThreadRowSlots.Item.PROJECT_ICON -> entry.hasProject
        ThreadRowSlots.Item.PROJECT_NAME -> entry.folderAndOriginLabel.isNotEmpty()
        ThreadRowSlots.Item.ENVIRONMENT -> entry.machineLabel != null
        ThreadRowSlots.Item.PULL_REQUEST -> prControl != null
        ThreadRowSlots.Item.AGENTS -> !entry.providerId.isNullOrBlank()
        ThreadRowSlots.Item.SPACER -> false
    }
    val lines = slots.lines.filter { line -> line.keepsHeight || line.parts.any { isShown(it.item) } }
    val showsTrailing = entry.hasQueuedMessages || entry.isPinned || entry.isWoke || entry.statusWord != null
    lines.forEachIndexed { index, line ->
        val lineModifier = Modifier.fillMaxWidth().heightIn(min = if (line.keepsHeight) 16.dp else 0.dp)
        // A status is measured before the parts beside it, so nothing they say can take its width.
        StatusLast(lineModifier, trailing.takeIf { index == 0 && showsTrailing }) {
            if (line.parts.any { it.item == ThreadRowSlots.Item.TITLE }) {
                // The title takes the free width of its line, so a spacer beside it needs none.
                val names = line.parts.count { it.item == ThreadRowSlots.Item.PROJECT_NAME || it.item == ThreadRowSlots.Item.ENVIRONMENT }
                val nameWidth = Modifier.widthIn(max = BESIDE_TITLE_WIDTH / names.coerceAtLeast(1))
                for (part in line.parts) Slot(part, entry, showsTime, prControl, colors, onOpenPullRequest, nameWidth)
            } else {
                // Each spacer pushes what follows it to the end. What comes before the first one gives way when the line is full.
                val groups = line.parts.splitAtSpacers()
                groups.forEachIndexed { position, parts ->
                    Row(
                        modifier = if (position == groups.lastIndex && position > 0) Modifier else Modifier.weight(1f),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(6.dp),
                    ) {
                        for (part in parts) Slot(part, entry, showsTime, prControl, colors, onOpenPullRequest, slotTextWidth(position))
                    }
                }
            }
        }
    }
    // Why a thread failed, auto-review state and what a search found have no slot, so no arrangement can take them away.
    if (entry.autoReviewActive || entry.lastError != null || entry.searchExcerpt != null || entry.historyArchive != null || entry.childKind != null) {
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(5.dp)) {
            if (entry.autoReviewActive) ThreadAutoReviewBadge(active = true, colors = colors)
            entry.childKind?.let { ThreadChildKindBadge(kind = it, colors = colors) }
            ThreadRowDetail(entry, colors)
        }
    }
}

@Composable
private fun StatusLast(modifier: Modifier, status: (@Composable () -> Unit)?, parts: @Composable RowScope.() -> Unit) {
    Row(modifier, verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
        Row(
            modifier = Modifier.weight(1f).clipToBounds(),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(6.dp),
            content = parts,
        )
        status?.invoke()
    }
}

private val BESIDE_TITLE_WIDTH = 120.dp

private fun List<ThreadRowSlots.Part>.splitAtSpacers(): List<List<ThreadRowSlots.Part>> {
    val groups = mutableListOf(mutableListOf<ThreadRowSlots.Part>())
    for (part in this) if (part.item == ThreadRowSlots.Item.SPACER) groups += mutableListOf<ThreadRowSlots.Part>() else groups.last() += part
    return groups
}

/** The first group shares what its line has left. A group after it is as wide as its words, up to a limit. */
private fun RowScope.slotTextWidth(group: Int): Modifier =
    if (group == 0) Modifier.weight(1f, fill = false) else Modifier.widthIn(max = BESIDE_TITLE_WIDTH)

@Composable
private fun RowScope.Slot(
    part: ThreadRowSlots.Part,
    entry: ThreadListV2Entry.ThreadRow,
    showsTime: Boolean,
    prControl: ThreadListV2PrControl?,
    colors: GoatColorTokens,
    onOpenPullRequest: (GoatRoute) -> Unit,
    textWidth: Modifier,
) {
    when (part.item) {
        ThreadRowSlots.Item.SPACER -> Unit
        ThreadRowSlots.Item.TITLE -> Text(
            text = entry.thread.title,
            style = MaterialTheme.typography.bodyLarge.copy(fontWeight = if (entry.isUnread) FontWeight.SemiBold else FontWeight.Medium),
            color = colors.foreground,
            maxLines = if (part.wraps) 2 else 1,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier.weight(1f),
        )
        ThreadRowSlots.Item.TIME -> if (showsTime) {
            Text(entry.timeLabel, style = GoatTokens.TabularNumericStyle, color = colors.foregroundTertiary, maxLines = 1)
        }
        ThreadRowSlots.Item.AGENTS -> ProviderMark(entry.providerId, entry.providerHistory, tint = colors.foregroundMuted)
        ThreadRowSlots.Item.PROJECT_ICON -> if (entry.hasProject) {
            Icon(Icons.Outlined.Folder, contentDescription = null, tint = colors.foregroundTertiary, modifier = Modifier.size(13.dp))
        }
        ThreadRowSlots.Item.PROJECT_NAME -> SlotText(entry.folderAndOriginLabel, colors, textWidth)
        ThreadRowSlots.Item.ENVIRONMENT -> SlotText(entry.machineLabel.orEmpty(), colors, textWidth)
        ThreadRowSlots.Item.PULL_REQUEST -> if (prControl != null) {
            ThreadPrControlButton(pr = prControl, colors = colors, onClick = { onOpenPullRequest(prControl.route) })
        }
    }
}

@Composable
private fun SlotText(text: String, colors: GoatColorTokens, modifier: Modifier) {
    if (text.isEmpty()) return
    Text(
        text = text,
        style = MaterialTheme.typography.bodySmall,
        color = colors.foregroundTertiary,
        maxLines = 1,
        overflow = TextOverflow.Ellipsis,
        modifier = modifier,
    )
}

/** TalkBack still says what the arrangement leaves out, and still offers a pull request it does not show. */
@Composable
internal fun Modifier.describeHiddenSlots(
    slots: ThreadRowSlots?,
    entry: ThreadListV2Entry.ThreadRow,
    prControl: ThreadListV2PrControl?,
    onOpenPullRequest: (GoatRoute) -> Unit,
): Modifier {
    if (slots == null) return this
    val facts = listOfNotNull(
        if (entry.autoReviewActive) appCopy().phrase("Auto review") else null,
        entry.folderAndOriginLabel.takeIf { !slots.draws(ThreadRowSlots.Item.PROJECT_NAME) },
        entry.machineLabel.takeIf { !slots.draws(ThreadRowSlots.Item.ENVIRONMENT) },
        entry.timeLabel.takeIf { !slots.draws(ThreadRowSlots.Item.TIME) && entry.statusWord == null && !entry.isWoke },
    ).filter(String::isNotEmpty)
    val pullRequest = prControl?.takeIf { !slots.draws(ThreadRowSlots.Item.PULL_REQUEST) }
    val label = pullRequest?.let { threadPrActionLabel(it) }
    if (facts.isEmpty() && label == null) return this
    return semantics {
        if (facts.isNotEmpty()) stateDescription = facts.joinToString(", ")
        if (label != null) {
            customActions = listOf(
                CustomAccessibilityAction(label) {
                    onOpenPullRequest(pullRequest.route)
                    true
                },
            )
        }
    }
}
