package si.goat.mobile.features.terminal

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.ScrollState
import androidx.compose.foundation.background
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Add
import androidx.compose.material.icons.rounded.KeyboardArrowDown
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.launch
import si.goat.mobile.core.TerminalSessionItem
import si.goat.mobile.core.TerminalStatus
import si.goat.mobile.ui.theme.GoatColorTokens
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

private const val TRAILING_EDGE_SCROLL_OFFSET = Int.MAX_VALUE / 2

/**
 * Scoped terminal palette tokens for the always-dark terminal canvas.
 *
 * Keeps dark-surface dividers (`#2F2F2F`) and WCAG AA ANSI colors tokenized inside the terminal
 * surface so Light mode chrome never bleeds bright borders onto the dark PTY viewport.
 */
object TerminalPalette {
    val Divider: Color = Color(0xFF2F2F2F)
    val JumpPillSurface: Color = Color(0xFF262830)
    val JumpPillContent: Color = Color(0xFFECECEC)

    // WCAG AA (>= 4.5:1) ANSI 16 foreground hues against #16171A and #101013 canvases.
    val AnsiBlack: Color = Color(0xFF7A8291)
    val AnsiRed: Color = Color(0xFFF87171)
    val AnsiGreen: Color = Color(0xFF34D399)
    val AnsiYellow: Color = Color(0xFFFBBF24)
    val AnsiBlue: Color = Color(0xFF60A5FA)
    val AnsiMagenta: Color = Color(0xFFA78BFA)
    val AnsiCyan: Color = Color(0xFF38BDF8)
    val AnsiWhite: Color = Color(0xFFECECEC)
    val AnsiBrightWhite: Color = Color(0xFFFFFFFF)

    fun colorFromRgb(rgb: Int): Color = Color(0xFF000000L or (rgb.toLong() and 0xFFFFFFL))
}

/**
 * Resolves the session tab status indicator color per PHIL-02 (Default Is Silent) and WCAG >= 3:1
 * non-text contrast:
 * - Healthy `RUNNING` / `STARTING` tabs render no dot (`null`).
 * - Abnormal states pick a contrast-safe token against the tab's actual background (which flips
 *   between light and dark when `selected` uses `colors.primary`).
 */
fun terminalSessionStatusDotColor(
    status: TerminalStatus,
    selected: Boolean,
    colors: GoatColorTokens,
): Color? {
    if (status == TerminalStatus.RUNNING || status == TerminalStatus.STARTING) return null
    val tabIsLightSurface = if (selected) colors.isDark else !colors.isDark
    val contrastPalette = if (tabIsLightSurface) GoatTokens.LightColors else GoatTokens.DarkColors
    return when (status) {
        TerminalStatus.RECONNECTING -> contrastPalette.warning
        TerminalStatus.ERROR, TerminalStatus.CLOSED -> contrastPalette.danger
        TerminalStatus.EXITED -> if (tabIsLightSurface) {
            contrastPalette.foregroundTertiary
        } else {
            contrastPalette.foregroundMuted
        }
        TerminalStatus.RUNNING, TerminalStatus.STARTING -> null
    }
}

@Composable
fun TerminalSessionTabsBar(
    sessions: List<TerminalSessionItem>,
    activeSessionId: String?,
    onSelect: (String) -> Unit,
    onCreate: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    Row(
        modifier = modifier
            .fillMaxWidth()
            .horizontalScroll(rememberScrollState())
            .padding(horizontal = 16.dp, vertical = 6.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        for (session in sessions) {
            val selected = session.sessionId == activeSessionId
            val dotColor = terminalSessionStatusDotColor(session.status, selected, colors)
            val tabDescription = if (dotColor != null) {
                "${session.metadata.title}, ${session.status.label}"
            } else {
                session.metadata.title
            }
            Surface(
                onClick = { onSelect(session.sessionId) },
                shape = RoundedCornerShape(12.dp),
                color = if (selected) colors.primary else colors.groupedCard,
                modifier = Modifier
                    .widthIn(min = GoatTokens.MinTouchTarget)
                    .heightIn(min = GoatTokens.MinTouchTarget)
                    .semantics {
                        this.role = Role.Tab
                        this.selected = selected
                        this.contentDescription = tabDescription
                    },
            ) {
                Row(
                    modifier = Modifier.padding(horizontal = 14.dp, vertical = 10.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    if (dotColor != null) {
                        Box(
                            modifier = Modifier
                                .size(7.dp)
                                .clip(CircleShape)
                                .background(dotColor),
                        )
                    }
                    Text(
                        text = session.metadata.title,
                        style = MaterialTheme.typography.labelLarge,
                        color = if (selected) colors.onPrimary else colors.foreground,
                        maxLines = 1,
                    )
                }
            }
        }
        IconButton(onClick = onCreate, modifier = Modifier.size(GoatTokens.MinTouchTarget)) {
            Icon(Icons.Rounded.Add, contentDescription = "New terminal session", tint = colors.foreground)
        }
    }
}

@Composable
fun TerminalViewportCard(
    session: TerminalSessionItem,
    activeSessionIds: Set<String>,
    softWrapEnabled: Boolean,
    pendingScrollToBottom: Boolean,
    onScrollToBottomConsumed: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val coroutineScope = rememberCoroutineScope()

    // Retain per-session LazyListState & ScrollState across tab switches; prune only closed sessions.
    val listStatesBySession = remember { mutableMapOf<String, LazyListState>() }
    val horizStatesBySession = remember { mutableMapOf<String, ScrollState>() }
    LaunchedEffect(activeSessionIds) {
        listStatesBySession.keys.retainAll(activeSessionIds)
        horizStatesBySession.keys.retainAll(activeSessionIds)
    }

    val listState = listStatesBySession.getOrPut(session.sessionId) { LazyListState() }
    val horizontalScrollState = horizStatesBySession.getOrPut(session.sessionId) { ScrollState(0) }

    val isPinnedToBottom by remember(listState) {
        derivedStateOf {
            val layoutInfo = listState.layoutInfo
            val total = layoutInfo.totalItemsCount
            if (total == 0) {
                true
            } else {
                val lastItem = layoutInfo.visibleItemsInfo.lastOrNull() ?: return@derivedStateOf false
                lastItem.index == total - 1 &&
                    (lastItem.offset + lastItem.size) <= (layoutInfo.viewportEndOffset + 4)
            }
        }
    }

    // Auto-scroll to the true trailing edge ONLY when the user is already pinned at the tail.
    LaunchedEffect(session.sessionId, session.outputLines.lastOrNull()?.id) {
        if (session.outputLines.isNotEmpty() && isPinnedToBottom) {
            listState.scrollToItem(session.outputLines.lastIndex, scrollOffset = TRAILING_EDGE_SCROLL_OFFSET)
        }
    }

    // One-shot jump to the true trailing edge when the user submits input; consumed immediately.
    LaunchedEffect(session.sessionId, pendingScrollToBottom, session.outputLines.lastOrNull()?.id) {
        if (pendingScrollToBottom) {
            if (session.outputLines.isNotEmpty()) {
                listState.scrollToItem(session.outputLines.lastIndex, scrollOffset = TRAILING_EDGE_SCROLL_OFFSET)
            }
            onScrollToBottomConsumed()
        }
    }

    Surface(
        shape = RoundedCornerShape(GoatTokens.CardRadius),
        color = colors.terminalCanvas,
        border = BorderStroke(GoatTokens.BorderWidth, TerminalPalette.Divider),
        modifier = modifier.fillMaxWidth(),
    ) {
        Column {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(horizontal = 12.dp, vertical = 8.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Text(
                    text = session.cwd,
                    style = GoatTokens.MonoStyle,
                    color = colors.terminalMuted,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f),
                )
                Text(
                    text = "${session.dimensions.cols}×${session.dimensions.rows} · ${session.outputLines.size}/${session.metadata.scrollbackLimit}",
                    style = GoatTokens.TabularNumericStyle,
                    color = colors.terminalMuted,
                )
            }
            HorizontalDivider(thickness = GoatTokens.BorderWidth, color = TerminalPalette.Divider)

            if (session.outputLines.isEmpty()) {
                Box(modifier = Modifier.weight(1f).fillMaxWidth().padding(12.dp)) {
                    Text(
                        text = "Scrollback cleared. Enter a command below.",
                        style = GoatTokens.MonoStyle,
                        color = colors.terminalMuted,
                    )
                }
            } else {
                Box(modifier = Modifier.weight(1f).fillMaxWidth()) {
                    val listModifier = if (softWrapEnabled) {
                        Modifier.fillMaxSize()
                    } else {
                        Modifier.fillMaxSize().horizontalScroll(horizontalScrollState)
                    }
                    LazyColumn(
                        state = listState,
                        contentPadding = PaddingValues(12.dp),
                        verticalArrangement = Arrangement.spacedBy(3.dp),
                        modifier = listModifier,
                    ) {
                        items(session.outputLines, key = { it.id }) { line ->
                            val annotated = remember(
                                line.id,
                                line.text,
                                colors.terminalForeground,
                                colors.terminalMuted,
                            ) {
                                buildTerminalAnnotatedLine(
                                    raw = line.text,
                                    defaultForeground = colors.terminalForeground,
                                    mutedForeground = colors.terminalMuted,
                                )
                            }
                            Text(
                                text = annotated,
                                style = GoatTokens.MonoStyle,
                                softWrap = softWrapEnabled,
                            )
                        }
                    }

                    if (!isPinnedToBottom) {
                        Surface(
                            onClick = {
                                coroutineScope.launch {
                                    if (session.outputLines.isNotEmpty()) {
                                        listState.scrollToItem(
                                            index = session.outputLines.lastIndex,
                                            scrollOffset = TRAILING_EDGE_SCROLL_OFFSET,
                                        )
                                    }
                                }
                            },
                            shape = RoundedCornerShape(12.dp),
                            color = TerminalPalette.JumpPillSurface,
                            border = BorderStroke(GoatTokens.BorderWidth, TerminalPalette.Divider),
                            modifier = Modifier
                                .align(Alignment.BottomEnd)
                                .padding(10.dp)
                                .heightIn(min = GoatTokens.MinTouchTarget)
                                .semantics { contentDescription = "Jump to latest terminal output" },
                        ) {
                            Row(
                                modifier = Modifier.padding(horizontal = 12.dp, vertical = 10.dp),
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(4.dp),
                            ) {
                                Icon(
                                    imageVector = Icons.Rounded.KeyboardArrowDown,
                                    contentDescription = null,
                                    tint = TerminalPalette.JumpPillContent,
                                    modifier = Modifier.size(18.dp),
                                )
                                Text(
                                    text = "Bottom",
                                    style = MaterialTheme.typography.labelMedium,
                                    color = TerminalPalette.JumpPillContent,
                                )
                            }
                        }
                    }
                }
            }
        }
    }
}

private fun buildTerminalAnnotatedLine(
    raw: String,
    defaultForeground: Color,
    mutedForeground: Color,
): AnnotatedString {
    val spans = TerminalAnsiParser.parse(raw)
    return buildAnnotatedString {
        for (span in spans) {
            val baseColor = when {
                span.foregroundRgb != null -> TerminalPalette.colorFromRgb(span.foregroundRgb)
                span.isDim && span.color == TerminalAnsiColor.STANDARD -> mutedForeground
                else -> when (span.color) {
                    TerminalAnsiColor.STANDARD -> defaultForeground
                    TerminalAnsiColor.MUTED -> mutedForeground
                    TerminalAnsiColor.BLACK -> TerminalPalette.AnsiBlack
                    TerminalAnsiColor.RED -> TerminalPalette.AnsiRed
                    TerminalAnsiColor.GREEN -> TerminalPalette.AnsiGreen
                    TerminalAnsiColor.YELLOW -> TerminalPalette.AnsiYellow
                    TerminalAnsiColor.BLUE -> TerminalPalette.AnsiBlue
                    TerminalAnsiColor.MAGENTA -> TerminalPalette.AnsiMagenta
                    TerminalAnsiColor.CYAN -> TerminalPalette.AnsiCyan
                    TerminalAnsiColor.WHITE -> TerminalPalette.AnsiWhite
                    TerminalAnsiColor.BRIGHT_WHITE -> TerminalPalette.AnsiBrightWhite
                }
            }
            val bgColor = span.backgroundRgb?.let(TerminalPalette::colorFromRgb) ?: Color.Unspecified
            withStyle(
                SpanStyle(
                    color = baseColor,
                    background = bgColor,
                    fontWeight = if (span.isBold) FontWeight.Bold else FontWeight.Normal,
                ),
            ) {
                append(span.text)
            }
        }
    }
}

@Composable
fun TerminalQuickKeysRow(
    enabled: Boolean,
    ctrlModifierActive: Boolean,
    onToggleCtrlModifier: () -> Unit,
    onSendKey: (TerminalQuickKey) -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    Row(
        modifier = modifier.fillMaxWidth().horizontalScroll(rememberScrollState()),
        horizontalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        Surface(
            onClick = { if (enabled) onToggleCtrlModifier() },
            enabled = enabled,
            shape = RoundedCornerShape(10.dp),
            color = if (ctrlModifierActive) colors.primary else colors.groupedCard,
            modifier = Modifier
                .widthIn(min = GoatTokens.MinTouchTarget)
                .heightIn(min = GoatTokens.MinTouchTarget)
                .semantics {
                    contentDescription = "Control modifier"
                    stateDescription = if (ctrlModifierActive) "Active" else "Inactive"
                },
        ) {
            Box(
                modifier = Modifier.padding(horizontal = 12.dp),
                contentAlignment = Alignment.Center,
            ) {
                Text(
                    text = "Ctrl",
                    style = GoatTokens.MonoStyle,
                    color = when {
                        !enabled -> colors.foregroundTertiary
                        ctrlModifierActive -> colors.onPrimary
                        else -> colors.foreground
                    },
                )
            }
        }

        for (key in TerminalQuickKey.entries) {
            Surface(
                onClick = { if (enabled) onSendKey(key) },
                enabled = enabled,
                shape = RoundedCornerShape(10.dp),
                color = colors.groupedCard,
                modifier = Modifier
                    .widthIn(min = GoatTokens.MinTouchTarget)
                    .heightIn(min = GoatTokens.MinTouchTarget)
                    .semantics { contentDescription = key.contentDescription },
            ) {
                Box(
                    modifier = Modifier.padding(horizontal = 12.dp),
                    contentAlignment = Alignment.Center,
                ) {
                    Text(
                        text = key.label,
                        style = GoatTokens.MonoStyle,
                        color = if (enabled) colors.foreground else colors.foregroundTertiary,
                    )
                }
            }
        }
    }
}
