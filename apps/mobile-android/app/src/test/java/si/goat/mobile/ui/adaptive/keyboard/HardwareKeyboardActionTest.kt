package si.goat.mobile.ui.adaptive.keyboard

import android.view.KeyEvent
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatFilesScope
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.navigation.GoatThreadTarget
import si.goat.mobile.features.adaptive.keyboard.HardwareKeyChord
import si.goat.mobile.features.adaptive.keyboard.HardwareKeyboardCommand
import si.goat.mobile.features.adaptive.keyboard.HardwareKeyboardCommandRegistry
import si.goat.mobile.features.adaptive.keyboard.handleHardwareKeyChord

/** Hardware shortcuts are left to the terminal while it has the focus. */
class HardwareKeyboardActionTest {
    private val threadRef = GoatThreadRef(environmentId = "env-1", threadId = "t-1")
    private val threadRoute = GoatRoute.Thread(GoatThreadTarget.Existing(threadRef))

    private fun navigator(vararg missing: GoatRouteName): GoatNavigator {
        val registry = GoatDestinationRegistry()
        GoatRouteName.entries.filter { it !in missing }.forEach { registry.register(it) { } }
        return GoatNavigator(
            state = GoatNavigationState(),
            registry = registry,
            onUnregisteredRoute = { throw AssertionError("Unexpected unregistered route: $it") },
        )
    }

    @Test
    fun handleHardwareKeyChordBypassesAllShortcutsWhileTerminalFocused() {
        val nav = navigator()
        nav.selectDetail(threadRoute)
        val registry = HardwareKeyboardCommandRegistry().apply {
            terminalFocused = true
        }
        var paletteOpened = 0
        var newTasks = 0

        assertFalse(
            handleHardwareKeyChord(
                chord = HardwareKeyChord(KeyEvent.KEYCODE_K, ctrl = true),
                navigator = nav,
                registry = registry,
                onNewTask = { newTasks += 1 },
                onOpenPalette = { paletteOpened += 1 },
                onCopyThreadReference = null,
                onGoBack = { nav.goBack() },
            ),
        )
        assertFalse(
            handleHardwareKeyChord(
                chord = HardwareKeyChord(KeyEvent.KEYCODE_N, ctrl = true),
                navigator = nav,
                registry = registry,
                onNewTask = { newTasks += 1 },
                onOpenPalette = { paletteOpened += 1 },
                onCopyThreadReference = null,
                onGoBack = { nav.goBack() },
            ),
        )
        assertFalse(
            handleHardwareKeyChord(
                chord = HardwareKeyChord(KeyEvent.KEYCODE_LEFT_BRACKET, ctrl = true),
                navigator = nav,
                registry = registry,
                onNewTask = { newTasks += 1 },
                onOpenPalette = { paletteOpened += 1 },
                onCopyThreadReference = null,
                onGoBack = { nav.goBack() },
            ),
        )
        assertEquals(0, paletteOpened)
        assertEquals(0, newTasks)
        assertEquals(threadRoute, nav.topRoute)
    }

    @Test
    fun handleHardwareKeyChordExecutesNavigationCallbacksAndRegistryHandlers() {
        val nav = navigator(GoatRouteName.ThreadReview)
        val registry = HardwareKeyboardCommandRegistry()
        var paletteOpened = 0
        var newTasks = 0
        val copiedRefs = mutableListOf<GoatThreadRef>()
        val searchCalls = mutableListOf<HardwareKeyboardCommand>()

        registry.register(listOf(HardwareKeyboardCommand.FocusSearch)) { cmd ->
            searchCalls += cmd
            true
        }

        // At Home: Back is not enabled, Ctrl+N works when callback provided, Ctrl+K opens palette.
        assertFalse(
            handleHardwareKeyChord(
                chord = HardwareKeyChord(KeyEvent.KEYCODE_LEFT_BRACKET, ctrl = true),
                navigator = nav,
                registry = registry,
                onNewTask = { newTasks += 1 },
                onOpenPalette = { paletteOpened += 1 },
                onCopyThreadReference = { copiedRefs += it },
                onGoBack = { nav.goBack() },
            ),
        )
        assertFalse(
            handleHardwareKeyChord(
                chord = HardwareKeyChord(KeyEvent.KEYCODE_N, ctrl = true),
                navigator = nav,
                registry = registry,
                onNewTask = null,
                onOpenPalette = { paletteOpened += 1 },
                onCopyThreadReference = { copiedRefs += it },
                onGoBack = { nav.goBack() },
            ),
        )
        assertTrue(
            handleHardwareKeyChord(
                chord = HardwareKeyChord(KeyEvent.KEYCODE_N, ctrl = true),
                navigator = nav,
                registry = registry,
                onNewTask = { newTasks += 1 },
                onOpenPalette = { paletteOpened += 1 },
                onCopyThreadReference = { copiedRefs += it },
                onGoBack = { nav.goBack() },
            ),
        )
        assertTrue(
            handleHardwareKeyChord(
                chord = HardwareKeyChord(KeyEvent.KEYCODE_K, ctrl = true),
                navigator = nav,
                registry = registry,
                onNewTask = { newTasks += 1 },
                onOpenPalette = { paletteOpened += 1 },
                onCopyThreadReference = { copiedRefs += it },
                onGoBack = { nav.goBack() },
            ),
        )
        assertTrue(
            handleHardwareKeyChord(
                chord = HardwareKeyChord(KeyEvent.KEYCODE_F, ctrl = true),
                navigator = nav,
                registry = registry,
                onNewTask = { newTasks += 1 },
                onOpenPalette = { paletteOpened += 1 },
                onCopyThreadReference = { copiedRefs += it },
                onGoBack = { nav.goBack() },
            ),
        )
        assertEquals(1, newTasks)
        assertEquals(1, paletteOpened)
        assertEquals(listOf(HardwareKeyboardCommand.FocusSearch), searchCalls)

        // Open a thread: Files & Terminal navigate, unregistered Review does not consume, Copy fires.
        nav.selectDetail(threadRoute)
        assertFalse(
            handleHardwareKeyChord(
                chord = HardwareKeyChord(KeyEvent.KEYCODE_R, ctrl = true, shift = true),
                navigator = nav,
                registry = registry,
                onNewTask = { newTasks += 1 },
                onOpenPalette = { paletteOpened += 1 },
                onCopyThreadReference = { copiedRefs += it },
                onGoBack = { nav.goBack() },
            ),
        )
        assertTrue(
            handleHardwareKeyChord(
                chord = HardwareKeyChord(KeyEvent.KEYCODE_C, ctrl = true, shift = true),
                navigator = nav,
                registry = registry,
                onNewTask = { newTasks += 1 },
                onOpenPalette = { paletteOpened += 1 },
                onCopyThreadReference = { copiedRefs += it },
                onGoBack = { nav.goBack() },
            ),
        )
        assertEquals(listOf(threadRef), copiedRefs)

        assertTrue(
            handleHardwareKeyChord(
                chord = HardwareKeyChord(KeyEvent.KEYCODE_F, ctrl = true, shift = true),
                navigator = nav,
                registry = registry,
                onNewTask = { newTasks += 1 },
                onOpenPalette = { paletteOpened += 1 },
                onCopyThreadReference = { copiedRefs += it },
                onGoBack = { nav.goBack() },
            ),
        )
        assertEquals(
            GoatRoute.ThreadFiles(GoatFilesScope(environmentId = "env-1", threadId = "t-1")),
            nav.topRoute,
        )

        // Pressing Ctrl+Shift+F again while on ThreadFiles consumes without pushing again.
        val stackSizeOnFiles = nav.stack.size
        assertTrue(
            handleHardwareKeyChord(
                chord = HardwareKeyChord(KeyEvent.KEYCODE_F, ctrl = true, shift = true),
                navigator = nav,
                registry = registry,
                onNewTask = { newTasks += 1 },
                onOpenPalette = { paletteOpened += 1 },
                onCopyThreadReference = { copiedRefs += it },
                onGoBack = { nav.goBack() },
            ),
        )
        assertEquals(stackSizeOnFiles, nav.stack.size)

        // Navigate to terminal, verify CopyThreadReference is disabled there, then Back pops.
        assertTrue(
            handleHardwareKeyChord(
                chord = HardwareKeyChord(KeyEvent.KEYCODE_T, ctrl = true, shift = true),
                navigator = nav,
                registry = registry,
                onNewTask = { newTasks += 1 },
                onOpenPalette = { paletteOpened += 1 },
                onCopyThreadReference = { copiedRefs += it },
                onGoBack = { nav.goBack() },
            ),
        )
        assertEquals(GoatRoute.ThreadTerminal(threadRef), nav.topRoute)
        assertFalse(
            handleHardwareKeyChord(
                chord = HardwareKeyChord(KeyEvent.KEYCODE_C, ctrl = true, shift = true),
                navigator = nav,
                registry = registry,
                onNewTask = { newTasks += 1 },
                onOpenPalette = { paletteOpened += 1 },
                onCopyThreadReference = { copiedRefs += it },
                onGoBack = { nav.goBack() },
            ),
        )
        assertEquals(1, copiedRefs.size)

        assertTrue(
            handleHardwareKeyChord(
                chord = HardwareKeyChord(KeyEvent.KEYCODE_LEFT_BRACKET, ctrl = true),
                navigator = nav,
                registry = registry,
                onNewTask = { newTasks += 1 },
                onOpenPalette = { paletteOpened += 1 },
                onCopyThreadReference = { copiedRefs += it },
                onGoBack = { nav.goBack() },
            ),
        )
        assertEquals(GoatRouteName.ThreadFiles, nav.topRoute?.name)
    }
}
