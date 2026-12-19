package si.goat.mobile.ui.features.thread

import androidx.compose.animation.core.LinearEasing
import androidx.compose.animation.core.animateFloat
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.infiniteRepeatable
import androidx.compose.animation.core.rememberInfiniteTransition
import androidx.compose.animation.core.tween
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.background
import androidx.compose.foundation.combinedClickable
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
import androidx.compose.material.icons.rounded.KeyboardArrowDown
import androidx.compose.material.icons.rounded.KeyboardArrowRight
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.rotate
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.delay
import si.goat.mobile.core.ThreadFeedLineCounts
import si.goat.mobile.ui.components.rememberSystemReduceMotionEnabled
import si.goat.mobile.ui.theme.GoatTheme

/** Work-log geometry (RN `features/threads/work-log-layout.tsx`; iOS `ThreadWorkLogMetrics`). */
internal object ThreadWorkLogMetrics {
    val RowMinHeight: Dp = 28.dp
    val ExpandableRowMinHeight: Dp = 44.dp
    val TurnFoldHeight: Dp = 44.dp
    val IconSlot: Dp = 24.dp
    val IconGap: Dp = 6.dp
    val GroupMaxHeight: Dp = 256.dp
    val DetailIndent: Dp = 28.dp
    /** RN `MOTION_TOKENS.durations.disclosureMs` (`packages/motion/src/tokens.ts:11`). */
    const val DisclosureMillis: Int = 180
    val LabelStyle = TextStyle(fontSize = 14.sp, lineHeight = 20.sp)
    val DetailStyle = TextStyle(fontFamily = FontFamily.Monospace, fontSize = 12.sp, lineHeight = 17.sp)
}

/** Chevron that turns as its row opens (RN `ThreadDisclosureChevron`, `thread-work-log.tsx:214-252`). */
@Composable
internal fun ThreadDisclosureChevron(expanded: Boolean, pointsRight: Boolean, size: Dp, color: Color) {
    val turn by animateFloatAsState(
        targetValue = if (expanded) (if (pointsRight) 90f else 180f) else 0f,
        animationSpec = tween(ThreadWorkLogMetrics.DisclosureMillis),
        label = "chevron",
    )
    Icon(
        imageVector = if (pointsRight) Icons.Rounded.KeyboardArrowRight else Icons.Rounded.KeyboardArrowDown,
        contentDescription = null,
        tint = color,
        modifier = Modifier.size(size + 4.dp).rotate(turn),
    )
}

/** RN `WorkLogPressable` (`work-log-layout.tsx:39-69`): tap and long-press with a pressed tint. */
@OptIn(ExperimentalFoundationApi::class)
internal fun Modifier.workLogPressable(onTap: (() -> Unit)?, onLongPress: (() -> Unit)?): Modifier =
    this
        .clip(RoundedCornerShape(6.dp))
        .combinedClickable(
            enabled = onTap != null || onLongPress != null,
            role = Role.Button,
            onClick = { onTap?.invoke() },
            onLongClick = onLongPress,
        )
        .padding(horizontal = 2.dp)

/** "Worked for 4.2s" fold header (RN `thread-feed/RunFoldButton.tsx:50-95`): label, then a right chevron. */
@Composable
internal fun ThreadRunFoldRow(label: String, expanded: Boolean, lineCounts: ThreadFeedLineCounts?, onToggle: () -> Unit) {
    val colors = GoatTheme.colors
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(min = ThreadWorkLogMetrics.TurnFoldHeight)
            .workLogPressable(onTap = onToggle, onLongPress = null)
            .semantics { stateDescription = if (expanded) "Expanded" else "Collapsed" },
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Text(
            text = label,
            style = ThreadWorkLogMetrics.LabelStyle.copy(fontWeight = FontWeight.Medium),
            color = colors.foregroundMuted,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier.weight(1f, fill = false),
        )
        ThreadDisclosureChevron(expanded, pointsRight = true, size = 15.dp, color = colors.foregroundMuted)
        Box(Modifier.weight(1f))
        if (lineCounts != null) ThreadLineCounts(lineCounts)
    }
}

/** "Working for 12s", ticking once a second; not tappable (RN `RunFoldWorking.tsx:6-25`). */
@Composable
internal fun ThreadWorkingRow(startedAt: Long?) {
    val colors = GoatTheme.colors
    var now by remember { mutableLongStateOf(System.currentTimeMillis()) }
    LaunchedEffect(startedAt) {
        while (startedAt != null) {
            now = System.currentTimeMillis()
            delay(1_000)
        }
    }
    val text = if (startedAt == null) {
        "Working"
    } else {
        "Working for " + formatThreadWorkDuration((now - startedAt).coerceAtLeast(0).toDouble())
    }
    Text(
        text = text,
        style = ThreadWorkLogMetrics.LabelStyle.copy(fontWeight = FontWeight.Medium),
        color = colors.foregroundMuted,
        maxLines = 1,
        modifier = Modifier.heightIn(min = ThreadWorkLogMetrics.TurnFoldHeight).padding(vertical = 12.dp),
    )
}

/** "+6 −2" in diff ink (RN `PullRequestDiffStats` compact). */
@Composable
internal fun ThreadLineCounts(counts: ThreadFeedLineCounts) {
    val colors = GoatTheme.colors
    Row(
        horizontalArrangement = Arrangement.spacedBy(4.dp),
        modifier = Modifier.semantics {
            contentDescription = "${counts.additions} lines added, ${counts.deletions} removed"
        },
    ) {
        val style = TextStyle(fontSize = 12.sp, fontWeight = FontWeight.Medium)
        Text("+${counts.additions}", style = style, color = colors.diffAddForeground)
        Text("\u2212${counts.deletions}", style = style, color = colors.diffRemoveForeground)
    }
}

/** Glyph slot plus a one-line label (RN `WorkLogIconSlot` + `WorkLogLabel`); live labels shimmer. */
@Composable
internal fun ThreadWorkLabelLine(
    glyph: ThreadWorkGlyph,
    glyphColor: Color,
    label: String,
    labelColor: Color,
    live: Boolean,
    modifier: Modifier = Modifier,
) {
    Row(
        modifier = modifier,
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(ThreadWorkLogMetrics.IconGap),
    ) {
        Box(Modifier.size(ThreadWorkLogMetrics.IconSlot), contentAlignment = Alignment.Center) {
            ThreadWorkGlyphView(glyph, glyphColor)
        }
        Text(
            text = label,
            style = ThreadWorkLogMetrics.LabelStyle.let { base ->
                if (live) base.copy(brush = rememberShimmerBrush(labelColor)) else base
            },
            color = if (live) Color.Unspecified else labelColor,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
    }
}

/** RN `ShimmeringWorkContent`: a light band sweeps the live label; still under reduce motion. */
@Composable
private fun rememberShimmerBrush(base: Color): Brush {
    if (rememberSystemReduceMotionEnabled()) return Brush.linearGradient(listOf(base, base))
    val transition = rememberInfiniteTransition(label = "shimmer")
    val shift by transition.animateFloat(
        initialValue = -300f,
        targetValue = 900f,
        animationSpec = infiniteRepeatable(tween(1_600, easing = LinearEasing)),
        label = "shimmer-shift",
    )
    val highlight = base.copy(alpha = base.alpha * 0.35f)
    return Brush.linearGradient(
        colors = listOf(base, highlight, base),
        start = androidx.compose.ui.geometry.Offset(shift, 0f),
        end = androidx.compose.ui.geometry.Offset(shift + 300f, 0f),
    )
}

/** "Thinking" / "Waiting on N subagents" placeholder row (RN `ThreadThinkingRow`, `thread-work-log.tsx:1699-1721`). */
@Composable
internal fun ThreadThinkingRow(label: String) {
    val colors = GoatTheme.colors
    ThreadWorkLabelLine(
        glyph = ThreadWorkGlyph.THOUGHT,
        glyphColor = colors.foregroundTertiary,
        label = label,
        labelColor = colors.foregroundMuted,
        live = true,
        modifier = Modifier
            .heightIn(min = ThreadWorkLogMetrics.RowMinHeight)
            .semantics { contentDescription = label },
    )
}

/** Inline "Copied" note shown for 1.2 s after a long-press copy (RN `useThreadFeedRowActions.ts:14-29`). */
@Composable
internal fun ThreadCopiedNote() {
    Text(
        text = "Copied",
        style = TextStyle(fontSize = 10.sp, fontWeight = FontWeight.Medium),
        color = GoatTheme.colors.statusOnline,
        modifier = Modifier.padding(end = 4.dp),
    )
}

/** Monospaced details under an opened row, indented past the glyph slot, capped and scrollable by the parent. */
@Composable
internal fun ThreadWorkRowDetails(callText: String?, detail: String?, answer: String?) {
    val colors = GoatTheme.colors
    Column(
        modifier = Modifier
            .fillMaxWidth()
            .padding(start = ThreadWorkLogMetrics.DetailIndent, end = 4.dp, bottom = 6.dp),
        verticalArrangement = Arrangement.spacedBy(4.dp),
    ) {
        if (!answer.isNullOrBlank()) {
            Text(answer, style = ThreadWorkLogMetrics.LabelStyle, color = colors.foreground)
        }
        listOfNotNull(callText, detail).filter { it.isNotBlank() }.forEach { block ->
            Text(
                text = block,
                style = ThreadWorkLogMetrics.DetailStyle,
                color = colors.foregroundMuted,
                modifier = Modifier
                    .fillMaxWidth()
                    .background(colors.groupedCard.copy(alpha = 0.5f), RoundedCornerShape(8.dp))
                    .padding(horizontal = 8.dp, vertical = 6.dp),
            )
        }
    }
}
