package si.goat.mobile.features.threads.detail

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.IntrinsicSize
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.ContentCopy
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import si.goat.mobile.designsystem.theme.GoatColorTokens
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.designsystem.theme.readerCodeStyle
import si.goat.mobile.designsystem.theme.readerTextStyle

private val MAX_INLINE_DIFF_CARD_HEIGHT = 288.dp
private val INLINE_DIFF_CORNER_RADIUS = 8.dp
private val INLINE_DIFF_HEADER_MIN_HEIGHT = 36.dp
private val INLINE_DIFF_CODE_BASE = TextStyle(
    fontFamily = FontFamily.Monospace,
    fontSize = 12.sp,
    lineHeight = 18.sp,
)
private val INLINE_DIFF_NOTE_BASE = TextStyle(
    fontSize = 12.sp,
    lineHeight = 16.sp,
)
private val INLINE_DIFF_CODE_STYLE: TextStyle get() = readerCodeStyle(INLINE_DIFF_CODE_BASE)
private val INLINE_DIFF_NOTE_STYLE: TextStyle get() = readerTextStyle(INLINE_DIFF_NOTE_BASE)

/**
 * Recessed Precision inline diff block rendered beneath an expanded `file_change` work-log row
 * (RN `FileChangeInlineDiff.tsx`).
 *
 * Uses Light/Dark semantic diff tokens (`GoatTheme.colors`), monospace horizontal scrolling,
 * bounded vertical height (`288.dp`), and non-dead-end Retry on lazy-fetch errors.
 */
@Composable
internal fun FileChangeInlineDiffCard(
    state: FileChangeInlineDiffState,
    onCopy: ((String) -> Unit)? = null,
    onRetry: (() -> Unit)? = null,
    onOpenFullDiff: (() -> Unit)? = null,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val isKo = ComposerCopy.isKorean()
    val containerModifier = modifier
        .fillMaxWidth()
        .padding(start = ThreadWorkLogMetrics.DetailIndent, end = 4.dp, top = 2.dp, bottom = 6.dp)

    when (state) {
        FileChangeInlineDiffState.Loading -> {
            Text(
                text = if (isKo) "diff 불러오는 중…" else "Loading diff\u2026",
                style = INLINE_DIFF_NOTE_STYLE,
                color = colors.foregroundMuted,
                modifier = containerModifier.padding(vertical = 4.dp),
            )
        }
        is FileChangeInlineDiffState.Empty -> {
            Text(
                text = state.note,
                style = INLINE_DIFF_NOTE_STYLE,
                color = colors.foregroundMuted,
                modifier = containerModifier.padding(vertical = 4.dp),
            )
        }
        is FileChangeInlineDiffState.Error -> {
            Row(
                modifier = containerModifier.padding(vertical = 4.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Text(
                    text = state.message,
                    style = INLINE_DIFF_NOTE_STYLE,
                    color = colors.danger,
                    modifier = Modifier.weight(1f, fill = false),
                )
                if (onRetry != null) {
                    Text(
                        text = if (isKo) "다시 시도" else "Retry",
                        style = INLINE_DIFF_NOTE_STYLE.copy(fontWeight = FontWeight.Medium),
                        color = colors.focus,
                        modifier = Modifier
                            .clip(RoundedCornerShape(6.dp))
                            .clickable(role = Role.Button, onClick = onRetry)
                            .padding(horizontal = 8.dp, vertical = 4.dp),
                    )
                }
            }
        }
        is FileChangeInlineDiffState.Loaded -> {
            val shape = RoundedCornerShape(INLINE_DIFF_CORNER_RADIUS)
            val lineKinds = remember(state.renderedLines) { classifyDiffLines(state.renderedLines) }
            val lineStyle = INLINE_DIFF_CODE_STYLE
            val boldLineStyle = lineStyle.copy(fontWeight = FontWeight.Medium)
            Column(
                modifier = containerModifier
                    .clip(shape)
                    .background(colors.card, shape)
                    .border(BorderStroke(GoatTokens.BorderWidth, colors.border), shape),
            ) {
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .heightIn(min = INLINE_DIFF_HEADER_MIN_HEIGHT)
                        .padding(start = 10.dp, end = 4.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    Text(
                        text = state.displayPath,
                        style = lineStyle,
                        color = if (onOpenFullDiff != null) colors.foreground else colors.foregroundMuted,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                        modifier = Modifier
                            .weight(1f)
                            .then(
                                if (onOpenFullDiff != null) {
                                    Modifier.clickable(role = Role.Button, onClick = onOpenFullDiff)
                                } else {
                                    Modifier
                                },
                            ),
                    )
                    if (onCopy != null && state.patch.isNotEmpty()) {
                        Box(
                            modifier = Modifier
                                .size(36.dp)
                                .clip(RoundedCornerShape(6.dp))
                                .clickable(role = Role.Button) { onCopy(state.patch) }
                                .semantics { contentDescription = if (isKo) "diff 복사" else "Copy diff" },
                            contentAlignment = Alignment.Center,
                        ) {
                            Icon(
                                imageVector = Icons.Rounded.ContentCopy,
                                contentDescription = null,
                                tint = colors.foregroundMuted,
                                modifier = Modifier.size(14.dp),
                            )
                        }
                    }
                }
                HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.divider)
                Box(
                    modifier = Modifier
                        .fillMaxWidth()
                        .heightIn(max = MAX_INLINE_DIFF_CARD_HEIGHT)
                        .verticalScroll(rememberScrollState())
                        .horizontalScroll(rememberScrollState()),
                ) {
                    Column(
                        modifier = Modifier
                            .width(IntrinsicSize.Max)
                            .padding(vertical = 6.dp),
                    ) {
                        state.renderedLines.forEachIndexed { index, line ->
                            val kind = lineKinds.getOrElse(index) { DiffLineKind.CONTEXT }
                            val style = inlineDiffLineColors(kind, colors)
                            Text(
                                text = if (line.isEmpty()) " " else line,
                                style = if (style.isBold) boldLineStyle else lineStyle,
                                color = style.foreground,
                                softWrap = false,
                                maxLines = 1,
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .background(style.background)
                                    .padding(horizontal = 10.dp, vertical = 1.dp),
                            )
                        }
                    }
                }
                if (state.truncated) {
                    val remaining = (state.totalLines - state.renderedLines.size).coerceAtLeast(0)
                    val moreText = if (isKo) {
                        "… (${remaining}줄 더 있음)"
                    } else {
                        val noun = if (remaining == 1) "line" else "lines"
                        "\u2026 ($remaining more $noun)"
                    }
                    HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.divider)
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .padding(horizontal = 10.dp, vertical = 6.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.SpaceBetween,
                    ) {
                        Text(
                            text = moreText,
                            style = INLINE_DIFF_NOTE_STYLE,
                            color = colors.foregroundMuted,
                        )
                        if (onOpenFullDiff != null) {
                            Text(
                                text = if (isKo) "전체 diff 열기" else "Open full diff",
                                style = INLINE_DIFF_NOTE_STYLE.copy(fontWeight = FontWeight.Medium),
                                color = colors.focus,
                                modifier = Modifier
                                    .clip(RoundedCornerShape(6.dp))
                                    .clickable(role = Role.Button, onClick = onOpenFullDiff)
                                    .padding(horizontal = 6.dp, vertical = 2.dp),
                            )
                        }
                    }
                }
            }
        }
    }
}

internal fun inlineDiffLineColors(
    kind: DiffLineKind,
    colors: GoatColorTokens,
): DiffLineVisualStyle = when (kind) {
    DiffLineKind.FILE_HEADER -> DiffLineVisualStyle(
        foreground = colors.foreground,
        background = Color.Transparent,
        isBold = true,
    )
    DiffLineKind.HUNK_HEADER -> DiffLineVisualStyle(
        foreground = colors.diffHunkForeground,
        background = colors.diffHunkSurface,
    )
    DiffLineKind.ADDED -> DiffLineVisualStyle(
        foreground = colors.diffAddForeground,
        background = colors.diffAddSurface,
    )
    DiffLineKind.REMOVED -> DiffLineVisualStyle(
        foreground = colors.diffRemoveForeground,
        background = colors.diffRemoveSurface,
    )
    DiffLineKind.CONTEXT -> DiffLineVisualStyle(
        foreground = colors.foregroundMuted,
        background = Color.Transparent,
    )
}
