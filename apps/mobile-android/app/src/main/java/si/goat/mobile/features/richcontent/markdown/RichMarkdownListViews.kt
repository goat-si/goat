package si.goat.mobile.features.richcontent.markdown

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.selection.DisableSelection
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Feedback
import androidx.compose.material.icons.outlined.Info
import androidx.compose.material.icons.outlined.Lightbulb
import androidx.compose.material.icons.outlined.Report
import androidx.compose.material.icons.outlined.WarningAmber
import androidx.compose.material.icons.rounded.Check
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.key
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.toggleableState
import androidx.compose.ui.state.ToggleableState
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.rememberTextMeasurer
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.LayoutDirection
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.times
import si.goat.mobile.designsystem.theme.GoatColorTokens
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import kotlin.math.roundToInt

private val MarkerGap = 8.dp
private val MinMarkerWidth = 14.dp
private val BULLETS = listOf("\u2022", "\u25E6", "\u25AA")

/** Where the text baseline crosses a checkbox, so its middle sits on the middle of the letters. */
private const val CHECKBOX_BASELINE = 0.8f

/** The bullet of a list [depth] levels inside other lists. */
internal fun bulletForDepth(depth: Int): String = BULLETS[depth.coerceAtLeast(0) % BULLETS.size]

/** What stands before the words of item [index] of [list] when they are copied. */
internal fun listMarker(list: RichBlock.ListBlock, index: Int, depth: Int): String {
    val marker = when (list.items[index].checked) {
        true -> "\u2611"
        false -> "\u2610"
        null -> if (list.ordered) "${list.start + index}." else bulletForDepth(depth)
    }
    return "  ".repeat(depth) + marker + " "
}

/** Texts whose widest one is at least as wide as every number of the list: the longest number, once in each digit. */
internal fun orderedMarkerProbes(start: Int, count: Int): List<String> {
    val digits = (start.toLong() + (count - 1).coerceAtLeast(0)).toString().length
    return ('0'..'9').map { digit -> digit.toString().repeat(digits) + "." }
}

/** A list whose items draw their own blocks, so nested lists, code and tables keep their structure. */
@Composable
internal fun RichListView(list: RichBlock.ListBlock, env: RichBlockEnv) {
    val inner = env.copy(listDepth = env.listDepth + 1)
    RichListLayout(list, env.body, env.listDepth) { index, item -> RichBlockChildren(item.blocks, inner.copy(marker = listMarker(list, index, env.listDepth))) }
}

/**
 * The marker column of [list]: every item's text starts at the same x whatever its number, and each marker shares its
 * text's baseline. [content] draws an item.
 */
@Composable
internal fun RichListLayout(
    list: RichBlock.ListBlock,
    body: TextStyle,
    depth: Int,
    content: @Composable (index: Int, item: RichListItem) -> Unit,
) {
    val markerStyle = body.copy(color = GoatTheme.colors.foregroundMuted)
    val checkboxSize = with(LocalDensity.current) { (body.fontSize * 1.1f).toDp() }
    val markerWidth = rememberMarkerWidth(list, markerStyle, checkboxSize)
    Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
        list.items.forEachIndexed { index, item ->
            Row(Modifier.fillMaxWidth()) {
                if (item.checked != null) {
                    Box(
                        Modifier
                            .width(markerWidth)
                            .alignBy { (it.measuredHeight * CHECKBOX_BASELINE).roundToInt() },
                    ) {
                        TaskCheckbox(item.checked, checkboxSize)
                    }
                } else {
                    // The first text of the item brings its marker along when it is copied, see [listMarker].
                    DisableSelection {
                        Text(
                            text = if (list.ordered) "${list.start + index}." else bulletForDepth(depth),
                            style = markerStyle.copy(textAlign = if (list.ordered) TextAlign.End else TextAlign.Start),
                            maxLines = 1,
                            softWrap = false,
                            modifier = Modifier.width(markerWidth).alignByBaseline(),
                        )
                    }
                }
                Column(
                    modifier = Modifier.weight(1f).padding(start = MarkerGap).alignByBaseline(),
                    verticalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    content(index, item)
                }
            }
        }
    }
}

@Composable
private fun rememberMarkerWidth(list: RichBlock.ListBlock, style: TextStyle, checkboxSize: Dp): Dp {
    val density = LocalDensity.current
    val measurer = rememberTextMeasurer()
    val hasTask = list.items.any { it.checked != null }
    return remember(list.ordered, list.start, list.items.size, hasTask, style, checkboxSize, density, measurer) {
        val number = if (list.ordered) {
            val widest = orderedMarkerProbes(list.start, list.items.size).maxOf { measurer.measure(it, style, maxLines = 1).size.width }
            with(density) { widest.toDp() } + 1.dp
        } else {
            0.dp
        }
        maxOf(MinMarkerWidth, number, if (hasTask) checkboxSize else 0.dp)
    }
}

/** The box of a GFM task item. It shows the state the Markdown holds and cannot be toggled. */
@Composable
private fun TaskCheckbox(checked: Boolean, size: Dp) {
    val colors = GoatTheme.colors
    val shape = RoundedCornerShape(4.dp)
    Box(
        modifier = Modifier
            .size(size)
            .clip(shape)
            .then(if (checked) Modifier.background(colors.primary) else Modifier.border(1.5.dp, colors.foregroundMuted, shape))
            .semantics {
                role = Role.Checkbox
                toggleableState = ToggleableState(checked)
            },
        contentAlignment = Alignment.Center,
    ) {
        if (checked) {
            Icon(Icons.Rounded.Check, contentDescription = null, tint = colors.onPrimary, modifier = Modifier.size(0.8f * size))
        }
    }
}

/** A quote with its blocks beside a bar, or a GitHub alert as a card under its title. */
@Composable
internal fun RichQuoteView(quote: RichBlock.Quote, env: RichBlockEnv) {
    val colors = GoatTheme.colors
    val alert = quote.alert
    if (alert != null) {
        val shape = RoundedCornerShape(10.dp)
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .clip(shape)
                .background(colors.groupedCard)
                .border(GoatTokens.BorderWidth, colors.border, shape)
                .padding(horizontal = 12.dp, vertical = 10.dp),
            verticalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            val tint = alertColor(alert, colors)
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                Icon(alertIcon(alert), contentDescription = null, tint = tint, modifier = Modifier.size(18.dp))
                Text(alert.title, style = env.body.copy(color = tint, fontWeight = FontWeight.SemiBold))
            }
            RichBlockChildren(quote.children, env.copy(body = env.body.copy(color = colors.foreground)))
        }
        return
    }
    val bar = colors.border
    Column(
        modifier = Modifier
            .fillMaxWidth()
            .drawBehind {
                val width = 3.dp.toPx()
                val left = if (layoutDirection == LayoutDirection.Rtl) size.width - width else 0f
                drawRoundRect(bar, Offset(left, 0f), Size(width, size.height), CornerRadius(2.dp.toPx()))
            }
            .padding(start = 13.dp),
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        RichBlockChildren(quote.children, env.copy(body = env.body.copy(color = colors.foregroundMuted)))
    }
}

private fun alertIcon(kind: MarkdownAlertKind): ImageVector = when (kind) {
    MarkdownAlertKind.NOTE -> Icons.Outlined.Info
    MarkdownAlertKind.TIP -> Icons.Outlined.Lightbulb
    MarkdownAlertKind.IMPORTANT -> Icons.Outlined.Feedback
    MarkdownAlertKind.WARNING -> Icons.Outlined.WarningAmber
    MarkdownAlertKind.CAUTION -> Icons.Outlined.Report
}

private fun alertColor(kind: MarkdownAlertKind, colors: GoatColorTokens): Color = when (kind) {
    MarkdownAlertKind.NOTE -> colors.link
    MarkdownAlertKind.TIP -> colors.statusOnline
    MarkdownAlertKind.IMPORTANT -> colors.prMerged
    MarkdownAlertKind.WARNING -> colors.warning
    MarkdownAlertKind.CAUTION -> colors.danger
}

/** The blocks inside a list item, quote or fold, in order. */
@Composable
internal fun RichBlockChildren(blocks: List<RichBlock>, env: RichBlockEnv) {
    blocks.forEachIndexed { index, block ->
        key(block.sourceOffset, block::class) { RichBlockView(block, if (index == 0 || env.marker == null) env else env.copy(marker = null)) }
    }
}
