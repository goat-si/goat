package si.goat.mobile.ui.adaptive.keyboard

import android.view.KeyEvent
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.features.adaptive.keyboard.HardwareKeyChord
import si.goat.mobile.features.adaptive.keyboard.HardwareKeyboardCommand
import si.goat.mobile.features.adaptive.keyboard.THREAD_JUMP_COMMANDS
import si.goat.mobile.features.adaptive.keyboard.commandFor
import si.goat.mobile.features.adaptive.keyboard.threadJumpIndex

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
    fun threadJumpCommandsAndIndexMatchContracts() {
        assertEquals(9, THREAD_JUMP_COMMANDS.size)
        THREAD_JUMP_COMMANDS.forEachIndexed { index, command ->
            assertEquals("thread.jump.${index + 1}", command.wire)
            assertEquals(index, threadJumpIndex(command))
            assertTrue(command.isThreadJump)
        }
        val nonJumps = HardwareKeyboardCommand.entries.filter { it !in THREAD_JUMP_COMMANDS }
        assertTrue(nonJumps.isNotEmpty())
        for (command in nonJumps) {
            assertEquals(-1, threadJumpIndex(command))
            assertFalse(command.isThreadJump)
        }
    }

    @Test
    fun mapsAllUnmodifiedPaletteChords() {
        assertEquals(
            HardwareKeyboardCommand.PaletteNext,
            commandFor(HardwareKeyChord(KeyEvent.KEYCODE_DPAD_DOWN), allCommands),
        )
        assertEquals(
            HardwareKeyboardCommand.PalettePrevious,
            commandFor(HardwareKeyChord(KeyEvent.KEYCODE_DPAD_UP), allCommands),
        )
        assertEquals(
            HardwareKeyboardCommand.PaletteDismiss,
            commandFor(HardwareKeyChord(KeyEvent.KEYCODE_ESCAPE), allCommands),
        )
        assertNull(commandFor(HardwareKeyChord(KeyEvent.KEYCODE_ENTER), allCommands))
        assertNull(commandFor(HardwareKeyChord(KeyEvent.KEYCODE_A), allCommands))
        assertNull(commandFor(HardwareKeyChord(KeyEvent.KEYCODE_ESCAPE), emptySet()))
    }

    @Test
    fun mapsAllCtrlChordsIncludingCtrlKFallback() {
        assertEquals(
            HardwareKeyboardCommand.NewTask,
            commandFor(HardwareKeyChord(KeyEvent.KEYCODE_N, ctrl = true), allCommands),
        )
        assertEquals(
            HardwareKeyboardCommand.FocusSearch,
            commandFor(HardwareKeyChord(KeyEvent.KEYCODE_F, ctrl = true), allCommands),
        )
        assertEquals(
            HardwareKeyboardCommand.CommandPalette,
            commandFor(HardwareKeyChord(KeyEvent.KEYCODE_K, ctrl = true), allCommands),
        )
        assertEquals(
            HardwareKeyboardCommand.FocusSearch,
            commandFor(
                HardwareKeyChord(KeyEvent.KEYCODE_K, ctrl = true),
                setOf(HardwareKeyboardCommand.FocusSearch),
            ),
        )
        assertNull(
            commandFor(
                HardwareKeyChord(KeyEvent.KEYCODE_K, ctrl = true),
                setOf(HardwareKeyboardCommand.NewTask),
            ),
        )
        assertEquals(
            HardwareKeyboardCommand.Back,
            commandFor(HardwareKeyChord(KeyEvent.KEYCODE_LEFT_BRACKET, ctrl = true), allCommands),
        )
        assertEquals(
            HardwareKeyboardCommand.ToggleSidebar,
            commandFor(HardwareKeyChord(KeyEvent.KEYCODE_BACKSLASH, ctrl = true), allCommands),
        )
        val digitKeyCodes = listOf(
            KeyEvent.KEYCODE_1,
            KeyEvent.KEYCODE_2,
            KeyEvent.KEYCODE_3,
            KeyEvent.KEYCODE_4,
            KeyEvent.KEYCODE_5,
            KeyEvent.KEYCODE_6,
            KeyEvent.KEYCODE_7,
            KeyEvent.KEYCODE_8,
            KeyEvent.KEYCODE_9,
        )
        digitKeyCodes.forEachIndexed { index, keyCode ->
            assertEquals(
                THREAD_JUMP_COMMANDS[index],
                commandFor(HardwareKeyChord(keyCode, ctrl = true), allCommands),
            )
        }
        assertNull(commandFor(HardwareKeyChord(KeyEvent.KEYCODE_0, ctrl = true), allCommands))
        assertNull(commandFor(HardwareKeyChord(KeyEvent.KEYCODE_Z, ctrl = true), allCommands))
    }

    @Test
    fun mapsAllCtrlShiftChords() {
        assertEquals(
            HardwareKeyboardCommand.CopyThreadReference,
            commandFor(HardwareKeyChord(KeyEvent.KEYCODE_C, ctrl = true, shift = true), allCommands),
        )
        assertEquals(
            HardwareKeyboardCommand.Files,
            commandFor(HardwareKeyChord(KeyEvent.KEYCODE_F, ctrl = true, shift = true), allCommands),
        )
        assertEquals(
            HardwareKeyboardCommand.CycleHost,
            commandFor(HardwareKeyChord(KeyEvent.KEYCODE_H, ctrl = true, shift = true), allCommands),
        )
        assertEquals(
            HardwareKeyboardCommand.Review,
            commandFor(HardwareKeyChord(KeyEvent.KEYCODE_R, ctrl = true, shift = true), allCommands),
        )
        assertEquals(
            HardwareKeyboardCommand.Terminal,
            commandFor(HardwareKeyChord(KeyEvent.KEYCODE_T, ctrl = true, shift = true), allCommands),
        )
        assertNull(
            commandFor(HardwareKeyChord(KeyEvent.KEYCODE_K, ctrl = true, shift = true), allCommands),
        )
        assertNull(
            commandFor(HardwareKeyChord(KeyEvent.KEYCODE_1, ctrl = true, shift = true), allCommands),
        )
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
