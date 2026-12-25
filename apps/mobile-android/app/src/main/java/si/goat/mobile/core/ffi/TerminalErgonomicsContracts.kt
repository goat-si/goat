package si.goat.mobile.core.ffi

/**
 * Kotlin side of terminal_ergonomics.rs: the keys of the terminal's key bar and the text size a pinch leads to.
 * Implemented by DirectTerminalErgonomicsUniFfi in src/uniffiDirect (the Rust library) and src/uniffiStub (a JVM without it).
 */
interface TerminalErgonomicsFfi {
    /** The keys from left to right. */
    fun keyBar(isMac: Boolean): List<RustTerminalBarKey>

    /** The size after a pinch that began at [startPt]. A [scale] that is not a positive number changes nothing. */
    fun pinchFontSize(startPt: Double, scale: Double): Double
}

/** [bytes] is null for a key that acts in the app, such as a modifier or paste. */
data class RustTerminalBarKey(val id: String, val bytes: String?)
