package si.goat.mobile.features.bots.tab

import androidx.compose.animation.animateContentSize
import androidx.compose.animation.core.Animatable
import androidx.compose.animation.core.Spring
import androidx.compose.animation.core.VectorConverter
import androidx.compose.animation.core.snap
import androidx.compose.animation.core.spring
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.widthIn
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.layout.Layout
import androidx.compose.ui.layout.onPlaced
import androidx.compose.ui.layout.positionInParent
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Constraints
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.round
import kotlinx.coroutines.launch
import si.goat.mobile.R
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.features.bots.BotRosterEntry
import si.goat.mobile.features.bots.GoatBotRosterClient
import si.goat.mobile.features.bots.RosterSections

/**
 * Partitions pinned bots into visually balanced centered rows (iOS PinnedBotsLayout.rowCounts):
 * - up to 3 bots -> one row
 * - 4 bots -> [2, 2] (balanced 2x2 instead of lopsided 3+1)
 * - 5 bots -> [3, 2] (centered second row)
 * - 6 bots -> [3, 3]
 * Very large text gets two in a row.
 */
internal fun pinnedBotRows(pinned: List<BotRosterEntry>, perRow: Int = 3): List<List<BotRosterEntry>> =
    pinned.chunked(if (pinned.size == 4) 2 else perRow)

/** From this text scale on, three names do not fit next to each other. */
private const val TWO_PER_ROW_TEXT_SCALE = 1.6f

/** Minimum inner width needed to place 3 pinned bot faces side by side without overlapping (3 × 96dp). */
private const val THREE_PER_ROW_MIN_INNER_DP = 288f

internal fun resolvedPinnedBotPerRow(availableInnerWidthDp: Float, textScale: Float): Int =
    if (textScale >= TWO_PER_ROW_TEXT_SCALE || availableInnerWidthDp < THREE_PER_ROW_MIN_INNER_DP) 2 else 3

/** The bots pinned on top of the Bots tab. Being here is what shows that a bot is pinned. */
@Composable
internal fun PinnedBotsStrip(
    sections: RosterSections,
    computer: String,
    nowMs: Long,
    enabled: Boolean,
    reduceMotion: Boolean,
    canOpenEntry: (BotRosterEntry) -> Boolean,
    onOpen: (BotRosterEntry) -> Unit,
    onUnpin: (BotRosterEntry) -> Unit,
    modifier: Modifier = Modifier,
    imageClient: GoatBotRosterClient? = null,
    environmentId: String? = null,
) {
    val onlyBot = sections.pinned.size + sections.unpinned.size == 1
    // The faces of the first frame are just there. Later ones were pinned while the person looked.
    var settled by remember { mutableStateOf(false) }
    LaunchedEffect(Unit) { settled = true }
    val scale = rosterTextScale()
    // The animated size cuts off what is outside it, so the room a face needs to flip is inside.
    val size = modifier.fillMaxWidth().animateContentSize(if (reduceMotion) snap() else spring(stiffness = Spring.StiffnessMediumLow))
    BoxWithConstraints(size.padding(start = 16.dp, top = 10.dp, end = 16.dp, bottom = 12.dp)) {
        val perRow = resolvedPinnedBotPerRow(availableInnerWidthDp = maxWidth.value, textScale = scale)
        val rows = pinnedBotRows(sections.pinned, perRow).map { it.size }
        val itemMinWidth = if (maxWidth.value < THREE_PER_ROW_MIN_INNER_DP) 72.dp else 96.dp
        PinnedBotsLayout(rows, Modifier.fillMaxWidth()) {
            sections.pinned.forEach { bot ->
                key(bot.id) {
                    BotPinMenu(
                        offer = botPinOffer(bot, sections),
                        enabled = enabled,
                        onOpen = { onOpen(bot) }.takeIf { canOpenEntry(bot) },
                        onPinChange = { onUnpin(bot) },
                        modifier = Modifier.slidesToPlace(animated = !reduceMotion).arrives(animated = settled && !reduceMotion)
                            .widthIn(min = itemMinWidth, max = if (onlyBot) 280.dp else if (perRow == 2) 168.dp else 140.dp),
                    ) { tap -> PinnedBotFace(bot, computer, nowMs, onlyBot, tap, imageClient, environmentId) }
                }
            }
        }
    }
}

@Composable
private fun PinnedBotFace(
    bot: BotRosterEntry, computer: String, nowMs: Long, onlyBot: Boolean, tap: Modifier, imageClient: GoatBotRosterClient?, environmentId: String?,
) {
    val colors = GoatTheme.colors
    val status = localizedBotStatus(bot, computer, nowMs)
    val unread = bot.unread && !status.needsYou && !status.working
    val unreadText = stringResource(R.string.bot_home_task_unread)
    val openLabel = when {
        onlyBot -> stringResource(R.string.bot_roster_open_name_status, bot.name, status.subtitle)
        status.needsYou -> stringResource(R.string.bot_roster_open_name_needs, bot.name)
        unread -> stringResource(R.string.bot_roster_open_name_status, bot.name, unreadText)
        else -> stringResource(R.string.bot_roster_open_name, bot.name)
    }
    val pinned = stringResource(R.string.threads_pinned)
    Column(
        tap.semantics(mergeDescendants = true) {
            contentDescription = openLabel
            if (!bot.isMain) stateDescription = pinned
        }.padding(horizontal = 4.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
    ) {
        BotRosterAvatar(bot, 66.dp, status.needsYou, status.working, imageClient, environmentId)
        Text(
            bot.name,
            Modifier.padding(top = 10.dp),
            color = colors.foreground,
            fontSize = rosterTextSize(14),
            fontWeight = if (bot.unread) FontWeight.SemiBold else FontWeight.Medium,
            maxLines = rosterTextLines(),
            overflow = TextOverflow.Ellipsis,
            textAlign = TextAlign.Center,
        )
        if (onlyBot) {
            Text(
                status.subtitle, fontSize = rosterTextSize(13), color = colors.foregroundMuted,
                maxLines = rosterTextLines(), overflow = TextOverflow.Ellipsis, textAlign = TextAlign.Center,
            )
        } else {
            // The line keeps its room when there is nothing to read, so a new message moves no face or name.
            Text(
                unreadText, (if (unread) Modifier else Modifier.alpha(0f)).clearAndSetSemantics { },
                fontSize = rosterTextSize(12), fontWeight = FontWeight.SemiBold, color = colors.foregroundMuted,
                maxLines = 1, overflow = TextOverflow.Ellipsis,
            )
        }
    }
}

/** Rows of [rows] bots each, every bot in an equal share of the width. One layout for all of them, so a face can slide to its place. */
@Composable
private fun PinnedBotsLayout(rows: List<Int>, modifier: Modifier, content: @Composable () -> Unit) {
    Layout(content, modifier) { measurables, constraints ->
        val width = constraints.maxWidth
        val gap = 16.dp.roundToPx()
        var next = 0
        val lines = rows.map { count ->
            List(count) { measurables[next++].measure(Constraints(maxWidth = width / count)) }
        }
        val height = lines.sumOf { line -> line.maxOf { it.height } } + gap * (lines.size - 1).coerceAtLeast(0)
        layout(width, height) {
            var top = 0
            lines.forEach { line ->
                line.forEachIndexed { column, face ->
                    face.placeRelative(width * (2 * column + 1) / (2 * line.size) - face.width / 2, top)
                }
                top += line.maxOf { it.height } + gap
            }
        }
    }
}

/** Grows and fades in when it appears after the first frame. */
@Composable
private fun Modifier.arrives(animated: Boolean): Modifier {
    val shown = remember { Animatable(if (animated) 0f else 1f) }
    LaunchedEffect(Unit) { shown.animateTo(1f, spring(stiffness = Spring.StiffnessMediumLow)) }
    return graphicsLayer {
        alpha = shown.value
        scaleX = 0.6f + 0.4f * shown.value
        scaleY = scaleX
    }
}

/** Slides to a new place of its parent. The first place is taken at once. */
@Composable
private fun Modifier.slidesToPlace(animated: Boolean): Modifier {
    val scope = rememberCoroutineScope()
    var place by remember { mutableStateOf<IntOffset?>(null) }
    val drawn = remember { mutableStateOf<Animatable<IntOffset, *>?>(null) }
    return onPlaced { coordinates ->
        val target = coordinates.positionInParent().round()
        if (place == target) return@onPlaced
        place = target
        val moving = drawn.value ?: Animatable(target, IntOffset.VectorConverter).also { drawn.value = it }
        scope.launch { if (animated) moving.animateTo(target, spring(stiffness = Spring.StiffnessMediumLow)) else moving.snapTo(target) }
    }.offset { drawn.value?.let { it.value - (place ?: it.value) } ?: IntOffset.Zero }
}
