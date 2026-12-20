package si.goat.mobile.ui.adaptive.keyboard

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.features.adaptive.keyboard.HardwareKeyboardCommand
import si.goat.mobile.features.adaptive.keyboard.HardwareKeyboardCommandRegistry

/**
 * Pure JVM tests for [HardwareKeyboardCommandRegistry] priority ordering, fallthrough,
 * registration lifecycle, and terminal focus capture tracking.
 * Ports `apps/mobile/src/features/keyboard/hardwareKeyboardCommandPriority.test.tsx`.
 */
class HardwareKeyboardCommandRegistryTest {
    @Test
    fun runsHigherPriorityHandlerFirstWhateverRegisteredLast() {
        val registry = HardwareKeyboardCommandRegistry()
        val calls = mutableListOf<String>()

        registry.register(listOf(HardwareKeyboardCommand.FocusSearch), priority = 1) {
            calls += "find"
            true
        }
        registry.register(listOf(HardwareKeyboardCommand.FocusSearch), priority = 0) {
            calls += "list"
            true
        }

        assertTrue(registry.dispatch(HardwareKeyboardCommand.FocusSearch))
        assertEquals(listOf("find"), calls)
    }

    @Test
    fun fallsThroughToLowerPriorityHandlerWhenHigherPriorityPasses() {
        val registry = HardwareKeyboardCommandRegistry()
        val calls = mutableListOf<String>()

        registry.register(listOf(HardwareKeyboardCommand.FocusSearch), priority = 0) {
            calls += "list"
            true
        }
        registry.register(listOf(HardwareKeyboardCommand.FocusSearch), priority = 1) {
            calls += "find"
            false
        }

        assertTrue(registry.dispatch(HardwareKeyboardCommand.FocusSearch))
        assertEquals(listOf("find", "list"), calls)
    }

    @Test
    fun conversationFindWinsWhenOnScreenAndLeavesFocusSearchToListWhenCovered() {
        val registry = HardwareKeyboardCommandRegistry()
        val calls = mutableListOf<String>()
        var openFindKey: String? = null

        registry.register(listOf(HardwareKeyboardCommand.FocusSearch), priority = 0) {
            calls += "list"
            true
        }

        // Covered conversation does not register (or unregisters) its find shortcut.
        assertTrue(registry.dispatch(HardwareKeyboardCommand.FocusSearch))
        assertEquals(listOf("list"), calls)
        assertNull(openFindKey)

        // Conversation comes on screen and registers at priority 1.
        val unregisterFind = registry.register(listOf(HardwareKeyboardCommand.FocusSearch), priority = 1) {
            openFindKey = "env:t1"
            true
        }
        assertTrue(registry.dispatch(HardwareKeyboardCommand.FocusSearch))
        assertEquals(listOf("list"), calls)
        assertEquals("env:t1", openFindKey)

        // Covered again -> list search resumes handling FocusSearch.
        unregisterFind()
        assertTrue(registry.dispatch(HardwareKeyboardCommand.FocusSearch))
        assertEquals(listOf("list", "list"), calls)
    }

    @Test
    fun runsNewestRegistrationFirstWithinSamePriorityAndFallsThrough() {
        val registry = HardwareKeyboardCommandRegistry()
        val calls = mutableListOf<String>()

        registry.register(listOf(HardwareKeyboardCommand.FocusSearch), priority = 0) {
            calls += "older"
            true
        }
        registry.register(listOf(HardwareKeyboardCommand.FocusSearch), priority = 0) {
            calls += "newer"
            false
        }

        assertTrue(registry.dispatch(HardwareKeyboardCommand.FocusSearch))
        assertEquals(listOf("newer", "older"), calls)
    }

    @Test
    fun returnsFalseWhenNoHandlerMatchesOrAllHandlersPass() {
        val registry = HardwareKeyboardCommandRegistry()
        assertFalse(registry.dispatch(HardwareKeyboardCommand.ToggleSidebar))

        registry.register(listOf(HardwareKeyboardCommand.ToggleSidebar)) { false }
        assertFalse(registry.dispatch(HardwareKeyboardCommand.ToggleSidebar))
    }

    @Test
    fun tracksRegisteredCommandsAndIdempotentUnregister() {
        val registry = HardwareKeyboardCommandRegistry()
        assertEquals(emptySet<HardwareKeyboardCommand>(), registry.registeredCommands)

        val unregisterFirst = registry.register(
            listOf(
                HardwareKeyboardCommand.FocusSearch,
                HardwareKeyboardCommand.FocusSearch,
                HardwareKeyboardCommand.CycleHost,
            ),
        ) { true }
        assertEquals(
            setOf(HardwareKeyboardCommand.FocusSearch, HardwareKeyboardCommand.CycleHost),
            registry.registeredCommands,
        )

        val unregisterSecond = registry.register(listOf(HardwareKeyboardCommand.FocusSearch)) { true }
        assertEquals(
            setOf(HardwareKeyboardCommand.FocusSearch, HardwareKeyboardCommand.CycleHost),
            registry.registeredCommands,
        )

        // First unregister removes CycleHost, keeps FocusSearch because second is still registered.
        unregisterFirst()
        assertEquals(setOf(HardwareKeyboardCommand.FocusSearch), registry.registeredCommands)

        // Calling unregister a second time is a safe no-op.
        unregisterFirst()
        assertEquals(setOf(HardwareKeyboardCommand.FocusSearch), registry.registeredCommands)

        unregisterSecond()
        assertEquals(emptySet<HardwareKeyboardCommand>(), registry.registeredCommands)
    }

    @Test
    fun registeringEmptyCollectionIsANoOpAndDuplicateCommandsFireOnce() {
        val registry = HardwareKeyboardCommandRegistry()
        val unregisterEmpty = registry.register(emptyList()) { true }
        assertEquals(emptySet<HardwareKeyboardCommand>(), registry.registeredCommands)
        unregisterEmpty()

        var invocations = 0
        registry.register(
            listOf(HardwareKeyboardCommand.CycleHost, HardwareKeyboardCommand.CycleHost),
        ) {
            invocations += 1
            false
        }
        assertFalse(registry.dispatch(HardwareKeyboardCommand.CycleHost))
        assertEquals(1, invocations)
    }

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
