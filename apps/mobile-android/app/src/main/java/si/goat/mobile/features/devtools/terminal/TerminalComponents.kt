package si.goat.mobile.features.devtools.terminal

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.ScrollState
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.sizeIn
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.KeyboardArrowLeft
import androidx.compose.material.icons.outlined.Terminal
import androidx.compose.material.icons.outlined.Visibility
import androidx.compose.material.icons.rounded.Add
import androidx.compose.material.icons.rounded.Keyboard
import androidx.compose.material.icons.rounded.KeyboardArrowDown
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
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
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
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
import si.goat.mobile.features.devtools.TerminalSessionItem
import si.goat.mobile.features.devtools.TerminalStatus
import si.goat.mobile.designsystem.components.GoatHeaderCircleButton
import si.goat.mobile.designsystem.components.GoatMenu
import si.goat.mobile.designsystem.components.GoatMenuItem
import si.goat.mobile.designsystem.components.goatFloatingSurface
import si.goat.mobile.designsystem.theme.GoatColorTokens
import si.goat.mobile.designsystem.theme.GoatLayout
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.designsystem.theme.GoatType
import si.goat.mobile.designsystem.theme.icon

private const val TRAILING_EDGE_SCROLL_OFFSET = Int.MAX_VALUE / 2

/**
 * Scoped terminal palette tokens for Dark and Light theme-matched terminal canvases
 * (mirrors RN `terminalTheme.ts` and `ThreadTerminal--default-keyboard-up.png`).
 */
object TerminalPalette {
    val Divider: Color = Color(0xFF2F2F2F)
    val JumpPillSurface: Color = Color(0xFF262830)
    val JumpPillContent: Color = Color(0xFFECECEC)

    // WCAG AA (>= 4.5:1) ANSI 16 foreground hues against dark canvases.
    val AnsiBlack: Color = Color(0xFF7A8291)
    val AnsiRed: Color = Color(0xFFF87171)
    val AnsiGreen: Color = Color(0xFF34D399)
    val AnsiYellow: Color = Color(0xFFFBBF24)
    val AnsiBlue: Color = Color(0xFF60A5FA)
    val AnsiMagenta: Color = Color(0xFFA78BFA)
    val AnsiCyan: Color = Color(0xFF38BDF8)
    val AnsiWhite: Color = Color(0xFFECECEC)
    val AnsiBrightWhite: Color = Color(0xFFFFFFFF)

    // WCAG AA (>= 4.5:1) ANSI hues against light porcelain canvases.
    val LightAnsiBlack: Color = Color(0xFF363E49)
    val LightAnsiRed: Color = Color(0xFFB91C1C)
    val LightAnsiGreen: Color = Color(0xFF047857)
    val LightAnsiYellow: Color = Color(0xFF9A4708)
    val LightAnsiBlue: Color = Color(0xFF115EA6)
    val LightAnsiMagenta: Color = Color(0xFF7C3AED)
    val LightAnsiCyan: Color = Color(0xFF0E7490)
    val LightAnsiWhite: Color = Color(0xFF555E6B)
    val LightAnsiBrightWhite: Color = Color(0xFF15171B)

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

/**
 * RN `TerminalHeader` (`ThreadTerminal--default-keyboard-up.png`) 1:1 header chrome:
 * floating circular `<` back button, left-aligned `"Terminal"` + cwd/project basename subtitle,
 * and a single trailing floating pill with `[>_]` (terminal options/sessions menu) and `[eye]`
 * (browse mode toggle).
 */
@Composable
fun TerminalScreenHeader(
    subtitle: String?,
    browseMode: Boolean,
    hasActiveSession: Boolean,
    optionsMenuItems: List<GoatMenuItem>,
    onBack: () -> Unit,
    onToggleBrowseMode: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    var optionsMenuExpanded by remember { mutableStateOf(false) }

    Row(
        modifier = modifier
            .fillMaxWidth()
            .heightIn(min = GoatLayout.HeaderHeight)
            .padding(horizontal = 11.dp, vertical = 4.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        GoatHeaderCircleButton(
            icon = Icons.AutoMirrored.Rounded.KeyboardArrowLeft,
            contentDescription = "Back",
            onClick = onBack,
        )

        Column(
            modifier = Modifier.weight(1f),
            verticalArrangement = Arrangement.spacedBy(1.dp),
        ) {
            Text(
                text = "Terminal",
                style = GoatType.HeaderTitle,
                color = colors.foreground,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.semantics { heading() },
            )
            if (!subtitle.isNullOrBlank()) {
                Text(
                    text = subtitle,
                    style = GoatType.Caption,
                    color = colors.foregroundMuted,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }
        }

        Box(
            modifier = Modifier
                .padding(end = 5.dp)
                .goatFloatingSurface(colors = colors, shape = CircleShape),
        ) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Box {
                    Box(
                        modifier = Modifier
                            .sizeIn(minWidth = GoatLayout.MinTouchTarget, minHeight = GoatLayout.MinTouchTarget)
                            .clip(CircleShape)
                            .clickable(role = Role.Button) { optionsMenuExpanded = true }
                            .semantics {
                                contentDescription = "Terminal options"
                                stateDescription = "Menu"
                            },
                        contentAlignment = Alignment.Center,
                    ) {
                        Icon(
                            imageVector = Icons.Outlined.Terminal,
                            contentDescription = null,
                            tint = colors.icon,
                            modifier = Modifier.size(GoatLayout.HeaderIconSize),
                        )
                    }
                    GoatMenu(
                        expanded = optionsMenuExpanded,
                        onDismissRequest = { optionsMenuExpanded = false },
                        items = optionsMenuItems,
                        title = "Terminal options",
                    )
                }

                Box(
                    modifier = Modifier
                        .sizeIn(minWidth = GoatLayout.MinTouchTarget, minHeight = GoatLayout.MinTouchTarget)
                        .clip(CircleShape)
                        .then(if (browseMode) Modifier.background(colors.primary, CircleShape) else Modifier)
                        .alpha(if (hasActiveSession) 1f else 0.45f)
                        .clickable(
                            enabled = hasActiveSession,
                            role = Role.Button,
                            onClick = onToggleBrowseMode,
                        )
                        .semantics {
                            contentDescription = if (browseMode) "Resume typing" else "Browse mode"
                            selected = browseMode
                        },
                    contentAlignment = Alignment.Center,
                ) {
                    Icon(
                        imageVector = if (browseMode) Icons.Rounded.Keyboard else Icons.Outlined.Visibility,
                        contentDescription = null,
                        tint = if (browseMode) colors.onPrimary else colors.icon,
                        modifier = Modifier.size(GoatLayout.HeaderIconSize),
                    )
                }
            }
        }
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

/**
 * Full-bleed edge-to-edge terminal canvas matching the active Light/Dark theme
 * (`ThreadTerminal--default-keyboard-up.png`) with ANSI rendering and an inline block cursor.
 */
@Composable
fun TerminalViewportCard(
    session: TerminalSessionItem,
    activeSessionIds: Set<String>,
    softWrapEnabled: Boolean,
    pendingScrollToBottom: Boolean,
    onScrollToBottomConsumed: () -> Unit,
    modifier: Modifier = Modifier,
    commandPreview: String = "",
    showCursor: Boolean = true,
    onRequestFocus: (() -> Unit)? = null,
    onViewportResized: ((cols: Int, rows: Int) -> Unit)? = null,
) {
    val colors = GoatTheme.colors
    val density = LocalDensity.current
    val isDarkCanvas = colors.isDark
    val canvasBackground = if (isDarkCanvas) colors.terminalCanvas else colors.screen
    val defaultForeground = if (isDarkCanvas) colors.terminalForeground else colors.foreground
    val mutedForeground = if (isDarkCanvas) colors.terminalMuted else colors.foregroundMuted
    val jumpSurface = if (isDarkCanvas) TerminalPalette.JumpPillSurface else colors.card
    val jumpContent = if (isDarkCanvas) TerminalPalette.JumpPillContent else colors.foreground
    val jumpBorder = if (isDarkCanvas) TerminalPalette.Divider else colors.border
    val promptBasename = session.cwd.trimEnd('/').substringAfterLast('/').ifBlank { "shell" }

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
            listState.scrollToItem(session.outputLines.size, scrollOffset = TRAILING_EDGE_SCROLL_OFFSET)
        }
    }

    // One-shot jump to the true trailing edge when the user submits input; consumed immediately.
    LaunchedEffect(session.sessionId, pendingScrollToBottom, session.outputLines.lastOrNull()?.id) {
        if (pendingScrollToBottom) {
            listState.scrollToItem(session.outputLines.size, scrollOffset = TRAILING_EDGE_SCROLL_OFFSET)
            onScrollToBottomConsumed()
        }
    }

    Box(
        modifier = modifier
            .fillMaxWidth()
            .background(canvasBackground)
            .onSizeChanged { size ->
                if (onViewportResized != null && size.width > 0 && size.height > 0) {
                    val horizontalPaddingPx = with(density) { 24.dp.toPx() }
                    val verticalPaddingPx = with(density) { 20.dp.toPx() }
                    val charWidthPx = with(density) { (GoatTokens.MonoStyle.fontSize.toPx() * 0.6f).coerceAtLeast(1f) }
                    val lineHeightPx = with(density) {
                        val lh = if (GoatTokens.MonoStyle.lineHeight.isSp) {
                            GoatTokens.MonoStyle.lineHeight.toPx()
                        } else {
                            GoatTokens.MonoStyle.fontSize.toPx() * 1.4f
                        }
                        (lh + 3.dp.toPx()).coerceAtLeast(1f)
                    }
                    val cols = ((size.width - horizontalPaddingPx) / charWidthPx).toInt().coerceIn(20, 500)
                    val rows = ((size.height - verticalPaddingPx) / lineHeightPx).toInt().coerceIn(5, 200)
                    onViewportResized(cols, rows)
                }
            }
            .then(
                if (onRequestFocus != null) {
                    Modifier.clickable(
                        interactionSource = remember { MutableInteractionSource() },
                        indication = null,
                        onClick = onRequestFocus,
                    )
                } else {
                    Modifier
                },
            ),
    ) {
        val listModifier = if (softWrapEnabled) {
            Modifier.fillMaxSize()
        } else {
            Modifier.fillMaxSize().horizontalScroll(horizontalScrollState)
        }
        LazyColumn(
            state = listState,
            contentPadding = PaddingValues(horizontal = 12.dp, vertical = 10.dp),
            verticalArrangement = Arrangement.spacedBy(3.dp),
            modifier = listModifier,
        ) {
            items(session.outputLines, key = { it.id }) { line ->
                val annotated = remember(
                    line.id,
                    line.text,
                    isDarkCanvas,
                    defaultForeground,
                    mutedForeground,
                ) {
                    buildTerminalAnnotatedLine(
                        raw = line.text,
                        isDarkCanvas = isDarkCanvas,
                        defaultForeground = defaultForeground,
                        mutedForeground = mutedForeground,
                    )
                }
                Text(
                    text = annotated,
                    style = GoatTokens.MonoStyle,
                    softWrap = softWrapEnabled,
                )
            }

            item(key = "terminal-live-prompt") {
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(2.dp),
                    modifier = Modifier.padding(top = 2.dp),
                ) {
                    Text(
                        text = "$promptBasename % $commandPreview",
                        style = GoatTokens.MonoStyle,
                        color = defaultForeground,
                        softWrap = softWrapEnabled,
                    )
                    if (showCursor && session.status.isInteractive) {
                        Box(
                            modifier = Modifier
                                .width(8.dp)
                                .height(16.dp)
                                .background(colors.focus),
                        )
                    }
                }
            }
        }

        if (!isPinnedToBottom) {
            Surface(
                onClick = {
                    coroutineScope.launch {
                        listState.scrollToItem(
                            index = session.outputLines.size,
                            scrollOffset = TRAILING_EDGE_SCROLL_OFFSET,
                        )
                    }
                },
                shape = CircleShape,
                color = jumpSurface,
                border = BorderStroke(GoatTokens.BorderWidth, jumpBorder),
                modifier = Modifier
                    .align(Alignment.BottomEnd)
                    .padding(12.dp)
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
                        tint = jumpContent,
                        modifier = Modifier.size(18.dp),
                    )
                    Text(
                        text = "Bottom",
                        style = MaterialTheme.typography.labelMedium,
                        color = jumpContent,
                    )
                }
            }
        }
    }
}

private fun buildTerminalAnnotatedLine(
    raw: String,
    isDarkCanvas: Boolean,
    defaultForeground: Color,
    mutedForeground: Color,
): AnnotatedString {
    val spans = TerminalAnsiParser.parse(raw)
    return buildAnnotatedString {
        for (span in spans) {
            val baseColor = when {
                span.foregroundRgb != null -> TerminalPalette.colorFromRgb(span.foregroundRgb)
                span.isDim && span.color == TerminalAnsiColor.STANDARD -> mutedForeground
                isDarkCanvas -> when (span.color) {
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
                else -> when (span.color) {
                    TerminalAnsiColor.STANDARD -> defaultForeground
                    TerminalAnsiColor.MUTED -> mutedForeground
                    TerminalAnsiColor.BLACK -> TerminalPalette.LightAnsiBlack
                    TerminalAnsiColor.RED -> TerminalPalette.LightAnsiRed
                    TerminalAnsiColor.GREEN -> TerminalPalette.LightAnsiGreen
                    TerminalAnsiColor.YELLOW -> TerminalPalette.LightAnsiYellow
                    TerminalAnsiColor.BLUE -> TerminalPalette.LightAnsiBlue
                    TerminalAnsiColor.MAGENTA -> TerminalPalette.LightAnsiMagenta
                    TerminalAnsiColor.CYAN -> TerminalPalette.LightAnsiCyan
                    TerminalAnsiColor.WHITE -> TerminalPalette.LightAnsiWhite
                    TerminalAnsiColor.BRIGHT_WHITE -> TerminalPalette.LightAnsiBrightWhite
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

/**
 * RN `TerminalOverlayControls` browse mode footer bar (`Browse mode` / `Scroll and inspect without typing`).
 */
@Composable
fun TerminalBrowseModeBar(
    onExitBrowseMode: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    Column(modifier = modifier.fillMaxWidth()) {
        HorizontalDivider(thickness = GoatLayout.HairlineWidth, color = colors.border)
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .background(colors.screen)
                .padding(horizontal = 14.dp, vertical = 10.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            Icon(
                imageVector = Icons.Outlined.Visibility,
                contentDescription = null,
                tint = colors.foregroundMuted,
                modifier = Modifier.size(18.dp),
            )
            Column(modifier = Modifier.weight(1f)) {
                Text(
                    text = "Browse mode",
                    style = MaterialTheme.typography.labelLarge.copy(fontWeight = FontWeight.SemiBold),
                    color = colors.foreground,
                    maxLines = 1,
                )
                Text(
                    text = "Scroll and inspect without typing",
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.foregroundMuted,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }
            Button(
                onClick = onExitBrowseMode,
                shape = CircleShape,
                colors = ButtonDefaults.buttonColors(
                    containerColor = colors.primary,
                    contentColor = colors.onPrimary,
                ),
                modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
            ) {
                Text("Type", style = MaterialTheme.typography.labelLarge)
            }
        }
    }
}

/**
 * RN keyboard accessory toolbar (`ThreadTerminal--default-keyboard-up.png`):
 * tactile circular arrow buttons (`↑`, `↓`, `←`, `→`), pill `esc`, pill `CTRL`, additional quick
 * keys (`tab`, `Ctrl+C`), and a pinned trailing circular keyboard-dismiss button.
 */
@Composable
fun TerminalQuickKeysRow(
    enabled: Boolean,
    ctrlModifierActive: Boolean,
    onToggleCtrlModifier: () -> Unit,
    onSendKey: (TerminalQuickKey) -> Unit,
    modifier: Modifier = Modifier,
    onDismissKeyboard: (() -> Unit)? = null,
) {
    val colors = GoatTheme.colors
    val arrowKeys = listOf(
        TerminalQuickKey.ARROW_UP,
        TerminalQuickKey.ARROW_DOWN,
        TerminalQuickKey.ARROW_LEFT,
        TerminalQuickKey.ARROW_RIGHT,
    )
    val extraKeys = listOf(
        TerminalQuickKey.TAB,
        TerminalQuickKey.CTRL_C,
    )

    Column(modifier = modifier.fillMaxWidth()) {
        HorizontalDivider(thickness = GoatLayout.HairlineWidth, color = colors.border)
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .background(colors.screen)
                .padding(horizontal = 8.dp, vertical = 6.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            Row(
                modifier = Modifier
                    .weight(1f)
                    .horizontalScroll(rememberScrollState()),
                horizontalArrangement = Arrangement.spacedBy(6.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                for (key in arrowKeys) {
                    TerminalAccessoryKeyButton(
                        label = key.label,
                        contentDescription = key.contentDescription,
                        enabled = enabled,
                        active = false,
                        isCircle = true,
                        onClick = { onSendKey(key) },
                    )
                }

                TerminalAccessoryKeyButton(
                    label = "esc",
                    contentDescription = TerminalQuickKey.ESCAPE.contentDescription,
                    enabled = enabled,
                    active = false,
                    isCircle = false,
                    onClick = { onSendKey(TerminalQuickKey.ESCAPE) },
                )

                TerminalAccessoryKeyButton(
                    label = "CTRL",
                    contentDescription = "Control modifier",
                    stateText = if (ctrlModifierActive) "Active" else "Inactive",
                    enabled = enabled,
                    active = ctrlModifierActive,
                    isCircle = false,
                    onClick = onToggleCtrlModifier,
                )

                for (key in extraKeys) {
                    TerminalAccessoryKeyButton(
                        label = if (key == TerminalQuickKey.TAB) "tab" else key.label,
                        contentDescription = key.contentDescription,
                        enabled = enabled,
                        active = false,
                        isCircle = false,
                        onClick = { onSendKey(key) },
                    )
                }
            }

            if (onDismissKeyboard != null) {
                Box(
                    modifier = Modifier
                        .size(GoatTokens.MinTouchTarget)
                        .clip(CircleShape)
                        .clickable(role = Role.Button, onClick = onDismissKeyboard)
                        .semantics { contentDescription = "Dismiss keyboard" },
                    contentAlignment = Alignment.Center,
                ) {
                    Surface(
                        shape = CircleShape,
                        color = colors.card,
                        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                        modifier = Modifier.size(42.dp),
                    ) {
                        Box(contentAlignment = Alignment.Center) {
                            Icon(
                                imageVector = Icons.Rounded.Keyboard,
                                contentDescription = null,
                                tint = colors.icon,
                                modifier = Modifier.size(18.dp),
                            )
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun TerminalAccessoryKeyButton(
    label: String,
    contentDescription: String,
    enabled: Boolean,
    active: Boolean,
    isCircle: Boolean,
    onClick: () -> Unit,
    stateText: String? = null,
) {
    val colors = GoatTheme.colors
    val container = if (active) colors.primary else colors.card
    val ink = when {
        !enabled -> colors.foregroundTertiary
        active -> colors.onPrimary
        else -> colors.foreground
    }
    Box(
        modifier = Modifier
            .heightIn(min = GoatTokens.MinTouchTarget)
            .widthIn(min = if (isCircle) GoatTokens.MinTouchTarget else 56.dp)
            .clip(CircleShape)
            .clickable(enabled = enabled, role = Role.Button, onClick = onClick)
            .semantics {
                this.contentDescription = contentDescription
                if (stateText != null) this.stateDescription = stateText
            },
        contentAlignment = Alignment.Center,
    ) {
        Surface(
            shape = CircleShape,
            color = container,
            border = if (active) null else BorderStroke(GoatTokens.BorderWidth, colors.border),
            modifier = if (isCircle) {
                Modifier.size(42.dp)
            } else {
                Modifier.heightIn(min = 42.dp).widthIn(min = 56.dp)
            },
        ) {
            Box(
                modifier = if (isCircle) Modifier else Modifier.padding(horizontal = 14.dp),
                contentAlignment = Alignment.Center,
            ) {
                Text(
                    text = label,
                    style = MaterialTheme.typography.labelLarge.copy(fontWeight = FontWeight.Medium),
                    color = ink,
                    maxLines = 1,
                )
            }
        }
    }
}
