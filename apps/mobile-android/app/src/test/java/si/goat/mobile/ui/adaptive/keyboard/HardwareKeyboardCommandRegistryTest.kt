package si.goat.mobile.ui.adaptive.keyboard

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.features.adaptive.keyboard.HardwareKeyboardCommand
import si.goat.mobile.features.adaptive.keyboard.HardwareKeyboardCommandRegistry

/** Terminal focus tracking, and a handler that unregisters itself while it runs. */
class HardwareKeyboardCommandRegistryTest {
    @Test
    fun handlerUnregisteringItselfDuringDispatchDoesNotThrow() {
        val registry = HardwareKeyboardCommandRegistry()
        val calls = mutableListOf<String>()

        registry.register(listOf(HardwareKeyboardCommand.FocusSearch), priority = 0) {
            calls += "fallback"
            true
        }
        lateinit var unregisterSelf: () -> Unit
        unregisterSelf = registry.register(listOf(HardwareKeyboardCommand.FocusSearch), priority = 1) {
            calls += "self-removing"
            unregisterSelf()
            false
        }

        assertTrue(registry.dispatch(HardwareKeyboardCommand.FocusSearch))
        assertEquals(listOf("self-removing", "fallback"), calls)
        assertEquals(setOf(HardwareKeyboardCommand.FocusSearch), registry.registeredCommands)
    }

    @Test
    fun tracksTerminalFocusAcrossDirectWritesAndOverlappingCaptureTokens() {
        val registry = HardwareKeyboardCommandRegistry()
        assertFalse(registry.terminalFocused)

        registry.terminalFocused = true
        assertTrue(registry.terminalFocused)
        registry.terminalFocused = false
        assertFalse(registry.terminalFocused)

        val terminalA = Any()
        val terminalB = Any()
        registry.setTerminalFocusCaptured(terminalA, focused = true)
        assertTrue(registry.terminalFocused)

        // Disposing an unfocused second terminal must not clear terminalA's focus.
        registry.setTerminalFocusCaptured(terminalB, focused = false)
        assertTrue(registry.terminalFocused)

        // Overlapping transition: terminalB focuses before terminalA blurs.
        registry.setTerminalFocusCaptured(terminalB, focused = true)
        registry.setTerminalFocusCaptured(terminalA, focused = false)
        assertTrue(registry.terminalFocused)

        registry.setTerminalFocusCaptured(terminalB, focused = false)
        assertFalse(registry.terminalFocused)
    }
}
