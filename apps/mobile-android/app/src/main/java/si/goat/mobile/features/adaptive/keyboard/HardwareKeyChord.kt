package si.goat.mobile.features.adaptive.keyboard

import android.view.KeyEvent as AndroidKeyEvent
import androidx.compose.ui.input.key.KeyEvent as ComposeKeyEvent

/**
 * Pure JVM representation of an Android hardware key event chord.
 *
 * Decouples shortcut resolution from constructing [AndroidKeyEvent] instances so chord mapping
 * stays deterministic and testable on the JVM without Robolectric.
 * Mirrors the fields inspected by `GoatKeyboardCommandsDispatcher.commandFor`
 * (`native/android/libs/goat-platform-core/src/main/java/si/goat/mobile/platform/GoatKeyboardCommandsCore.kt:28-62`).
 */
data class HardwareKeyChord(
    val keyCode: Int,
    val isKeyDown: Boolean = true,
    val repeatCount: Int = 0,
    val ctrl: Boolean = false,
    val shift: Boolean = false,
    val alt: Boolean = false,
    val meta: Boolean = false,
)

/**
 * Maps a Compose [ComposeKeyEvent] to a [HardwareKeyChord] using its underlying [AndroidKeyEvent].
 */
fun ComposeKeyEvent.toHardwareKeyChord(): HardwareKeyChord = toHardwareKeyChord(nativeKeyEvent)

/**
 * Maps an Android [AndroidKeyEvent] to a [HardwareKeyChord]
 * (`GoatKeyboardCommandsCore.kt:29-35`).
 */
fun toHardwareKeyChord(event: AndroidKeyEvent): HardwareKeyChord = HardwareKeyChord(
    keyCode = event.keyCode,
    isKeyDown = event.action == AndroidKeyEvent.ACTION_DOWN,
    repeatCount = event.repeatCount,
    ctrl = event.isCtrlPressed,
    shift = event.isShiftPressed,
    alt = event.isAltPressed,
    meta = event.isMetaPressed,
)

/**
 * Resolves [chord] to an enabled [HardwareKeyboardCommand], or `null` when the chord is not an
 * active shortcut.
 *
 * Exact port of `GoatKeyboardCommandsDispatcher.commandFor`
 * (`native/android/libs/goat-platform-core/src/main/java/si/goat/mobile/platform/GoatKeyboardCommandsCore.kt:28-62`):
 * - Only non-repeating key-down events are handled.
 * - Unmodified Down/Up/Escape map to palette navigation/dismissal.
 * - Any Alt or Meta modifier disables app shortcuts.
 * - Ctrl+Shift maps C/F/H/R/T to copyThreadReference/files/cycleHost/review/terminal.
 * - Ctrl maps N/F/K/[/\/1..9, with Ctrl+K falling back to `focusSearch` when `commandPalette`
 *   is not enabled.
 */
fun commandFor(
    chord: HardwareKeyChord,
    enabled: Set<HardwareKeyboardCommand>,
): HardwareKeyboardCommand? {
    if (!chord.isKeyDown || chord.repeatCount != 0) {
        return null
    }
    if (!chord.ctrl && !chord.alt && !chord.meta && !chord.shift) {
        return when (chord.keyCode) {
            AndroidKeyEvent.KEYCODE_DPAD_DOWN -> HardwareKeyboardCommand.PaletteNext
            AndroidKeyEvent.KEYCODE_DPAD_UP -> HardwareKeyboardCommand.PalettePrevious
            AndroidKeyEvent.KEYCODE_ESCAPE -> HardwareKeyboardCommand.PaletteDismiss
            else -> null
        }?.takeIf { it in enabled }
    }
    if (!chord.ctrl || chord.alt || chord.meta) {
        return null
    }
    if (chord.shift) {
        return when (chord.keyCode) {
            AndroidKeyEvent.KEYCODE_C -> HardwareKeyboardCommand.CopyThreadReference
            AndroidKeyEvent.KEYCODE_F -> HardwareKeyboardCommand.Files
            AndroidKeyEvent.KEYCODE_H -> HardwareKeyboardCommand.CycleHost
            AndroidKeyEvent.KEYCODE_R -> HardwareKeyboardCommand.Review
            AndroidKeyEvent.KEYCODE_T -> HardwareKeyboardCommand.Terminal
            else -> null
        }?.takeIf { it in enabled }
    }
    return when (chord.keyCode) {
        AndroidKeyEvent.KEYCODE_N -> HardwareKeyboardCommand.NewTask
        AndroidKeyEvent.KEYCODE_F -> HardwareKeyboardCommand.FocusSearch
        AndroidKeyEvent.KEYCODE_K -> {
            if (HardwareKeyboardCommand.CommandPalette in enabled) {
                HardwareKeyboardCommand.CommandPalette
            } else {
                HardwareKeyboardCommand.FocusSearch
            }
        }
        AndroidKeyEvent.KEYCODE_LEFT_BRACKET -> HardwareKeyboardCommand.Back
        AndroidKeyEvent.KEYCODE_BACKSLASH -> HardwareKeyboardCommand.ToggleSidebar
        in AndroidKeyEvent.KEYCODE_1..AndroidKeyEvent.KEYCODE_9 -> {
            THREAD_JUMP_COMMANDS[chord.keyCode - AndroidKeyEvent.KEYCODE_1]
        }
        else -> null
    }?.takeIf { it in enabled }
}
