package ai.trygoat.bridge.access

import android.view.KeyEvent
import ai.trygoat.bridge.control.BridgeControlState
import ai.trygoat.bridge.control.Origin
import ai.trygoat.bridge.control.PausedBy

/**
 * Volume down stops the computer at once, if the person turned that on. It never gives control back: once the person paused, the
 * key changes the volume again. Used on the main thread only.
 */
class VolumePauseKey(private val control: BridgeControlState, private val isWanted: () -> Boolean) {
    private var holding = false

    /** True when the key was used up here, so Android does not change the volume. */
    fun onKey(keyCode: Int, down: Boolean, repeat: Int): Boolean {
        if (keyCode != KeyEvent.KEYCODE_VOLUME_DOWN) return false
        // A press that was used up is used up to its end. Another app would else see a release without a press.
        if (!down) return holding.also { holding = false }
        if (repeat > 0) return holding
        val now = control.snapshot()
        // A pause by the host is not enough: the host can lift that one.
        holding = isWanted() && !now.revoked && now.pausedBy != PausedBy.PERSON
        if (holding) control.pause(Origin.PERSON)
        return holding
    }
}
