package si.goat.mobile.features.devtools.terminal

import android.content.Context
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.toArgb
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.viewinterop.AndroidView
import si.goat.mobile.core.models.GoatCoreLog
import si.goat.mobile.designsystem.theme.GoatColorTokens
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.features.devtools.TerminalDimensions
import si.goat.mobile.terminal.GoatTerminalCoreView
import si.goat.mobile.terminal.TerminalNativeBridges

/** Lets the screen read the drawn terminal, for copying and attaching what a full-screen program shows. */
internal class TerminalSurfaceController {
    internal var view: GoatTerminalCoreView? = null

    fun screenLines(): List<String> = view?.screenText().orEmpty().lines().dropLastWhile(String::isBlank)
}

/**
 * The terminal grid of libghostty-vt (native/android/libs/goat-terminal-core): cursor addressing, the alternate screen,
 * colors, scrollback and selection. Keys come from the screen's own input field, so this view never takes the keyboard.
 */
@Composable
internal fun TerminalSurface(
    output: TerminalRawOutput,
    grid: TerminalDimensions,
    fontSizePt: Double,
    readOnly: Boolean,
    composingText: String,
    scrollToBottom: Boolean,
    onScrolledToBottom: () -> Unit,
    /** Answers to questions the program asks its terminal, such as the cursor's position. */
    onReply: (String) -> Unit,
    onGridMeasured: (cols: Int, rows: Int) -> Unit,
    onOpenLink: (TerminalOpenableLink) -> Unit,
    /** Text a program copies (OSC 52). */
    onCopy: (String) -> Unit,
    onRequestKeyboard: (() -> Unit)?,
    controller: TerminalSurfaceController,
    modifier: Modifier = Modifier,
) {
    val context = LocalContext.current
    val colors = GoatTheme.colors
    val reply by rememberUpdatedState(onReply)
    val gridMeasured by rememberUpdatedState(onGridMeasured)
    val openLink by rememberUpdatedState(onOpenLink)
    val copy by rememberUpdatedState(onCopy)
    val requestKeyboard by rememberUpdatedState(onRequestKeyboard)

    val view = remember(output, context) {
        createTerminalView(context).apply {
            onInput = { payload -> (payload["data"] as? String)?.let { reply(it) } }
            onResize = { size -> gridMeasured(size["cols"] as Int, size["rows"] as Int) }
            onTap = { tap -> tap.openableLink()?.let(openLink) ?: requestKeyboard?.invoke() }
            onClipboardWrite = { text -> copy(text) }
        }
    }
    DisposableEffect(view) {
        controller.view = view
        onDispose {
            if (controller.view === view) controller.view = null
            view.cleanup()
        }
    }
    LaunchedEffect(view) {
        var position: TerminalRawOutput.Position? = null
        output.revision.collect {
            val delta = output.readFrom(position)
            position = delta.next
            if (delta.startsOver) {
                view.writeOutput(delta.data, reset = true)
            } else {
                val live = delta.data.substring(delta.replayedLength)
                if (delta.replayedLength > 0) view.writeOutput(delta.data.take(delta.replayedLength), reset = false, replay = true)
                if (live.isNotEmpty()) view.writeOutput(live, reset = false)
            }
        }
    }
    LaunchedEffect(view, scrollToBottom) {
        if (scrollToBottom) {
            view.scrollToBottom()
            onScrolledToBottom()
        }
    }
    // AndroidView runs its factory once, so another terminal needs an AndroidView of its own.
    key(view) {
        AndroidView(
            factory = { view },
            update = {
                it.applyTerminalColors(colors)
                it.fontSize = fontSizePt.toFloat()
                it.readOnly = readOnly
                it.sharedGrid = listOf(grid.cols, grid.rows)
                it.composingText = composingText
            },
            modifier = modifier,
        )
    }
}

private fun createTerminalView(context: Context): GoatTerminalCoreView {
    val bridge = TerminalNativeBridges.available()
    TerminalNativeBridges.nativeLoadError?.let { GoatCoreLog.w("libghostty-vt did not load; using the Kotlin terminal", it) }
    return GoatTerminalCoreView(context) { bridge }
}

private fun GoatTerminalCoreView.applyTerminalColors(colors: GoatColorTokens) {
    // The dark canvas has its own surface; the light one sits on the screen, as TerminalViewportCard draws it.
    backgroundColorHex = (if (colors.isDark) colors.terminalCanvas else colors.screen).hex()
    foregroundColorHex = (if (colors.isDark) colors.terminalForeground else colors.foreground).hex()
    themeConfig = terminalThemeConfig(colors)
}

/** RN buildGhosttyThemeConfig (terminalTheme.ts:118-131): the cursor and the 16 base colors. */
internal fun terminalThemeConfig(colors: GoatColorTokens): String = buildString {
    append("cursor-color=").append(colors.focus.hex())
    TerminalPalette.gridColors(colors.isDark).forEachIndexed { index, color ->
        append("\npalette=").append(index).append('=').append(color.hex())
    }
}

private fun Color.hex(): String = "#%06X".format(toArgb() and 0xFFFFFF)
