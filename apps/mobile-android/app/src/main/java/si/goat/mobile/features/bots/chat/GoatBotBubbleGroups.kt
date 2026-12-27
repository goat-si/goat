package si.goat.mobile.features.bots.chat

import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp

internal val GoatBotGroupPosition.startsGroup: Boolean
    get() = this == GoatBotGroupPosition.SINGLE || this == GoatBotGroupPosition.FIRST

internal val GoatBotGroupPosition.gapAbove: Dp get() = if (startsGroup) 16.dp else 4.dp

/** The space above a row. An artifact card belongs to the reply above it. */
internal val GoatBotChatRow.Item.gapAbove: Dp
    get() = if (entry is GoatBotEntry.Artifact && !position.startsGroup) 8.dp else position.gapAbove

/**
 * The rows that the chat draws. The groups stay as [GoatBotTimeline.build] made them, but a row that is not drawn neither ends a group nor
 * holds its footer. The footer is under the last bubble of a group, also when a result follows it, because those have none. The artifact
 * cards right after that bubble belong to it, so the footer goes under the last of them.
 */
internal fun goatBotShownRows(rows: List<GoatBotChatRow>, isHidden: (GoatBotChatRow.Item) -> Boolean): List<GoatBotChatRow> {
    var group = 0
    val shown = rows.mapNotNull { row ->
        if (row !is GoatBotChatRow.Item) return@mapNotNull row to group
        if (row.position.startsGroup) group++
        if (isHidden(row)) null else row to group
    }
    val groups = shown.mapNotNull { (row, group) -> (row as? GoatBotChatRow.Item)?.let { group to it } }.groupBy({ it.first }, { it.second })
    val footers = groups.mapValues { (_, items) ->
        items.lastOrNull { row -> (row.entry as? GoatBotEntry.Bot)?.let { it.text.isNotBlank() || it.attachments.isNotEmpty() } == true }
    }
    val lastCards = footers.mapValues { (group, bubble) ->
        val items = groups.getValue(group)
        items.drop(items.indexOfFirst { it === bubble } + 1).takeWhile { bubble != null && it.entry is GoatBotEntry.Artifact }.lastOrNull()
    }
    return shown.map { (row, group) ->
        if (row !is GoatBotChatRow.Item) return@map row
        val items = groups.getValue(group)
        val isFirst = row === items.first()
        val isLast = row === items.last()
        row.copy(
            position = when {
                isFirst && isLast -> GoatBotGroupPosition.SINGLE
                isFirst -> GoatBotGroupPosition.FIRST
                isLast -> GoatBotGroupPosition.LAST
                else -> GoatBotGroupPosition.MIDDLE
            },
            hasFooter = row === footers[group] && lastCards[group] == null,
            footerReply = (footers[group]?.entry as? GoatBotEntry.Bot)?.takeIf { row === lastCards[group] },
        )
    }
}
