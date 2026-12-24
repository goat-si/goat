package si.goat.mobile.features.threads.detail

import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.res.stringResource
import si.goat.mobile.R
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
import androidx.compose.material.icons.automirrored.rounded.KeyboardArrowRight
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.State
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawWithContent
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.BlendMode
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.CompositingStrategy
import androidx.compose.ui.graphics.graphicsLayer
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
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.compose.currentStateAsState
import androidx.lifecycle.repeatOnLifecycle
import kotlinx.coroutines.delay
import si.goat.mobile.designsystem.l10n.threadCopy
import si.goat.mobile.features.threads.ThreadFeedLineCounts
import si.goat.mobile.designsystem.components.rememberSystemReduceMotionEnabled
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.readerCodeStyle
import si.goat.mobile.designsystem.theme.readerTextStyle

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
    val OutputMaxHeight: Dp = 240.dp
    private val LabelBase = TextStyle(fontSize = 14.sp, lineHeight = 20.sp)
    private val DetailBase = TextStyle(fontFamily = FontFamily.Monospace, fontSize = 12.sp, lineHeight = 17.sp)
    private val NoteBase = TextStyle(fontSize = 12.sp)
    private val ProseNoteBase = TextStyle(fontSize = 12.sp, lineHeight = 17.sp)

    // At the reader's text size (Settings > Appearance); details follow the code size.
    val LabelStyle: TextStyle get() = readerTextStyle(LabelBase)
    val DetailStyle: TextStyle get() = readerCodeStyle(DetailBase)
    val NoteStyle: TextStyle get() = readerTextStyle(NoteBase)
    val ProseNoteStyle: TextStyle get() = readerTextStyle(ProseNoteBase)
}

private val SHIMMER_MASK_COLORS = listOf(
    Color.White,
    Color.White.copy(alpha = 0.35f),
    Color.White,
)

/** Chevron that turns as its row opens (RN `ThreadDisclosureChevron`, `thread-work-log.tsx:214-252`). */
@Composable
internal fun ThreadDisclosureChevron(expanded: Boolean, pointsRight: Boolean, size: Dp, color: Color) {
    val turn = animateFloatAsState(
        targetValue = if (expanded) (if (pointsRight) 90f else 180f) else 0f,
        animationSpec = tween(ThreadWorkLogMetrics.DisclosureMillis),
        label = "chevron",
    )
    Icon(
        imageVector = if (pointsRight) Icons.AutoMirrored.Rounded.KeyboardArrowRight else Icons.Rounded.KeyboardArrowDown,
        contentDescription = null,
        tint = color,
        modifier = Modifier
            .size(size + 4.dp)
            .graphicsLayer { rotationZ = turn.value },
    )
}

/** RN `WorkLogPressable` (`work-log-layout.tsx:39-69`): tap and long-press with a pressed tint. */
@OptIn(ExperimentalFoundationApi::class)
internal fun Modifier.workLogPressable(onTap: (() -> Unit)?, onLongPress: (() -> Unit)?, tapLabel: String? = null): Modifier =
    this
        .clip(RoundedCornerShape(6.dp))
        .combinedClickable(
            enabled = onTap != null || onLongPress != null,
            role = Role.Button,
            onClickLabel = tapLabel,
            onClick = { onTap?.invoke() },
            onLongClick = onLongPress,
        )
        .padding(horizontal = 2.dp)

/** "Worked for 4.2s" fold header (RN `thread-feed/RunFoldButton.tsx:50-95`): label, then a right chevron. */
@Composable
internal fun ThreadRunFoldRow(
    label: String,
    expanded: Boolean,
    lineCounts: ThreadFeedLineCounts?,
    onToggle: () -> Unit,
    onRevert: (() -> Unit)? = null,
) {
    val colors = GoatTheme.colors
    val copy = threadCopy()
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(min = ThreadWorkLogMetrics.TurnFoldHeight)
            .workLogPressable(onTap = onToggle, onLongPress = null)
            .semantics { stateDescription = copy(if (expanded) "Expanded" else "Collapsed") },
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Row(
            modifier = Modifier.weight(1f),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Text(
                text = copy(label),
                style = ThreadWorkLogMetrics.LabelStyle.copy(fontWeight = FontWeight.Medium),
                color = colors.foregroundMuted,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.weight(1f, fill = false),
            )
            ThreadDisclosureChevron(expanded, pointsRight = true, size = 15.dp, color = colors.foregroundMuted)
        }
        if (lineCounts != null) ThreadLineCounts(lineCounts)
        if (onRevert != null) {
            Text(
                text = copy("Revert"),
                style = ThreadWorkLogMetrics.NoteStyle.copy(fontWeight = FontWeight.Medium),
                color = colors.foregroundMuted,
                modifier = Modifier
                    .workLogPressable(onTap = onRevert, onLongPress = null)
                    .padding(horizontal = 6.dp, vertical = 4.dp),
            )
        }
    }
}

internal suspend fun runWorkingTicker(
    lifecycle: Lifecycle,
    intervalMs: Long = 1_000L,
    onTick: () -> Unit,
) {
    lifecycle.repeatOnLifecycle(Lifecycle.State.STARTED) {
        while (true) {
            onTick()
            delay(intervalMs)
        }
    }
}

/** "Working for 12s", ticking once a second while STARTED; pauses on ON_STOP (RN `RunFoldWorking.tsx:6-25`). */
@Composable
internal fun ThreadWorkingRow(
    startedAt: Long?,
    nowProvider: () -> Long = System::currentTimeMillis,
) {
    val colors = GoatTheme.colors
    val lifecycleOwner = LocalLifecycleOwner.current
    var now by remember(startedAt) { mutableLongStateOf(nowProvider()) }
    LaunchedEffect(startedAt, lifecycleOwner) {
        if (startedAt == null) return@LaunchedEffect
        runWorkingTicker(lifecycleOwner.lifecycle) {
            now = nowProvider()
        }
    }
    val text = if (startedAt == null) {
        "Working"
    } else {
        "Working for " + formatThreadWorkDuration((now - startedAt).coerceAtLeast(0).toDouble())
    }
    Text(
        text = threadCopy()(text),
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
    val spoken = threadCopy()("${counts.additions} lines added, ${counts.deletions} removed")
    Row(
        horizontalArrangement = Arrangement.spacedBy(4.dp),
        modifier = Modifier.semantics {
            contentDescription = spoken
        },
    ) {
        val style = ThreadWorkLogMetrics.NoteStyle.copy(fontWeight = FontWeight.Medium)
        Text("+${counts.additions}", style = style, color = colors.diffAddForeground)
        Text("\u2212${counts.deletions}", style = style, color = colors.diffRemoveForeground)
    }
}

/** Optional test observer invoked on each [ThreadWorkLabelLine] composition; always null in production. */
internal var onWorkLabelLineComposeForTests: (() -> Unit)? = null

/** Glyph slot plus a one-line label (RN `WorkLogIconSlot` + `WorkLogLabel`); live labels shimmer in draw phase. */
@Composable
internal fun ThreadWorkLabelLine(
    glyph: ThreadWorkGlyph,
    glyphColor: Color,
    label: String,
    labelColor: Color,
    live: Boolean,
    modifier: Modifier = Modifier,
    icon: (@Composable () -> Unit)? = null,
) {
    onWorkLabelLineComposeForTests?.invoke()
    val reduceMotion = rememberSystemReduceMotionEnabled()
    val lifecycleState by LocalLifecycleOwner.current.lifecycle.currentStateAsState()
    val animateShimmer = live && !reduceMotion && lifecycleState.isAtLeast(Lifecycle.State.STARTED)
    val shimmerModifier = if (animateShimmer) {
        val shiftState = rememberShimmerShiftState()
        Modifier.shimmerDrawPhase(shiftState)
    } else {
        Modifier
    }
    Row(
        modifier = modifier,
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(ThreadWorkLogMetrics.IconGap),
    ) {
        Box(Modifier.size(ThreadWorkLogMetrics.IconSlot), contentAlignment = Alignment.Center) {
            if (icon != null) icon() else ThreadWorkGlyphView(glyph, glyphColor)
        }
        Text(
            text = label,
            style = ThreadWorkLogMetrics.LabelStyle,
            color = labelColor,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
            modifier = shimmerModifier,
        )
    }
}

/** RN `ShimmeringWorkContent`: animates a draw-phase alpha band without recomposing or relayouting Text. */
@Composable
private fun rememberShimmerShiftState(): State<Float> {
    val transition = rememberInfiniteTransition(label = "shimmer")
    return transition.animateFloat(
        initialValue = -300f,
        targetValue = 900f,
        animationSpec = infiniteRepeatable(tween(1_600, easing = LinearEasing)),
        label = "shimmer-shift",
    )
}

private fun Modifier.shimmerDrawPhase(shiftState: State<Float>): Modifier =
    this
        .graphicsLayer(compositingStrategy = CompositingStrategy.Offscreen)
        .drawWithContent {
            drawContent()
            val shift = shiftState.value
            val brush = Brush.linearGradient(
                colors = SHIMMER_MASK_COLORS,
                start = Offset(shift, 0f),
                end = Offset(shift + 300f, 0f),
            )
            drawRect(brush = brush, blendMode = BlendMode.DstIn)
        }

/** "Thinking" / "Waiting on N subagents" placeholder row (RN `ThreadThinkingRow`, `thread-work-log.tsx:1699-1721`). */
@Composable
internal fun ThreadThinkingRow(label: String) {
    val colors = GoatTheme.colors
    val shown = threadCopy()(label)
    ThreadWorkLabelLine(
        glyph = ThreadWorkGlyph.THOUGHT,
        glyphColor = colors.foregroundTertiary,
        label = shown,
        labelColor = colors.foregroundMuted,
        live = true,
        modifier = Modifier
            .heightIn(min = ThreadWorkLogMetrics.RowMinHeight)
            .semantics { contentDescription = shown },
    )
}

/** Inline "Copied" note shown for 1.2 s after a long-press copy (RN `useThreadFeedRowActions.ts:14-29`). */
@Composable
internal fun ThreadCopiedNote() {
    Text(
        text = threadCopy()("Copied"),
        style = ThreadWorkLogMetrics.NoteStyle.copy(fontWeight = FontWeight.Medium),
        color = GoatTheme.colors.statusOnline,
        modifier = Modifier.padding(end = 4.dp),
    )
}

/**
 * Monospaced details under an opened row, indented past the glyph slot. [commandOutput] is terminal text: it is cleaned of
 * escape sequences and scrolls in its own capped area, following new lines while the command is [running].
 */
@Composable
internal fun ThreadWorkRowDetails(callText: String?, detail: String?, answer: String?, commandOutput: String? = null, running: Boolean = false, exitCode: Int? = null, isProse: Boolean = false) {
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
        val clipboard = LocalClipboardManager.current
        if (isProse && !detail.isNullOrBlank()) {
            MarkdownMessageBody(
                detail, onCopyCode = { clipboard.setText(AnnotatedString(it)) }, onOpenThreadLink = rememberThreadLinkOpener(), inCardContainer = true, mutedProse = true,
            )
        }
        listOfNotNull(callText, detail.takeUnless { isProse }).filter { it.isNotBlank() }.forEach { block ->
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
        if (commandOutput != null) ThreadCommandOutputBlock(commandOutput, running)
        if (exitCode != null) {
            Text(stringResource(R.string.b25_exit_code, exitCode), style = ThreadWorkLogMetrics.NoteStyle, color = if (exitCode == 0) colors.foregroundMuted else colors.danger)
        }
    }
}
