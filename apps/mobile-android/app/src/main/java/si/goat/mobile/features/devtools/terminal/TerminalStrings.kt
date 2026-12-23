package si.goat.mobile.features.devtools.terminal

import android.content.res.Resources
import androidx.annotation.StringRes
import androidx.compose.runtime.Composable
import androidx.compose.ui.res.stringResource
import si.goat.mobile.R
import si.goat.mobile.features.devtools.TerminalStatus

/**
 * Terminal messages that are made outside a composable, such as banners and refused actions. The terminal screens hand
 * over the resources of the language the app shows. Until one has opened, the messages are English.
 */
object TerminalStrings {
    @Volatile private var resources: Resources? = null

    fun bind(resources: Resources) { this.resources = resources }

    private fun text(@StringRes id: Int, english: String, vararg args: Any): String =
        resources?.getString(id, *args) ?: english.format(*args)

    val restartNeedsHost get() = text(R.string.b25_a4_restart_needs_host, "Restarting needs a connected computer.")
    val reconnectStalled get() = text(
        R.string.b25_a4_reconnect_stalled,
        "The computer did not answer for this terminal. Try again, or restart the terminal from the menu.",
    )
    val pasteFailed get() = text(R.string.b25_a4_paste_failed, "Could not send the paste.")
    val cancelled get() = text(R.string.b25_a4_op_cancelled, "The terminal action was cancelled.")
    val failed get() = text(R.string.b25_a4_op_failed, "The terminal action did not work.")
    val closed get() = text(R.string.b25_a4_closed, "Terminal closed.")
    val openThreadToConnect get() = text(R.string.b25_a4_no_thread_connect, "Open a thread to connect to its terminal.")
    val openThreadToStart get() = text(R.string.b25_a4_no_thread_start, "Open a thread to start a terminal.")
    val notConnected get() = text(R.string.b25_a4_not_connected, "The computer is not connected.")
    val gone get() = text(R.string.b25_a4_gone, "This terminal is no longer open. Start a new one.")
    val tuiUnavailable get() = text(R.string.b25_a4_tui_unavailable, "Opening CLI TUI requires a live connected host.")
    val tuiNeedsThread get() = text(R.string.b25_a4_tui_no_thread, "Open a thread to launch CLI TUI.")

    fun reconnected(title: String) = text(R.string.b25_a4_reconnected, "Reconnected %1\$s.", title)
    fun endedShowingOther(title: String) = text(R.string.b25_a4_ended_other, "%1\$s ended. Showing another open terminal.", title)
    fun copied(title: String) = text(R.string.b25_a4_copied, "Copied the output of %1\$s.", title)
    fun cleared(title: String) = text(R.string.b25_a4_cleared, "Cleared the history of %1\$s.", title)
    fun tuiOpened(title: String) = text(R.string.b25_a4_tui_opened, "Opened %1\$s TUI session.", title)
}

@get:StringRes
internal val TerminalStatus.labelRes: Int
    get() = when (this) {
        TerminalStatus.STARTING -> R.string.b25_a4_status_starting
        TerminalStatus.RUNNING -> R.string.b25_a4_status_running
        TerminalStatus.RECONNECTING -> R.string.b25_a4_status_reconnecting
        TerminalStatus.EXITED -> R.string.b25_a4_status_exited
        TerminalStatus.CLOSED -> R.string.b25_a4_status_closed
        TerminalStatus.ERROR -> R.string.b25_a4_status_error
    }

/** What a screen reader says for a key of the key bar. */
@Composable
internal fun TerminalQuickKey.spokenLabel(): String =
    stringResource(R.string.b25_a4_send_key, nameRes?.let { stringResource(it) } ?: spokenName)
