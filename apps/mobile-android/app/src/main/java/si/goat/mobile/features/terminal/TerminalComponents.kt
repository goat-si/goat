package si.goat.mobile.features.terminal

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Add
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.dp
import si.goat.mobile.core.TerminalSessionItem
import si.goat.mobile.core.TerminalStatus
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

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
            val dotColor = when (session.status) {
                TerminalStatus.RUNNING, TerminalStatus.STARTING -> colors.statusOnline
                TerminalStatus.RECONNECTING -> colors.warning
                TerminalStatus.ERROR, TerminalStatus.CLOSED -> colors.danger
                TerminalStatus.EXITED -> colors.foregroundMuted
            }
            Surface(
                onClick = { onSelect(session.sessionId) },
                shape = RoundedCornerShape(12.dp),
                color = if (selected) colors.primary else colors.groupedCard,
                border = if (selected) null else BorderStroke(GoatTokens.BorderWidth, colors.border),
                modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
            ) {
                Row(
                    modifier = Modifier.padding(horizontal = 12.dp, vertical = 8.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    Box(modifier = Modifier.size(7.dp).clip(CircleShape).background(dotColor))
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
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val listState = rememberLazyListState()
    LaunchedEffect(session.outputLines.lastOrNull()?.id) {
        if (session.outputLines.isNotEmpty()) {
            listState.scrollToItem(session.outputLines.lastIndex)
        }
    }

    Surface(
        shape = RoundedCornerShape(GoatTokens.CardRadius),
        color = colors.terminalCanvas,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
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
            HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.border)

            if (session.outputLines.isEmpty()) {
                Box(modifier = Modifier.weight(1f).fillMaxWidth().padding(12.dp)) {
                    Text(
                        text = "Scrollback cleared. Enter a command below.",
                        style = GoatTokens.MonoStyle,
                        color = colors.terminalMuted,
                    )
                }
            } else {
                LazyColumn(
                    state = listState,
                    contentPadding = PaddingValues(12.dp),
                    verticalArrangement = Arrangement.spacedBy(3.dp),
                    modifier = Modifier.weight(1f).fillMaxWidth(),
                ) {
                    items(session.outputLines, key = { it.id }) { line ->
                        val spans = TerminalAnsiParser.parse(line.text)
                        Text(
                            text = buildAnnotatedString {
                                for (span in spans) {
                                    val spanColor = when (span.color) {
                                        TerminalAnsiColor.STANDARD -> colors.terminalForeground
                                        TerminalAnsiColor.MUTED -> colors.terminalMuted
                                        TerminalAnsiColor.RED -> Color(0xFFF87171)
                                        TerminalAnsiColor.GREEN -> Color(0xFF34D399)
                                        TerminalAnsiColor.YELLOW -> Color(0xFFFBBF24)
                                        TerminalAnsiColor.BLUE -> Color(0xFF60A5FA)
                                        TerminalAnsiColor.MAGENTA -> Color(0xFFA78BFA)
                                        TerminalAnsiColor.CYAN -> Color(0xFF38BDF8)
                                    }
                                    withStyle(
                                        SpanStyle(
                                            color = spanColor,
                                            fontWeight = if (span.isBold) FontWeight.Bold else FontWeight.Normal,
                                        ),
                                    ) {
                                        append(span.text)
                                    }
                                }
                            },
                            style = GoatTokens.MonoStyle,
                        )
                    }
                }
            }
        }
    }
}

@Composable
fun TerminalQuickKeysRow(
    enabled: Boolean,
    onSendKey: (TerminalQuickKey) -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    Row(
        modifier = modifier.fillMaxWidth().horizontalScroll(rememberScrollState()),
        horizontalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        for (key in TerminalQuickKey.entries) {
            Surface(
                onClick = { if (enabled) onSendKey(key) },
                enabled = enabled,
                shape = RoundedCornerShape(10.dp),
                color = colors.groupedCard,
                border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                modifier = Modifier
                    .widthIn(min = GoatTokens.MinTouchTarget)
                    .heightIn(min = GoatTokens.MinTouchTarget),
            ) {
                Box(
                    modifier = Modifier.padding(horizontal = 12.dp),
                    contentAlignment = Alignment.Center,
                ) {
                    Text(
                        text = key.label,
                        style = GoatTokens.MonoStyle,
                        color = if (enabled) colors.foreground else colors.foregroundMuted,
                    )
                }
            }
        }
    }
}
