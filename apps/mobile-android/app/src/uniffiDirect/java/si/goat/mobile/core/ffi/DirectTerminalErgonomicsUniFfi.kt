package si.goat.mobile.core.ffi

import expo.modules.goatpenrs.core.terminalKeyBar as nativeTerminalKeyBar
import expo.modules.goatpenrs.core.terminalPinchFontSize as nativeTerminalPinchFontSize

/** terminal_ergonomics.rs through the generated bindings. */
internal object DirectTerminalErgonomicsUniFfi : TerminalErgonomicsFfi {
    override fun keyBar(isMac: Boolean): List<RustTerminalBarKey> = nativeTerminalKeyBar(isMac).map { RustTerminalBarKey(it.id, it.bytes) }

    override fun pinchFontSize(startPt: Double, scale: Double): Double = nativeTerminalPinchFontSize(startPt, scale)
}
