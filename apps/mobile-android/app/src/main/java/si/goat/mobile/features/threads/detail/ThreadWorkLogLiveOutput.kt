package si.goat.mobile.features.threads.detail

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshotFlow
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.ensureActive
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.components.endCaptureOnRemoval

/** Terminal output as plain text (iOS `ThreadLiveCommandOutput`, `ThreadRunningToolRowView.swift`). */
internal object ThreadLiveCommandOutput {
    const val PREVIEW_LINES = 3

    /** Enough text for the preview lines; the whole kept tail is 64K characters and changes with every chunk. */
    private const val PREVIEW_SOURCE_CHARS = 8 * 1024
    private const val ESC = '\u001b'
    private const val BEL = '\u0007'

    /** Drops escape sequences and keeps what each line shows after its last carriage return (a progress bar redraws itself). */
    fun plainText(raw: String): String {
        if (raw.none { it.isISOControl() && it != '\n' && it != '\t' }) return raw
        val out = StringBuilder(raw.length)
        var lineStart = 0
        var returned = false
        var i = 0
        while (i < raw.length) {
            val c = raw[i]
            when {
                c == ESC -> {
                    val end = escapeEnd(raw, i)
                    // "Erase line" after a carriage return empties the line even when nothing is printed over it.
                    if (returned && raw.getOrNull(i + 1) == '[' && raw.getOrNull(end - 1) == 'K') out.setLength(lineStart)
                    i = end
                    continue
                }
                c == '\r' -> returned = true
                c == '\n' -> {
                    out.append(c)
                    lineStart = out.length
                    returned = false
                }
                c.isISOControl() && c != '\t' -> Unit
                else -> {
                    if (returned) out.setLength(lineStart)
                    returned = false
                    out.append(c)
                }
            }
            i++
        }
        return out.toString()
    }

    /** The newest lines that hold text. */
    fun tail(raw: String, maxLines: Int = PREVIEW_LINES): List<String> {
        val recent = raw.takeLast(PREVIEW_SOURCE_CHARS)
        // A cut can land inside a line or an escape sequence, so start at the next line when there is one.
        val whole = if (recent.length == raw.length) recent else recent.substringAfter('\n', "").ifBlank { recent }
        return plainText(whole).lineSequence().filter { it.isNotBlank() }.toList().takeLast(maxLines)
    }

    /** The index after the escape sequence at [start]; the end of the text when its rest has not arrived yet. */
    private fun escapeEnd(raw: String, start: Int): Int {
        var i = start + 2
        when (raw.getOrNull(start + 1)) {
            null -> return raw.length
            '[' -> {
                while (i < raw.length && raw[i] !in '@'..'~') i++
                return (i + 1).coerceAtMost(raw.length)
            }
            // OSC, DCS, SOS, PM and APC carry text up to BEL or ESC \.
            ']', 'P', 'X', '^', '_' -> {
                while (i < raw.length) {
                    if (raw[i] == BEL) return i + 1
                    if (raw[i] == ESC) return (i + 2).coerceAtMost(raw.length)
                    i++
                }
                return raw.length
            }
            // Two-character sequences, and the longer ones that name a character set (ESC ( B).
            else -> {
                i = start + 1
                while (i < raw.length && raw[i] in ' '..'/') i++
                return (i + 1).coerceAtMost(raw.length)
            }
        }
    }
}

/** The newest lines of a running command under its collapsed row. */
@Composable
internal fun ThreadLiveOutputPreview(output: String) {
    val preview = remember(output) { ThreadLiveCommandOutput.tail(output) }
    if (preview.isEmpty()) return
    val colors = GoatTheme.colors
    Column(
        modifier = Modifier
            .semantics(mergeDescendants = true) {}
            .fillMaxWidth()
            .padding(start = ThreadWorkLogMetrics.DetailIndent, end = 4.dp, bottom = 6.dp)
            .background(colors.groupedCard.copy(alpha = 0.5f), RoundedCornerShape(8.dp))
            .padding(horizontal = 8.dp, vertical = 6.dp),
        verticalArrangement = Arrangement.spacedBy(2.dp),
    ) {
        // One row per line, so a long line cannot push out the newest one.
        preview.forEach { line ->
            Text(line, style = ThreadWorkLogMetrics.DetailStyle, color = colors.foregroundMuted, maxLines = 1, overflow = TextOverflow.Ellipsis)
        }
    }
}

/** A command's output in its own capped scroll area. While the command runs it stays at the newest line until the reader scrolls up. */
@Composable
internal fun ThreadCommandOutputBlock(output: String, running: Boolean, modifier: Modifier = Modifier) {
    val text = remember(output) { ThreadLiveCommandOutput.plainText(output).trimEnd() }
    if (text.isBlank()) return
    val scroll = rememberScrollState(if (running) Int.MAX_VALUE else 0)
    // Saved with the scroll position, so a row that leaves the feed and comes back stays where the reader left it.
    var following by rememberSaveable { mutableStateOf(running) }
    if (running) {
        LaunchedEffect(scroll) {
            var last = scroll.value
            snapshotFlow { Triple(scroll.value, scroll.maxValue, scroll.isScrollInProgress) }.collect { (value, end, moving) ->
                if (moving) {
                    if (value != last) following = value >= end
                } else if (value >= end) {
                    // A quick flick can reach the end between two frames, so resting there counts too.
                    following = true
                } else if (following) {
                    try {
                        scroll.scrollTo(end)
                    } catch (_: CancellationException) {
                        // The reader touched the output first. Only the end of this effect may stop the following.
                        currentCoroutineContext().ensureActive()
                    }
                }
                last = value
            }
        }
    }
    val colors = GoatTheme.colors
    Text(
        text = text,
        style = ThreadWorkLogMetrics.DetailStyle,
        color = colors.foregroundMuted,
        modifier = modifier
            .fillMaxWidth()
            .background(colors.groupedCard.copy(alpha = 0.5f), RoundedCornerShape(8.dp))
            .heightIn(max = ThreadWorkLogMetrics.OutputMaxHeight)
            .endCaptureOnRemoval(scroll)
            .verticalScroll(scroll)
            .padding(horizontal = 8.dp, vertical = 6.dp),
    )
}
