package si.goat.mobile.features.devtools.diff

import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.combinedClickable

import androidx.compose.foundation.ScrollState
import androidx.compose.foundation.background
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import si.goat.mobile.R
import si.goat.mobile.features.devtools.DiffLineItem
import si.goat.mobile.features.devtools.DiffLineKind
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens

/**
 * Virtualized single diff line item rendered directly inside [LazyColumn], sharing a synchronized
 * [horizontalScrollState] and uniform [sharedRowWidth] so `+`/`-` background tints span edge-to-edge.
 */
@OptIn(ExperimentalFoundationApi::class)
@Composable
fun DiffCodeLineRow(
    line: DiffLineItem,
    renderedText: String,
    isContinuationChunk: Boolean,
    sharedRowWidth: Dp,
    horizontalScrollState: ScrollState,
    isLastInHunk: Boolean,
    modifier: Modifier = Modifier,
    wordWrap: Boolean = false,
    /** Colours for the line, and where in it [renderedText] starts. */
    style: DiffLineStyle? = null,
    textStart: Int = 0,
    selected: Boolean = false,
    onClick: (() -> Unit)? = null,
    onLongClick: (() -> Unit)? = null,
) {
    val colors = GoatTheme.colors
    val bg = when (line.kind) {
        DiffLineKind.ADDITION -> colors.diffAddSurface
        DiffLineKind.DELETION -> colors.diffRemoveSurface
        DiffLineKind.CONTEXT -> colors.card
        DiffLineKind.NO_NEWLINE -> colors.groupedCard
    }
    val fg = when (line.kind) {
        DiffLineKind.ADDITION -> colors.diffAddForeground
        DiffLineKind.DELETION -> colors.diffRemoveForeground
        DiffLineKind.CONTEXT -> colors.foreground
        DiffLineKind.NO_NEWLINE -> colors.foregroundMuted
    }
    val annotated = remember(renderedText, textStart, style, colors) {
        DiffLineStyles.compose(renderedText, textStart, style, mark = fg, word = fg.copy(alpha = if (colors.isDark) 0.28f else 0.2f))
    }
    val shape = groupedRowShape(isFirst = false, isLast = isLastInHunk, radius = GoatTokens.CardRadius)

    Box(
        modifier = modifier
            .fillMaxWidth()
            .clip(shape)
            .background(bg)
            .drawGroupedFrameOverlay(
                borderColor = colors.border,
                drawTop = false,
                drawBottom = isLastInHunk,
                radius = GoatTokens.CardRadius,
            )
            .then(
                if (onClick != null) {
                    Modifier
                        .semantics { this.selected = selected }
                        .combinedClickable(
                            role = Role.Button,
                            onLongClickLabel = stringResource(R.string.label_select_range),
                            onLongClick = onLongClick,
                            onClick = onClick,
                        )
                } else {
                    Modifier
                },
            )
            // Drawn over the +/- tint, so a selected line still shows what changed.
            .then(if (selected) Modifier.background(colors.foreground.copy(alpha = 0.14f)) else Modifier)
            .then(if (wordWrap) Modifier else Modifier.horizontalScroll(horizontalScrollState)),
    ) {
        Row(
            modifier = (if (wordWrap) Modifier.fillMaxWidth() else Modifier.width(sharedRowWidth))
                .padding(horizontal = 8.dp, vertical = 2.dp),
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Text(
                text = if (isContinuationChunk) "" else line.oldLine?.toString().orEmpty(),
                style = GoatTokens.MonoStyle,
                color = colors.foregroundMuted,
                textAlign = TextAlign.End,
                modifier = Modifier.width(34.dp),
            )
            Text(
                text = if (isContinuationChunk) "" else line.newLine?.toString().orEmpty(),
                style = GoatTokens.MonoStyle,
                color = colors.foregroundMuted,
                textAlign = TextAlign.End,
                modifier = Modifier.width(34.dp),
            )
            Text(
                text = annotated,
                style = GoatTokens.MonoStyle,
                // The tint and the mark say added or removed; the code keeps its own colours.
                color = if (line.kind == DiffLineKind.NO_NEWLINE) fg else colors.foreground,
                softWrap = wordWrap,
                maxLines = if (wordWrap) Int.MAX_VALUE else 1,
                modifier = if (wordWrap) Modifier.weight(1f) else Modifier,
            )
        }
    }
}
