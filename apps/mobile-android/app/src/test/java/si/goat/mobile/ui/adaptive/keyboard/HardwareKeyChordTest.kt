package si.goat.mobile.ui.adaptive.keyboard

import android.view.KeyEvent
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test
import si.goat.mobile.features.adaptive.keyboard.HardwareKeyChord
import si.goat.mobile.features.adaptive.keyboard.HardwareKeyboardCommand
import si.goat.mobile.features.adaptive.keyboard.commandFor

/**
 * Pure JVM tests for [HardwareKeyboardCommand] wire encoding and [commandFor] chord mapping.
 * Ports `GoatKeyboardCommandsDispatcherTest`
 * (`native/android/libs/goat-platform-core/src/test/java/si/goat/mobile/platform/GoatKeyboardCommandsDispatcherTest.kt`).
 */
class HardwareKeyChordTest {
    private val allCommands: Set<HardwareKeyboardCommand> = HardwareKeyboardCommand.entries.toSet()

    @Test
    fun wireStringsMatchRnContractAndRoundTrip() {
        val expectedWire = mapOf(
            HardwareKeyboardCommand.CommandPalette to "commandPalette",
            HardwareKeyboardCommand.PaletteNext to "paletteNext",
            HardwareKeyboardCommand.PalettePrevious to "palettePrevious",
            HardwareKeyboardCommand.PaletteDismiss to "paletteDismiss",
            HardwareKeyboardCommand.NewTask to "newTask",
            HardwareKeyboardCommand.FocusSearch to "focusSearch",
            HardwareKeyboardCommand.Back to "back",
            HardwareKeyboardCommand.Files to "files",
            HardwareKeyboardCommand.Terminal to "terminal",
            HardwareKeyboardCommand.Review to "review",
            HardwareKeyboardCommand.CopyThreadReference to "copyThreadReference",
            HardwareKeyboardCommand.ToggleSidebar to "toggleSidebar",
            HardwareKeyboardCommand.CycleHost to "cycleHost",
            HardwareKeyboardCommand.ThreadJump1 to "thread.jump.1",
            HardwareKeyboardCommand.ThreadJump2 to "thread.jump.2",
            HardwareKeyboardCommand.ThreadJump3 to "thread.jump.3",
            HardwareKeyboardCommand.ThreadJump4 to "thread.jump.4",
            HardwareKeyboardCommand.ThreadJump5 to "thread.jump.5",
            HardwareKeyboardCommand.ThreadJump6 to "thread.jump.6",
            HardwareKeyboardCommand.ThreadJump7 to "thread.jump.7",
            HardwareKeyboardCommand.ThreadJump8 to "thread.jump.8",
            HardwareKeyboardCommand.ThreadJump9 to "thread.jump.9",
        )
        assertEquals(HardwareKeyboardCommand.entries.size, expectedWire.size)
        for ((command, wire) in expectedWire) {
            assertEquals(wire, command.wire)
            assertEquals(command, HardwareKeyboardCommand.fromWire(wire))
        }
        assertNull(HardwareKeyboardCommand.fromWire("unknown"))
        assertNull(HardwareKeyboardCommand.fromWire("thread.jump.0"))
        assertNull(HardwareKeyboardCommand.fromWire("thread.jump.10"))
    }

    @Test
    fun ignoresKeyUpRepeatsDisabledCommandsAndUnsupportedModifiers() {
        assertNull(
            commandFor(
                HardwareKeyChord(KeyEvent.KEYCODE_K, isKeyDown = false, ctrl = true),
                allCommands,
            ),
        )
        assertNull(
            commandFor(
                HardwareKeyChord(KeyEvent.KEYCODE_K, repeatCount = 1, ctrl = true),
                allCommands,
            ),
        )
        assertNull(
            commandFor(
                HardwareKeyChord(KeyEvent.KEYCODE_K, ctrl = true, meta = true),
                allCommands,
            ),
        )
        assertNull(
            commandFor(
                HardwareKeyChord(KeyEvent.KEYCODE_K, ctrl = true, alt = true),
                allCommands,
            ),
        )
        assertNull(
            commandFor(
                HardwareKeyChord(KeyEvent.KEYCODE_F, ctrl = true, shift = true, alt = true),
                allCommands,
            ),
        )
        assertNull(
            commandFor(
                HardwareKeyChord(KeyEvent.KEYCODE_F, ctrl = true, shift = true, meta = true),
                allCommands,
            ),
        )
        assertNull(
            commandFor(
                HardwareKeyChord(KeyEvent.KEYCODE_ESCAPE, shift = true),
                allCommands,
            ),
        )
        assertNull(
            commandFor(
                HardwareKeyChord(KeyEvent.KEYCODE_ESCAPE, alt = true),
                allCommands,
            ),
        )
        assertNull(
            commandFor(
                HardwareKeyChord(KeyEvent.KEYCODE_ESCAPE, meta = true),
                allCommands,
            ),
        )
        assertNull(
            commandFor(
                HardwareKeyChord(KeyEvent.KEYCODE_K, ctrl = true),
                emptySet(),
            ),
        )
        assertNull(
            commandFor(
                HardwareKeyChord(KeyEvent.KEYCODE_C, ctrl = true, shift = true),
                setOf(HardwareKeyboardCommand.Files),
            ),
        )
    }
}
