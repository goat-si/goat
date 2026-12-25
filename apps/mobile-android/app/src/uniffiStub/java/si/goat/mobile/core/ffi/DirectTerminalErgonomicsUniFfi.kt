package si.goat.mobile.core.ffi

import kotlin.math.floor

/**
 * Stands in for terminal_ergonomics.rs on a JVM without the Rust library. An app never contains it.
 * TerminalErgonomicsVectorsTest holds it to the vectors of the Rust crate.
 */
internal object DirectTerminalErgonomicsUniFfi : TerminalErgonomicsFfi {
    private val bytes = mapOf(
        "up" to "\u001B[A", "down" to "\u001B[B", "left" to "\u001B[D", "right" to "\u001B[C", "escape" to "\u001B",
        "tab" to "\t", "ctrl_c" to "\u0003", "tilde" to "~", "pipe" to "|", "slash" to "/", "dash" to "-",
        "home" to "\u001B[H", "end" to "\u001B[F", "page_up" to "\u001B[5~", "page_down" to "\u001B[6~",
        "shift_tab" to "\u001B[Z", "shift_left" to "\u001B[1;2D",
    )

    override fun keyBar(isMac: Boolean): List<RustTerminalBarKey> = buildList {
        addAll(listOf("up", "down", "left", "right", "escape"))
        addAll(if (isMac) listOf("cmd", "ctrl") else listOf("ctrl", "alt"))
        addAll(
            listOf(
                "tab", "ctrl_c", "paste", "clear", "tilde", "pipe", "slash", "dash", "home", "end", "page_up", "page_down",
                "shift_tab", "shift_left", "compose", "browse",
            ),
        )
    }.map { RustTerminalBarKey(it, bytes[it]) }

    override fun pinchFontSize(startPt: Double, scale: Double): Double {
        val snapped = floor(startPt * (if (scale.isFinite() && scale > 0.0) scale else 1.0) / 0.5 + 0.5) * 0.5
        return if (snapped.isNaN()) 6.0 else snapped.coerceIn(6.0, 14.0)
    }
}
